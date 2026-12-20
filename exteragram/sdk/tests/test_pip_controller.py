"""Offline tests for shared dependencies. Run from sdk with unittest discover -s tests."""
import hashlib
import importlib.util
import io
from pathlib import Path
import shutil
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch
import zipfile


class SharedRequirements(unittest.TestCase):
    def setUp(self):
        spec = importlib.util.spec_from_file_location(
            "pip_controller", Path(__file__).resolve().parents[1] / "src/pip_controller.py")
        self.pip = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.pip)
        root = self.enterContext(tempfile.TemporaryDirectory())
        self.enterContext(patch.object(self.pip, "_files_dir", return_value=root))
        self.enterContext(patch.object(sys, "path", sys.path.copy()))
        self.enterContext(patch.object(self.pip, "is_provided", return_value=False))
        self.enterContext(patch.object(self.pip, "bundled_version", return_value=None))
        data = io.BytesIO()
        with zipfile.ZipFile(data, "w") as archive:
            archive.writestr("demo_lib.py", "value = 1")
        payload = data.getvalue()
        self.index = {"releases": {
            version: [{"filename": f"demo_lib-{version}-py3-none-any.whl",
                       "packagetype": "bdist_wheel", "url": f"wheel/{version}",
                       "digests": {"sha256": hashlib.sha256(payload).hexdigest()}}]
            for version in ("1.0", "2.0")}}
        self.enterContext(patch.object(self.pip, "_fetch_pypi_json", return_value=self.index))
        response = Mock()
        response.iter_content.return_value = [payload]
        self.get = Mock(return_value=response)
        self.enterContext(patch.object(self.pip, "requests", Mock(get=self.get)))

    def entry(self):
        return self.pip.installed_packages()["demo-lib"]

    def install(self):
        self.pip.ensure_requirements("first", ["demo-lib==1.0"])
        return Path(self.entry()["path"])

    def test_repair_keeps_original_version_and_owners(self):
        folder = self.install()
        shutil.rmtree(folder)
        self.pip.ensure_requirements("second", ["Demo_Lib>=1"])
        self.assertTrue((folder / "demo_lib.py").is_file())
        self.assertEqual(self.get.call_args.args[0], "wheel/1.0")
        self.pip._manifest_cache = None
        self.assertEqual(self.entry()["plugins"], ["first", "second"])
        self.pip.remove_requirements("first")
        self.assertTrue(folder.is_dir())
        self.pip.remove_requirements("second")
        self.assertFalse(folder.exists())
        self.assertNotIn(str(folder), sys.path)

    def test_failed_repair_does_not_claim_success_or_upgrade(self):
        shutil.rmtree(self.install())
        del self.index["releases"]["1.0"]
        with self.assertRaises(RuntimeError):
            self.pip.ensure_requirements("second", ["demo-lib"])
        self.assertEqual(self.entry()["plugins"], ["first"])
        self.assertEqual(self.get.call_count, 1)

    def test_restore_after_import_path_reset(self):
        folder = str(self.install())
        sys.path.remove(folder)
        self.pip.restore_sys_path()
        self.pip.restore_sys_path()
        self.assertEqual(sys.path.count(folder), 1)
        self.assertEqual(self.get.call_count, 1)

    def test_intersect_active_constraints_before_downloading(self):
        self.pip.ensure_requirements("first", [
            "demo-lib>=1", "Demo.Lib<2", "demo_lib>5; python_version < '3'"])
        self.assertEqual(self.entry()["version"], "1.0")
        self.assertEqual(self.get.call_count, 1)

    def test_unsatisfiable_constraints_do_not_leave_an_install(self):
        with self.assertRaises(RuntimeError):
            self.pip.ensure_requirements("first", ["demo-lib>=2", "demo_lib<2"])
        self.assertEqual(self.pip.installed_packages(), {})
        self.get.assert_not_called()

    def test_manifest_failure_does_not_create_a_phantom_owner(self):
        self.install()
        with patch.object(self.pip, "_save_manifest", side_effect=OSError("disk full")):
            with self.assertRaises(OSError):
                self.pip.ensure_requirements("second", ["demo-lib"])
        self.assertEqual(self.entry()["plugins"], ["first"])
        self.pip.ensure_requirements("second", ["demo-lib"])
        self.pip._manifest_cache = None
        self.assertEqual(self.entry()["plugins"], ["first", "second"])
        self.assertEqual(self.get.call_count, 1)

    def test_conflict_does_not_repair_a_different_version(self):
        shutil.rmtree(self.install())
        with self.assertRaisesRegex(RuntimeError, "Dependency conflict"):
            self.pip.ensure_requirements("second", ["demo-lib>=2"])
        self.assertEqual(self.entry()["plugins"], ["first"])
        self.get.assert_called_once()

    def test_failed_uninstall_keeps_files_and_all_owners(self):
        folder = self.install()
        with patch.object(self.pip.os, "replace", side_effect=OSError("disk full")):
            with self.assertRaises(OSError):
                self.pip.remove_requirements("first")
        self.assertTrue((folder / "demo_lib.py").is_file())
        self.assertIn(str(folder), sys.path)
        self.assertEqual(self.entry()["plugins"], ["first"])
        self.assertFalse(Path(self.pip._manifest_path() + ".tmp").exists())
        self.pip.ensure_requirements("second", ["demo-lib"])
        with patch.object(self.pip, "_save_manifest", side_effect=OSError("disk full")):
            with self.assertRaises(OSError):
                self.pip.remove_requirements("first")
        self.assertEqual(self.entry()["plugins"], ["first", "second"])
        self.pip.remove_requirements("first")
        self.assertEqual(self.entry()["plugins"], ["second"])

    def test_corrupt_manifest_is_not_overwritten(self):
        folder = self.install()
        manifest = Path(self.pip._manifest_path())
        original = manifest.read_bytes()
        for bad in (b"{", b'{"packages":[]}', b'{"packages":{"demo-lib":null}}'):
            self.pip._manifest_cache = None
            manifest.write_bytes(bad)
            with self.assertRaises(RuntimeError):
                self.pip.ensure_requirements("second", ["demo-lib"])
            self.assertEqual(manifest.read_bytes(), bad)
            self.assertTrue(folder.is_dir())
            manifest.write_bytes(original)
            self.assertEqual(self.entry()["plugins"], ["first"])
        self.get.assert_called_once()

    def test_repair_clears_negative_importer_cache(self):
        folder = self.install()
        shutil.rmtree(folder)
        with patch.dict(sys.path_importer_cache, {str(folder): None}):
            self.pip.ensure_requirements("second", ["demo-lib"])
            self.assertIsNotNone(importlib.machinery.PathFinder.find_spec("demo_lib", [str(folder)]))
            self.pip.remove_requirements("first")
            self.pip.remove_requirements("second")
            self.assertNotIn(str(folder), sys.path_importer_cache)

    def test_removing_unknown_plugin_does_not_rewrite_manifest(self):
        folder = self.install()
        with patch.object(self.pip, "_save_manifest") as save:
            self.pip.remove_requirements("unrelated")
            save.assert_not_called()
        self.assertTrue(folder.is_dir())
        self.assertEqual(self.entry()["plugins"], ["first"])

    def test_direct_reference_never_falls_back_to_index(self):
        with self.assertRaisesRegex(RuntimeError, "direct URL"):
            self.pip.ensure_requirements("first", ["demo-lib @ https://example.invalid/demo.whl"])
        self.pip._fetch_pypi_json.assert_not_called()
        self.get.assert_not_called()
        self.assertEqual(self.pip.installed_packages(), {})

    def test_inactive_url_is_skipped(self):
        self.pip.ensure_requirements("first", ["demo-lib @ https://example.invalid/demo.whl ; python_version < '3'"])
        self.get.assert_not_called()

    def test_unpinned_install_skips_yanked_wheel(self):
        self.index["releases"]["2.0"][0]["yanked"] = True
        self.pip.ensure_requirements("first", ["demo-lib>=1"])
        self.assertEqual(self.entry()["version"], "1.0")

    def test_exact_pin_can_restore_yanked_version(self):
        folder = self.install()
        shutil.rmtree(folder)
        self.index["releases"]["1.0"][0]["yanked"] = True
        self.pip.ensure_requirements("second", ["demo-lib>=1"])
        self.assertEqual(self.entry()["version"], "1.0")
        self.assertTrue(folder.is_dir())

    def test_late_conflict_does_not_publish_an_earlier_install(self):
        existing = self.install()
        before = sys.path.copy()
        with self.assertRaisesRegex(RuntimeError, "Dependency conflict"):
            self.pip.ensure_requirements("second", ["other==1", "demo-lib==2"])
        self.assertEqual(sys.path, before)
        self.assertFalse((existing.parents[1] / "other/1.0").exists())
        self.pip._manifest_cache = None
        self.assertEqual(list(self.pip.installed_packages()), ["demo-lib"])
        self.assertEqual(self.entry()["plugins"], ["first"])

    def test_late_failure_does_not_claim_shared_package(self):
        existing = self.install()
        with self.assertRaises(RuntimeError):
            self.pip.ensure_requirements("second", ["demo-lib", "other>5"])
        self.pip._manifest_cache = None
        self.assertEqual(self.entry()["plugins"], ["first"])
        self.assertTrue(existing.is_dir())

    def test_failed_batch_keeps_repair_for_prior_owner(self):
        folder = self.install()
        shutil.rmtree(folder)
        with self.assertRaises(RuntimeError):
            self.pip.ensure_requirements("second", ["demo-lib", "other>5"])
        self.assertTrue((folder / "demo_lib.py").is_file())
        self.assertEqual(self.entry()["plugins"], ["first"])

    def test_failed_first_manifest_write_discards_unowned_files(self):
        with patch.object(self.pip, "_save_manifest", side_effect=OSError("disk full")):
            with self.assertRaises(OSError):
                self.pip.ensure_requirements("first", ["demo-lib==1"])
        self.assertFalse((Path(self.pip._shared_libs_dir()) / "demo-lib/1.0").exists())
        self.assertEqual(self.pip.installed_packages(), {})

    def test_successful_batch_commits_once_and_keeps_import_order(self):
        with patch.object(self.pip, "_save_manifest", wraps=self.pip._save_manifest) as save:
            self.pip.ensure_requirements("first", ["demo-lib==1", "other==2"])
        save.assert_called_once()
        self.pip._manifest_cache = None
        packages = self.pip.installed_packages()
        self.assertEqual(sys.path[:2], [packages["other"]["path"], packages["demo-lib"]["path"]])
