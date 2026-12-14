import argparse
import hashlib
import os
from pathlib import Path
import re
import struct
import subprocess
import zipfile
import zlib

DEX = re.compile(r"classes(?:[2-9]|[1-9][0-9]+)?\.dex")
RUNTIMES = (
    b"Lapp/exteraless/", b"Lcom/exteragram/", b"Lcom/chaquo/python/",
    b"Ltw/nekomimi/nekogram/", b"Lorg/mvel2/", b"Lcom/android/dx/", b"Lcom/android/dex/",
    b"Ldesu/inugram/helpers/plugins/PythonPluginUi", b"Ldesu/inugram/helpers/plugins/PythonMenuBridge",
    b"Ldesu/inugram/helpers/plugins/PythonPluginTitles",
    b"Ldesu/inugram/ui/settings/PythonEngineSettingsActivity", b"Ldesu/inugram/ui/settings/PythonEnginePluginList",
    b"Ldesu/inugram/ui/settings/PythonPluginPermissionsActivity", b"Ldesu/inugram/ui/settings/PythonPluginSettingsActivity",
)
ARM7_PROBE = "lib/armeabi-v7a/libshadowhook_nothing.so"
SHADOWHOOK_PROBE = "lib/arm64-v8a/libshadowhook_nothing.so"
SHADOWHOOK_PROBE_SHA256 = "f2cc6a6f94d7361be915daafff1d25b7b3af34972e7308ac540982cfd608bd32"
LIBRARIES = {
    "libinu_native.so", "liblsplant.so", "libshadowhook.so", "libshadowhook_nothing.so",
    "libpython3.11.so", "libpython3.so", "libchaquopy_java.so",
    *(f"lib{lib}_{suffix}.so" for lib in ("crypto", "sqlite3", "ssl") for suffix in ("python", "chaquopy")),
}
BRIDGE = {
    b"Ldesu/inugram/helpers/plugins/PluginManager;", b"Ldesu/inugram/helpers/plugins/QuickJs;",
    b"Ldesu/inugram/helpers/plugins/platform/PluginXposed;",
    b"Ldesu/inugram/helpers/plugins/ExternalEngines;", b"Ldesu/inugram/helpers/plugins/ExternalPythonHost;",
    b"Ldesu/inugram/helpers/plugins/PythonEngineBridge;", b"Ldesu/inugram/ui/settings/PluginsActivity;",
    b"Ldesu/inugram/helpers/update/EnginePackRepository;", b"Ldesu/inugram/helpers/update/InuExternalRuntime;",
    b"Ldesu/inugram/core/engines/EngineArchive;", b"Ldesu/inugram/core/engines/EnginePackIntegrity;",
    b"Lde/robv/android/xposed/XposedBridge;", b"Lorg/telegram/ui/Wallet/WalletPluginFreeze;",
    b"Lcom/bytedance/shadowhook/ShadowHook;",
}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def dex_types(data):
    def u32(offset):
        return struct.unpack_from("<I", data, offset)[0]

    require(112 <= len(data) <= 64 * 1024 ** 2 and data[:4] == b"dex\n" and data[7] == 0
            and data[4:7] in {b"035", b"037", b"038", b"039", b"040"}
            and u32(32) == len(data) and u32(36) == 112 and u32(40) == 0x12345678, "Invalid DEX header")
    require(data[12:32] == hashlib.sha1(data[32:]).digest() and u32(8) == zlib.adler32(data[12:]),
            "Invalid DEX checksum")

    def table(offset, width):
        count, start = u32(offset), u32(offset + 4)
        require(count <= 2_000_000 and (start >= 112 or not count) and start + width * count <= len(data),
                "Invalid DEX table")
        return [u32(start + i * width) for i in range(count)]

    strings = table(56, 4)
    types = []
    for i in table(64, 4):
        require(i < len(strings), "Invalid type index")
        pos = strings[i]
        for _ in range(5):
            require(pos < len(data), "Truncated descriptor")
            pos += 1
            if data[pos - 1] < 128:
                break
        else:
            raise ValueError("Invalid descriptor length")
        end = data.find(b"\0", pos, pos + 4097)
        require(end > pos, "Invalid descriptor")
        types.append(data[pos:end])
    definitions = set()
    for i in table(96, 32):
        require(i < len(types) and types[i].startswith(b"L") and types[i].endswith(b";"), "Invalid definition")
        require(types[i] not in definitions, "Duplicate class")
        definitions.add(types[i])
    return definitions, {t.lstrip(b"[") for t in types if t.lstrip(b"[").startswith(b"L")}


def read_classes(archive, pattern):
    definitions, references = set(), set()
    for entry in archive.infolist():
        if not pattern.fullmatch(entry.filename):
            continue
        require(entry.file_size <= 64 * 1024 ** 2, "Oversized DEX")
        classes, types = dex_types(archive.read(entry))
        require(not (classes & definitions), "Duplicate class across DEX files")
        definitions.update(classes)
        references.update(types)
    require(definitions, "No DEX classes")
    return definitions, references


