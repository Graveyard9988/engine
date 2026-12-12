import io
import unittest
import zipfile

from assemble import BOOTSTRAP, InvalidPack, android_requirements, bootstrap_bytes
from test_pack_extera_engine import zip_fixture


class AssemblyTests(unittest.TestCase):
    def test_bootstrap_uses_verified_importer(self):
        original = zip_fixture("java/android/importer.pyc", b"old")
        with zipfile.ZipFile(io.BytesIO(bootstrap_bytes(original))) as archive:
            self.assertNotIn("java/android/importer.pyc", archive.namelist())
            self.assertEqual(archive.read("java/android/importer.py"), (BOOTSTRAP / "importer.py").read_bytes())
            self.assertEqual(archive.read("LICENSE-chaquopy.txt"), (BOOTSTRAP / "LICENSE-chaquopy.txt").read_bytes())

    def test_unexpected_bootstrap_layout_is_rejected(self):
        with self.assertRaisesRegex(InvalidPack, "importer layout"):
            bootstrap_bytes(zip_fixture("java/android/new_importer.pyc"))

    def test_removes_only_known_foreign_targets(self):
        data = io.BytesIO()
        remove = ["setuptools/cli.exe", "debugpy/_vendored/pydevd/debug.dll",
                  "debugpy/_vendored/pydevd/pydevd_attach_to_process/attach_linux_amd64.so"]
        keep = ["debugpy/__init__.py", "setuptools/__init__.py", "library/android.so", "other/unexpected.exe"]
        with zipfile.ZipFile(data, "w") as z:
            for name in remove + keep:
                z.writestr(name, b"fixture")
        with zipfile.ZipFile(io.BytesIO(android_requirements(data.getvalue()))) as android:
            self.assertEqual(android.namelist(), keep)
            for name in keep:
                self.assertEqual(android.read(name), b"fixture")


if __name__ == "__main__":
    unittest.main()
