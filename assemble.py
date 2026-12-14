from __future__ import annotations

import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import zipfile

import pack_extera_engine as extera
import pack_inugram_engine as inu
from pack_extera_engine import ABI, MAX_TOTAL, InvalidPack, parse_json, require, safe_path

ROOT = Path(__file__).resolve().parent
BOOTSTRAP = ROOT / "extera-bootstrap"
PREFIX = "assets/chaquopy/"


def sdk_jar(root, pattern):
    matches = sorted(root.rglob(pattern))
    require(len(matches) == 1, f"expected one {pattern} under {root}")
    return matches[0]


def build_adapter(dex, temp, sdk, chaquopy, build_tools):
    android = sdk / "platforms/android-36/android.jar"
    d8 = sdk / "build-tools" / build_tools / "lib/d8.jar"
    for path in (android, chaquopy, d8):
        require(path.is_file(), f"missing build input: {path}")
    classes = temp / "platform"
    classes.mkdir()
    subprocess.run(["javac", "--release", "8", "-encoding", "UTF-8", "-cp",
                    os.pathsep.join(map(str, [android, chaquopy])), "-d", classes,
                    BOOTSTRAP / "PackAndroidPlatform.java", BOOTSTRAP / "PackRuntimeFiles.java"],
                   check=True)
    out = temp / "adapter-dex"
    out.mkdir()
    subprocess.run(["java", "-cp", d8, "com.android.tools.r8.D8", "--min-api", "26",
                    "--lib", android, "--release", "--output", out, chaquopy,
                    *sorted(classes.rglob("*.class"))], check=True)
    require(list(out.iterdir()) == [out / "classes.dex"], "expected one adapter DEX")
    (out / "classes.dex").replace(dex / "classes2.dex")


def extract_provider(apk, dex, sdk):
    libs = sdk / "cmdline-tools/latest/lib"
    cp = os.pathsep.join(str(sdk_jar(libs, pattern)) for pattern in
                         ("smali-dexlib2-*.jar", "guava-*-jre.jar", "failureaccess-*.jar"))
    subprocess.run(["java", "-cp", cp, ROOT / "tools/java/ExtractProvider.java", apk, dex / "classes.dex"],
                   check=True)


def bootstrap_bytes(data):
    output = io.BytesIO()
    with zipfile.ZipFile(io.BytesIO(data)) as original, zipfile.ZipFile(output, "w") as patched:
        names = original.namelist()
        require(len(names) == len(set(names)), "duplicate bootstrap path")
        require(names.count("java/android/importer.pyc") == 1 and
                "java/android/importer.py" not in names, "unexpected Chaquopy importer layout")
        require(sum(e.file_size for e in original.infolist()) <= MAX_TOTAL, "bootstrap too large")
        for info in original.infolist():
            if info.filename == "java/android/importer.pyc":
                entry = zipfile.ZipInfo("java/android/importer.py")
                patched.writestr(entry, (BOOTSTRAP / "importer.py").read_bytes(), zipfile.ZIP_DEFLATED)
            else:
                patched.writestr(info, original.read(info))
        patched.writestr(zipfile.ZipInfo("LICENSE-chaquopy.txt"), (BOOTSTRAP / "LICENSE-chaquopy.txt").read_bytes())
    return output.getvalue()


def android_requirements(data):
    output = io.BytesIO()
    with zipfile.ZipFile(io.BytesIO(data)) as original, zipfile.ZipFile(output, "w") as android:
        require(len(original.namelist()) == len(set(original.namelist())), "duplicate Python requirement")
        require(sum(e.file_size for e in original.infolist()) <= MAX_TOTAL, "requirements too large")
        for info in original.infolist():
            name = info.filename
            if name.startswith(("debugpy/_vendored/pydevd/", "setuptools/")) and (
                name.endswith((".exe", ".dll", ".pyd", ".dylib")) or
                name.endswith("/pydevd_attach_to_process/attach_linux_amd64.so")
            ):
                continue
            android.writestr(info, original.read(info))
    return output.getvalue()


