//! Bounded static deobfuscation and constant-decoding primitives shared across
//! Python, JavaScript, DEX, and Python bytecode analyzers. Never executes input code.

use base64::{
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD},
    Engine as _,
};
use std::io::Read;

pub(crate) const MAX_DECODE_INPUT: usize = 2 * 1024 * 1024;
pub(crate) const MAX_DECODE_OUTPUT: usize = 4 * 1024 * 1024;
pub(crate) const MAX_CHAIN_DEPTH: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CompressionKind {
    Zlib,
    RawDeflate,
    Gzip,
    Bzip2,
    Xz,
}

#[derive(Debug, Clone)]
pub(crate) struct DeobfuscateResult {
    pub bytes: Vec<u8>,
    pub layers: Vec<&'static str>,
    pub hit_budget: bool,
    pub trailing_data: bool,
    pub unverified_opaque: bool,
}

pub(crate) fn decode_base64(input: &[u8]) -> Option<Vec<u8>> {
    if input.len() > MAX_DECODE_INPUT * 2 {
        return None;
    }
    let clean: Vec<u8> = input
        .iter()
        .copied()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if clean.len() < 4
        || clean.len() > MAX_DECODE_INPUT
        || !clean
            .iter()
            .all(|x| x.is_ascii_alphanumeric() || b"+/=_-".contains(x))
    {
        return None;
    }
    [&STANDARD, &STANDARD_NO_PAD, &URL_SAFE, &URL_SAFE_NO_PAD]
        .iter()
        .find_map(|engine| engine.decode(&clean).ok())
        .filter(|out| out.len() <= MAX_DECODE_OUTPUT)
}

pub(crate) fn decode_base32(input: &[u8]) -> Option<Vec<u8>> {
    let clean: Vec<u8> = input
        .iter()
        .copied()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if clean.len() < 8 || clean.len() > MAX_DECODE_INPUT || !clean.len().is_multiple_of(8) {
        return None;
    }
    let mut out = Vec::with_capacity((clean.len() * 5) / 8);
    for chunk in clean.as_chunks::<8>().0 {
        let mut buf = 0u64;
        let mut pad = 0usize;
        for (i, &c) in chunk.iter().enumerate() {
            let v = match c {
                b'A'..=b'Z' => c - b'A',
                b'a'..=b'z' => c - b'a',
                b'2'..=b'7' => c - b'2' + 26,
                b'=' => {
                    pad += 1;
                    0
                }
                _ => return None,
            };
            if pad > 0 && c != b'=' {
                return None;
            }
            if c == b'=' && i < 2 {
                return None;
            }
            buf = (buf << 5) | u64::from(v);
        }
        let valid_bytes = match pad {
            0 => 5,
            1 => 4,
            3 => 3,
            4 => 2,
            6 => 1,
            _ => return None,
        };
        for shift in (0..valid_bytes).rev() {
            out.push(((buf >> (8 * (4 - (valid_bytes - 1 - shift)))) & 0xff) as u8);
        }
    }
    (out.len() <= MAX_DECODE_OUTPUT).then_some(out)
}

const B85_ALPHABET: &[u8; 85] =
    b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz!#$%&()*+-;<=>?@^_`{|}~";

pub(crate) fn decode_base85(input: &[u8]) -> Option<Vec<u8>> {
    let clean: Vec<u8> = input
        .iter()
        .copied()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if clean.is_empty() || clean.len() > MAX_DECODE_INPUT {
        return None;
    }
    let mut table = [255u8; 256];
    for (i, &b) in B85_ALPHABET.iter().enumerate() {
        table[b as usize] = i as u8;
    }
    let mut out = Vec::with_capacity((clean.len() * 4) / 5 + 4);
    for chunk in clean.chunks(5) {
        let mut v: u64 = 0;
        for &b in chunk {
            let d = table[b as usize];
            if d == 255 {
                return None;
            }
            v = v * 85 + u64::from(d);
        }
        if chunk.len() == 5 {
            let val = u32::try_from(v).ok()?;
            out.extend_from_slice(&val.to_be_bytes());
        } else {
            let pad = 5 - chunk.len();
            for _ in 0..pad {
                v = v * 85 + 84;
            }
            let val = u32::try_from(v).ok()?;
            let bytes = val.to_be_bytes();
            out.extend_from_slice(&bytes[..chunk.len() - 1]);
        }
        if out.len() > MAX_DECODE_OUTPUT {
            return None;
        }
    }
    Some(out)
}

