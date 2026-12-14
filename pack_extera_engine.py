#!/usr/bin/env python3
from __future__ import annotations
import argparse
import hashlib
import io
import stat
import json
import os
from pathlib import Path, PurePosixPath
import re
import struct
import tempfile
import zipfile
import zlib

MAX_TOTAL = 128 * 1024 * 1024
MAX_FILES = 20000
ABI = os.environ.get("ENGINE_ABI", "arm64-v8a")
if ABI not in ("arm64-v8a", "armeabi-v7a"):
    raise ValueError("Unsupported engine ABI")
REQUIRED_CLASSES = {
    "Lapp/exteraless/plugins/PluginsController;",
    "Lapp/exteraless/plugins/PythonPluginsEngine;",
    "Lcom/chaquo/python/Python;",
    "Lapp/exteraless/plugins/runtime/PackAndroidPlatform;",
    "Lapp/exteraless/plugins/runtime/PackRuntimeFiles;",
    "Ldesu/inugram/helpers/plugins/PythonPluginUi;",
    "Ldesu/inugram/helpers/plugins/PythonMenuBridge;",
}
PROVIDER_UI = re.compile(
    r"Ldesu/inugram/(?:helpers/plugins/Python(?:PluginUi|PluginTitles|MenuBridge)|"
    r"ui/settings/Python(?:EngineSettingsActivity|EnginePluginList|PluginPermissionsActivity|PluginSettingsActivity))"
    r"(?:\$[A-Za-z0-9_$-]+)?;"
)
HOST_PREFIXES = (
    "Landroid/", "Landroidx/", "Ljava/", "Ljavax/", "Lsun/",
    "Lkotlin/", "Lkotlinx/", "Lorg/telegram/", "Ldesu/inugram/",
    "Lua/lezneve/pluginguard/", "Lde/robv/android/xposed/",
)
NATIVE_NAMES = {
    "libchaquopy_java.so", "libpython3.11.so", "libpython3.so", "libc++_shared.so",
    *{f"lib{base}_{suffix}.so" for base in ("crypto", "ssl", "sqlite3")
      for suffix in ("chaquopy", "python")},
}

class InvalidPack(ValueError):
    pass

def require(ok, message):
    if not ok:
        raise InvalidPack(message)

def safe_path(name):
    require(isinstance(name, str) and name and "\\" not in name and ":" not in name,
            f"invalid path: {name!r}")
    parts = name.split("/")
    require(not name.startswith("/") and all(p not in ("", ".", "..") for p in parts)
            and all(ord(c) >= 32 for c in name), f"invalid path: {name!r}")
    return name

def parse_json(data, label):
    def pairs(items):
        result = {}
        for key, value in items:
            require(key not in result, f"duplicate JSON key in {label}: {key}")
            result[key] = value
        return result
    try:
        return json.loads(data.decode("utf-8"), object_pairs_hook=pairs)
    except (UnicodeError, json.JSONDecodeError) as exc:
        raise InvalidPack(f"invalid JSON: {label}") from exc

def defined_classes(data):
    require(len(data) >= 112 and data[:4] == b"dex\n"
            and data[4:8] in (b"035\0", b"037\0", b"038\0", b"039\0", b"040\0"),
            "unsupported DEX format")
    u32 = lambda off: struct.unpack_from("<I", data, off)[0]
    require(u32(32) == len(data) and u32(36) == 112 and u32(40) == 0x12345678,
            "invalid DEX header")
    require(data[12:32] == hashlib.sha1(data[32:]).digest(), "DEX SHA-1 mismatch")
    require(u32(8) == zlib.adler32(data[12:]) & 0xffffffff, "DEX checksum mismatch")
    def table(size_offset, width):
        count, start = u32(size_offset), u32(size_offset + 4)
        require(count <= 2_000_000 and (count == 0 or start >= 112)
                and start + count * width <= len(data), "DEX table out of bounds")
        return count, start
    strings, string_off = table(56, 4)
    types, type_off = table(64, 4)
    classes, class_off = table(96, 32)
    result = set()
    for i in range(classes):
        type_id = u32(class_off + i * 32)
        require(type_id < types, "invalid DEX class type")
        string_id = u32(type_off + type_id * 4)
        require(string_id < strings, "invalid DEX descriptor index")
        pos = u32(string_off + string_id * 4)
        size, shift = 0, 0
        for _ in range(5):
            require(pos < len(data), "truncated DEX string")
            byte = data[pos]; pos += 1
            size |= (byte & 0x7f) << shift; shift += 7
            if byte < 0x80:
                break
        else:
            raise InvalidPack("invalid DEX string length")
        end = data.find(b"\0", pos)
        require(end >= pos and end - pos <= 4096, "invalid DEX class descriptor")
        try:
            name = data[pos:end].decode("ascii")
        except UnicodeError as exc:
            raise InvalidPack("non-ASCII class name requires explicit review") from exc
        require(len(name) == size and re.fullmatch(r"L[A-Za-z0-9_$/-]+;", name),
                "invalid DEX class descriptor")
        require(name not in result, f"duplicate class definition: {name}")
        require(not name.startswith(HOST_PREFIXES) or PROVIDER_UI.fullmatch(name),
                f"host-owned class in engine: {name}")
        result.add(name)
    return result