def check_probe(archive):
    for path, size, digest, arch in (
        (SHADOWHOOK_PROBE, 1112, SHADOWHOOK_PROBE_SHA256, "ARM64"),
        (ARM7_PROBE, 704, "6975ae37551113e93937b5f5d924378ed91b6f7d97d8f2dd8fd0851e65a1168f", "ARMv7"),
    ):
        if not any(name.startswith(path.rsplit("/", 1)[0] + "/") for name in archive.namelist()):
            continue
        require(path in archive.namelist(), f"Missing {arch} ShadowHook initialization probe")
        info = archive.getinfo(path)
        require(info.file_size == size and hashlib.sha256(archive.read(info)).hexdigest() == digest,
                "Unexpected ShadowHook initialization probe")


SUBTITLE_BRIDGE = {
    b"Lcom/exteragram/messenger/components/ChooseSubtitlesLayout;",
    b"Lcom/exteragram/messenger/utils/VideoSubtitlesHelper;",
    b"Lcom/exteragram/messenger/utils/VideoSubtitlesHelper$LoadError;",
    b"Lcom/exteragram/messenger/utils/VideoSubtitlesHelper$SubtitleState;",
    b"Lcom/exteragram/messenger/utils/VideoSubtitlesHelper$SubtitleLoadResult;",
}


def check_host(names, classes):
    require(len(set(names)) == len(names), "Duplicate APK path")
    for name in names:
        if name in (SHADOWHOOK_PROBE, ARM7_PROBE):
            continue
        require(not name.startswith("assets/chaquopy/") and name.rsplit("/", 1)[-1] not in LIBRARIES
                and not name.endswith((".egengine", ".imy")), f"Engine bundled in APK: {name}")
    leaked = {name for name in classes if name.startswith(RUNTIMES)} - SUBTITLE_BRIDGE
    require(not (classes & SUBTITLE_BRIDGE) or SUBTITLE_BRIDGE <= classes, "Incomplete subtitle bridge")
    require(not leaked, f"Found {len(leaked)} engine classes: {sorted(leaked)[:4]}")
    require(BRIDGE <= classes, f"Missing bridge classes: {sorted(BRIDGE - classes)}")


def check_provider(host, provider, references):
    require(not (host & provider), f"Duplicate engine classes: {sorted(host & provider)[:5]}")
    external = references - host - provider
    missing = {name for name in external if name.startswith((
        b"Ldesu/inugram/", b"Lorg/telegram/", b"Lde/robv/android/xposed/", b"Lua/lezneve/",
        b"Lorg/lsposed/", b"Lcom/google/gson/", b"Lkotlin/", b"Landroidx/", b"Lj$/", *RUNTIMES,
    )) or b"$$ExternalSynthetic" in name}
    require(not missing, f"Missing {len(missing)} provider dependencies: {sorted(missing)[:12]}")


def check_links(apk, extera, sdk):
    platform = sdk / "platforms/android-36/android.jar"
    require(platform.is_file(), "Android SDK platform 36 is required for member checks")
    jars = [platform]
    for pattern in ("smali-dexlib2-*.jar", "guava-*-jre.jar", "failureaccess-*.jar"):
        matches = list((sdk / "cmdline-tools/latest/lib").rglob(pattern))
        require(len(matches) == 1, f"Expected one {pattern} in the Android SDK command-line tools")
        jars.append(matches[0])
    source = Path(__file__).with_name("CheckEngineLinks.java")
    subprocess.run(["java", "-Xmx1g", "-cp", os.pathsep.join(map(str, jars)), source, apk, extera], check=True)


def verify(apk, extera=None, sdk=None):
    require(sdk is None or extera is not None, "Member checks require --extera")
    with zipfile.ZipFile(apk) as z:
        host, _ = read_classes(z, DEX)
        check_host(z.namelist(), host)
        check_probe(z)
    if extera is not None:
        with zipfile.ZipFile(extera) as z:
            provider, references = read_classes(z, re.compile(r"dex/" + DEX.pattern))
        check_provider(host, provider, references)
        if sdk is not None:
            check_links(apk, extera, sdk)
    return len(host)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("apk", type=Path)
    parser.add_argument("--extera", type=Path)
    parser.add_argument("--sdk", type=Path, help="Android SDK for checking provider method and field references")
    args = parser.parse_args()
    try:
        print(f"Bridge present, no bundled engine, {verify(args.apk, args.extera, args.sdk)} host classes")
    except (ValueError, OSError, struct.error, zipfile.BadZipFile, subprocess.CalledProcessError) as error:
        parser.exit(1, f"Host verification failed: {error}\n")
