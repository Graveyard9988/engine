use crate::deobfuscate::{
    decode_base32, decode_base64, decode_base85, decode_hex, decompress_bounded,
    exceeds_decode_input, is_binary_control, is_textlike, is_zlib_header, unwrap_layers,
    CompressionKind,
};
use crate::*;
use std::io::{Cursor, Read};

const TOTAL: usize = 24 * 1024 * 1024;
const MAX_FILES: usize = 96;
const MAX_DEPTH: usize = 5;

pub(crate) fn known(b: &[u8]) -> bool {
    b.starts_with(b"dex\n")
        || b.starts_with(b"PK\x03\x04")
        || b.starts_with(b"\x1f\x8b")
        || b.starts_with(b"\x7fELF")
        || b.starts_with(b"\xfd7zXZ\0")
        || b.starts_with(b"BZh")
        || crate::pyc::recognizes(b)
        || is_zlib_header(b)
}

// Static candidate decoding, only for recognizable container signatures.
// Avoid treating arbitrary decoded text or weak zlib headers as executable evidence.
pub(crate) fn decode_known(data: &[u8]) -> Option<Vec<u8>> {
    let strong = |b: &[u8]| {
        b.starts_with(b"dex\n")
            || b.starts_with(b"PK\x03\x04")
            || b.starts_with(b"\x7fELF")
            || b.starts_with(b"\x1f\x8b")
            || b.starts_with(b"\xfd7zXZ\0")
            || b.starts_with(b"BZh")
            || crate::pyc::recognizes(b)
    };
    decode_base64(data)
        .filter(|b| strong(b))
        .or_else(|| decode_hex(data).filter(|b| strong(b)))
        .or_else(|| decode_base32(data).filter(|b| strong(b)))
}

struct Budget {
    bytes: usize,
    files: usize,
}

pub(crate) fn run(engine: Option<Engine>, bytes: &[u8], filename: &str, r: &mut Report) {
    let mut budget = Budget { bytes: 0, files: 0 };
    let name = if filename.to_ascii_lowercase().ends_with(".pyc") {
        "root.pyc"
    } else {
        "root"
    };
    visit(engine, bytes, name, 0, &mut budget, r);
}

