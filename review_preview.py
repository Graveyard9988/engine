import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess

from check_pair import check_pair
from pack_extera_engine import ABI, MAX_TOTAL, require

REPO = "entinyGram/engine"
RELEASES = "repos/" + REPO + "/releases"


def validate(release, host, version, digests, signed=False, update=False):
    require(re.fullmatch(r"[a-f0-9]{40}", host), "expected host SHA")
    require(len(version) <= 80 and re.fullmatch(r"\d+\.\d+\.\d+-[a-zA-Z0-9.-]+", version),
            "expected a preview version")
    require(not (update and signed), "update drafts must stay unpublished")
    tag = f"engines-{host}-{version}" if update else f"engines-{host}"
    require(release["draft"] and release["prerelease"] and release["tag_name"] == tag,
            "expected the matching unpublished preview")
    expected = {}
    for engine, digest in zip(("inugram", "extera"), digests, strict=True):
        require(re.fullmatch(r"[0-9a-f]{64}", digest), "invalid approved digest")
        expected[f"{engine}-{version}-{ABI}.egengine"] = digest
    if signed:
        for filename in ["catalog.json", "catalog.sig"]:
            expected[filename] = hashlib.sha256((Path("signed") / filename).read_bytes()).hexdigest()
    assets = {asset["name"]: asset for asset in release["assets"]}
    require(assets.keys() == expected.keys() and len(release["assets"]) == len(expected), "unexpected draft contents")
    for name, wanted in expected.items():
        asset = assets[name]
        require(asset["state"] == "uploaded" and 0 < asset["size"] <= MAX_TOTAL
                and asset["digest"] == "sha256:" + wanted, "draft asset digest or size mismatch")
    return assets


def main(args):
    require(args.draft > 0, "invalid draft number")
    endpoint = RELEASES + "/" + str(args.draft)
    release = json.loads(subprocess.check_output(["gh", "api", endpoint]))
    assets = validate(release, args.host, args.version, args.sha256, args.publish,
                      update=os.environ.get("UPDATE_EXISTING") == "true")
    if args.publish:
        subprocess.run(["gh", "api", "--method", "PATCH", endpoint, "-F", "draft=false", "-F",
                        "prerelease=true", "-f", "make_latest=false", "--jq", ".html_url"], check=True)
        return
    dest = Path("packs")
    dest.mkdir()
    for name, asset in assets.items():
        with (dest / name).open("xb") as stream:
            subprocess.run(["gh", "api", RELEASES + "/assets/" + str(int(asset["id"])),
                            "-H", "Accept: application/octet-stream"], stdout=stream, check=True)
        actual = hashlib.sha256((dest / name).read_bytes()).hexdigest()
        require(asset["digest"] == "sha256:" + actual, "changed download")
    print(*check_pair(dest, args.host, args.version), sep="\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("draft", type=int)
    parser.add_argument("host")
    parser.add_argument("version")
    parser.add_argument("sha256", nargs=2)
    parser.add_argument("--publish", action="store_true")
    main(parser.parse_args())
