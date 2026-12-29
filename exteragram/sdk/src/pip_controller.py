"""Mini-pip for plugin ``__requirements__`` — pure Python (requests + packaging).

Resolution goes through the PyPI JSON API; only pure-Python wheels are
supported (``py3-none-any.whl`` / ``py2.py3-none-any.whl``). Packages are
extracted into ``<files>/plugins/shared_libs/<normalized_name>/<version>/``
and shared between plugins with reference counting tracked in
``shared_libs/manifest.json`` — removing a plugin drops dependencies no other
plugin needs anymore (PLUGINS-API.md §9).

Called from extera_utils.plugin_loader, which runs on the engine's
background executor thread, so network I/O here never touches the UI thread.
PyPI responses are cached in-memory for the process lifetime.
"""

import base64
import csv
import io
import json
import os
import platform
import re
import hashlib
import shutil
import sys
import tempfile
import threading
import types
import zipfile

import importlib as _importlib


class _LazyModule:
    def __init__(self, name):
        self._name = name
        self._module = None

    def _load(self):
        module = self._module
        if module is None:
            module = self._module = _importlib.import_module(self._name)
        return module

    def __getattr__(self, attr):
        return getattr(self._load(), attr)


class _LazyAttr:
    def __init__(self, module, attr):
        self._module = module
        self._attr = attr
        self._value = None

    def _load(self):
        value = self._value
        if value is None:
            value = self._value = getattr(_importlib.import_module(self._module), self._attr)
        return value

    def __call__(self, *args, **kwargs):
        return self._load()(*args, **kwargs)

    def __getattr__(self, attr):
        return getattr(self._load(), attr)


requests = _LazyModule("requests")
Requirement = _LazyAttr("packaging.requirements", "Requirement")
Version = _LazyAttr("packaging.version", "Version")
SpecifierSet = _LazyAttr("packaging.specifiers", "SpecifierSet")


def _invalid_version():
    return _importlib.import_module("packaging.version").InvalidVersion

_PYPI_JSON = "https://pypi.org/pypi/{}/json"
_HTTP_TIMEOUT = 30
#: Потолок размера колеса, MAX_WHEEL_BYTES = 262144000: без него опечатка в имени зависимости может
#: утянуть на телефон гигабайты, а места на нём и так немного.
_MAX_WHEEL_BYTES = 250 * 1024 * 1024

_lock = threading.RLock()
_pypi_cache = {}          # normalized name -> PyPI JSON dict
# Serialize installs and removals without holding the manifest lock during HTTP.
_mutation_lock = threading.RLock()
_manifest_cache = None    # manifest dict, loaded lazily


# Paths / manifest

def _files_dir() -> str:
    """The app-private files dir (same source as the rest of the SDK).

    Falls back to $EXTERALESS_FILES_DIR so the controller stays testable on
    a host interpreter.
    """
    try:
        import file_utils
        path = file_utils.get_files_dir()
        if path:
            return path
    except Exception:
        pass
    path = os.environ.get("EXTERALESS_FILES_DIR")
    if path:
        return path
    raise RuntimeError("pip_controller: cannot resolve the app files directory")


def _shared_libs_dir() -> str:
    path = os.path.join(_files_dir(), "plugins", "shared_libs")
    os.makedirs(path, exist_ok=True)
    return path


def _manifest_path() -> str:
    return os.path.join(_shared_libs_dir(), "manifest.json")


class _ManifestError(RuntimeError):
    pass


def _validate_location(root, name, version, path):
    if path is None:
        return
    if not re.fullmatch(r"[a-z0-9]+(?:-[a-z0-9]+)*", name) or not re.fullmatch(
            r"[A-Za-z0-9][A-Za-z0-9.+!_-]*", version):
        raise _ManifestError(f"invalid package location for {name!r}")
    parent = os.path.join(root, name)
    if (path != os.path.join(parent, version) or os.path.islink(root)
            or os.path.islink(parent) or os.path.islink(path)):
        raise _ManifestError(f"unexpected package location for {name!r}")


