import ast
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parent
REFERENCE = ROOT / "exteragram-api.json"
MODULES = ("base_plugin", "client_utils", "android_utils", "hook_utils", "markdown_utils",
           "file_utils", "ui/settings", "extera_utils/classes", "elyxcore/assets",
           "elyxcore/settings", "elyxcore/localization", "elyxcore/utils")


def declarations(source, module):
    return ast.parse((source / (module + ".py")).read_bytes()).body


def snapshot(source):
    result = {}
    for module in MODULES:
        names = set()
        for node in declarations(source, module):
            if not isinstance(node, (ast.ClassDef, ast.FunctionDef)) or node.name.startswith("_"):
                continue
            names.add(node.name)
            if isinstance(node, ast.ClassDef):
                names.update(node.name + "." + method.name for method in node.body
                             if isinstance(method, ast.FunctionDef) and not method.name.startswith("_"))
        result[module] = sorted(names)
    return result


def exports(nodes):
    names = set()
    for node in nodes:
        if isinstance(node, (ast.ClassDef, ast.FunctionDef)):
            names.add(node.name)
            if isinstance(node, ast.ClassDef):
                names.update(node.name + "." + member for member in exports(node.body))
        elif isinstance(node, ast.ImportFrom):
            names.update(alias.asname or alias.name for alias in node.names)
        elif isinstance(node, ast.Assign):
            names.update(ast.unparse(target) for target in node.targets)
        elif isinstance(node, ast.AnnAssign):
            names.add(ast.unparse(node.target))
    return names


def check_api(source, version):
    reference = json.loads(REFERENCE.read_text(encoding="utf8"))
    if reference["version"] != version:
        raise ValueError("Review the exteraGram API snapshot before changing SDK version")
    missing = []
    for module, expected in reference["modules"].items():
        nodes = declarations(source, module)
        actual = exports(nodes)
        for node in nodes:
            if not isinstance(node, ast.ImportFrom) or not node.module or node.level:
                continue
            origin = node.module.replace(".", "/")
            if not (source / (origin + ".py")).is_file():
                continue
            members = exports(declarations(source, origin))
            for alias in node.names:
                actual.update((alias.asname or alias.name) + name[len(alias.name):]
                              for name in members if name.startswith(alias.name + "."))
        missing.extend(module + ":" + name for name in expected if name not in actual)
    if missing:
        raise ValueError("Missing exteraGram API names: " + ", ".join(missing))


if __name__ == "__main__":
    import argparse

    parser = argparse.ArgumentParser()
    parser.add_argument("source", type=Path, help="exteraGram/plugins-pysdk/src")
    args = parser.parse_args()
    reference = json.loads(REFERENCE.read_text(encoding="utf8"))
    if snapshot(args.source) != reference["modules"]:
        parser.error("upstream declarations differ from the reviewed snapshot")
    print("Verified upstream API snapshot", reference["commit"])