def copy_assets(apk, target):
    manifest = parse_json(apk.read(PREFIX + "build.json"), "Chaquopy build.json")
    require(manifest.get("python_version") == "3.11", "Python 3.11 required")
    assets = manifest["assets"]
    require(isinstance(assets, dict) and 0 < len(assets) <= 256, "invalid asset inventory")
    actual = {e.filename[len(PREFIX):] for e in apk.infolist()
              if e.filename.startswith(PREFIX) and not e.is_dir() and e.filename != PREFIX + "build.json"}
    require(set(assets) == actual, "APK asset inventory mismatch")
    for key, expected in assets.items():
        path = target / PREFIX / safe_path(key)
        path.parent.mkdir(parents=True, exist_ok=True)
        data = apk.read(PREFIX + key)
        algo = hashlib.sha1 if len(expected) == 40 else hashlib.sha256
        require(algo(data).hexdigest() == expected, f"source asset changed: {key}")
        if key == "bootstrap.imy":
            data = bootstrap_bytes(data)
        if key == "requirements-common.imy":
            data = android_requirements(data)
        assets[key] = hashlib.sha256(data).hexdigest()
        path.write_bytes(data)
    (target / PREFIX / "build.json").write_bytes(json.dumps(manifest, sort_keys=True).encode())


def copy_libraries(apk, target, names):
    base = target / "jni" / ABI
    base.mkdir(parents=True, exist_ok=True)
    for name in sorted(names):
        path = f"lib/{ABI}/{name}"
        require(path in apk.NameToInfo, f"missing required runtime library: {path}")
        (base / name).write_bytes(apk.read(path))


def build(args):
    require(re.fullmatch("[0-9a-f]{40}", args.host_build), "invalid host build")
    require(re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[A-Za-z0-9.-]+)?", args.version),
            "invalid engine version")
    require(args.apk.is_file() and not args.apk.is_symlink(), "invalid provider input")
    engines = ("inugram", "extera") if args.engine == "both" else (args.engine,)
    results = {}
    args.out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=args.out) as scratch, zipfile.ZipFile(args.apk) as apk:
        tmp = Path(scratch)
        require(len(apk.namelist()) == len(set(apk.namelist())), "duplicate APK path")
        require(sum(e.file_size for e in apk.infolist() if e.filename.startswith((PREFIX, "lib/" + ABI + "/")))
                <= MAX_TOTAL, "oversized source assets")
        for engine in engines:
            spec = inu if engine == "inugram" else extera
            folder = tmp / engine
            copy_libraries(apk, folder, inu.NATIVE_NAMES)
            if engine == "extera":
                require(args.sdk and args.chaquopy, "Extera requires --sdk and --chaquopy")
                copy_libraries(apk, folder, extera.NATIVE_NAMES)
                copy_assets(apk, folder)
                dex = folder / "dex"
                dex.mkdir()
                extract_provider(args.apk, dex, args.sdk)
                build_adapter(dex, tmp, args.sdk, args.chaquopy, args.build_tools)
            dest = args.out / f"{engine}-{args.version}-{ABI}.egengine"
            require(not dest.exists(), f"output already exists: {dest}")
            results[engine] = spec.export(folder, tmp / dest.name, args.version, args.host_build, 1)
            results[engine]["path"] = str(dest)
        for result in results.values():
            dest = Path(result["path"])
            os.link(tmp / dest.name, dest)
    return results


def main():
    parser = argparse.ArgumentParser(description="Split compiled provider artifacts into ARM64 engine packs")
    parser.add_argument("--apk", type=Path, required=True)
    parser.add_argument("--host-build", required=True)
    parser.add_argument("--version", required=True)
    parser.add_argument("--engine", choices=["both", "inugram", "extera"], default="both")
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--sdk", type=Path, default=os.environ.get("ANDROID_HOME"))
    parser.add_argument("--chaquopy", type=Path)
    parser.add_argument("--build-tools", default="36.0.0")
    args = parser.parse_args()
    try:
        print(json.dumps(build(args), sort_keys=True, indent=2))
    except (OSError, InvalidPack, zipfile.BadZipFile, subprocess.CalledProcessError) as exc:
        parser.exit(1, f"Assembly failed: {exc}\n")


if __name__ == "__main__":
    main()
