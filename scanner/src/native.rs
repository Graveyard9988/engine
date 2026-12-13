//! Native metadata, import/export, SVC inventory, and bounded string scanner.
//! Never loads an object or treats an import/string as guaranteed execution.
use crate::*;
use object::read::elf::{ElfFile32, ElfFile64, FileHeader, ProgramHeader};
use object::{Architecture, Endianness, Object, ObjectSection, ObjectSymbol, SectionKind};
use std::collections::BTreeSet;

const MAX_STRING_SCAN_BYTES: usize = 512 * 1024;
const MAX_STRING_FINDINGS: usize = 32;
const MAX_JNI_EXPORTS: usize = 8;

fn push_native(r: &mut Report, f: Finding) -> bool {
    if r.findings.len() >= 512 {
        r.limit("finding_limit");
        return false;
    }
    r.add(f);
    true
}

fn import_category(n: &str) -> Option<(&'static str, &'static str, Severity)> {
    Some(match n {
        "system" | "popen" | "execve" | "execv" | "posix_spawn" => {
            ("native-process-import", "device", Severity::Danger)
        }
        "dlopen" | "android_dlopen_ext" | "dlsym" => {
            ("native-loader-import", "code", Severity::Danger)
        }
        "socket" | "connect" | "send" | "sendto" | "recv" | "getaddrinfo" => {
            ("native-network-import", "network", Severity::Caution)
        }
        "ptrace" | "process_vm_readv" | "process_vm_writev" => {
            ("native-process-access", "device", Severity::Danger)
        }
        "mprotect" | "memfd_create" | "chmod" | "fchmod" | "prctl" | "kill" | "fork" | "vfork"
        | "clone" => ("native-memory-or-proc-control", "device", Severity::Danger),
        "SSL_CTX_set_verify" | "SSL_set_verify" => {
            ("native-crypto-import", "network", Severity::Caution)
        }
        "open" | "openat" | "fopen" | "unlink" => {
            ("native-file-import", "files", Severity::Caution)
        }
        _ => return None,
    })
}

pub(crate) fn scan(b: &[u8], path: &str, r: &mut Report) {
    r.limit("native_code_not_disassembled");
    let Ok(file) = object::File::parse(b) else {
        r.limit("invalid_elf");
        return;
    };
    scan_elf_program_headers(b, path, r);
    scan_svc(&file, b, path, r);
    scan_symbols(&file, path, r);
    scan_rodata_strings(&file, b, path, r);
}

fn scan_elf_program_headers(b: &[u8], path: &str, r: &mut Report) {
    fn check_phdrs<P: ProgramHeader<Endian = Endianness>>(
        phdrs: &[P],
        end: Endianness,
        path: &str,
        r: &mut Report,
    ) {
        for ph in phdrs {
            if ph.p_type(end) == object::elf::PT_GNU_STACK
                && ph.p_flags(end) & object::elf::PF_X != 0
            {
                let _ = push_native(
                    r,
                    Finding {
                        rule: "native-executable-stack".into(),
                        severity: Severity::Danger,
                        confidence: Confidence::Direct,
                        category: "code".into(),
                        symbol: "PT_GNU_STACK".into(),
                        message: "ELF declares an executable stack segment (PT_GNU_STACK PF_X)"
                            .into(),
                        location: Location {
                            line: 0,
                            column: 0,
                            byte_start: 0,
                            byte_end: 0,
                        },
                        origins: vec![],
                        artifact: path.into(),
                    },
                );
                break;
            }
        }
    }

    if let Ok(elf64) = ElfFile64::<Endianness>::parse(b) {
        if let Ok(phdrs) = elf64.elf_header().program_headers(elf64.endian(), b) {
            check_phdrs(phdrs, elf64.endian(), path, r);
        }
    } else if let Ok(elf32) = ElfFile32::<Endianness>::parse(b) {
        if let Ok(phdrs) = elf32.elf_header().program_headers(elf32.endian(), b) {
            check_phdrs(phdrs, elf32.endian(), path, r);
        }
    }
}

