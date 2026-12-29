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

    def test_removed_requirement_releases_only_this_owner(self):
        folder = self.install()
        self.pip.ensure_requirements("second", ["demo-lib"])
        self.pip.ensure_requirements("first", [])
        self.assertEqual(self.entry()["plugins"], ["second"])
        self.assertTrue(folder.is_dir())
        self.pip.ensure_requirements("second", ["demo-lib; python_version < '3'"])
        self.assertFalse(folder.exists())
        self.assertEqual(self.pip.installed_packages(), {})
        self.pip.ensure_requirements("third", ["demo-lib==2.0"])
        self.assertEqual(self.entry()["version"], "2.0")

    def test_uninstall_evicts_only_modules_loaded_from_orphan(self):
        folder = self.install()
        with patch.dict(sys.modules):
            sys.modules.pop("demo_lib", None)
            old = importlib.import_module("demo_lib")
            self.pip.ensure_requirements("second", ["demo-lib"])
            self.pip.remove_requirements("first")
            self.assertIs(sys.modules["demo_lib"], old)
            self.pip.remove_requirements("second")
            self.assertNotIn("demo_lib", sys.modules)
            self.assertIs(sys.modules["zipfile"], zipfile)
            self.assertFalse(folder.exists())
            self.pip.ensure_requirements("second", ["demo-lib==2.0"])
            new = importlib.import_module("demo_lib")
            self.assertIsNot(old, new)
            self.assertEqual(Path(new.__file__).parent, Path(self.entry()["path"]))

    def test_sole_owner_can_upgrade_but_shared_pin_is_protected(self):
        folder = self.install()
        self.pip.ensure_requirements("first", ["demo-lib==2.0"])
        self.assertFalse(folder.exists())
        self.assertNotIn(str(folder), sys.path)
        self.pip.ensure_requirements("second", ["demo-lib"])
        with self.assertRaises(RuntimeError):
            self.pip.ensure_requirements("first", ["demo-lib==1.0"])
        self.assertEqual(self.entry()["version"], "2.0")
        self.assertEqual(self.entry()["plugins"], ["first", "second"])

    def test_failed_upgrade_keeps_old_path_and_manifest(self):
        folder = self.install()
        with patch.object(self.pip, "_save_manifest", side_effect=OSError("disk full")):
            with self.assertRaises(OSError):
                self.pip.ensure_requirements("first", ["demo-lib==2.0"])
        self.assertTrue((folder / "demo_lib.py").exists())
        self.assertIn(str(folder), sys.path)
        self.assertFalse((folder.parent / "2.0").exists())
        self.assertEqual(self.entry()["version"], "1.0")

    def test_repair_missing_or_truncated_module_with_directory_intact(self):
        folder = self.install()
        source = folder / "demo_lib.py"
        source.unlink()
        self.pip._manifest_cache = None
        self.pip.ensure_requirements("second", ["demo-lib"])
        self.assertEqual(source.read_text(), "value = 1")
        source.write_bytes(b"")
        self.pip.ensure_requirements("first", ["demo-lib"])
        self.assertEqual(source.read_text(), "value = 1")
        self.assertEqual(self.get.call_count, 3)
        self.assertEqual(self.entry()["plugins"], ["first", "second"])

    def test_legacy_record_works_offline_and_detects_missing_source(self):
        folder = self.install()
        record = folder / "demo_lib-1.0.dist-info" / "RECORD"
        record.parent.mkdir()
        record.write_text("demo_lib.py,,9\ndemo_lib-1.0.dist-info/RECORD,,\n")
        self.pip._load_manifest()["packages"]["demo-lib"].pop("files", None)
        self.pip.ensure_requirements("second", ["demo-lib"])
        self.assertEqual(self.get.call_count, 1)
        (folder / "demo_lib.py").unlink()
        self.pip.ensure_requirements("second", ["demo-lib"])
        self.assertTrue((folder / "demo_lib.py").is_file())
        self.assertEqual(self.get.call_count, 2)

    def test_failed_repair_preserves_remaining_files(self):
        folder = self.install()
        source = folder / "demo_lib.py"
        source.write_bytes(b"truncated!")
        with patch.object(self.pip, "_safe_extract", side_effect=OSError("disk full")):
            with self.assertRaises(OSError):
                self.pip.ensure_requirements("second", ["demo-lib"])
        self.assertEqual(source.read_bytes(), b"truncated!")
        self.assertEqual(self.entry()["plugins"], ["first"])

    def test_equal_size_corruption_is_repaired(self):
        source = self.install() / "demo_lib.py"
        source.write_bytes(b"value = 7")
        self.pip._manifest_cache = None
        self.pip.ensure_requirements("first", ["demo-lib"])
        self.assertEqual(source.read_bytes(), b"value = 1")
        self.assertEqual(self.get.call_count, 2)

    def test_repair_keeps_loaded_module_for_other_owner(self):
        source = self.install() / "demo_lib.py"
        with patch.dict(sys.modules):
            sys.modules.pop("demo_lib", None)
            old = importlib.import_module("demo_lib")
            source.unlink()
            self.pip.ensure_requirements("second", ["demo-lib"])
            self.assertTrue(source.is_file())
            self.assertIs(importlib.import_module("demo_lib"), old)

    def test_cleanup_does_not_trigger_lazy_module_attributes(self):
        class Lazy(type(sys)):
            def __getattribute__(self, attr):
                raise RuntimeError("unrelated lazy import")
        folder = self.install()
        with patch.dict(sys.modules, {"other_lazy_module": Lazy("other_lazy_module")}):
            self.pip.remove_requirements("first")
        self.assertFalse(folder.exists())

    def test_unrelated_folder_in_invalid_manifest_is_never_deleted(self):
        folder = self.install()
        other = folder.parents[2] / "other-plugin"
        other.mkdir()
        self.pip._load_manifest()["packages"]["demo-lib"]["path"] = str(other)
        self.pip._save_manifest()
        self.pip._manifest_cache = None
        with self.assertRaises(RuntimeError):
            self.pip.remove_requirements("first")
        self.assertTrue(other.is_dir())
        self.assertTrue(folder.is_dir())

    def test_cached_path_rechecked_before_removing_owner(self):
        folder = self.install()
        original = folder.parent
        moved = original.with_name("moved")
        original.rename(moved)
        original.symlink_to(moved, target_is_directory=True)
        with self.assertRaises(RuntimeError):
            self.pip.remove_requirements("first")
        self.assertTrue((moved / "1.0" / "demo_lib.py").exists())
        self.assertEqual(self.entry()["plugins"], ["first"])

    def test_corrupt_manifest_does_not_block_dependency_free_plugin(self):
        manifest = Path(self.pip._manifest_path())
        manifest.write_bytes(b"{")
        self.pip._manifest_cache = None
        self.pip.ensure_requirements("unrelated", [])
        self.assertEqual(manifest.read_bytes(), b"{")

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

    def test_prefer_stable_wheel_unless_prereleases_requested(self):
        releases = self.index["releases"]
        releases["3.0rc1"] = [dict(releases["2.0"][0], filename="demo_lib-3.0rc1-py3-none-any.whl")]
        for spec, expected in ((">=1", "2.0"), (">=3.0rc1", "3.0rc1")):
            with self.subTest(spec=spec):
                version, _ = self.pip._pick_pure_wheel(self.index, self.pip.Requirement("demo-lib" + spec))
                self.assertEqual(str(version), expected)

    def test_unknown_interpreter_tag_is_not_a_generic_python_wheel(self):
        self.index["releases"]["2.0"][0]["filename"] = "demo_lib-2.0-cpy3-none-any.whl"
        self.pip.ensure_requirements("first", ["demo-lib>=1"])
        self.assertEqual(self.entry()["version"], "1.0")

    def test_python_minor_specific_pure_wheel(self):
        tag = f"py{sys.version_info.major}{sys.version_info.minor}"
        self.index["releases"]["2.0"][0]["filename"] = f"demo_lib-2.0-{tag}-none-any.whl"
        self.pip.ensure_requirements("first", ["demo-lib>=1"])
        self.assertEqual(self.entry()["version"], "2.0")

    def test_ignore_mismatched_wheel_names_and_versions(self):
        for name in ("other-2.0", "demo_lib-1.0", "demo_lib-invalid"):
            with self.subTest(name=name):
                self.index["releases"]["2.0"][0]["filename"] = name + "-py3-none-any.whl"
                version, _ = self.pip._pick_pure_wheel(self.index, self.pip.Requirement("demo-lib"))
                self.assertEqual(str(version), "1.0")