def _load_manifest() -> dict:
    global _manifest_cache
    with _lock:
        if _manifest_cache is not None:
            return _manifest_cache
        path = _manifest_path()
        try:
            with open(path, "r", encoding="utf-8") as handle:
                data = json.load(handle)
            if not isinstance(data, dict) or not isinstance(data.get("packages"), dict):
                raise ValueError("bad manifest shape")
            for name, entry in data["packages"].items():
                if not isinstance(entry, dict) or not isinstance(entry.get("version"), str) \
                        or not isinstance(entry.get("plugins"), list) \
                        or not all(isinstance(owner, str) for owner in entry["plugins"]) \
                        or not isinstance(entry.get("path"), (str, type(None))):
                    raise ValueError(f"invalid package record for {name!r}")
                _validate_location(os.path.dirname(path), name, entry["version"], entry["path"])
        except FileNotFoundError:
            data = {"packages": {}}
        except (OSError, ValueError) as exc:
            # Never treat unreadable ownership data as an empty first install.
            raise _ManifestError(f"Cannot read shared dependency manifest: {exc}") from exc
        _manifest_cache = data
        return _manifest_cache


def _save_manifest() -> None:
    with _lock:
        if _manifest_cache is None:
            return
        path = _manifest_path()
        tmp = path + ".tmp"
        try:
            with open(tmp, "w", encoding="utf-8") as handle:
                json.dump(_manifest_cache, handle, indent=2, sort_keys=True)
            os.replace(tmp, path)
        except Exception:
            try:
                os.unlink(tmp)
            except OSError:
                pass
            raise


def _normalize(name: str) -> str:
    """PEP 503 normalization."""
    return re.sub(r"[-_.]+", "-", name).lower()


def _ensure_on_sys_path(path: str) -> None:
    with _lock:
        if sys.path_importer_cache.get(path) is None:
            sys.path_importer_cache.pop(path, None)
        if path not in sys.path:
            sys.path.insert(0, path)


def restore_sys_path() -> None:
    """Re-add every already-installed package to sys.path (engine start)."""
    with _lock:
        try:
            manifest = _load_manifest()
        except RuntimeError as exc:
            print(f"[exteraless:pip] {exc}", file=sys.stderr)
            return
        for entry in manifest["packages"].values():
            path = entry.get("path")
            if path and os.path.isdir(path):
                _ensure_on_sys_path(path)


# PyPI resolution

def _fetch_pypi_json(normalized_name: str) -> dict:
    with _lock:
        cached = _pypi_cache.get(normalized_name)
    if cached is not None:
        return cached
    try:
        response = requests.get(_PYPI_JSON.format(normalized_name),
                                timeout=_HTTP_TIMEOUT)
    except requests.RequestException as e:
        raise RuntimeError(f"failed to reach PyPI for {normalized_name!r}: {e}")
    if response.status_code == 404:
        raise RuntimeError(f"Package not found: {normalized_name!r}")
    try:
        response.raise_for_status()
        data = response.json()
    except Exception as e:
        raise RuntimeError(f"bad PyPI response for {normalized_name!r}: {e}")
    with _lock:
        _pypi_cache[normalized_name] = data
    return data


#: Имя пакета не совпадает с именем модуля чаще, чем кажется.
_IMPORT_ALIASES = {
    "python-telegram-bot": "telegram",
    "pytelegrambotapi": "telebot",
    "python-dotenv": "dotenv",
    "websocket-client": "websocket",
    "python-socks": "python_socks",
    "pysocks": "socks",
    "pyjwt": "jwt",
    "pillow": "PIL",
    "beautifulsoup4": "bs4",
    "pyyaml": "yaml",
    "python-dateutil": "dateutil",
    "msgpack-python": "msgpack",
    "opencv-python": "cv2",
    "scikit-learn": "sklearn",
    "protobuf": "google.protobuf",
    "pycryptodome": "Crypto",
    "pycryptodomex": "Cryptodome",
}