def check_elf(data, name):
    size, kind, machine = (52, 1, 40) if ABI == "armeabi-v7a" else (64, 2, 183)
    require(len(data) >= size and data[:4] == b"\x7fELF" and data[4:7] == bytes((kind, 1, 1)),
            f"not little-endian ELF for {ABI}: {name}")
    require(struct.unpack_from("<HH", data, 16) == (3, machine), f"not {ABI} shared ELF: {name}")

def collect(root):
    require(root.is_dir() and not root.is_symlink(), "input must be a real directory")
    result = {}; total = 0
    for path in sorted(root.rglob("*")):
        require(not path.is_symlink() and not getattr(path.lstat(), "st_file_attributes", 0) & 0x400,
                f"symlink input: {path}")
        if path.is_dir():
            continue
        require(path.is_file(), f"non-regular input: {path}")
        name = safe_path(path.relative_to(root).as_posix())
        require(re.fullmatch(r"dex/classes(?:[2-9]|[1-9][0-9]+)?\.dex", name)
                or re.fullmatch(rf"jni/{ABI}/[A-Za-z0-9_.+-]+\.so", name)
                or name.startswith("assets/chaquopy/"), f"unexpected payload path: {name}")
        total += path.stat().st_size
        require(total <= MAX_TOTAL and len(result) < MAX_FILES, "pack inputs exceed size/count limit")
        data = path.read_bytes()
        require(len(data) == path.stat().st_size, f"input changed while reading: {name}")
        result[name] = data
    require(result, "empty input")
    return result

REQUIRED_SDK_MODULES = ("_sdk_version", "base_plugin", "plugin_settings", "extera_utils/plugin_loader", "elyxcore/_plugin_engine")

def validate(files):
    require("dex/classes.dex" in files, "missing dex/classes.dex")
    dexes = sorted((n for n in files if n.startswith("dex/")),
                   key=lambda n: int(re.search(r"classes(\d*)", n)[1] or 1))
    require(dexes == ["dex/classes.dex"] + [f"dex/classes{i}.dex" for i in range(2, len(dexes)+1)],
            "DEX sequence has gaps")
    classes = set()
    for name in dexes:
        new = defined_classes(files[name])
        require(not classes.intersection(new), "duplicate defined class across DEX files")
        classes.update(new)
    require(REQUIRED_CLASSES.issubset(classes), "missing Python engine/runtime class definitions")
    nested_total = 0
    for name, data in files.items():
        if name.startswith("assets/chaquopy/") and name.endswith((".imy", ".zip")):
            try:
                with zipfile.ZipFile(io.BytesIO(data)) as inner:
                    seen = set()
                    for entry in inner.infolist():
                        clean = entry.filename.rstrip("/") if entry.is_dir() else entry.filename
                        safe_path(clean)
                        require(entry.filename not in seen, f"duplicate nested ZIP path: {name}")
                        seen.add(entry.filename)
                        require(not stat.S_ISLNK(entry.external_attr >> 16) and not entry.flag_bits & 1,
                                f"symlink/encrypted nested ZIP entry: {name}")
                        nested_total += entry.file_size
                        require(nested_total <= MAX_TOTAL and len(seen) <= MAX_FILES,
                                "nested Chaquopy assets exceed limits")
                        require(not clean.lower().endswith((".exe", ".dll", ".pyd", ".dylib")),
                                f"non-Android binary: {clean}")
                        if entry.filename.endswith(".so"):
                            check_elf(inner.read(entry), name + "!/" + entry.filename)
                    if name == "assets/chaquopy/app.imy":
                        for module in REQUIRED_SDK_MODULES:
                            require(any(module + suffix in seen and inner.getinfo(module + suffix).file_size > 0
                                        for suffix in (".pyc", ".py")), f"missing Python SDK module: {module}")
            except (zipfile.BadZipFile, RuntimeError) as exc:
                raise InvalidPack(f"invalid Chaquopy archive: {name}") from exc
        if name.endswith(".so"):
            check_elf(data, name)
        require(not any(part != ABI and part in ("x86", "x86_64", "armeabi-v7a", "arm64-v8a") for part in PurePosixPath(name).parts),
                f"foreign ABI payload: {name}")
    missing = sorted(f"jni/{ABI}/{n}" for n in NATIVE_NAMES if f"jni/{ABI}/{n}" not in files)
    require(not missing, "missing native runtime files: " + ", ".join(missing))
    prefix = "assets/chaquopy/"
    require(prefix + "build.json" in files, "missing Chaquopy build.json")
    build = parse_json(files[prefix + "build.json"], "Chaquopy build.json")
    require(isinstance(build, dict) and build.get("python_version") == "3.11", "expected Python 3.11 assets")
    recorded = build.get("assets")
    require(isinstance(recorded, dict) and recorded, "missing Chaquopy asset inventory")
    for path, digest in recorded.items():
        safe_path(path)
        require(prefix + path in files, f"missing declared Chaquopy asset: {path}")
        require(isinstance(digest, str) and re.fullmatch(r"[0-9a-f]{40}|[0-9a-f]{64}", digest),
                f"unsupported Chaquopy hash: {path}")
        algo = hashlib.sha1 if len(digest) == 40 else hashlib.sha256
        require(algo(files[prefix + path]).hexdigest() == digest, f"Chaquopy hash mismatch: {path}")
    actual = {n[len(prefix):] for n in files if n.startswith(prefix) and n != prefix + "build.json"}
    require(actual == set(recorded), "unlisted Chaquopy assets")
    for stem in ("bootstrap", "app", "stdlib-common", f"stdlib-{ABI}", "requirements-common"):
        require(stem + ".imy" in actual, f"missing Chaquopy {stem}")
    require("cacert.pem" in actual and f"bootstrap-native/{ABI}/java/chaquopy.so" in actual,
            "missing Chaquopy bootstrap native/certificate asset")
    return len(classes)

