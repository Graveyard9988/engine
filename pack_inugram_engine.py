#!/usr/bin/env python3
from __future__ import annotations
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import struct
import tempfile
import zipfile

from pack_extera_engine import ABI, MAX_TOTAL, InvalidPack, check_elf, require, safe_path

NATIVE_NAMES = frozenset(("libinu_native.so", "liblsplant.so", "libshadowhook.so", "libshadowhook_nothing.so"))
SYSTEM_LIBS = frozenset(("libc.so", "libm.so", "libdl.so", "liblog.so", "libandroid.so", "libjnigraphics.so", "libz.so"))
JNI_PREFIXES = (
    "Java_desu_inugram_helpers_plugins_QuickJs_",
    "Java_desu_inugram_helpers_plugins_platform_PluginJvm_00024Native_",
    "Java_desu_inugram_helpers_plugins_platform_PluginXposed_00024Native_",
    "Java_desu_inugram_helpers_plugins_ui_NativePixels_",
)
REQUIRED_JNI = frozenset("Java_desu_inugram_helpers_plugins_QuickJs_" + name
                         for name in ("nativeCreate", "nativeEvaluate", "nativeDestroy"))


def elf_metadata(data, filename):
    check_elf(data, filename)
    arm7 = ABI == "armeabi-v7a"
    header = struct.Struct("<16sHHI3II6H" if arm7 else "<16sHHIQQQIHHHHHH")
    program = struct.Struct("<8I" if arm7 else "<IIQQQQQQ")
    section_header = struct.Struct("<10I" if arm7 else "<IIQQQQIIQQ")
    symbol = struct.Struct("<IIIBBH" if arm7 else "<IBBHQQ")
    dyn = struct.Struct("<iI" if arm7 else "<qQ")
    values = header.unpack_from(data)
    _, _, _, version, _, phoff, shoff, _, ehsize, phentsize, phnum, shentsize, shnum, _ = values
    require(version == 1 and ehsize == header.size and phentsize == program.size and 0 < phnum <= 1000
            and phoff >= ehsize and phoff + phnum * phentsize <= len(data), "invalid ELF program table")
    require(shentsize == section_header.size and 0 < shnum <= 10000 and shoff >= ehsize
            and shoff + shnum * shentsize <= len(data), "ELF section table required for export audit")
    load_found = False
    for i in range(phnum):
        row = program.unpack_from(data, phoff + i * phentsize)
        if arm7:
            kind, offset, _, _, size, memsize, _, _ = row
        else:
            kind, _, offset, _, _, size, memsize, _ = row
        require(offset + size <= len(data) and size <= memsize, "ELF segment out of bounds")
        load_found |= kind == 1 and size > 0
    require(load_found, "missing ELF load segment")
    sections = [section_header.unpack_from(data, shoff + i * shentsize) for i in range(shnum)]
    for section in sections:
        if section[1] != 8:
            require(section[4] + section[5] <= len(data), "ELF section out of bounds")
    def linked_strings(section):
        link = section[6]
        require(link < len(sections) and sections[link][1] == 3, "ELF string table missing")
        table = sections[link]
        return data[table[4]:table[4]+table[5]]
    def string(table, offset):
        require(0 <= offset < len(table), "ELF string offset out of bounds")
        end = table.find(b"\0", offset)
        require(end >= offset and end-offset <= 65536, "ELF unterminated string")
        try:
            return table[offset:end].decode("ascii")
        except UnicodeError as exc:
            raise InvalidPack("non-ASCII ELF symbol requires review") from exc
    symbols = set(); needed = set(); soname = None
    symtables = [s for s in sections if s[1] == 11]
    dynamic = [s for s in sections if s[1] == 6]
    require(len(symtables) == 1 and len(dynamic) == 1, "expected one ELF dynsym and dynamic table")
    section = symtables[0]; strings = linked_strings(section)
    require(section[9] == symbol.size and section[5] % symbol.size == 0 and section[5] // symbol.size <= 2_000_000,
            "invalid ELF dynamic symbols")
    for offset in range(section[4], section[4]+section[5], symbol.size):
        row = symbol.unpack_from(data, offset)
        if arm7:
            name, _, _, info, other, index = row
        else:
            name, info, other, index, _, _ = row
        if name and index and info >> 4 in (1,2) and other & 3 in (0,3):
            symbols.add(string(strings,name))
    section = dynamic[0]; strings = linked_strings(section)
    require(section[5] % dyn.size == 0, "invalid ELF dynamic entries")
    terminated = False
    for offset in range(section[4], section[4]+section[5], dyn.size):
        tag, value = dyn.unpack_from(data, offset)
        if tag == 0:
            terminated = True; break
        if tag in (1,14):
            name = string(strings,value)
            require(re.fullmatch(r"lib[A-Za-z0-9_.+-]+\.so",name), "unexpected native library name")
            if tag == 1:
                needed.add(name)
            else:
                require(soname is None, "duplicate ELF SONAME")
                soname = name
    require(terminated, "unterminated ELF dynamic table")
    require(soname is None or soname == filename, "ELF SONAME does not match payload name")
    return {"exports": symbols, "needed": needed, "soname": soname}