_bundled_versions = {}
_provided = set()


def bundled_version(name: str):
    """Версия пакета, вшитого в сборку приложения, или None.

    Chaquopy ставит часть колёс во время сборки — там же собираются нативные,
    которых на PyPI под Android нет вовсе. Ставить такое в рантайме не нужно
    и невозможно.
    """
    cached = _bundled_versions.get(name)
    if cached is not None:
        return cached
    from importlib.metadata import version as _version
    for candidate in (name, _normalize(name), name.replace("-", "_")):
        try:
            found = Version(_version(candidate))
        except Exception:
            continue
        _bundled_versions[name] = found
        return found
    return None


def is_provided(name: str) -> bool:
    """Есть ли пакет в сборке, даже если метаданные до него не достают.

    Chaquopy держит зависимости в своих архивах, и importlib.metadata видит
    их не всегда, — поэтому вторая попытка идёт по имени модуля.
    """
    if name in _provided:
        return True
    if bundled_version(name) is not None:
        _provided.add(name)
        return True
    import importlib.util
    key = _normalize(name)
    alias = _IMPORT_ALIASES.get(key)
    if key in {"pyjwt", "websocket-client", "python-telegram-bot", "pytelegrambotapi", "python-dotenv", "pysocks"} and bundled_version(alias) is not None:
        alias = None
    candidates = [alias, name.replace("-", "_"),
                  name.replace("-", "_").lower(), key.replace("-", "_")]
    for candidate in candidates:
        if not candidate:
            continue
        try:
            if importlib.util.find_spec(candidate) is not None:
                _provided.add(name)
                return True
        except Exception:
            continue
    return False


def _bundled_names() -> str:
    """Имена вшитых пакетов — для сообщения об ошибке."""
    try:
        from importlib.metadata import distributions
        names = sorted({d.metadata["Name"] for d in distributions()
                        if d.metadata and d.metadata["Name"]})
        return ", ".join(names)
    except Exception:
        return ""


def _pick_pure_wheel(pypi_data: dict, requirement: Requirement):
    """-> (Version, file dict) of the newest satisfying pure-Python wheel."""
    from packaging.tags import compatible_tags
    from packaging.utils import InvalidWheelFilename, parse_wheel_filename

    supported = set(compatible_tags(platforms=["any"]))
    python_version = platform.python_version()
    exact_pin = any(
        spec.operator in ("==", "===") and not spec.version.endswith(".*")
        for spec in requirement.specifier
    )
    best = None
    preview = None
    releases = pypi_data.get("releases") or {}
    for version_text, files in releases.items():
        try:
            version = Version(version_text)
        except _invalid_version():
            continue
        if not requirement.specifier.contains(version, prereleases=True):
            continue
        for file_info in sorted(files or [], key=lambda item: bool(item.get("yanked"))):
            if file_info.get("yanked") and not exact_pin:
                continue
            filename = file_info.get("filename") or ""
            if file_info.get("packagetype") != "bdist_wheel" or not filename.endswith("-none-any.whl"):
                continue
            try:
                name, wheel_version, _, tags = parse_wheel_filename(filename)
            except InvalidWheelFilename:
                continue
            if name != _normalize(requirement.name) or wheel_version != version or supported.isdisjoint(tags):
                continue
            requires_python = file_info.get("requires_python")
            if requires_python:
                try:
                    if not SpecifierSet(requires_python).contains(python_version):
                        continue
                except Exception:
                    continue
            if version.is_prerelease and not requirement.specifier.prereleases:
                if preview is None or version > preview[0]:
                    preview = (version, file_info)
            elif best is None or version > best[0]:
                best = (version, file_info)
            break  # one pure wheel per release is enough
    if best is None and requirement.specifier.prereleases is None:
        best = preview
    if best is None:
        spec = str(requirement.specifier) or "(any version)"
        bundled = _bundled_names()
        raise RuntimeError(
            f"{requirement.name} {spec}: на Android ставятся только чисто "
            "питоновские пакеты, а у этого есть нативная часть — её собирают "
            "вместе с приложением, а не по требованию плагина."
            + (f" Уже вшиты: {bundled}." if bundled else ""))
    return best


