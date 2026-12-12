import hashlib
import io
import json
from pathlib import Path
import struct
import tempfile
import unittest
from unittest.mock import patch
import zipfile
import zlib

import pack_extera_engine as pack
def dex_fixture(classes):
    names = sorted(classes)
    count = len(names)
    strings = 112; types = strings + count * 4; defs = types + count * 4
    data_offset = defs + count * 32
    body = bytearray(); offsets = []
    for name in names:
        offsets.append(data_offset + len(body))
        value = len(name)
        while value >= 128:
            body.append((value & 127) | 128); value >>= 7
        body.append(value)
        body.extend(name.encode() + b'\0')
    data = bytearray(data_offset) + body
    data[:8] = b'dex\n035\0'
    for offset, value in [(32,len(data)),(36,112),(40,0x12345678),
                          (56,count),(60,strings),(64,count),(68,types),
                          (96,count),(100,defs),(104,len(body)),(108,data_offset)]:
        struct.pack_into('<I', data, offset, value)
    for i, offset in enumerate(offsets):
        struct.pack_into('<I', data, strings + i*4, offset)
        struct.pack_into('<I', data, types + i*4, i)
        struct.pack_into('<I', data, defs + i*32, i)
    data[12:32] = hashlib.sha1(data[32:]).digest()
    struct.pack_into('<I', data, 8, zlib.adler32(data[12:]) & 0xffffffff)
    return bytes(data)

def elf_fixture(machine=183):
    data = bytearray(64)
    data[:7] = b'\x7fELF\x02\x01\x01'
    struct.pack_into('<HH', data, 16, 3, machine)
    return bytes(data)

def zip_fixture(name='__init__.py', data=b''):
    target = io.BytesIO()
    with zipfile.ZipFile(target, 'w') as archive:
        archive.writestr(name, data)
    return target.getvalue()

def sdk_fixture(skip=None):
    target = io.BytesIO()
    with zipfile.ZipFile(target, "w") as z:
        for module in pack.REQUIRED_SDK_MODULES:
            if module != skip:
                z.writestr(module + ".pyc", b"fixture")
    return target.getvalue()

def inventory(files):
    assets = {n.removeprefix('assets/chaquopy/'): hashlib.sha1(data).hexdigest()
              for n,data in files.items() if n.startswith('assets/chaquopy/') and not n.endswith('/build.json')}
    files['assets/chaquopy/build.json'] = json.dumps({'python_version':'3.11', 'assets':assets}).encode()
    return files

def payload():
    files = {'dex/classes.dex': dex_fixture(pack.REQUIRED_CLASSES)}
    for name in pack.NATIVE_NAMES:
        files['jni/arm64-v8a/'+name] = elf_fixture()
    for name in ('bootstrap','app','stdlib-common','stdlib-arm64-v8a','requirements-common'):
        files['assets/chaquopy/'+name+'.imy'] = zip_fixture()
    files['assets/chaquopy/app.imy'] = sdk_fixture()
    files['assets/chaquopy/cacert.pem'] = b'fixture'
    files['assets/chaquopy/bootstrap-native/arm64-v8a/java/chaquopy.so'] = elf_fixture()
    return inventory(files)

def write_payload(root, files):
    for name,data in files.items():
        path = root/name; path.parent.mkdir(parents=True,exist_ok=True); path.write_bytes(data)

