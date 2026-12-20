"""Read-only, offline metadata check for plain exteraGram plugins."""
import argparse
import json
from pathlib import Path
import sys

from packaging.requirements import Requirement

sys.path.insert(0, str(Path(__file__).resolve().parent / "src"))
from extera_utils import metadata_parser as parser


def inspect_plugin(path: Path) -> dict:
    if path.suffix.lower() not in (".plugin", ".py"):
        raise ValueError("expected a plain .plugin or .py source file")
    if path.stat().st_size > parser.MAX_SOURCE_BYTES:
        raise ValueError("source exceeds SDK size limit")
    # Ignore any adjacent .meta.json and don't write a cache next to the input.
    meta = parser._read_metadata_uncached(str(path))
    for raw in meta["requirements"]:
        Requirement(raw)  # Check syntax only. Host markers may differ from Android.
    return {
        "id": meta["id"],
        "name": meta["name"],
        "version": meta["version"],
        "category": meta["category"],
        "app_version": meta["app_version"],
        "sdk_version": meta["sdk_version"],
        "permissions_declared": meta["permissions_declared"],
        "permissions": meta["permissions"],
        "requirements": meta["requirements"],
        "imports": parser.import_roots(str(path)),
    }


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("files", nargs="+", type=Path)
    failed = False
    for path in cli.parse_args().files:
        try:
            result = {"file": str(path), "ok": True, **inspect_plugin(path)}
            line = json.dumps(result, allow_nan=False)
        except (OSError, ValueError, TypeError, RecursionError, parser.PluginMetadataError) as exc:
            failed = True
            line = json.dumps({"file": str(path), "ok": False, "error": str(exc)})
        print(line)
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