def _safe_extract(archive_bytes: bytes, target_dir: str) -> None:
    os.makedirs(target_dir, exist_ok=True)
    with zipfile.ZipFile(io.BytesIO(archive_bytes)) as zf:
        for member in zf.namelist():
            normalized = os.path.normpath(member)
            if normalized.startswith("..") or os.path.isabs(normalized):
                raise RuntimeError(f"unsafe path in wheel archive: {member!r}")
        zf.extractall(target_dir)


def _verify_digest(normalized_name: str, version: Version, file_info: dict,
                   payload: bytes) -> None:
    """Сверить sha256 с тем, что отдал индекс PyPI.

    Цифры нет — не повод отказывать (её нет у части старых релизов), но если
    она есть и не сходится, файл не наш и разворачивать его нельзя.
    """
    expected = (file_info.get("digests") or {}).get("sha256")
    if not expected:
        return
    actual = hashlib.sha256(payload).hexdigest()
    if actual != expected.lower():
        raise RuntimeError(
            f"sha256 mismatch for {normalized_name!r} {version}: "
            f"PyPI says {expected}, downloaded file is {actual}")


def _file_digest(path):
    digest = hashlib.sha256()
    with open(path, "rb") as stream:
        for chunk in iter(lambda: stream.read(65536), b""):
            digest.update(chunk)
    return "sha256=" + base64.urlsafe_b64encode(digest.digest()).rstrip(b"=").decode("ascii")


def _download_and_install(normalized_name: str, version: Version, file_info: dict) -> tuple:
    url = file_info.get("url")
    if not url:
        raise RuntimeError(f"No pure-Python wheel found for {normalized_name!r} "
                           f"{version} (file entry has no download URL)")
    declared = file_info.get("size")
    if isinstance(declared, int) and declared > _MAX_WHEEL_BYTES:
        raise RuntimeError(
            f"{normalized_name!r} {version} is {declared // (1024 * 1024)} MB, "
            f"over the {_MAX_WHEEL_BYTES // (1024 * 1024)} MB limit")
    try:
        response = requests.get(url, timeout=_HTTP_TIMEOUT * 2, stream=True)
        response.raise_for_status()
        chunks = []
        received = 0
        for chunk in response.iter_content(chunk_size=64 * 1024):
            if not chunk:
                continue
            received += len(chunk)
            # Проверяем по мере скачивания: заявленный размер PyPI может и
            # соврать, а память телефона кончится по-настоящему.
            if received > _MAX_WHEEL_BYTES:
                raise RuntimeError(
                    f"{normalized_name!r} {version} exceeds the "
                    f"{_MAX_WHEEL_BYTES // (1024 * 1024)} MB limit")
            chunks.append(chunk)
        payload = b"".join(chunks)
    except requests.RequestException as e:
        raise RuntimeError(f"failed to download {normalized_name!r} {version}: {e}")
    _verify_digest(normalized_name, version, file_info, payload)
    root = _shared_libs_dir()
    target = os.path.join(root, normalized_name, str(version))
    _validate_location(root, normalized_name, str(version), target)
    parent = os.path.dirname(target)
    os.makedirs(parent, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=parent) as staging:
        fresh = os.path.join(staging, "fresh")
        _safe_extract(payload, fresh)
        files = {}
        for folder, _, names in os.walk(fresh):
            for item in names:
                file = os.path.join(folder, item)
                files[os.path.relpath(file, fresh)] = [os.path.getsize(file), _file_digest(file)]
        if not files:
            raise RuntimeError(f"Empty wheel for {normalized_name}")
        backup = os.path.join(staging, "previous")
        if os.path.isdir(target):
            os.replace(target, backup)
        try:
            os.replace(fresh, target)
        except OSError:
            if os.path.isdir(backup):
                os.replace(backup, target)
            raise
    # A same-version repair must preserve module identity for running owners.
    _clear_finders(target)
    return target, files