pub(crate) fn decode_hex(input: &[u8]) -> Option<Vec<u8>> {
    let clean: Vec<u8> = input
        .iter()
        .copied()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    if clean.is_empty() || !clean.len().is_multiple_of(2) || clean.len() > MAX_DECODE_INPUT {
        return None;
    }
    clean
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| Some((p[0] as char).to_digit(16)? as u8 * 16 + (p[1] as char).to_digit(16)? as u8))
        .collect()
}

pub(crate) fn decode_url(input: &str) -> Option<String> {
    if input.len() > MAX_DECODE_INPUT {
        return None;
    }
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let h1 = (bytes[i + 1] as char).to_digit(16)?;
            let h2 = (bytes[i + 2] as char).to_digit(16)?;
            out.push((h1 * 16 + h2) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
        if out.len() > MAX_DECODE_OUTPUT {
            return None;
        }
    }
    String::from_utf8(out).ok()
}

pub(crate) fn decode_rot13(input: &str) -> String {
    input
        .chars()
        .map(|c| match c {
            'a'..='m' | 'A'..='M' => ((c as u8) + 13) as char,
            'n'..='z' | 'N'..='Z' => ((c as u8) - 13) as char,
            _ => c,
        })
        .collect()
}

pub(crate) fn reverse_str(input: &str) -> String {
    input.chars().rev().collect()
}

/// Parse a Python or JavaScript string literal (including Python `b`/`r`/`u` prefixes
/// and triple-quoted strings, as well as JS `\u{...}` ES6 escapes and octal escapes).
pub(crate) fn parse_string_literal(raw: &str) -> Option<String> {
    if raw.len() < 2 || raw.len() > MAX_DECODE_OUTPUT {
        return None;
    }
    let mut prefix_len = 0usize;
    let mut is_raw = false;
    let mut is_bytes = false;
    let mut is_fstring = false;
    for ch in raw.chars().take(2) {
        if matches!(ch, '\'' | '"') {
            break;
        }
        match ch.to_ascii_lowercase() {
            'r' => is_raw = true,
            'b' => is_bytes = true,
            'u' => {}
            'f' => is_fstring = true,
            _ => return None,
        }
        prefix_len += ch.len_utf8();
    }
    if is_bytes && is_fstring {
        return None;
    }
    let body = raw.get(prefix_len..)?;
    let quote = body.chars().next()?;
    if !matches!(quote, '\'' | '"') {
        return None;
    }
    let triple = [quote, quote, quote].iter().collect::<String>();
    let inner = if body.len() >= 6 && body.starts_with(&triple) && body.ends_with(&triple) {
        body.get(3..body.len() - 3)?
    } else if body.len() >= 2 && body.ends_with(quote) {
        body.get(1..body.len() - 1)?
    } else {
        return None;
    };
    if is_raw {
        if !is_fstring {
            return Some(inner.to_owned());
        }
        let mut out = String::with_capacity(inner.len());
        let mut it = inner.chars().peekable();
        while let Some(c) = it.next() {
            if matches!(c, '{' | '}') {
                if it.peek() == Some(&c) {
                    it.next();
                    out.push(c);
                } else {
                    return None;
                }
            } else {
                out.push(c);
            }
        }
        return Some(out);
    }
    let mut out = String::with_capacity(inner.len());
    let mut it = inner.chars().peekable();
    while let Some(c) = it.next() {
        if is_fstring && matches!(c, '{' | '}') {
            if it.peek() == Some(&c) {
                it.next();
                out.push(c);
                continue;
            }
            return None;
        }
        if c != '\\' {
            if is_bytes && !c.is_ascii() {
                return None;
            }
            out.push(c);
            continue;
        }
        match it.next()? {
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            '\\' => out.push('\\'),
            '\'' => out.push('\''),
            '"' => out.push('"'),
            'a' => out.push('\x07'),
            'b' => out.push('\x08'),
            'f' => out.push('\x0c'),
            'v' => out.push('\x0b'),
            '\n' => {}
            '\r' => {
                if it.peek() == Some(&'\n') {
                    it.next();
                }
            }
            'x' => {
                let mut n = 0u32;
                for _ in 0..2 {
                    n = n * 16 + it.next()?.to_digit(16)?;
                }
                if is_bytes {
                    out.push(n as u8 as char);
                } else {
                    out.push(char::from_u32(n)?);
                }
            }
            'u' if !is_bytes => {
                if it.peek() == Some(&'{') {
                    it.next();
                    let mut n = 0u32;
                    let mut digits = 0;
                    while let Some(&ch) = it.peek() {
                        if ch == '}' {
                            it.next();
                            break;
                        }
                        if digits >= 6 {
                            return None;
                        }
                        n = n.checked_mul(16)?.checked_add(it.next()?.to_digit(16)?)?;
                        digits += 1;
                    }
                    if digits == 0 {
                        return None;
                    }
                    out.push(char::from_u32(n)?);
                } else {
                    let mut n = 0u32;
                    for _ in 0..4 {
                        n = n * 16 + it.next()?.to_digit(16)?;
                    }
                    out.push(char::from_u32(n)?);
                }
            }
            'U' if !is_bytes => {
                let mut n = 0u32;
                for _ in 0..8 {
                    n = n * 16 + it.next()?.to_digit(16)?;
                }
                out.push(char::from_u32(n)?);
            }
            d @ '0'..='7' => {
                let mut n = d.to_digit(8)?;
                for _ in 0..2 {
                    if let Some(&nx) = it.peek() {
                        if ('0'..='7').contains(&nx) {
                            n = n * 8 + it.next()?.to_digit(8)?;
                            continue;
                        }
                    }
                    break;
                }
                out.push(char::from_u32(n)?);
            }
            other => {
                // Unknown escape in Python behaves as literal `\other`
                out.push('\\');
                out.push(other);
            }
        }
    }
    Some(out)
}

