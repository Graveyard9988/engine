from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "sdk"))
from check import check, SOURCE, MODULES
from upstream import check_api


class SdkTest(unittest.TestCase):
    def test_actual_source(self):
        version = check(SOURCE)
        check_api(SOURCE, version)
        with self.assertRaisesRegex(ValueError, "snapshot"):
            check_api(SOURCE, "0.0.0")

    def test_inconsistent_or_incomplete_sources(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for module in MODULES:
                file = root / (module + ".py")
                file.parent.mkdir(parents=True, exist_ok=True)
                file.write_text("pass\n")
            version = root / "_sdk_version.py"
            version.write_text('__version__ = "1.3.2"\nversion = (1, 3, 4)\n')
            with self.assertRaisesRegex(ValueError, "tuple"):
                check(root)
            version.write_text('__version__ = "1.3.2"\nversion = (1, 3, 2)\n')
            constants = root / "java/app/exteraless/plugins/PluginsConstants.java"
            constants.parent.mkdir(parents=True)
            constants.write_text('public static final String SDK_VERSION = "1.3.1";')
            with self.assertRaisesRegex(ValueError, "versions differ"):
                check(root, root)
            constants.write_text('public static final String SDK_VERSION = "1.3.2";')
            self.assertEqual("1.3.2", check(root, root))
            (root / "plugin_settings.py").unlink()
            with self.assertRaisesRegex(ValueError, "plugin_settings"):
                check(root)