fn scan_symbols(file: &object::File<'_>, path: &str, r: &mut Report) {
    let mut seen_imports = BTreeSet::new();
    let mut seen_exports = BTreeSet::new();
    let mut jni_count = 0usize;

    for (i, sym) in file.dynamic_symbols().chain(file.symbols()).enumerate() {
        if i >= 100_000 {
            r.limit("native_symbol_budget");
            break;
        }
        let Ok(raw_name) = sym.name() else {
            r.limit("invalid_native_symbol");
            continue;
        };
        let name = raw_name.split('@').next().unwrap_or(raw_name);
        if name.is_empty() {
            continue;
        }

        if sym.is_undefined() {
            let Some((rule, cat, sev)) = import_category(name) else {
                continue;
            };
            if !seen_imports.insert(name) {
                continue;
            }
            if !push_native(
                r,
                Finding {
                    rule: rule.into(),
                    severity: sev,
                    confidence: Confidence::Heuristic,
                    category: cat.into(),
                    symbol: name.into(),
                    message: "Undefined ELF symbol; import only, no execution established".into(),
                    location: Location {
                        line: 0,
                        column: 0,
                        byte_start: 0,
                        byte_end: 0,
                    },
                    origins: vec![],
                    artifact: path.into(),
                },
            ) {
                return;
            }
        } else {
            if [
                "RegisterNatives",
                "MSHookFunction",
                "DobbyHook",
                "SubstrateHook",
                "ShadowHook",
                "LSPlant",
                "AndHook",
            ]
            .iter()
            .any(|h| name.contains(h))
                && seen_exports.insert(name)
                && !push_native(
                    r,
                    Finding {
                        rule: "native-hook-symbol".into(),
                        severity: Severity::Danger,
                        confidence: Confidence::Heuristic,
                        category: "code".into(),
                        symbol: name.into(),
                        message: "Defined hooking or dynamic JNI registration symbol in ELF".into(),
                        location: Location {
                            line: 0,
                            column: 0,
                            byte_start: 0,
                            byte_end: 0,
                        },
                        origins: vec![],
                        artifact: path.into(),
                    },
                )
            {
                return;
            }
            if (name == "JNI_OnLoad" || name.starts_with("Java_"))
                && jni_count < MAX_JNI_EXPORTS
                && seen_exports.insert(name)
            {
                jni_count += 1;
                if !push_native(
                    r,
                    Finding {
                        rule: "native-jni-entrypoint".into(),
                        severity: Severity::Info,
                        confidence: Confidence::Direct,
                        category: "code".into(),
                        symbol: name.into(),
                        message: "Exported JNI entrypoint declared in native library".into(),
                        location: Location {
                            line: 0,
                            column: 0,
                            byte_start: 0,
                            byte_end: 0,
                        },
                        origins: vec![],
                        artifact: path.into(),
                    },
                ) {
                    return;
                }
            }
        }
    }
}

// Inventory AArch64 and ARM/Thumb SVC instructions in file-backed executable sections.
// This is not a disassembler, reachability proof, or syscall number inference.
fn is_svc(word: u32) -> bool {
    word & 0xffe0_001f == 0xd400_0001
}

fn is_arm32_svc(word: u32) -> bool {
    (word >> 28) != 0xf && (word & 0x0f00_0000) == 0x0f00_0000
}

fn is_thumb16_svc(hw: u16) -> bool {
    (hw & 0xff00) == 0xdf00
}

fn is_thumb32_prefix(hw: u16) -> bool {
    (hw & 0xf800) >= 0xe800
}

fn has_thumb_symbols(file: &object::File<'_>) -> bool {
    file.dynamic_symbols()
        .chain(file.symbols())
        .take(4096)
        .any(|s| {
            !s.is_undefined()
                && ((s.address() & 1 == 1 && s.kind() == object::SymbolKind::Text)
                    || s.name().is_ok_and(|n| n == "$t" || n.starts_with("$t.")))
        })
}