pub(crate) fn is_zlib_header(b: &[u8]) -> bool {
    b.len() > 2
        && b[0] & 15 == 8
        && b[0] >> 4 <= 7
        && u16::from_be_bytes([b[0], b[1]]).is_multiple_of(31)
}

pub(crate) fn zlib_stream(b: &[u8], limit: usize) -> Result<(Vec<u8>, usize), &'static str> {
    deflate_stream(b, limit, true)
}

pub(crate) fn deflate_stream(
    b: &[u8],
    limit: usize,
    zlib_header: bool,
) -> Result<(Vec<u8>, usize), &'static str> {
    use flate2::{Decompress, FlushDecompress, Status};
    let mut decoder = Decompress::new(zlib_header);
    let mut out = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let input = decoder.total_in() as usize;
        let before = decoder.total_out() as usize;
        let available = (limit.saturating_sub(out.len()) + 1).min(chunk.len());
        let status = decoder
            .decompress(&b[input..], &mut chunk[..available], FlushDecompress::None)
            .map_err(|_| "invalid_zlib_stream")?;
        let used = decoder.total_out() as usize - before;
        if out.len().saturating_add(used) > limit {
            return Err("zlib_output_limit");
        }
        out.extend_from_slice(&chunk[..used]);
        let consumed = decoder.total_in() as usize;
        if status == Status::StreamEnd {
            return Ok((out, consumed));
        }
        if consumed == input && used == 0 {
            return Err("invalid_zlib_stream");
        }
    }
}

fn read_limited(r: impl Read, limit: usize) -> Option<Vec<u8>> {
    let mut v = Vec::new();
    r.take((limit + 1) as u64).read_to_end(&mut v).ok()?;
    (v.len() <= limit).then_some(v)
}

