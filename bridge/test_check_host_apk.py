from pathlib import Path
import hashlib
import struct
import tempfile
import unittest
from unittest.mock import patch
import zipfile
import zlib

import check_host_apk as host


def dex(classes):
    count = len(classes)
    definitions = 112 + 8 * count
    data = bytearray(definitions + count * 32)
    data[:8] = b"dex\n039\0"
    for i, name in enumerate(sorted(classes)):
        struct.pack_into("<I", data, 112 + i * 4, len(data))
        struct.pack_into("<I", data, 112 + (count + i) * 4, i)
        struct.pack_into("<I", data, definitions + i * 32, i)
        data.extend(bytes([len(name)]) + name + b"\0")
    for pos, values in [(32, (len(data), 112, 0x12345678)), (56, (count, 112, count, 112 + 4 * count)),
                        (96, (count, definitions))]:
        struct.pack_into("<" + "I" * len(values), data, pos, *values)
    data[12:32] = hashlib.sha1(data[32:]).digest()
    struct.pack_into("<I", data, 8, zlib.adler32(data[12:]))
    return bytes(data)


class HostTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.apk = Path(folder.name) / "host.apk"

    def write(self, classes, **extra):
        with zipfile.ZipFile(self.apk, "w") as output:
            output.writestr("classes.dex", dex(classes))
            for name, value in extra.items():
                output.writestr(name, value)

    def test_bridge_and_scanner_are_allowed(self):
        probe = bytes(1112)
        self.write(host.BRIDGE, **{"lib/arm64-v8a/libplugin_analyzer_android.so": b"scanner",
                                  host.SHADOWHOOK_PROBE: probe})
        with patch.object(host, "SHADOWHOOK_PROBE_SHA256", hashlib.sha256(probe).hexdigest()):
            self.assertEqual(host.verify(self.apk), len(host.BRIDGE))

    def test_subtitle_compatibility_is_an_exact_set(self):
        classes = host.BRIDGE | host.SUBTITLE_BRIDGE
        host.check_host([], classes)
        for name in host.SUBTITLE_BRIDGE:
            with self.assertRaisesRegex(ValueError, "Incomplete subtitle bridge"):
                host.check_host([], classes - {name})
        with self.assertRaisesRegex(ValueError, "engine classes"):
            host.check_host([], classes | {b"Lcom/exteragram/messenger/utils/VideoSubtitlesHelper$Engine;"})

    def test_arm64_requires_probe(self):
        self.write(host.BRIDGE, **{"lib/arm64-v8a/libplugin_analyzer_android.so": b"scanner"})
        with self.assertRaisesRegex(ValueError, "Missing ARM64 ShadowHook"):
            host.verify(self.apk)

    def test_corrupt_or_oversized_probe_rejected(self):
        for data in (bytes(1112), bytes(1113)):
            self.write(host.BRIDGE, **{host.SHADOWHOOK_PROBE: data})
            with self.subTest(size=len(data)), self.assertRaisesRegex(ValueError, "Unexpected ShadowHook"):
                host.verify(self.apk)

    def test_arm7_requires_probe(self):
        self.write(host.BRIDGE, **{"lib/armeabi-v7a/libplugin_analyzer_android.so": b"scanner"})
        with self.assertRaisesRegex(ValueError, "Missing ARMv7 ShadowHook"):
            host.verify(self.apk)
        self.write(host.BRIDGE, **{host.ARM7_PROBE: bytes(704)})
        with self.assertRaisesRegex(ValueError, "Unexpected ShadowHook"):
            host.verify(self.apk)

    def test_split_dex(self):
        self.write(host.BRIDGE, **{"classes10.dex": dex({b"Lexample/Client;"})})
        self.assertEqual(host.verify(self.apk), len(host.BRIDGE) + 1)

    def test_duplicate_dex_class(self):
        self.write(host.BRIDGE, **{"classes2.dex": dex(host.BRIDGE)})
        with self.assertRaisesRegex(ValueError, "Duplicate class"):
            host.verify(self.apk)

    def test_damaged_dex(self):
        self.write(host.BRIDGE, **{"classes2.dex": dex(host.BRIDGE)[:-2]})
        with self.assertRaisesRegex(ValueError, "Invalid DEX"):
            host.verify(self.apk)

    def test_missing_bridge(self):
        for cls in host.BRIDGE:
            with self.subTest(cls=cls), self.assertRaisesRegex(ValueError, "Missing bridge"):
                host.check_host([], host.BRIDGE - {cls})

    def test_rejects_runtime_payload(self):
        for name in ["assets/chaquopy/file", "assets/extera.egengine", "renamed/stdlib.imy",
                     "lib/x86/libshadowhook_nothing.so", "assets/libshadowhook_nothing.so",
                     *("lib/arm64-v8a/" + lib for lib in host.LIBRARIES if lib != "libshadowhook_nothing.so")]:
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, "Engine bundled"):
                host.check_host([name], host.BRIDGE)

    def test_rejects_runtime_classes(self):
        for prefix in host.RUNTIMES:
            with self.subTest(prefix=prefix), self.assertRaisesRegex(ValueError, "engine classes"):
                host.check_host([], host.BRIDGE | {prefix + b"Engine;"})

    def test_provider_must_not_shadow_host(self):
        with self.assertRaisesRegex(ValueError, "Duplicate engine"):
            host.check_provider(host.BRIDGE, host.BRIDGE, set())

    def test_member_check_requires_a_provider(self):
        with self.assertRaisesRegex(ValueError, "require --extera"):
            host.verify(self.apk, sdk=self.apk.parent)

    def test_rejects_incomplete_dexmaker(self):
        with self.assertRaisesRegex(ValueError, "dependencies"):
            host.check_provider(host.BRIDGE, {b"Lcom/android/dx/rop/code/Rop;"}, {b"Lcom/android/dx/TypeId;"})

    def test_missing_host_symbols_fail(self):
        host.check_provider(host.BRIDGE, set(), {b"Landroid/app/Activity;"})
        for cls in [b"Lorg/telegram/messenger/Utilities;", b"Lj$/util/Objects;",
                    b"Lfoo/Opaque$$ExternalSyntheticBUOutline0;"]:
            with self.subTest(cls=cls), self.assertRaisesRegex(ValueError, "dependencies"):
                host.check_provider(host.BRIDGE, set(), {cls})


if __name__ == "__main__":
    unittest.main()
