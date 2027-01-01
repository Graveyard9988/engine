"""Use actual SDK parsers without starting the Android host."""
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))
from extera_utils import metadata_parser as parser
from elyx_runtime import metadata as elyx
import pip_controller


class PluginMetadata(unittest.TestCase):
    def setUp(self):
        self.folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.plugin = self.folder / "example.plugin"
        self.header = '__id__ = "sample_plugin"\n__name__ = "نمونه"\n'

    def test_same_stem_files_have_independent_metadata_and_imports(self):
        other = self.plugin.with_suffix(".py")
        self.plugin.write_text(self.header + "import math\n", encoding="utf-8")
        other.write_text(self.header.replace("sample_plugin", "second_plugin") + "import json\n", encoding="utf-8")
        stamp = self.plugin.stat().st_mtime_ns
        os.utime(other, ns=(stamp, stamp))
        parser.read_metadata(str(self.plugin))
        self.assertEqual(parser.read_metadata(str(other))["id"], "second_plugin")
        self.assertEqual(parser.import_roots(str(other)), ["json"])

    def test_replacement_preserving_size_and_timestamp_invalidates_both_caches(self):
        path = str(self.plugin)
        self.plugin.write_text(self.header + "import math\n", encoding="utf-8")
        stamp = self.plugin.stat().st_mtime_ns
        parser.read_metadata(path)
        replacement = self.folder / "replacement"
        replacement.write_text(self.header.replace("sample_plugin", "second_plugin") + "import json\n", encoding="utf-8")
        os.utime(replacement, ns=(stamp, stamp))
        replacement.replace(self.plugin)
        self.assertEqual(parser.import_roots(path), ["json"])
        self.assertEqual(parser.read_metadata(path)["id"], "second_plugin")

    def test_replaced_source_after_memory_cache_reset(self):
        path = str(self.plugin)
        self.plugin.write_text(self.header + "import math\n", encoding="utf-8")
        parser.read_metadata(path)
        stamp = self.plugin.stat().st_mtime_ns
        parser._metadata_cache.pop(path, None)
        parser._roots_cache.pop(path, None)
        replacement = self.folder / "replacement"
        replacement.write_text(self.header.replace("sample_plugin", "second_plugin") + "import json\n", encoding="utf-8")
        os.utime(replacement, ns=(stamp, stamp))
        replacement.replace(self.plugin)
        self.assertEqual(parser.read_metadata(path)["id"], "second_plugin")
        self.assertEqual(parser.import_roots(path), ["json"])

    def test_requirements_match_across_formats(self):
        deps = ['demo[one,two]>=1,<3; python_version not in "2.7, 3.6"', 'cachetools!=5.0']
        raw = ", ".join(deps)
        self.plugin.write_text(self.header + f"__requirements__ = {raw!r}\n", encoding="utf-8")
        for meta in (parser.read_metadata(str(self.plugin)),
                     elyx.build_metadata(dict(id="sample_plugin", name="demo", requirements=raw))):
            with self.subTest(meta=meta["requirements"]):
                self.assertEqual(meta["requirements"], deps)

    def test_elyx_version_ranges(self):
        self.assertEqual(elyx._parse_requirements("demo>=1, <2, other"), ["demo>=1,<2", "other"])

    def test_inactive_dependencies_are_not_checked(self):
        active = pip_controller._active_requirements([
            'missing; python_version < "3"', 'demo_lib>=1', 'Demo-Lib<2'])
        self.assertEqual(list(active), ["demo-lib"])
        self.assertEqual(active["demo-lib"].name, "demo_lib")

    def test_utf8_signature_and_category(self):
        self.plugin.write_text(self.header + '__category__ = "tools"\nimport collections\n'
                               'raise RuntimeError("must not execute")\n', encoding="utf-8-sig")
        path = str(self.plugin)
        self.assertEqual(parser.import_roots(path), ["collections"])
        self.assertEqual(parser.read_metadata(path)["category"], "tools")
        self.assertEqual(parser.get_metadata(path)["category"], "tools")

    def test_invalid_utf8_is_a_metadata_error(self):
        self.plugin.write_bytes(bytes([255]))
        with self.assertRaises(parser.PluginMetadataError):
            parser.read_metadata(str(self.plugin))

    def test_permissions_are_not_requirements(self):
        self.plugin.write_text(self.header + '__permissions__ = "ui,unknown"\n', encoding="utf-8")
        result = json.loads(parser.read_metadata_json(str(self.plugin)))
        self.assertFalse(result["ok"])
        self.assertIn("unknown permission", result["error"])

    def test_trailing_newline_is_not_part_of_an_id(self):
        with self.assertRaises(parser.PluginMetadataError):
            parser._validate_plugin_id("demo\n")
        with self.assertRaises(elyx.MetainfoError):
            elyx.validate_plugin_id("demo\n")

    def test_cli_batch_never_imports_source_or_creates_plugin_cache(self):
        import subprocess
        self.plugin.write_text(self.header + """
__category__ = "tools"
__min_version__ = "12.5"
__permissions__ = ["ui"]
__requirements__ = ["demo[one,two]>=1,<3"]
from base_plugin import BasePlugin
raise RuntimeError("do not import")
class Sample(BasePlugin):
    def on_plugin_load(self):
        pass
""", encoding="utf-8")
        bad = self.folder / "bad.plugin"
        bad.write_text(self.header + '__requirements__ = "demo[bad"\n', encoding="utf-8")
        before = set(self.folder.iterdir())
        cli = Path(__file__).resolve().parents[1] / "check_plugin.py"
        run = subprocess.run([sys.executable, str(cli), str(bad), str(self.plugin)],
                             capture_output=True, text=True, cwd=self.folder)
        self.assertEqual(run.returncode, 1, run.stderr)
        error, ok = map(json.loads, run.stdout.splitlines())
        self.assertFalse(error["ok"])
        self.assertTrue(ok["ok"])
        self.assertEqual(ok["imports"], ["base_plugin"])
        self.assertEqual(ok["app_version"], ">=12.5")
        self.assertEqual(ok["permissions"], ["ui"])
        self.assertEqual(set(self.folder.iterdir()), before)

    def test_bad_requirement_type_is_not_a_missing_declaration(self):
        self.plugin.write_text(self.header + "__requirements__ = False\n", encoding="utf-8")
        with self.assertRaises(parser.PluginMetadataError):
            parser.read_metadata(str(self.plugin))

    def test_elyx_json_with_utf8_signature(self):
        raw = elyx.parse_mapping_file("metainfo.json", '{"id":"demo","name":"نمونه"}'.encode("utf-8-sig"))
        self.assertEqual(elyx.build_metadata(raw)["name"], "نمونه")

    def test_cli_batch_on_ascii_console(self):
        import os
        import subprocess
        self.plugin.write_text(self.header, encoding="utf-8")
        cli = Path(__file__).resolve().parents[1] / "check_plugin.py"
        run = subprocess.run([sys.executable, str(cli), str(self.plugin)],
                             env=dict(os.environ, PYTHONIOENCODING="ascii"),
                             capture_output=True)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(json.loads(run.stdout)["name"], "نمونه")


    def test_elyx_python_wrapped_fields_in_archive(self):
        path = self.folder / "example.elyx"
        with zipfile.ZipFile(path, "w") as archive:
            archive.writestr("refmap.json", '{"metainfo":"meta.py"}'.encode("utf-8-sig"))
            archive.writestr("meta.py", self.header + '__category__ = ["tools"]\n__version__ = "2.0"\n')
        meta = elyx.read_metadata(str(path))
        self.assertEqual((meta["id"], meta["name"], meta["version"], meta["category"]),
                         ("sample_plugin", "نمونه", "2.0", "tools"))

    def test_elyx_python_does_not_inherit_module_name_or_private_fields(self):
        raw = elyx.parse_mapping_file("meta.py", b'id="ab"\n_hidden=1\n')
        self.assertEqual(raw, {"id": "ab"})
        with self.assertRaises(elyx.MetainfoError):
            elyx.build_metadata(raw)
        self.assertEqual(elyx.parse_mapping_file("en.py", b'__id__="aa"\nlabel="A"', what="localization"),
                         {"label": "A"})

    def test_elyx_plain_keys_win_and_categories_are_scalar(self):
        raw = elyx.parse_mapping_file("meta.py", b'__id__="ab"\nid="cd"\nname="Test"\n__category__=3')
        self.assertEqual(elyx.build_metadata(raw)["id"], "cd")
        self.assertEqual(elyx.build_metadata(raw)["category"], 3)
        for value in (True, [], ["a", "b"], {}):
            self.assertIsNone(elyx.build_metadata(dict(raw, category=value))["category"])