fn scan_svc(file: &object::File<'_>, bytes: &[u8], path: &str, r: &mut Report) {
    if !file.is_little_endian() {
        return;
    }
    let arch = file.architecture();
    if !matches!(arch, Architecture::Aarch64 | Architecture::Arm) {
        return;
    }
    let thumb_mode = arch == Architecture::Arm && has_thumb_symbols(file);
    let mut visited = 0usize;

    for (i, section) in file.sections().enumerate() {
        if i >= 4096 {
            r.limit("native_section_budget");
            break;
        }
        if section.kind() != SectionKind::Text {
            continue;
        }
        let Some((offset, size)) = section.file_range() else {
            r.limit("native_section_not_file_backed");
            continue;
        };
        let (Ok(offset), Ok(size)) = (usize::try_from(offset), usize::try_from(size)) else {
            r.limit("invalid_native_section_range");
            continue;
        };
        let Some(data) = offset
            .checked_add(size)
            .and_then(|end| bytes.get(offset..end))
        else {
            r.limit("invalid_native_section_range");
            continue;
        };

        if arch == Architecture::Aarch64 {
            if section.address() % 4 != 0 || size % 4 != 0 {
                r.limit("native_section_alignment");
                continue;
            }
            for (j, chunk) in data.as_chunks::<4>().0.iter().enumerate() {
                visited += 1;
                if visited > 1_000_000 {
                    r.limit("native_instruction_budget");
                    return;
                }
                let word = u32::from_le_bytes(*chunk);
                if is_svc(word) {
                    let pos = offset + j * 4;
                    if !push_native(
                        r,
                        Finding {
                            rule: "native-arm64-svc".into(),
                            severity: Severity::Caution,
                            confidence: Confidence::Heuristic,
                            category: "device".into(),
                            symbol: "AArch64 SVC".into(),
                            message: "Supervisor call encoding in an executable section; reachability and purpose unknown".into(),
                            location: Location { line: 0, column: 0, byte_start: pos, byte_end: pos + 4 },
                            origins: vec![],
                            artifact: path.into(),
                        },
                    ) {
                        return;
                    }
                }
            }
        } else if thumb_mode {
            let halfs = data.as_chunks::<2>().0;
            let mut j = 0usize;
            while j < halfs.len() {
                visited += 1;
                if visited > 1_000_000 {
                    r.limit("native_instruction_budget");
                    return;
                }
                let hw = u16::from_le_bytes(halfs[j]);
                if is_thumb32_prefix(hw) && j + 1 < halfs.len() {
                    j += 2;
                    continue;
                }
                if is_thumb16_svc(hw) {
                    let pos = offset + j * 2;
                    if !push_native(
                        r,
                        Finding {
                            rule: "native-arm-svc".into(),
                            severity: Severity::Caution,
                            confidence: Confidence::Heuristic,
                            category: "device".into(),
                            symbol: "Thumb SVC".into(),
                            message: "Thumb supervisor call encoding in an executable section; reachability and purpose unknown".into(),
                            location: Location { line: 0, column: 0, byte_start: pos, byte_end: pos + 2 },
                            origins: vec![],
                            artifact: path.into(),
                        },
                    ) {
                        return;
                    }
                }
                j += 1;
            }
        } else {
            if section.address() % 4 != 0 || size % 4 != 0 {
                r.limit("native_section_alignment");
                continue;
            }
            for (j, chunk) in data.as_chunks::<4>().0.iter().enumerate() {
                visited += 1;
                if visited > 1_000_000 {
                    r.limit("native_instruction_budget");
                    return;
                }
                let word = u32::from_le_bytes(*chunk);
                if is_arm32_svc(word) {
                    let pos = offset + j * 4;
                    if !push_native(
                        r,
                        Finding {
                            rule: "native-arm-svc".into(),
                            severity: Severity::Caution,
                            confidence: Confidence::Heuristic,
                            category: "device".into(),
                            symbol: "ARM32 SVC".into(),
                            message: "ARM32 supervisor call encoding in an executable section; reachability and purpose unknown".into(),
                            location: Location { line: 0, column: 0, byte_start: pos, byte_end: pos + 4 },
                            origins: vec![],
                            artifact: path.into(),
                        },
                    ) {
                        return;
                    }
                }
            }
        }
    }
}

