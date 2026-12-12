import ast
import io
import os
from pathlib import Path
import stat
import tempfile
import time
import types
import unittest
from calendar import timegm
from shutil import copyfileobj
from tempfile import NamedTemporaryFile
from zipfile import ZipFile, ZipInfo

ROOT = Path(__file__).resolve().parent
tree = ast.parse((ROOT / "importer.py").read_text(encoding="utf-8"))
subject = next(node for node in tree.body if isinstance(node, ast.ClassDef) and node.name == "AssetZipFile")
scope = dict(ZipFile=ZipFile, ZipInfo=ZipInfo, os=os, normpath=os.path.normpath,
             join=os.path.join, dirname=os.path.dirname, basename=os.path.basename,
             NamedTemporaryFile=NamedTemporaryFile, copyfileobj=copyfileobj,
             exists=os.path.exists, timegm=timegm, time=time)
exec(compile(ast.Module(body=[subject], type_ignores=[]), "actual_patched_AssetZipFile", "exec"), scope)
AssetZipFile = scope["AssetZipFile"]


class AssetTests(unittest.TestCase):
    def archive(self, **members):
        stream = io.BytesIO()
        with ZipFile(stream, "w") as output:
            for name, value in members.items():
                info = ZipInfo()
                info.filename = name
                info.orig_filename = name
                output.writestr(info, value)
        return stream.getvalue()

    def context(self, filename):
        return types.SimpleNamespace(resolveChaquopyAsset=lambda path: filename)

    def test_filesystem_asset_does_not_touch_asset_manager(self):
        with tempfile.TemporaryDirectory(dir=ROOT) as directory:
            path = Path(directory) / "app.imy"
            path.write_bytes(self.archive(**{"example.py": "value=1"}))
            with AssetZipFile(self.context(str(path)), "chaquopy/app.imy") as z:
                self.assertEqual(z.read("example.py"), b"value=1")

    def test_missing_optional_archive_matches_existing_filenotfound_contract(self):
        with self.assertRaises(FileNotFoundError):
            AssetZipFile(self.context(None), "chaquopy/app-common.imy")

    def test_embedded_asset_manager_path_stays_intact(self):
        seen = []
        def original(context, path):
            seen.append(path)
            return io.BytesIO(self.archive(**{"value.py": "pass"}))
        scope["java"] = types.SimpleNamespace(chaquopy=types.SimpleNamespace(AssetFile=original))
        with AssetZipFile(object(), "chaquopy/app.imy") as z:
            self.assertFalse(z.pack_assets)
            self.assertEqual(z.read("value.py"), b"pass")
        self.assertEqual(seen, ["chaquopy/app.imy"])

    def test_pack_archive_rejects_traversal_absolute_empty_and_windows_names(self):
        for member in ("../escape", "/absolute", "a//b", "a/./b", "a\\b", "c:escape"):
            with self.subTest(member=member), tempfile.TemporaryDirectory(dir=ROOT) as directory:
                path = Path(directory) / "bad.imy"
                path.write_bytes(self.archive(**{member: "bad"}))
                with self.assertRaises(ValueError):
                    AssetZipFile(self.context(str(path)), "chaquopy/bad.imy")

    def test_pack_native_extraction_is_readonly_before_publish(self):
        with tempfile.TemporaryDirectory(dir=ROOT) as directory:
            path = Path(directory) / "native.imy"
            path.write_bytes(self.archive(**{"native.so": "fixture-not-ELF"}))
            with AssetZipFile(self.context(str(path)), "chaquopy/native.imy") as z:
                result = Path(z.extract("native.so", str(Path(directory) / "extract")))
                try:
                    self.assertEqual(result.read_bytes(), b"fixture-not-ELF")
                    self.assertFalse(result.stat().st_mode & stat.S_IWUSR)
                finally:
                    result.chmod(stat.S_IRUSR | stat.S_IWUSR)

    def test_pack_native_cache_is_not_trusted_by_size_and_timestamp(self):
        with tempfile.TemporaryDirectory(dir=ROOT) as directory:
            path = Path(directory) / "native.imy"
            path.write_bytes(self.archive(**{"native.so": "trusted"}))
            target = Path(directory) / "extract"
            target.mkdir()
            existing = target / "native.so"
            existing.write_bytes(b"corrupt")
            with AssetZipFile(self.context(str(path)), "chaquopy/native.imy") as z:
                member = z.getinfo("native.so")
                os.utime(existing, (timegm(member.date_time), timegm(member.date_time)))
                result = Path(z.extract_if_changed(member, str(target)))
                try:
                    self.assertEqual(result.read_bytes(), b"trusted")
                finally:
                    result.chmod(stat.S_IRUSR | stat.S_IWUSR)

    def test_pack_directory_index_preserved(self):
        with tempfile.TemporaryDirectory(dir=ROOT) as directory:
            path = Path(directory) / "app.imy"
            path.write_bytes(self.archive(**{"pkg/mod.py": "pass", "pkg/data.txt": "hello"}))
            with AssetZipFile(self.context(str(path)), "chaquopy/app.imy") as z:
                self.assertTrue(z.isdir("pkg"))
                self.assertEqual(z.listdir("pkg"), ["data.txt", "mod.py"])


if __name__ == "__main__":
    unittest.main()
