import hashlib
import json
from pathlib import Path
import struct
import tempfile
import unittest
from unittest.mock import patch
import zipfile

import pack_inugram_engine as pack


def elf_fixture(name, exports=(), needed=("libc.so",), machine=183, soname=True, arm7=False):
    names = sorted(set(exports) | set(needed) | ({name} if soname else set()))
    strings = bytearray(b"\0"); indexes = {}
    for value in names:
        indexes[value] = len(strings);strings.extend(value.encode()+b"\0")
    symbols = bytearray(16 if arm7 else 24)
    for value in sorted(set(exports)):
        symbols.extend(struct.pack("<IIIBBH", indexes[value], 0, 0, 0x12, 0, 1) if arm7 else
                       struct.pack("<IBBHQQ", indexes[value], 0x12, 0, 1, 0, 0))
    dynamic = bytearray()
    for value in needed:
        dynamic.extend(struct.pack("<iI" if arm7 else "<qQ",1,indexes[value]))
    if soname:
        dynamic.extend(struct.pack("<iI" if arm7 else "<qQ",14,indexes[name]))
    dynamic.extend(struct.pack("<iI" if arm7 else "<qQ",0,0))
    result=bytearray(120)
    offsets=[]
    for block in (strings,symbols,dynamic):
        while len(result)%8:result.append(0)
        offsets.append(len(result));result.extend(block)
    while len(result)%8:result.append(0)
    shoff = len(result)
    if arm7:
        result.extend(bytes(4 * 40))
        struct.pack_into("<16sHHI3II6H", result, 0, b"\x7fELF\x01\x01\x01", 3, machine, 1, 0, 52, shoff, 0, 52, 32, 1, 40, 4, 0)
        struct.pack_into("<8I", result, 52, 1, 0, 0, 0, len(result), len(result), 7, 4096)
        for i, (kind, block, offset, link, size) in enumerate(zip((3, 11, 6), (strings, symbols, dynamic), offsets, (0, 1, 1), (0, 16, 8)), 1):
            struct.pack_into("<10I", result, shoff + i * 40, 0, kind, 2, offset, offset, len(block), link, 0, 4, size)
        return bytes(result)
    result.extend(bytes(4*64))
    struct.pack_into("<16sHHIQQQIHHHHHH",result,0,b"\x7fELF\x02\x01\x01"+bytes(9),
                     3,machine,1,0,64,shoff,0,64,56,1,64,4,0)
    struct.pack_into("<IIQQQQQQ",result,64,1,7,0,0,0,len(result),len(result),4096)
    for i,(kind,block,offset,link,entry_size) in enumerate(zip((3,11,6),(strings,symbols,dynamic),offsets,(0,1,1),(0,24,16)),1):
        struct.pack_into("<IIQQQQIIQQ",result,shoff+i*64,0,kind,2,offset,offset,len(block),link,0,8,entry_size)
    return bytes(result)


def payload():
    result={}
    for name in pack.NATIVE_NAMES:
        symbols=pack.REQUIRED_JNI if name=='libinu_native.so' else ()
        result[f'jni/arm64-v8a/{name}']=elf_fixture(name,symbols)
    return result


def write_payload(root,files):
    for name,data in files.items():
        path=root/name;path.parent.mkdir(parents=True,exist_ok=True);path.write_bytes(data)


