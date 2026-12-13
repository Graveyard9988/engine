import importlib.util
from pathlib import Path
import sys
import types
import unittest
from unittest.mock import patch

SOURCE = Path(__file__).resolve().parents[1] / "sdk/src/extera_utils/class_aliases.py"
spec = importlib.util.spec_from_file_location("extera_utils.class_aliases", SOURCE)
aliases = importlib.util.module_from_spec(spec)
spec.loader.exec_module(aliases)


class DexLoaderTest(unittest.TestCase):
    def test_only_application_parent_is_adapted(self):
        host, provider, custom = object(), object(), object()

        class Loader:
            def __init__(self, data, parent):
                self.data = data
                self.parent = parent

        utils = types.SimpleNamespace(pluginParent=lambda parent: provider if parent is host else parent)
        module = types.SimpleNamespace(engine_java_class=lambda name: utils)
        with patch.dict(sys.modules, {"extera_utils.plugin_loader": module}):
            name = "dalvik.system.InMemoryDexClassLoader"
            adapter = aliases.adapt(name, Loader)
            self.assertIs(aliases.adapt(name, adapter), adapter)
            self.assertIs(aliases.adapt("java.lang.ClassLoader", Loader), Loader)
            result = adapter(b"payload", host)
            self.assertIsInstance(result, adapter)
            self.assertEqual(result.data, b"payload")
            self.assertIs(result.parent, provider)
            self.assertIs(adapter(None, custom).parent, custom)
            self.assertIsNone(adapter(None, None).parent)