def _complete(entry):
    path = entry.get("path")
    if not path or not os.path.isdir(path):
        return False
    try:
        files = entry.get("files")
        if files is None:
            # Older installs already have a wheel inventory. Avoid downloading them again.
            records = [os.path.join(path, d, "RECORD") for d in os.listdir(path)
                       if d.endswith(".dist-info")]
            if len(records) != 1:
                return False
            with open(records[0], encoding="utf-8", newline="") as stream:
                files = {name: [int(size) if size else None, digest]
                         for name, digest, size in csv.reader(stream)}
        if not isinstance(files, dict) or not files:
            return False
        for name, info in files.items():
            if isinstance(info, list):
                size, digest = info
                if not isinstance(digest, str):
                    return False
            else:
                size, digest = info, ""  # size-only inventories
            if os.path.isabs(name) or ".." in name.split(os.sep):
                return False
            file = os.path.join(path, name)
            if not os.path.isfile(file) or (size is not None and os.path.getsize(file) != size):
                return False
            if digest.startswith("sha256=") and _file_digest(file) != digest:
                return False
        return True
    except (OSError, ValueError, csv.Error):
        return False


def _forget_imports(path):
    prefix = os.path.abspath(path) + os.sep
    for name, module in sys.modules.copy().items():
        if not issubclass(type(module), types.ModuleType):
            continue
        origin = types.ModuleType.__getattribute__(module, "__dict__").get("__file__")
        if isinstance(origin, str) and origin.startswith(prefix) and sys.modules.get(name) is module:
            sys.modules.pop(name, None)
    _clear_finders(path)


def _clear_finders(path):
    prefix = os.path.abspath(path) + os.sep
    for cached in sys.path_importer_cache.copy():
        if cached == path or (isinstance(cached, str) and cached.startswith(prefix)):
            sys.path_importer_cache.pop(cached, None)
    _bundled_versions.clear()
    _provided.clear()


# Public API

def ensure_requirements(plugin_id: str, requirements) -> None:
    """Install (or reuse) every PEP 508 requirement of *plugin_id*.

    Raises RuntimeError with a clear message on unresolvable requirements,
    missing pure-Python wheels or version conflicts with packages already
    installed for other plugins.
    """
    parsed = _active_requirements(requirements or ())
    if not parsed:
        try:
            remove_requirements(plugin_id)
        except _ManifestError as exc:
            # A broken inventory must not disable unrelated dependency-free plugins.
            print(f"[exteraless:pip] {exc}", file=sys.stderr)
        return
    with _mutation_lock:
        previous = _load_manifest()["packages"]
        updated = previous.copy()
        paths = []
        created = []
        try:
            for name, requirement in parsed.items():
                entry = _prepare_package(plugin_id, name, requirement, previous.get(name))
                if entry is None:
                    continue
                updated[name] = entry
                paths.append(entry["path"])
                if name not in previous or previous[name]["version"] != entry["version"]:
                    created.append(entry["path"])
            with _lock:
                _reconcile(plugin_id, parsed, previous, updated)
        except Exception:
            # Keep repairs of packages that already belong to other plugins.
            for path in created:
                shutil.rmtree(path, ignore_errors=True)
                sys.path_importer_cache.pop(path, None)
            raise
        for path in paths:
            _ensure_on_sys_path(path)


