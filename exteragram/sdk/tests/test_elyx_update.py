import json
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))
from elyx_runtime.metadata import build_metadata, read_metadata, MetainfoError


class ArchiveUpdate(unittest.TestCase):
    def test_refresh(self):
        with tempfile.TemporaryDirectory() as folder:
            for extension in (".elyx", ".eaf", ".ELYX"):
                path = Path(folder) / ("demo" + extension)
                for version in ("2.0.6", "3.2.1"):
                    with zipfile.ZipFile(path, "w") as archive:
                        archive.writestr("refmap.yml", "metainfo: metainfo.json")
                        archive.writestr("metainfo.json", json.dumps(dict(
                            id="demo", name="Demo", version=version,
                            requires={f"lib (>={version})": None})))
                    meta = read_metadata(str(path))
                    self.assertEqual(meta["version"], version)
                    self.assertEqual(meta["requires"]["lib"]["min_version"], version)

    def test_ambiguous(self):
        for deps in ({"lib (2)": None, "lib": None}, {"lib (<2)": None},
                     {"lib ()": None}, {"lib (  )": None}):
            with self.subTest(deps=deps), self.assertRaises(MetainfoError):
                build_metadata(dict(id="demo", name="Demo", requires=deps))

    def test_plain_keys_win(self):
        meta = build_metadata(dict(id="demo", name="Demo", __version__="1", version="2"))
        self.assertEqual(meta["version"], "2")
