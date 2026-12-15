use super::*;
use anyhow::Result;
pub const INU: [&str; 4] = [
    "libinu_native.so",
    "liblsplant.so",
    "libshadowhook.so",
    "libshadowhook_nothing.so",
];
const SYSTEM: [&str; 7] = [
    "libc.so",
    "libm.so",
    "libdl.so",
    "liblog.so",
    "libandroid.so",
    "libjnigraphics.so",
    "libz.so",
];
fn u16_at(b: &[u8], i: usize) -> usize {
    u16::from_le_bytes(b[i..i + 2].try_into().unwrap()).into()
}
fn u32_at(b: &[u8], i: usize) -> usize {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap()) as usize
}
pub fn check(b: &[u8], abi: &str) -> Result<()> {
    let (size, kind, machine) = if abi == V7 { (52, 1, 40) } else { (64, 2, 183) };
    ensure!(
        b.len() >= size
            && b.starts_with(b"\x7fELF")
            && b[4..7] == [kind, 1, 1]
            && u16_at(b, 16) == 3
            && u16_at(b, 18) == machine,
        "expected {abi} shared ELF"
    );
    Ok(())
}
fn block(b: &[u8], start: usize, n: usize) -> Result<&[u8]> {
    b.get(start..)
        .and_then(|s| s.get(..n))
        .context("ELF range out of bounds")
}
fn string(b: &[u8], idx: usize) -> Result<&str> {
    let rest = b.get(idx..).context("invalid string index")?;
    let end = rest
        .iter()
        .take(65537)
        .position(|x| *x == 0)
        .context("unterminated ELF string")?;
    ensure!(rest[..end].is_ascii(), "non-ASCII symbol");
    Ok(std::str::from_utf8(&rest[..end])?)
}
pub fn audit(b: &[u8], name: &str, abi: &str) -> Result<Value> {
    check(b, abi)?;
    let (w, header, ph, sh, sym) = if abi == V7 {
        (4, 52, 32, 40, 16)
    } else {
        (8, 64, 56, 64, 24)
    };
    let word = |s: &[u8], p: usize| {
        if w == 4 {
            u32_at(s, p)
        } else {
            u64::from_le_bytes(s[p..p + 8].try_into().unwrap()) as usize
        }
    };
    let (p, s) = (word(b, 24 + w), word(b, 24 + 2 * w));
    let (pn, sn) = (u16_at(b, header - 8), u16_at(b, header - 4));
    ensure!(
        u32_at(b, 20) == 1
            && u16_at(b, header - 12) == header
            && u16_at(b, header - 10) == ph
            && (1..=1000).contains(&pn)
            && p >= header,
        "invalid ELF program table"
    );
    ensure!(
        u16_at(b, header - 6) == sh && (1..=10000).contains(&sn) && s >= header,
        "invalid ELF section table"
    );
    let mut load = false;
    for row in block(b, p, pn * ph)?.chunks_exact(ph) {
        let len = word(row, 4 * w);
        block(b, word(row, w), len)?;
        ensure!(len <= word(row, 5 * w), "invalid ELF segment");
        load |= u32_at(row, 0) == 1 && len > 0;
    }
    ensure!(load, "missing load segment");
    let sections = block(b, s, sn * sh)?.chunks_exact(sh).collect::<Vec<_>>();
    let data = |r: &[u8]| block(b, word(r, 8 + 2 * w), word(r, 8 + 3 * w));
    for row in &sections {
        if u32_at(row, 4) != 8 {
            data(row)?;
        }
    }
    let table = |kind| -> Result<(&[u8], &[u8], usize)> {
        let mut rows = sections.iter().filter(|r| u32_at(r, 4) == kind);
        let row = rows.next().context("missing dynamic section")?;
        ensure!(rows.next().is_none(), "duplicate dynamic section");
        let strings = sections
            .get(u32_at(row, 8 + 4 * w))
            .context("missing string table")?;
        ensure!(u32_at(strings, 4) == 3, "invalid string table");
        Ok((data(row)?, data(strings)?, word(row, sh - w)))
    };
    let (symbols, names, entry) = table(11)?;
    ensure!(
        entry == sym && symbols.len() % sym == 0 && symbols.len() / sym <= 2_000_000,
        "invalid dynamic symbols"
    );
    let mut exports = BTreeSet::new();
    for row in symbols.chunks_exact(sym) {
        let pos = if w == 4 { 12 } else { 4 };
        let idx = u32_at(row, 0);
        if idx != 0
            && u16_at(row, pos + 2) != 0
            && matches!(row[pos] >> 4, 1 | 2)
            && matches!(row[pos + 1] & 3, 0 | 3)
        {
            let symbol = string(names, idx)?;
            if symbol.starts_with("Java_") {
                exports.insert(symbol);
            }
        }
    }
    let (dynamic, names, _) = table(6)?;
    ensure!(dynamic.len() % (2 * w) == 0, "invalid dynamic table");
    let mut needed = BTreeSet::new();
    let mut soname = false;
    let mut terminated = false;
    for row in dynamic.chunks_exact(w * 2) {
        let tag = word(row, 0);
        if tag == 0 {
            terminated = true;
            break;
        }
        if tag == 1 || tag == 14 {
            let lib = string(names, word(row, w))?;
            if tag == 1 {
                ensure!(
                    INU.contains(&lib) || SYSTEM.contains(&lib),
                    "unexpected dependency {lib}"
                );
                needed.insert(lib);
            } else {
                ensure!(!soname && lib == name, "mismatched or duplicate SONAME");
                soname = true;
            }
        }
    }
    ensure!(terminated, "unterminated dynamic table");
    match name {
        "libinu_native.so" => {
            for f in ["nativeCreate", "nativeEvaluate", "nativeDestroy"] {
                ensure!(
                    exports.contains(format!("{}{f}", boundary::OWNERS[0].0).as_str()),
                    "missing {f}"
                );
            }
            ensure!(
                exports
                    .iter()
                    .all(|x| boundary::OWNERS.iter().any(|(p, _)| x.starts_with(p))),
                "unexpected JNI owner"
            );
        }
        "libshadowhook.so" => ensure!(
            exports
                .iter()
                .all(|x| x.starts_with("Java_com_bytedance_shadowhook_ShadowHook_")),
            "unexpected ShadowHook JNI"
        ),
        _ => ensure!(exports.is_empty(), "unexpected companion JNI"),
    }
    Ok(json!({"needed":needed,"jniExports":exports.len()}))
}