def validate(files):
    expected = {f"jni/{ABI}/{name}" for name in NATIVE_NAMES}
    require(set(files) == expected, "Inu native pack must contain exactly the four approved native libraries; no DEX or host assets")
    result = {}
    for path,data in sorted(files.items()):
        name = Path(path).name
        metadata = elf_metadata(data,name)
        require(metadata["needed"].issubset(NATIVE_NAMES | SYSTEM_LIBS),
                "unbundled native dependencies: " + ", ".join(sorted(metadata["needed"] - NATIVE_NAMES - SYSTEM_LIBS)))
        exported_jni = {x for x in metadata["exports"] if x.startswith("Java_")}
        if name == "libinu_native.so":
            require(REQUIRED_JNI.issubset(exported_jni), "missing QuickJs JNI exports")
            require(all(x.startswith(JNI_PREFIXES) for x in exported_jni), "unexpected JNI owner in Inu runtime")
        elif name == "libshadowhook.so":
            require(all(x.startswith("Java_com_bytedance_shadowhook_ShadowHook_") for x in exported_jni),
                    "unexpected JNI owner in ShadowHook")
        else:
            require(not exported_jni, "unexpected JNI entry point in companion library")
        result[name] = {"needed": sorted(metadata["needed"]), "jniExports": len(exported_jni)}
    return result


def collect(root):
    require(root.is_dir() and not root.is_symlink(), "input must be a real directory")
    files = {}; total = 0
    for path in sorted(root.rglob("*")):
        attrs = getattr(path.lstat(), "st_file_attributes", 0)
        require(not path.is_symlink() and not attrs & 0x400, "symlink/reparse input")
        if path.is_dir():
            continue
        require(path.is_file(), "non-regular input")
        name = safe_path(path.relative_to(root).as_posix())
        require(name in {f"jni/{ABI}/{x}" for x in NATIVE_NAMES}, "unexpected Inu payload path: " + name)
        total += path.stat().st_size
        require(total <= MAX_TOTAL, "Inu payload exceeds 128 MiB")
        data = path.read_bytes()
        require(len(data) == path.stat().st_size, "input changed while reading")
        files[name] = data
    return files


def export(root, output, version, host_build, host_api):
    require(re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[A-Za-z0-9.-]+)?", version), "invalid engine version")
    require(re.fullmatch(r"[0-9a-f]{40}",host_build), "hostBuild must be an exact 40-character commit")
    require(isinstance(host_api,int) and not isinstance(host_api,bool) and host_api > 0,"invalid hostApi")
    require(not output.resolve().is_relative_to(root.resolve()), "output must be outside input tree")
    files = collect(root); native = validate(files)
    manifest = {"schema":1,"engineId":"inugram","version":version,"hostBuild":host_build,
                "hostApi":host_api,"abi":ABI,
                "files":[{"path":name,"size":len(data),"sha256":hashlib.sha256(data).hexdigest()}
                         for name,data in sorted(files.items())]}
    inventory = (json.dumps(manifest,sort_keys=True,separators=(",",":"))+"\n").encode()
    output.parent.mkdir(parents=True,exist_ok=True)
    fd,temp_name=tempfile.mkstemp(prefix=".egengine-",dir=output.parent);os.close(fd)
    try:
        with zipfile.ZipFile(temp_name,"w",compression=zipfile.ZIP_STORED) as archive:
            for name,data in [("engine.json",inventory),*sorted(files.items())]:
                info=zipfile.ZipInfo(name,(1980,1,1,0,0,0));info.create_system=3
                info.external_attr=0o100444<<16
                archive.writestr(info, data, compress_type=zipfile.ZIP_DEFLATED, compresslevel=9)
        require(os.path.getsize(temp_name)<=MAX_TOTAL,"archive exceeds 128 MiB")
        os.link(temp_name,output)
    finally:
        os.unlink(temp_name)
    data=output.read_bytes()
    return {"path":str(output),"size":len(data),"sha256":hashlib.sha256(data).hexdigest(),
            "runtimeTested":False,"native":native}


def main():
    parser=argparse.ArgumentParser(description="Export first-party InuGram native pack; host Kotlin/JNI glue stays in the APK")
    parser.add_argument("--input-dir",type=Path,required=True)
    parser.add_argument("--output",type=Path,required=True)
    parser.add_argument("--version",required=True)
    parser.add_argument("--host-build",required=True)
    parser.add_argument("--host-api",type=int,required=True)
    args=parser.parse_args()
    try:
        result=export(args.input_dir,args.output,args.version,args.host_build,args.host_api)
    except (InvalidPack,OSError) as exc:
        parser.exit(1,f"Inu pack export rejected: {exc}\n")
    print(json.dumps(result,sort_keys=True))

if __name__=="__main__":
    main()
