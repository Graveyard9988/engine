import argparse
from pathlib import Path
import zipfile

from verify_artifacts import ABI, InvalidPack, require, verify_pack


def check_pair(directory, host, version):
    entries = {f"{engine}-{version}-{ABI}.egengine" for engine in ("inugram", "extera")}
    require({path.name for path in directory.iterdir()} == entries, "unexpected release files")
    common = None
    summaries = []
    for name in sorted(entries):
        path = directory / name
        require(not path.is_symlink() and path.is_file(), "unexpected release file type")
        entry, native = verify_pack(path)
        require(entry["hostBuild"] == host and entry["version"] == version, "release target mismatch")
        require(name == f"{entry['engineId']}-{version}-{ABI}.egengine", "wrong engine file name")
        require(not common or native == common, "different shared libraries")
        common = native
        summaries.append(f"{entry['sha256']}  {name}")
    return summaries


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("directory", type=Path)
    parser.add_argument("host")
    parser.add_argument("version")
    args = parser.parse_args()
    try:
        print(*check_pair(args.directory, args.host, args.version), sep="\n")
    except (InvalidPack, KeyError, ValueError, OSError, zipfile.BadZipFile) as error:
        parser.exit(1, f"Release verification failed: {error}\n")