fn visit(
    engine: Option<Engine>,
    b: &[u8],
    path: &str,
    d: usize,
    budget: &mut Budget,
    r: &mut Report,
) {
    if d > MAX_DEPTH
        || budget.files >= MAX_FILES
        || b.len() > MAX_BYTES
        || budget.bytes.saturating_add(b.len()) > TOTAL
    {
        r.limit("artifact_budget");
        return;
    }
    budget.files += 1;
    budget.bytes += b.len();
    let format = if b.starts_with(b"dex\n") {
        "dex"
    } else if b.starts_with(b"PK\x03\x04") || b.starts_with(b"PK\x05\x06") {
        "zip"
    } else if b.starts_with(b"\x1f\x8b") {
        "gzip"
    } else if is_zlib_header(b) && !(engine.is_some() && is_textlike(b)) {
        "zlib"
    } else if b.starts_with(b"\x7fELF") {
        "elf"
    } else if b.starts_with(b"\xfd7zXZ\0") {
        "xz"
    } else if b.starts_with(b"BZh") {
        "bzip2"
    } else if crate::pyc::recognizes(b) || path.to_ascii_lowercase().ends_with(".pyc") {
        "pyc"
    } else if is_textlike(b) && engine.is_some() {
        "source"
    } else {
        "opaque"
    };
    r.artifacts.push(Artifact {
        path: path.into(),
        format: format.into(),
        sha256: format!("{:x}", Sha256::digest(b)),
        size: b.len(),
    });
    match format {
        "dex" => {
            crate::dex::scan(b, path, r);
            r.limit("dex_no_full_verifier_or_runtime_reflection");
            for (offset, payload) in crate::dex::payloads(b, r) {
                visit(
                    None,
                    &payload,
                    &format!("{path}/dex-string@{offset}"),
                    d + 1,
                    budget,
                    r,
                );
            }
            if b.get(32..36)
                .and_then(|v| v.try_into().ok())
                .map(u32::from_le_bytes)
                .is_some_and(|n| (n as usize) < b.len())
            {
                r.limit("dex_trailing_or_container_bytes");
                embedded(b, path, d, budget, r);
            }
        }
        "gzip" | "zlib" | "xz" | "bzip2" => {
            let limit = MAX_BYTES.min(TOTAL.saturating_sub(budget.bytes));
            let kind = match format {
                "gzip" => CompressionKind::Gzip,
                "zlib" => CompressionKind::Zlib,
                "bzip2" => CompressionKind::Bzip2,
                _ => CompressionKind::Xz,
            };
            match decompress_bounded(kind, b, limit) {
                Ok((data, consumed)) => {
                    if format == "zlib" && consumed != b.len() {
                        r.limit("zlib_trailing_data");
                        embedded(b, path, d, budget, r);
                    }
                    visit(engine, &data, &format!("{path}/{format}"), d + 1, budget, r);
                }
                Err(reason) => {
                    if format == "zlib" {
                        r.limit(reason);
                    }
                    r.limit("decompression_failed_or_limit");
                }
            }
        }
        "zip" => {
            if !zip_ends_at_eof(b) {
                r.limit("zip_end_record_not_at_eof");
                embedded(b, path, d, budget, r);
            }
            let Ok(mut zip) = zip::ZipArchive::new(Cursor::new(b)) else {
                r.limit("invalid_zip");
                return;
            };
            if zip.len() > MAX_FILES {
                r.limit("archive_entry_limit");
                return;
            }
            let mut names = std::collections::BTreeSet::new();
            for i in 0..zip.len() {
                if budget.files >= MAX_FILES || budget.bytes >= TOTAL {
                    r.limit("artifact_budget");
                    break;
                }
                let Ok(f) = zip.by_index(i) else {
                    r.limit("archive_entry_unreadable_or_encrypted");
                    continue;
                };
                if f.is_dir() {
                    continue;
                }
                if f.enclosed_name().is_none() {
                    r.limit("archive_unsafe_path");
                    continue;
                }
                if f.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000) {
                    r.limit("archive_symlink");
                    continue;
                }
                if !names.insert(f.name().to_owned()) {
                    r.limit("archive_duplicate_path");
                }
                let name = f.name().chars().take(160).collect::<String>();
                let e = Engine::from_filename(&name);
                let limit = MAX_BYTES.min(TOTAL.saturating_sub(budget.bytes));
                if f.size() > limit as u64 {
                    r.limit("archive_entry_size");
                    continue;
                }
                let Some(data) = read_zip_entry(f, limit) else {
                    r.limit("archive_entry_read_failed");
                    continue;
                };
                visit(e, &data, &format!("{path}/{i}:{name}"), d + 1, budget, r);
            }
        }
        "source" => {
            // RFC 1950 header validation alone is not a magic number: e.g.
            // the Python source prefix `x ` satisfies it. For declared text
            // source, only treat zlib as a competing interpretation if its
            // stream actually decodes (or exceeds the decompression budget).
            if is_zlib_header(b) && b[1] & 0x20 == 0 {
                let limit = MAX_BYTES.min(TOTAL.saturating_sub(budget.bytes));
                match decompress_bounded(CompressionKind::Zlib, b, limit) {
                    Ok((decoded, consumed)) => {
                        r.limit("ambiguous_zlib_source");
                        if consumed != b.len() {
                            r.limit("zlib_trailing_data");
                        }
                        visit(
                            engine,
                            &decoded,
                            &format!("{path}/ambiguous-zlib"),
                            d + 1,
                            budget,
                            r,
                        );
                    }
                    Err("zlib_output_limit") => r.limit("ambiguous_zlib_source_budget"),
                    Err(_) => {}
                }
            }
            let Some(e) = engine else {
                return;
            };
            let Ok(s) = std::str::from_utf8(b) else {
                return;
            };
            let payloads = crate::scan::run(e, s, path, r);
            for (name, p) in payloads {
                if budget.files >= MAX_FILES || budget.bytes >= TOTAL {
                    r.limit("artifact_budget");
                    break;
                }
                if name.starts_with("asset@") {
                    let e = Engine::from_filename(&name);
                    visit(e, &p, &format!("{path}/{name}"), d + 1, budget, r);
                    continue;
                }
                if name.starts_with("source@") {
                    r.coverage.deobfuscated_layers += 1;
                    visit(Some(e), &p, &format!("{path}/{name}"), d + 1, budget, r);
                    continue;
                }
                let explicit = name.starts_with("decode@");
                let data =
                    if name.ends_with(":bytes.fromhex") || name.ends_with(":binascii.unhexlify") {
                        decode_hex(&p)
                    } else if name.ends_with(":base64.b32decode") {
                        decode_base32(&p)
                    } else if name.ends_with(":base64.b85decode") {
                        decode_base85(&p)
                    } else if explicit {
                        decode_base64(&p)
                    } else {
                        let a = decode_base64(&p);
                        let h = decode_hex(&p);
                        if a.as_deref().is_some_and(known) {
                            a
                        } else if h.as_deref().is_some_and(known) {
                            h
                        } else {
                            a.or(h)
                        }
                    };
                if let Some(data) = data {
                    let unwrapped = unwrap_layers(&data);
                    if unwrapped.hit_budget {
                        r.limit("deobfuscation_budget");
                    }
                    if unwrapped.trailing_data {
                        r.limit("zlib_trailing_data");
                    }
                    if unwrapped.unverified_opaque {
                        r.limit("unverified_encrypted_or_opaque_payload");
                    }
                    if !unwrapped.layers.is_empty() {
                        r.coverage.deobfuscated_layers += unwrapped.layers.len();
                    }
                    if known(&data) || explicit || known(&unwrapped.bytes) {
                        r.coverage.deobfuscated_layers += 1;
                        visit(
                            Some(e),
                            &data,
                            &format!("{path}/{name}/decoded"),
                            d + 1,
                            budget,
                            r,
                        );
                    } else if !is_textlike(&data)
                        && (name.starts_with("comment@") || name.starts_with("literal@"))
                    {
                        r.limit("opaque_encoded_candidate");
                    }
                } else if explicit {
                    r.limit("decode_failed");
                } else if (name.starts_with("literal@") || name.starts_with("comment@"))
                    && exceeds_decode_input(&p)
                {
                    r.limit("deobfuscation_budget");
                }
            }
        }
        "elf" => {
            crate::native::scan(b, path, r);
            embedded(b, path, d, budget, r);
        }
        "pyc" => {
            r.add(Finding {
                rule: "python-bytecode".into(),
                severity: Severity::Danger,
                confidence: Confidence::Heuristic,
                category: "code".into(),
                symbol: "pyc".into(),
                message: "Python bytecode is not executed; analysis coverage is version-specific"
                    .into(),
                location: Location {
                    line: 0,
                    column: 0,
                    byte_start: 0,
                    byte_end: b.len().min(16),
                },
                origins: vec![],
                artifact: path.into(),
            });
            for (offset, payload) in crate::pyc::scan(b, path, r) {
                visit(
                    None,
                    &payload,
                    &format!("{path}/constant@{offset}"),
                    d + 1,
                    budget,
                    r,
                );
            }
            embedded(b, path, d, budget, r);
        }
        _ => {
            r.limit("opaque_or_unsupported_artifact");
            if crate::deobfuscate::shannon_entropy(b) > 5.8 && b.len() >= 64 {
                r.limit("unverified_encrypted_or_opaque_payload");
            }
            // A JS asset-bearing file may start with ordinary source. Scan the
            // valid text prefix as partial evidence, never claim footer coverage.
            if let Some(e) = engine {
                let valid_utf8 = match std::str::from_utf8(b) {
                    Ok(s) => s,
                    Err(err) => std::str::from_utf8(&b[..err.valid_up_to()]).unwrap_or(""),
                };
                let end = valid_utf8
                    .char_indices()
                    .find(|(_, c)| is_binary_control(*c))
                    .map(|(i, _)| i)
                    .unwrap_or(valid_utf8.len());
                if end > 0 && end < b.len() && is_textlike(&b[..end]) {
                    r.limit("binary_suffix_source_prefix_only");
                    visit(
                        Some(e),
                        &b[..end],
                        &format!("{path}/text-prefix"),
                        d + 1,
                        budget,
                        r,
                    );
                }
            }
            embedded(b, path, d, budget, r);
        }
    }
}