class NativePackTests(unittest.TestCase):
    def test_arm7_accepts_only_arm32_and_checks_jni(self):
        with patch.object(pack, "ABI", "armeabi-v7a"), patch("pack_extera_engine.ABI", "armeabi-v7a"):
            files = {f"jni/armeabi-v7a/{n}": elf_fixture(n, pack.REQUIRED_JNI if n == "libinu_native.so" else (),
                     machine=40, arm7=True) for n in pack.NATIVE_NAMES}
            pack.validate(files)
            for wrong in (elf_fixture("libinu_native.so", pack.REQUIRED_JNI),
                          elf_fixture("libinu_native.so", pack.REQUIRED_JNI, machine=3, arm7=True),
                          elf_fixture("libinu_native.so", machine=40, arm7=True)):
                files["jni/armeabi-v7a/libinu_native.so"] = wrong
                with self.assertRaises(pack.InvalidPack):
                    pack.validate(files)

    def test_native_fixture_inventory(self):
        result=pack.validate(payload())
        self.assertEqual(result['libinu_native.so']['jniExports'],3)

    def test_keeps_real_native_name(self):
        result=pack.elf_metadata(payload()['jni/arm64-v8a/libinu_native.so'],'libinu_native.so')
        self.assertEqual(result['soname'],'libinu_native.so')

    def test_reject_dex(self):
        files=payload();files['dex/classes.dex']=b'anything'
        with self.assertRaisesRegex(pack.InvalidPack,'exactly'):
            pack.validate(files)

    def test_reject_extra_lib(self):
        files=payload();files['jni/arm64-v8a/libtmessages.so']=elf_fixture('libtmessages.so')
        with self.assertRaisesRegex(pack.InvalidPack,'exactly'):
            pack.validate(files)

    def test_reject_missing_companion(self):
        files=payload();del files['jni/arm64-v8a/libshadowhook_nothing.so']
        with self.assertRaisesRegex(pack.InvalidPack,'exactly'):
            pack.validate(files)

    def test_reject_wrong_machine(self):
        with self.assertRaisesRegex(pack.InvalidPack,'arm64'):
            pack.elf_metadata(elf_fixture('libinu_native.so',machine=62),'libinu_native.so')

    def test_reject_bad_soname(self):
        with self.assertRaisesRegex(pack.InvalidPack,'SONAME'):
            pack.elf_metadata(elf_fixture('libother.so'),'libinu_native.so')

    def test_optional_soname(self):
        self.assertIsNone(pack.elf_metadata(elf_fixture('libinu_native.so',soname=False),'libinu_native.so')['soname'])

    def test_reject_unrelated_jni(self):
        files=payload();files['jni/arm64-v8a/libinu_native.so']=elf_fixture('libinu_native.so',
            pack.REQUIRED_JNI | {'Java_org_telegram_Other_nativeStart'})
        with self.assertRaisesRegex(pack.InvalidPack,'unexpected JNI owner'):
            pack.validate(files)

    def test_allow_pixels_and_platform_jni(self):
        files=payload();files['jni/arm64-v8a/libinu_native.so']=elf_fixture('libinu_native.so',
            pack.REQUIRED_JNI | {'Java_desu_inugram_helpers_plugins_ui_NativePixels_rgbaToYuv420',
                                'Java_desu_inugram_helpers_plugins_platform_PluginJvm_00024Native_nativeCallNonvirtual'})
        self.assertEqual(pack.validate(files)['libinu_native.so']['jniExports'],5)

    def test_reject_incomplete_runtime(self):
        files=payload();files['jni/arm64-v8a/libinu_native.so']=elf_fixture('libinu_native.so')
        with self.assertRaisesRegex(pack.InvalidPack,'missing QuickJs'):
            pack.validate(files)

    def test_reject_unbundled_dependency(self):
        files=payload();files['jni/arm64-v8a/liblsplant.so']=elf_fixture('liblsplant.so',needed=('libc++_shared.so',))
        with self.assertRaisesRegex(pack.InvalidPack,'unbundled native'):
            pack.validate(files)

    def test_allow_bundled_dependency(self):
        files=payload();files['jni/arm64-v8a/liblsplant.so']=elf_fixture('liblsplant.so',needed=('libshadowhook.so','libdl.so'))
        self.assertEqual(pack.validate(files)['liblsplant.so']['needed'],['libdl.so','libshadowhook.so'])

    def test_reject_companion_jni(self):
        files=payload();files['jni/arm64-v8a/liblsplant.so']=elf_fixture('liblsplant.so',{'Java_test_Test_nativeStart'})
        with self.assertRaisesRegex(pack.InvalidPack,'unexpected JNI entry'):
            pack.validate(files)

    def test_shadowhook_own_jni(self):
        files=payload();files['jni/arm64-v8a/libshadowhook.so']=elf_fixture('libshadowhook.so',{'Java_com_bytedance_shadowhook_ShadowHook_nativeInit'})
        self.assertEqual(pack.validate(files)['libshadowhook.so']['jniExports'],1)

    def test_reject_truncated_sections(self):
        data=elf_fixture('libinu_native.so')[:-1]
        with self.assertRaises(pack.InvalidPack):
            pack.elf_metadata(data,'libinu_native.so')

    def test_collect_rejects_assets(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp);write_payload(root,{'assets/not-native.txt':b'x'})
            with self.assertRaisesRegex(pack.InvalidPack,'unexpected Inu'):
                pack.collect(root)

    def test_collect_rejects_symlink(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp);(root/'link').symlink_to(root/'missing')
            with self.assertRaisesRegex(pack.InvalidPack,'symlink'):
                pack.collect(root)

    def test_collect_limit(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp);write_payload(root,payload())
            with patch.object(pack,'MAX_TOTAL',1):
                with self.assertRaisesRegex(pack.InvalidPack,'exceeds'):
                    pack.collect(root)

    def test_exact_host_build(self):
        with self.assertRaisesRegex(pack.InvalidPack,'40-character'):
            pack.export(Path('/none'),Path('/else'),'1.0.0','main',1)

    def test_deterministic_export_and_inventory(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp)/'inputs';root.mkdir();write_payload(root,payload())
            a=Path(temp)/'a.egengine';b=Path(temp)/'b.egengine'
            result=pack.export(root,a,'0.1.0-test','a'*40,1)
            pack.export(root,b,'0.1.0-test','a'*40,1)
            self.assertEqual(a.read_bytes(),b.read_bytes());self.assertFalse(result['runtimeTested'])
            with zipfile.ZipFile(a) as archive:
                manifest=json.loads(archive.read('engine.json'))
                self.assertEqual(manifest['engineId'],'inugram')
                self.assertEqual(len(manifest['files']),4)
                for f in manifest['files']:
                    self.assertEqual(hashlib.sha256(archive.read(f['path'])).hexdigest(),f['sha256'])
            with self.assertRaises(FileExistsError):
                pack.export(root,a,'0.1.0-test','a'*40,1)


if __name__=='__main__':
    unittest.main()