def _active_requirements(requirements) -> dict:
    """Resolve the same marker-filtered names for installation and import checks."""
    parsed = {}
    for raw in requirements:
        try:
            requirement = Requirement(str(raw))
        except Exception as e:
            raise RuntimeError(f"invalid requirement {raw!r}: {e}")
        if requirement.marker is not None and not requirement.marker.evaluate():
            continue  # base marker support: python_version/sys_platform & co.
        if requirement.url is not None:
            raise RuntimeError(f"{requirement.name}: direct URL requirements are unsupported; use a PyPI version specifier")
        name = _normalize(requirement.name)
        if name in parsed:
            parsed[name].specifier &= requirement.specifier
        else:
            parsed[name] = requirement
    return parsed


def _prepare_package(plugin_id: str, name: str, requirement: Requirement, existing):
    if existing is not None:
        installed = Version(existing["version"])
        if not requirement.specifier.contains(installed, prereleases=True):
            if existing["plugins"] == [plugin_id]:
                version, info = _pick_pure_wheel(_fetch_pypi_json(name), requirement)
                path, files = _download_and_install(name, version, info)
                return dict(existing, version=str(version), path=path, files=files)
            others = ", ".join(existing.get("plugins") or ()) or "other plugins"
            raise RuntimeError(
                f"Dependency conflict: {name} {existing['version']} is already "
                f"installed for {others}, but {plugin_id!r} requires "
                f"'{requirement}'")

        path = existing.get("path")
        if not _complete(existing):
            # Other plugins may require a tighter pin than the new caller.
            pinned = Requirement(f"{name}=={installed}")
            version, info = _pick_pure_wheel(_fetch_pypi_json(name), pinned)
            if version != installed:
                raise RuntimeError(f"Cannot restore {name} {installed}")
            path, files = _download_and_install(name, version, info)
            existing = dict(existing, files=files)

        plugins = list(existing.get("plugins", []))
        if plugin_id not in plugins:
            plugins.append(plugin_id)
        return dict(existing, plugins=plugins, path=path)

    bundled = bundled_version(requirement.name)
    if bundled is not None:
        if not requirement.specifier.contains(bundled, prereleases=True):
            print(f"[exteraless:pip] {plugin_id!r} wants '{requirement}', "
                  f"the build ships {bundled} — using it anyway",
                  file=sys.stderr)
        return
    if is_provided(requirement.name):
        print(f"[exteraless:pip] '{requirement}' is already in the build",
              file=sys.stderr)
        return

    pypi_data = _fetch_pypi_json(name)
    version, file_info = _pick_pure_wheel(pypi_data, requirement)
    path, files = _download_and_install(name, version, file_info)
    return {"version": str(version), "path": path, "plugins": [plugin_id], "files": files}


def _commit_packages(updated: dict) -> None:
    manifest = _load_manifest()
    previous = manifest["packages"]
    manifest["packages"] = updated
    try:
        _save_manifest()
    except Exception:
        manifest["packages"] = previous
        raise


def _reconcile(plugin_id, active, previous, updated):
    for name, entry in previous.items():
        if name in active or plugin_id not in entry["plugins"]:
            continue
        owners = [owner for owner in entry["plugins"] if owner != plugin_id]
        if owners:
            updated[name] = dict(entry, plugins=owners)
        else:
            del updated[name]
    if updated == previous:
        return
    retained = {entry.get("path") for entry in updated.values()}
    retired = []
    root = _shared_libs_dir()
    for name, entry in previous.items():
        path = entry.get("path")
        if path and path not in retained:
            _validate_location(root, name, entry["version"], path)
            retired.append(path)
    _commit_packages(updated)
    for path in retired:
        while path in sys.path:
            sys.path.remove(path)
        _forget_imports(path)
        shutil.rmtree(path, ignore_errors=True)


def remove_requirements(plugin_id: str) -> None:
    """Drop the plugin's ownership and remove only orphaned packages."""
    with _mutation_lock, _lock:
        previous = _load_manifest()["packages"]
        _reconcile(plugin_id, (), previous, previous.copy())


def installed_packages() -> dict:
    """Snapshot of the manifest (name -> entry); for diagnostics/dev-server."""
    with _lock:
        return json.loads(json.dumps(_load_manifest()["packages"]))