fn read_zip_entry(r: impl std::io::Read, limit: usize) -> Option<Vec<u8>> {
    let mut v = Vec::new();
    r.take((limit + 1) as u64).read_to_end(&mut v).ok()?;
    (v.len() <= limit).then_some(v)
}

// Search opaque/container bytes for embedded standard DEX or ELF payloads.
fn embedded(b: &[u8], path: &str, d: usize, budget: &mut Budget, r: &mut Report) {
    let mut candidates = 0;
    let mut pos = 0;
    while pos + 112 <= b.len() {
        if pos > 0 && b.get(pos..pos + 4) == Some(b"\x7fELF") {
            if let Ok(elf) = object::File::parse(&b[pos..]) {
                use object::{Object, ObjectSection};
                if let Some(end_off) = elf
                    .sections()
                    .filter_map(|s| s.file_range().map(|(o, sz)| o.saturating_add(sz)))
                    .max()
                {
                    if let Ok(elf_len) = usize::try_from(end_off) {
                        if elf_len >= 64 && pos.checked_add(elf_len).is_some_and(|e| e <= b.len()) {
                            candidates += 1;
                            if candidates > 32 {
                                r.limit("embedded_executable_candidate_budget");
                                break;
                            }
                            visit(
                                None,
                                &b[pos..pos + elf_len],
                                &format!("{path}/embedded-elf@{pos}"),
                                d + 1,
                                budget,
                                r,
                            );
                            pos += elf_len;
                            continue;
                        }
                    }
                }
            }
        }
        if &b[pos..pos + 4] != b"dex\n" {
            pos += 1;
            continue;
        }
        candidates += 1;
        if candidates > 32 {
            r.limit("embedded_dex_candidate_budget");
            break;
        }
        let Some(h) = b.get(pos..pos + 112) else {
            break;
        };
        let read = |i: usize| u32::from_le_bytes(h[i..i + 4].try_into().unwrap_or([0; 4])) as usize;
        let size = read(32);
        let valid = matches!(
            &h[4..8],
            b"035\0" | b"037\0" | b"038\0" | b"039\0" | b"040\0"
        ) && read(36) == 112
            && read(40) == 0x12345678
            && size >= 112;
        if valid {
            if let Some(end) = pos.checked_add(size) {
                if let Some(slice) = b.get(pos..end) {
                    visit(
                        None,
                        slice,
                        &format!("{path}/embedded-dex@{pos}"),
                        d + 1,
                        budget,
                        r,
                    );
                    pos = end;
                    continue;
                }
            }
        }
        pos += 4;
    }
}

// Check that a ZIP end-of-central-directory record accounts for the final
// bytes (including the specified ZIP comment). This is not a ZIP verifier.
fn zip_ends_at_eof(b: &[u8]) -> bool {
    if b.len() < 22 {
        return false;
    }
    let start = b.len().saturating_sub(65535 + 22);
    (start..=b.len() - 22).rev().any(|p| {
        &b[p..p + 4] == b"PK\x05\x06"
            && p + 22 + u16::from_le_bytes([b[p + 20], b[p + 21]]) as usize == b.len()
    })
}