class ExportTests(unittest.TestCase):
    def test_complete_fixture_inventory(self):
        self.assertEqual(pack.validate(payload()),len(pack.REQUIRED_CLASSES))

    def test_required_python_sdk_modules(self):
        for module in pack.REQUIRED_SDK_MODULES:
            with self.subTest(module=module):
                files = payload()
                files['assets/chaquopy/app.imy'] = sdk_fixture(skip=module)
                with self.assertRaisesRegex(pack.InvalidPack, 'missing Python SDK module'):
                    pack.validate(inventory(files))

    def test_host_class_rejected(self):
        with self.assertRaisesRegex(pack.InvalidPack,'host-owned'):
            pack.defined_classes(dex_fixture(pack.REQUIRED_CLASSES | {'Lorg/telegram/messenger/MessageObject;'}))

    def test_shared_xposed_class_rejected(self):
        with self.assertRaisesRegex(pack.InvalidPack,'host-owned'):
            pack.defined_classes(dex_fixture({'Lde/robv/android/xposed/XposedBridge;'}))

    def test_corrupt_dex_rejected(self):
        data = bytearray(dex_fixture(pack.REQUIRED_CLASSES)); data[-2] ^= 1
        with self.assertRaisesRegex(pack.InvalidPack,'SHA-1'):
            pack.defined_classes(bytes(data))

    def test_duplicate_class_between_dex(self):
        files=payload(); files['dex/classes2.dex']=files['dex/classes.dex']
        with self.assertRaisesRegex(pack.InvalidPack,'duplicate defined class'):
            pack.validate(files)

    def test_dex_gap(self):
        files=payload(); files['dex/classes3.dex']=dex_fixture({'Lengine/Extra;'})
        with self.assertRaisesRegex(pack.InvalidPack,'gaps'):
            pack.validate(files)

    def test_multi_digit_dex_names(self):
        files=payload()
        for i in range(2,13):
            files[f'dex/classes{i}.dex']=dex_fixture({f'Lengine/Extra{i};'})
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp);write_payload(root,files)
            self.assertEqual(pack.validate(pack.collect(root)),len(pack.REQUIRED_CLASSES) + 11)

    def test_wrong_abi(self):
        files=payload(); files['jni/arm64-v8a/libpython3.11.so']=elf_fixture(62)
        with self.assertRaisesRegex(pack.InvalidPack,'arm64'):
            pack.validate(files)

    def test_missing_runtime(self):
        files=payload(); del files['jni/arm64-v8a/libchaquopy_java.so']
        with self.assertRaisesRegex(pack.InvalidPack,'missing native'):
            pack.validate(files)

    def test_declared_asset_missing(self):
        files=payload(); del files['assets/chaquopy/app.imy']
        with self.assertRaisesRegex(pack.InvalidPack,'missing declared'):
            pack.validate(files)

    def test_unlisted_asset(self):
        files=payload(); files['assets/chaquopy/extra.txt']=b'extra'
        with self.assertRaisesRegex(pack.InvalidPack,'unlisted'):
            pack.validate(files)

    def test_asset_hash(self):
        files=payload(); files['assets/chaquopy/cacert.pem']=b'changed'
        with self.assertRaisesRegex(pack.InvalidPack,'hash mismatch'):
            pack.validate(files)

    def test_nested_wrong_abi(self):
        files=payload(); files['assets/chaquopy/app.imy']=zip_fixture('native.so',elf_fixture(62))
        with self.assertRaisesRegex(pack.InvalidPack,'arm64'):
            pack.validate(inventory(files))

    def test_nested_traversal(self):
        files=payload(); files['assets/chaquopy/app.imy']=zip_fixture('../escape.py')
        with self.assertRaisesRegex(pack.InvalidPack,'invalid path'):
            pack.validate(inventory(files))

    def test_nested_duplicate(self):
        files=payload(); z=io.BytesIO()
        import warnings
        with warnings.catch_warnings():
            warnings.simplefilter('ignore')
            with zipfile.ZipFile(z,'w') as archive:
                archive.writestr('same.py','a');archive.writestr('same.py','b')
        files['assets/chaquopy/app.imy']=z.getvalue()
        with self.assertRaisesRegex(pack.InvalidPack,'duplicate nested'):
            pack.validate(inventory(files))

    def test_json_duplicates(self):
        with self.assertRaisesRegex(pack.InvalidPack,'duplicate JSON'):
            pack.parse_json(b'{"x":1,"x":2}', 'fixture')

    def test_symlink_rejected(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp); (root/'dex').mkdir(); (root/'dex/classes.dex').symlink_to('/dev/null')
            with self.assertRaisesRegex(pack.InvalidPack,'symlink'):
                pack.collect(root)

    def test_extra_apk_rejected(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp); (root/'full.apk').write_bytes(b'not a runtime')
            with self.assertRaisesRegex(pack.InvalidPack,'unexpected payload'):
                pack.collect(root)

    def test_limit(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp);write_payload(root,payload())
            with patch.object(pack,'MAX_TOTAL',64):
                with self.assertRaisesRegex(pack.InvalidPack,'limit'):
                    pack.collect(root)

    def test_exact_host_commit(self):
        with self.assertRaisesRegex(pack.InvalidPack,'exact 40'):
            pack.export(Path('/none'),Path('/none-out'),'1.0.0','main',1)

    def test_deterministic_export_and_no_overwrite(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp)/'inputs';root.mkdir();write_payload(root,payload())
            a=Path(temp)/'a.egengine';b=Path(temp)/'b.egengine'
            result=pack.export(root,a,'0.1.0-test','a'*40,1)
            pack.export(root,b,'0.1.0-test','a'*40,1)
            self.assertEqual(a.read_bytes(),b.read_bytes())
            self.assertFalse(result['runtimeTested'])
            with zipfile.ZipFile(a) as archive:
                data=json.loads(archive.read('engine.json'))
                self.assertEqual(data['hostBuild'],'a'*40)
                self.assertEqual(set(archive.namelist()),{'engine.json',*[x['path'] for x in data['files']]})
                for f in data['files']:
                    self.assertEqual(hashlib.sha256(archive.read(f['path'])).hexdigest(),f['sha256'])
            with self.assertRaises(FileExistsError):
                pack.export(root,a,'0.1.0-test','a'*40,1)

if __name__=='__main__':
    unittest.main()
