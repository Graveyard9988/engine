import argparse
import ast
from pathlib import Path
import re

SOURCE = Path(__file__).resolve().parent / "src"
MODULES = ("_sdk_version", "base_plugin", "plugin_settings", "extera_utils/plugin_loader", "elyxcore/_plugin_engine")


def check(source, provider=None):
    for module in MODULES:
        path = source / (module + ".py")
        if not path.is_file() or not path.stat().st_size:
            raise ValueError(f"Missing Python SDK module {module}")
    for file in source.rglob("*"):
        if file.is_symlink():
            raise ValueError(f"Unexpected SDK link {file}")
        if file.suffix == ".py":
            compile(file.read_bytes(), str(file), "exec")
    tree = ast.parse((source / "_sdk_version.py").read_bytes())
    values = {}
    for node in tree.body:
        if isinstance(node, ast.Assign) and len(node.targets) == 1 and isinstance(node.targets[0], ast.Name):
            key = node.targets[0].id
            if key in ("__version__", "version"):
                if key in values:
                    raise ValueError(f"Duplicate SDK version declaration {key}")
                values[key] = ast.literal_eval(node.value)
    version = values.get("__version__")
    if not isinstance(version, str) or not re.fullmatch(r"[0-9]{1,4}(?:\.[0-9]{1,4}){1,3}", version):
        raise ValueError("Invalid Python SDK version")
    parts = values.get("version")
    if parts != tuple(map(int, version.split("."))) or any(type(n) is not int for n in parts):
        raise ValueError("Python SDK version tuple mismatch")
    if provider:
        constants = provider / "java/app/exteraless/plugins/PluginsConstants.java"
        declared = re.findall(r'\bString\s+SDK_VERSION\s*=\s*"([^"]+)"\s*;', constants.read_text(encoding="utf8"))
        if declared != [version]:
            raise ValueError(f"Provider and Python SDK versions differ, expected {version}")
    return version


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--provider", type=Path)
    args = parser.parse_args()
    from upstream import check_api
    version = check(SOURCE, args.provider)
    check_api(SOURCE, version)
    print("Verified Python SDK", version)