def export(root, output, version, host_build, host_api):
    require(re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[A-Za-z0-9.-]+)?", version), "invalid engine version")
    require(re.fullmatch(r"[0-9a-f]{40}", host_build), "hostBuild must be an exact 40-character commit")
    require(isinstance(host_api, int) and not isinstance(host_api, bool) and host_api > 0, "invalid hostApi")
    require(not output.resolve().is_relative_to(root.resolve()), "output must be outside input tree")
    files = collect(root)
    class_count = validate(files)
    manifest = {"schema": 1, "engineId": "extera", "version": version,
                "hostBuild": host_build, "hostApi": host_api, "abi": ABI,
                "files": [{"path": name, "size": len(data), "sha256": hashlib.sha256(data).hexdigest()}
                          for name, data in sorted(files.items())]}
    inventory = (json.dumps(manifest, ensure_ascii=True, sort_keys=True, separators=(",", ":")) + "\n").encode()
    output.parent.mkdir(parents=True, exist_ok=True)
    fd, temp_name = tempfile.mkstemp(prefix=".egengine-", dir=output.parent)
    os.close(fd)
    try:
        with zipfile.ZipFile(temp_name, "w", compression=zipfile.ZIP_STORED) as archive:
            for name, data in [("engine.json", inventory), *sorted(files.items())]:
                info = zipfile.ZipInfo(name, (1980, 1, 1, 0, 0, 0))
                info.create_system = 3
                info.external_attr = 0o100444 << 16
                archive.writestr(info, data, compress_type=zipfile.ZIP_DEFLATED, compresslevel=9)
        require(os.path.getsize(temp_name) <= MAX_TOTAL, "archive exceeds 128 MiB")
        os.link(temp_name, output)
    finally:
        os.unlink(temp_name)
    data = output.read_bytes()
    return {"path": str(output), "sha256": hashlib.sha256(data).hexdigest(),
            "size": len(data), "definedClasses": class_count, "runtimeTested": False}

def main():
    parser = argparse.ArgumentParser(description="Export validated first-party Extera pack inputs; no runtime execution")
    parser.add_argument("--input-dir", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--version", required=True)
    parser.add_argument("--host-build", required=True)
    parser.add_argument("--host-api", type=int, required=True)
    args = parser.parse_args()
    try:
        result = export(args.input_dir, args.output, args.version, args.host_build, args.host_api)
    except (InvalidPack, OSError) as exc:
        parser.exit(1, f"pack export rejected: {exc}\n")
    print(json.dumps(result, sort_keys=True))

if __name__ == "__main__":
    main()