pub(crate) fn decompress_bounded(
    kind: CompressionKind,
    b: &[u8],
    limit: usize,
) -> Result<(Vec<u8>, usize), &'static str> {
    let cap = limit.min(MAX_DECODE_OUTPUT);
    match kind {
        CompressionKind::Zlib => zlib_stream(b, cap),
        CompressionKind::RawDeflate => deflate_stream(b, cap, false),
        CompressionKind::Gzip => read_limited(flate2::read::MultiGzDecoder::new(b), cap)
            .map(|v| (v, b.len()))
            .ok_or("decompression_failed_or_limit"),
        CompressionKind::Bzip2 => read_limited(bzip2::read::MultiBzDecoder::new(b), cap)
            .map(|v| (v, b.len()))
            .ok_or("decompression_failed_or_limit"),
        CompressionKind::Xz => {
            xz2::stream::Stream::new_stream_decoder(32 * 1024 * 1024, xz2::stream::CONCATENATED)
                .ok()
                .and_then(|stream| read_limited(xz2::read::XzDecoder::new_stream(b, stream), cap))
                .map(|v| (v, b.len()))
                .ok_or("decompression_failed_or_limit")
        }
    }
}

pub(crate) fn shannon_entropy(data: &[u8]) -> f64 {
    if data.is_empty() {
        return 0.0;
    }
    let mut counts = [0usize; 256];
    for &b in data {
        counts[b as usize] += 1;
    }
    let len = data.len() as f64;
    let mut entropy = 0.0f64;
    for &c in &counts {
        if c > 0 {
            let p = (c as f64) / len;
            entropy -= p * p.log2();
        }
    }
    entropy
}

// entiny: C1 controls (U+0080..U+009F) appear in valid UTF-8 mojibake; only reject non-whitespace ASCII controls.
pub(crate) fn is_binary_control(c: char) -> bool {
    c.is_ascii_control() && !matches!(c, '\n' | '\r' | '\t' | '\x0b' | '\x0c')
}

pub(crate) fn is_textlike(b: &[u8]) -> bool {
    !b.is_empty() && std::str::from_utf8(b).is_ok_and(|s| !s.chars().any(is_binary_control))
}

pub(crate) fn looks_encoded_blob(input: &[u8], min_non_ws: usize) -> bool {
    let mut non_ws = 0usize;
    for &b in input {
        if b.is_ascii_whitespace() {
            continue;
        }
        if !(b.is_ascii_alphanumeric() || b"+/=_-".contains(&b)) {
            return false;
        }
        non_ws += 1;
    }
    non_ws >= min_non_ws
}

pub(crate) fn exceeds_decode_input(input: &[u8]) -> bool {
    let mut non_ws = 0usize;
    for &b in input {
        if b.is_ascii_whitespace() {
            continue;
        }
        if !(b.is_ascii_alphanumeric() || b"+/=_-".contains(&b)) {
            return false;
        }
        non_ws += 1;
    }
    non_ws > MAX_DECODE_INPUT || (non_ws >= 64 && input.len() > MAX_DECODE_INPUT * 2)
}

// entiny: Only treat strictly image-only EOF-terminated PNGs without text/custom chunks or embedded containers as benign assets.
pub(crate) fn is_strict_png(b: &[u8]) -> bool {
    if b.len() < 33 || !b.starts_with(b"\x89PNG\r\n\x1a\n") {
        return false;
    }
    if b.windows(4)
        .any(|w| w == b"\x7fELF" || w == b"dex\n" || w == b"PK\x03\x04")
    {
        return false;
    }
    let mut pos = 8usize;
    let mut seen_ihdr = false;
    let mut seen_idat = false;
    let mut chunks = 0usize;
    while pos + 12 <= b.len() {
        chunks += 1;
        if chunks > 512 {
            return false;
        }
        let len = u32::from_be_bytes([b[pos], b[pos + 1], b[pos + 2], b[pos + 3]]) as usize;
        let ctype = &b[pos + 4..pos + 8];
        let Some(next) = pos.checked_add(12).and_then(|x| x.checked_add(len)) else {
            return false;
        };
        if next > b.len() {
            return false;
        }
        if !seen_ihdr {
            if ctype != b"IHDR" || len != 13 {
                return false;
            }
            seen_ihdr = true;
            pos = next;
            continue;
        }
        match ctype {
            b"IDAT" => seen_idat = true,
            b"PLTE" | b"tRNS" | b"pHYs" | b"gAMA" | b"cHRM" | b"sRGB" | b"bKGD" | b"sBIT" => {}
            b"IEND" => return len == 0 && next == b.len() && seen_idat,
            _ => return false,
        }
        pos = next;
    }
    false
}

