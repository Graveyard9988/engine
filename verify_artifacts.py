from __future__ import annotations

import argparse
import hashlib
import io
from pathlib import Path
import re
import subprocess
import tempfile
import zipfile

import pack_extera_engine as extera
import pack_inugram_engine as inu
from bridge.check_host_apk import DEX, read_classes
from pack_extera_engine import ABI, MAX_TOTAL, InvalidPack, parse_json, require, safe_path

ROOT = Path(__file__).resolve().parent
CORE_PATH = "src/core/src/main/java/desu/inugram/core/engines"


def verify_pack(path):
    require(0 < path.stat().st_size <= MAX_TOTAL, "invalid archive size")
    with zipfile.ZipFile(path) as z:
        require(len(z.namelist()) == len(set(z.namelist())) <= 257, "duplicate or excessive ZIP entries")
        require("engine.json" in z.NameToInfo and z.getinfo("engine.json").file_size <= 65536,
                "no bounded manifest")
        manifest = parse_json(z.read("engine.json"), "engine.json")
        require(sum(x.file_size for x in z.infolist()) <= MAX_TOTAL + 65536, "unpacked size limit")
        files = {safe_path(n): z.read(n) for n in z.namelist() if n != "engine.json"}
        rows = [{"path": n, "size": len(data), "sha256": hashlib.sha256(data).hexdigest()}
                for n, data in sorted(files.items())]
        require(rows == manifest["files"], "inventory differs from payload")
        require(manifest["abi"] == ABI and manifest["schema"] == 1 and manifest["hostApi"] == 1,
                "unsupported engine schema, ABI or host API")
        require(re.fullmatch("[0-9a-f]{40}", manifest["hostBuild"]), "invalid host fingerprint")
        engine = manifest["engineId"]
        require(engine in {"inugram", "extera"}, "unknown engine")
        if engine == "extera":
            extera.validate(files)
            try:
                classes, references = read_classes(z, re.compile(r"dex/" + DEX.pattern))
            except ValueError as error:
                raise InvalidPack(str(error)) from error
            missing = sorted(t for t in references - classes if b"$$ExternalSynthetic" in t)
            require(not missing, f"provider depends on generated host classes: {missing[:5]}")
            with zipfile.ZipFile(io.BytesIO(files["assets/chaquopy/bootstrap.imy"])) as bootstrap:
                require("java/android/importer.pyc" not in bootstrap.namelist() and
                        bootstrap.read("java/android/importer.py") == (ROOT / "extera-bootstrap/importer.py").read_bytes(),
                        "provider uses a different Chaquopy importer")
        shared = {f"jni/{ABI}/{n}": files[f"jni/{ABI}/{n}"] for n in inu.NATIVE_NAMES}
        native = inu.validate(shared)
        require(native["libinu_native.so"]["jniExports"] == 71, "unexpected bridge exports")
        if engine == "inugram":
            require(shared == files, "additional native runtime files")
        return {**manifest, "size": path.stat().st_size, "sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
                "asset": path.name}, shared


def verify(paths, android=ROOT.parent, signed=None):
    entries = {}
    native = None
    core = android / CORE_PATH
    with tempfile.TemporaryDirectory() as scratch:
        root = Path(scratch)
        subprocess.run(["javac", "-d", root, core / "EnginePackIntegrity.java", core / "EngineArchive.java",
                        ROOT / "EnginePackIntegritySmoke.java", ROOT / "EngineArchiveSmoke.java",
                        ROOT / "extera-bootstrap/PackRuntimeFiles.java",
                        ROOT / "extera-bootstrap/PackRuntimeFilesTest.java"], check=True)
        subprocess.run(["java", "-cp", root, "EnginePackIntegritySmoke", ROOT / "fixtures-catalog"], check=True)
        if signed is not None:
            subprocess.run(["java", "-cp", root, "EnginePackIntegritySmoke", signed], check=True)
        subprocess.run(["java", "-cp", root, "PackRuntimeFilesTest", root], check=True)
        for path in paths:
            entry, shared = verify_pack(path)
            require(native is None or native == shared, "different shared hooks in engine pair")
            native = shared
            require(entry["engineId"] not in entries, "duplicate engine ID")
            entries[entry["engineId"]] = entry
            subprocess.run(["java", "-cp", root, "EngineArchiveSmoke", path, root,
                            entry["engineId"], entry["hostBuild"], entry["version"], str(entry["size"]),
                            entry["sha256"]], check=True)
    require(len({e["hostBuild"] for e in entries.values()}) <= 1, "host mismatch")
    return entries


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--android", type=Path, default=ROOT.parent)
    parser.add_argument("--signed", type=Path)
    parser.add_argument("packages", nargs="+", type=Path)
    args = parser.parse_args()
    try:
        for name, entry in verify(args.packages, args.android, args.signed).items():
            print(name, entry["version"], entry["size"], entry["sha256"])
    except (InvalidPack, KeyError, OSError, zipfile.BadZipFile, subprocess.CalledProcessError) as error:
        parser.exit(1, f"Verification failed: {error}\n")
