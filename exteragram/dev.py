"""Control the Python engine through entinyGram's developer mode."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys


def run(adb, package, command, target):
    if not re.fullmatch(r"[A-Za-z][A-Za-z0-9_.]*", package):
        raise ValueError("invalid package name")

    def shell(*args, data=None):
        result = subprocess.run([*adb, "shell", *args], input=data, capture_output=True,
                                timeout=60, check=True)
        return (result.stdout + result.stderr).decode("utf-8", "replace").strip()

    args = ["am", "broadcast", "-a", "desu.inugram.plugins.DEV", "-p", package,
            "--es", "engine", "extera", "--es", "cmd", command]
    if command in ("install", "review"):
        path = Path(target)
        if path.suffix.lower() != ".plugin" or not path.is_file():
            raise ValueError("expected a .plugin file")
        data = path.read_bytes()
        name = hashlib.sha256(data).hexdigest() + ".plugin"
        output = shell("content", "write", "--uri", f"content://{package}.plugindev/{name}", data=data)
        if re.search("error|exception|unsupported|usage:|failed", output, re.I):
            raise ValueError(output)
        args.extend(["--es", "file", name])
    elif command not in ("list", "ping"):
        if not re.fullmatch(r"[A-Za-z0-9_][A-Za-z0-9_.-]*", target):
            raise ValueError("invalid plugin id")
        args.extend(["--es", "id", target])
    output = shell(*args)
    match = re.search(r'data="(\{.*\})"', output, re.S)
    if not match:
        raise ValueError("no reply, open entinyGram and enable developer mode")
    return json.loads(match[1])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("-s", "--serial")
    parser.add_argument("--package", default="ua.entaytion.entinygram")
    parser.add_argument("--adb", default="adb")
    commands = parser.add_subparsers(dest="command", required=True)
    for cmd in ("ping", "list", "install", "review", "enable", "disable", "reload", "remove"):
        sub = commands.add_parser(cmd)
        if cmd not in ("ping", "list"):
            sub.add_argument("target", metavar="FILE" if cmd in ("install", "review") else "ID")
    args = parser.parse_args()
    adb = [args.adb]
    if args.serial:
        adb.extend(["-s", args.serial])
    try:
        result = run(adb, args.package, args.command, getattr(args, "target", None))
    except (OSError, subprocess.SubprocessError, ValueError) as exc:
        parser.error(str(exc))
    print(json.dumps(result, indent=2))
    return 0 if result.get("ok") else 1


if __name__ == "__main__":
    sys.exit(main())