/// Iteratively unwrap statically recognizable encoding/compression layers within strict
/// memory, depth, and size budgets. Marks high-entropy unresolvable blobs as opaque.
pub(crate) fn unwrap_layers(input: &[u8]) -> DeobfuscateResult {
    let mut current = input.to_vec();
    let mut layers = Vec::new();
    let mut hit_budget = false;
    let mut trailing_data = false;

    for _ in 0..MAX_CHAIN_DEPTH {
        if current.len() > MAX_DECODE_OUTPUT {
            hit_budget = true;
            break;
        }
        if current.starts_with(b"\x1f\x8b") {
            match decompress_bounded(CompressionKind::Gzip, &current, MAX_DECODE_OUTPUT) {
                Ok((next, _)) => {
                    layers.push("gzip");
                    current = next;
                    continue;
                }
                Err("zlib_output_limit") => {
                    hit_budget = true;
                    break;
                }
                Err(_) => break,
            }
        }
        if is_zlib_header(&current) && !is_textlike(&current) {
            match decompress_bounded(CompressionKind::Zlib, &current, MAX_DECODE_OUTPUT) {
                Ok((next, consumed)) => {
                    if consumed != current.len() {
                        trailing_data = true;
                    }
                    layers.push("zlib");
                    current = next;
                    continue;
                }
                Err("zlib_output_limit") => {
                    hit_budget = true;
                    break;
                }
                Err(_) => break,
            }
        }
        if current.starts_with(b"BZh") {
            if let Ok((next, _)) =
                decompress_bounded(CompressionKind::Bzip2, &current, MAX_DECODE_OUTPUT)
            {
                layers.push("bzip2");
                current = next;
                continue;
            }
            break;
        }
        if current.starts_with(b"\xfd7zXZ\0") {
            if let Ok((next, _)) =
                decompress_bounded(CompressionKind::Xz, &current, MAX_DECODE_OUTPUT)
            {
                layers.push("xz");
                current = next;
                continue;
            }
            break;
        }
        // Only peel textual encodings if the result is a known container or clean text
        if is_textlike(&current) && current.len() >= 16 {
            if let Some(decoded) = decode_hex(&current) {
                if decoded.starts_with(b"\x1f\x8b")
                    || decoded.starts_with(b"BZh")
                    || decoded.starts_with(b"\xfd7zXZ\0")
                    || decoded.starts_with(b"dex\n")
                    || decoded.starts_with(b"\x7fELF")
                    || decoded.starts_with(b"PK\x03\x04")
                    || is_zlib_header(&decoded)
                    || is_textlike(&decoded)
                {
                    layers.push("hex");
                    current = decoded;
                    continue;
                }
            }
            if let Some(decoded) = decode_base64(&current) {
                if decoded.starts_with(b"\x1f\x8b")
                    || decoded.starts_with(b"BZh")
                    || decoded.starts_with(b"\xfd7zXZ\0")
                    || decoded.starts_with(b"dex\n")
                    || decoded.starts_with(b"\x7fELF")
                    || decoded.starts_with(b"PK\x03\x04")
                    || is_zlib_header(&decoded)
                    || is_textlike(&decoded)
                {
                    layers.push("base64");
                    current = decoded;
                    continue;
                }
            }
        }
        break;
    }

    let unverified_opaque = current.len() >= 64
        && !is_textlike(&current)
        && !crate::artifacts::known(&current)
        && shannon_entropy(&current) > 5.8;

    DeobfuscateResult {
        bytes: current,
        layers,
        hit_budget,
        trailing_data,
        unverified_opaque,
    }
}