fn scan_rodata_strings(file: &object::File<'_>, bytes: &[u8], path: &str, r: &mut Report) {
    let mut scanned = 0usize;
    let mut emitted = 0usize;
    let mut seen_hosts = BTreeSet::new();
    let mut seen_indicators = BTreeSet::new();

    for section in file.sections().take(256) {
        let name = section.name().unwrap_or("");
        if !matches!(
            section.kind(),
            SectionKind::ReadOnlyData | SectionKind::ReadOnlyString | SectionKind::Data
        ) && !matches!(name, ".rodata" | ".data" | ".dynstr" | ".strtab")
        {
            continue;
        }
        let Some((offset, size)) = section.file_range() else {
            continue;
        };
        let (Ok(offset), Ok(size)) = (usize::try_from(offset), usize::try_from(size)) else {
            continue;
        };
        let take = size.min(MAX_STRING_SCAN_BYTES.saturating_sub(scanned));
        if take == 0 {
            r.limit("native_string_budget");
            break;
        }
        let Some(slice) = offset
            .checked_add(take)
            .and_then(|end| bytes.get(offset..end))
        else {
            continue;
        };
        scanned += slice.len();

        let mut i = 0usize;
        while i < slice.len() {
            if slice[i].is_ascii_graphic() || slice[i] == b' ' {
                let start = i;
                while i < slice.len()
                    && i - start < 2048
                    && (slice[i].is_ascii_graphic() || slice[i] == b' ')
                {
                    i += 1;
                }
                if i - start >= 6 {
                    if let Ok(s) = std::str::from_utf8(&slice[start..i]) {
                        let abs_start = offset + start;
                        let abs_end = offset + i;
                        for host in crate::grants::extract_embedded_hosts(s) {
                            if seen_hosts.insert(host.clone()) {
                                emitted += 1;
                                if emitted > MAX_STRING_FINDINGS
                                    || !push_native(
                                        r,
                                        Finding {
                                            rule: "native-network-host".into(),
                                            severity: Severity::Info,
                                            confidence: Confidence::Heuristic,
                                            category: "network".into(),
                                            symbol: host,
                                            message: "HTTP(S) host string embedded in ELF section"
                                                .into(),
                                            location: Location {
                                                line: 0,
                                                column: 0,
                                                byte_start: abs_start,
                                                byte_end: abs_end,
                                            },
                                            origins: vec![],
                                            artifact: path.into(),
                                        },
                                    )
                                {
                                    return;
                                }
                            }
                        }
                        let lower = s.to_ascii_lowercase();
                        for (kw, sev) in [
                            ("registernatives", Severity::Danger),
                            ("pluginguard", Severity::Danger),
                            ("frida-server", Severity::Danger),
                            ("magisk", Severity::Danger),
                            ("/system/bin/su", Severity::Caution),
                            ("/system/xbin/su", Severity::Caution),
                            ("cache4.db", Severity::Caution),
                            ("userconfing.xml", Severity::Caution),
                            ("tgnet", Severity::Caution),
                            ("getprimaryclip", Severity::Caution),
                        ] {
                            if lower.contains(kw) && seen_indicators.insert(kw) {
                                emitted += 1;
                                if emitted > MAX_STRING_FINDINGS
                                    || !push_native(
                                        r,
                                        Finding {
                                            rule: "native-sensitive-string".into(),
                                            severity: sev,
                                            confidence: Confidence::Heuristic,
                                            category: "privacy".into(),
                                            symbol: kw.into(),
                                            message:
                                                "Sensitive Android/Telegram or tamper indicator embedded in ELF string data".into(),
                                            location: Location {
                                                line: 0,
                                                column: 0,
                                                byte_start: abs_start,
                                                byte_end: abs_end,
                                            },
                                            origins: vec![],
                                            artifact: path.into(),
                                        },
                                    )
                                {
                                    return;
                                }
                            }
                        }
                    }
                }
            }
            i += 1;
        }
    }
}
