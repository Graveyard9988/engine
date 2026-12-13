//! Bounded DEX 035-040 decoder, integrity checker, CFG + exception analyzer,
//! interprocedural call-graph tracker, and readable disassembler.
use crate::deobfuscate::is_textlike;
use crate::*;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;

fn u32at(b: &[u8], o: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(o..o.checked_add(4)?)?.try_into().ok()?) as usize)
}

fn u16at(b: &[u8], o: usize) -> Option<usize> {
    Some(u16::from_le_bytes(b.get(o..o.checked_add(2)?)?.try_into().ok()?) as usize)
}

fn table(b: &[u8], h: usize, w: usize) -> Option<(usize, usize)> {
    let count = u32at(b, h)?;
    let off = u32at(b, h + 4)?;
    if count > 200_000 {
        return None;
    }
    if count == 0 {
        return (off == 0).then_some((0, 0));
    }
    if off < 112 || !off.is_multiple_of(4) || off.checked_add(count.checked_mul(w)?)? > b.len() {
        return None;
    }
    Some((off, count))
}

fn uleb(b: &[u8], p: &mut usize) -> Option<usize> {
    let mut v = 0u32;
    for i in 0..5 {
        let c = *b.get(*p)?;
        *p = (*p).checked_add(1)?;
        if i == 4 && c > 15 {
            return None;
        }
        v |= u32::from(c & 127) << (7 * i);
        if c & 128 == 0 {
            return Some(v as usize);
        }
    }
    None
}

// Signed LEB128 as used by encoded_catch_handler. Reject overflow and truncation.
fn sleb(b: &[u8], p: &mut usize) -> Option<i32> {
    let mut value = 0i64;
    for i in 0..5 {
        let c = *b.get(*p)?;
        *p = (*p).checked_add(1)?;
        let shift = 7 * i;
        value |= i64::from(c & 127) << shift;
        if c & 128 == 0 {
            if c & 64 != 0 {
                value |= !0i64 << (shift + 7);
            }
            return i32::try_from(value).ok();
        }
    }
    None
}

fn string(b: &[u8], t: (usize, usize), i: usize) -> Option<&[u8]> {
    if i >= t.1 {
        return None;
    }
    let mut p = u32at(b, t.0 + i * 4)?;
    let mut end = false;
    for _ in 0..5 {
        let c = *b.get(p)?;
        p = p.checked_add(1)?;
        if c & 128 == 0 {
            end = true;
            break;
        }
    }
    if !end {
        return None;
    }
    let slice = b.get(p..)?;
    let len = slice.iter().take(4097).position(|x| *x == 0)?;
    Some(&slice[..len])
}

#[derive(Clone, Copy)]
struct DexTables {
    strings: (usize, usize),
    types: (usize, usize),
    protos: (usize, usize),
    fields: (usize, usize),
    methods: (usize, usize),
    classes: (usize, usize),
}

impl DexTables {
    fn parse(b: &[u8]) -> Option<Self> {
        if b.len() < 112
            || !matches!(
                b.get(4..8)?,
                b"035\0" | b"037\0" | b"038\0" | b"039\0" | b"040\0"
            )
            || u32at(b, 32)? != b.len()
            || u32at(b, 36)? != 112
            || u32at(b, 40)? != 0x12345678
        {
            return None;
        }
        let strings = table(b, 56, 4)?;
        let types = table(b, 64, 4)?;
        let protos = table(b, 72, 12)?;
        let fields = table(b, 80, 8)?;
        let methods = table(b, 88, 8)?;
        let classes = table(b, 96, 32)?;
        // Validate optional data & map_off when non-zero.
        let data_size = u32at(b, 104)?;
        let data_off = u32at(b, 108)?;
        if data_size > 0 && (data_off < 112 || data_off.checked_add(data_size)? > b.len()) {
            return None;
        }
        let map_off = u32at(b, 52)?;
        if map_off != 0 {
            if map_off < 112 || !map_off.is_multiple_of(4) {
                return None;
            }
            let map_size = u32at(b, map_off)?;
            if map_size > 4096 || map_off + 4 + map_size.checked_mul(12)? > b.len() {
                return None;
            }
        }
        Some(Self {
            strings,
            types,
            protos,
            fields,
            methods,
            classes,
        })
    }

    fn type_name<'a>(&self, b: &'a [u8], type_idx: usize) -> Option<&'a [u8]> {
        if type_idx >= self.types.1 {
            return None;
        }
        let str_idx = u32at(b, self.types.0 + type_idx * 4)?;
        string(b, self.strings, str_idx)
    }

    fn method_ref<'a>(&self, b: &'a [u8], i: usize) -> Option<(&'a [u8], &'a [u8])> {
        if i >= self.methods.1 {
            return None;
        }
        let p = self.methods.0 + i * 8;
        let c = u16at(b, p)?;
        let name = u32at(b, p + 4)?;
        Some((self.type_name(b, c)?, string(b, self.strings, name)?))
    }

    fn field_ref<'a>(&self, b: &'a [u8], i: usize) -> Option<(&'a [u8], &'a [u8], &'a [u8])> {
        if i >= self.fields.1 {
            return None;
        }
        let p = self.fields.0 + i * 8;
        let c = u16at(b, p)?;
        let ty = u16at(b, p + 2)?;
        let name = u32at(b, p + 4)?;
        Some((
            self.type_name(b, c)?,
            string(b, self.strings, name)?,
            self.type_name(b, ty)?,
        ))
    }

    fn proto_sig(&self, b: &[u8], method_idx: usize) -> Option<String> {
        if method_idx >= self.methods.1 {
            return None;
        }
        let proto_idx = u16at(b, self.methods.0 + method_idx * 8 + 2)?;
        if proto_idx >= self.protos.1 {
            return None;
        }
        let p = self.protos.0 + proto_idx * 12;
        let ret = self.type_name(b, u32at(b, p + 4)?)?;
        let params_off = u32at(b, p + 8)?;
        let mut sig = String::from("(");
        if params_off != 0 {
            if params_off < 112 || !params_off.is_multiple_of(4) {
                return None;
            }
            let n = u32at(b, params_off)?;
            if n > 256 || params_off + 4 + n * 2 > b.len() {
                return None;
            }
            for i in 0..n {
                let ty = u16at(b, params_off + 4 + i * 2)?;
                sig.push_str(&String::from_utf8_lossy(self.type_name(b, ty)?));
            }
        }
        sig.push(')');
        sig.push_str(&String::from_utf8_lossy(ret));
        Some(sig)
    }
}

fn inspect(b: &[u8], tables: &DexTables, path: &str, r: &mut Report) -> Option<()> {
    for i in 0..tables.methods.1 {
        let p = tables.methods.0 + i * 8;
        let (c, m) = tables.method_ref(b, i)?;
        let (rule, category, severity) = match (c, m) {
            (b"Ljava/lang/Runtime;", b"exec") | (b"Ljava/lang/ProcessBuilder;", b"start") => {
                ("dex-process-ref", "device", Severity::Danger)
            }
            (b"Ldalvik/system/DexClassLoader;", _)
            | (b"Ldalvik/system/InMemoryDexClassLoader;", _)
            | (b"Ldalvik/system/PathClassLoader;", _)
            | (b"Ldalvik/system/DexFile;", b"loadDex") => {
                ("dex-loader-ref", "code", Severity::Danger)
            }
            (b"Ljava/net/HttpURLConnection;", _)
            | (b"Ljava/net/Socket;", _)
            | (b"Ljava/net/DatagramSocket;", _)
            | (b"Lokhttp3/OkHttpClient;", _)
            | (b"Landroid/webkit/WebView;", b"loadUrl" | b"postUrl") => {
                ("dex-network-ref", "network", Severity::Caution)
            }
            (b"Landroid/content/ClipboardManager;", b"getPrimaryClip" | b"getText") => {
                ("dex-clipboard-ref", "privacy", Severity::Caution)
            }
            (b"Lorg/telegram/messenger/MessagesStorage;", _)
            | (b"Lorg/telegram/messenger/MessagesController;", _)
            | (b"Lorg/telegram/messenger/UserConfig;", _)
            | (b"Lorg/telegram/tgnet/ConnectionsManager;", _) => {
                ("dex-telegram-ref", "account", Severity::Caution)
            }
            (b"Ljava/lang/System;", b"load" | b"loadLibrary") => {
                ("dex-native-ref", "code", Severity::Danger)
            }
            _ => continue,
        };
        if r.findings.len() >= 512 {
            r.limit("finding_limit");
            break;
        }
        r.findings.push(Finding {
            rule: rule.into(),
            severity,
            confidence: Confidence::Heuristic,
            category: category.into(),
            symbol: format!(
                "{}->{}",
                String::from_utf8_lossy(c),
                String::from_utf8_lossy(m)
            ),
            message: "DEX method reference; does not establish that the method is called".into(),
            location: Location {
                line: 0,
                column: 0,
                byte_start: p,
                byte_end: p + 8,
            },
            origins: vec![],
            artifact: path.into(),
        });
    }
    Some(())
}

fn checksum(b: &[u8]) -> u32 {
    let (mut a, mut c) = (1u32, 0u32);
    for chunk in b.chunks(4096) {
        for &x in chunk {
            a += u32::from(x);
            c += a;
        }
        a %= 65521;
        c %= 65521;
    }
    (c << 16) | a
}

fn sha1_digest(data: &[u8]) -> [u8; 20] {
    let mut h = [
        0x67452301u32,
        0xEFCDAB89,
        0x98BADCFE,
        0x10325476,
        0xC3D2E1F0,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, word) in h.into_iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

pub(crate) fn scan(b: &[u8], path: &str, r: &mut Report) {
    if b.len() >= 112 && u32at(b, 8).is_some_and(|v| v != checksum(&b[12..]) as usize) {
        r.limit("dex_checksum_mismatch");
    }
    if b.len() >= 112 {
        let sig = &b[12..32];
        if sig.iter().any(|&x| x != 0) && sig != sha1_digest(&b[32..]) {
            r.limit("dex_signature_mismatch");
        }
    }
    let Some(tables) = DexTables::parse(b) else {
        r.limit("malformed_or_unsupported_dex");
        return;
    };
    if inspect(b, &tables, path, r).is_none() || inspect_code(b, &tables, path, r).is_none() {
        r.limit("malformed_or_unsupported_dex");
    }
}

// Dalvik instruction widths in 16-bit code units. Reserved and optimized-only
// opcodes are rejected rather than guessing boundaries.
fn width(b: &[u8], p: usize, op: usize, word: usize) -> Option<usize> {
    Some(match op {
        0x00 => match word {
            0 => 1,
            0x0100 => 4usize.checked_add(u16at(b, p + 2)?.checked_mul(2)?)?,
            0x0200 => 2usize.checked_add(u16at(b, p + 2)?.checked_mul(4)?)?,
            0x0300 => {
                let size = u16at(b, p + 2)?;
                if !matches!(size, 1 | 2 | 4 | 8) {
                    return None;
                }
                4usize.checked_add(size.checked_mul(u32at(b, p + 4)?)?.checked_add(1)? / 2)?
            }
            _ => return None,
        },
        0x01
        | 0x04
        | 0x07
        | 0x0a..=0x12
        | 0x1d
        | 0x1e
        | 0x21
        | 0x27
        | 0x28
        | 0x7b..=0x8f
        | 0xb0..=0xcf => 1,
        0x02
        | 0x05
        | 0x08
        | 0x13
        | 0x15
        | 0x16
        | 0x19
        | 0x1a
        | 0x1c
        | 0x1f
        | 0x20
        | 0x22
        | 0x23
        | 0x29
        | 0x2d..=0x3d
        | 0x44..=0x6d
        | 0x90..=0xaf
        | 0xd0..=0xe2
        | 0xfe
        | 0xff => 2,
        0x03
        | 0x06
        | 0x09
        | 0x14
        | 0x17
        | 0x1b
        | 0x24..=0x26
        | 0x2a..=0x2c
        | 0x6e..=0x72
        | 0x74..=0x78
        | 0xfc
        | 0xfd => 3,
        0xfa | 0xfb => 4,
        0x18 => 5,
        _ => return None,
    })
}

fn mnemonic(op: usize, word: usize) -> &'static str {
    match op {
        0x00 => match word {
            0x0000 => "nop",
            0x0100 => "packed-switch-payload",
            0x0200 => "sparse-switch-payload",
            0x0300 => "fill-array-data-payload",
            _ => "nop-invalid",
        },
        0x01 => "move",
        0x02 => "move/from16",
        0x03 => "move/16",
        0x04 => "move-wide",
        0x05 => "move-wide/from16",
        0x06 => "move-wide/16",
        0x07 => "move-object",
        0x08 => "move-object/from16",
        0x09 => "move-object/16",
        0x0a => "move-result",
        0x0b => "move-result-wide",
        0x0c => "move-result-object",
        0x0d => "move-exception",
        0x0e => "return-void",
        0x0f => "return",
        0x10 => "return-wide",
        0x11 => "return-object",
        0x12 => "const/4",
        0x13 => "const/16",
        0x14 => "const",
        0x15 => "const/high16",
        0x16 => "const-wide/16",
        0x17 => "const-wide/32",
        0x18 => "const-wide",
        0x19 => "const-wide/high16",
        0x1a => "const-string",
        0x1b => "const-string/jumbo",
        0x1c => "const-class",
        0x1d => "monitor-enter",
        0x1e => "monitor-exit",
        0x1f => "check-cast",
        0x20 => "instance-of",
        0x21 => "array-length",
        0x22 => "new-instance",
        0x23 => "new-array",
        0x24 => "filled-new-array",
        0x25 => "filled-new-array/range",
        0x26 => "fill-array-data",
        0x27 => "throw",
        0x28 => "goto",
        0x29 => "goto/16",
        0x2a => "goto/32",
        0x2b => "packed-switch",
        0x2c => "sparse-switch",
        0x2d..=0x31 => "cmp",
        0x32 => "if-eq",
        0x33 => "if-ne",
        0x34 => "if-lt",
        0x35 => "if-ge",
        0x36 => "if-gt",
        0x37 => "if-le",
        0x38 => "if-eqz",
        0x39 => "if-nez",
        0x3a => "if-ltz",
        0x3b => "if-gez",
        0x3c => "if-gtz",
        0x3d => "if-lez",
        0x44..=0x4a => "aget",
        0x4b..=0x51 => "aput",
        0x52..=0x58 => "iget",
        0x59..=0x5f => "iput",
        0x60..=0x66 => "sget",
        0x67..=0x6d => "sput",
        0x6e => "invoke-virtual",
        0x6f => "invoke-super",
        0x70 => "invoke-direct",
        0x71 => "invoke-static",
        0x72 => "invoke-interface",
        0x74 => "invoke-virtual/range",
        0x75 => "invoke-super/range",
        0x76 => "invoke-direct/range",
        0x77 => "invoke-static/range",
        0x78 => "invoke-interface/range",
        0x7b..=0x8f => "unop",
        0x90..=0xaf => "binop",
        0xb0..=0xcf => "binop/2addr",
        0xd0..=0xe2 => "binop/lit",
        0xfa => "invoke-polymorphic",
        0xfb => "invoke-polymorphic/range",
        0xfc => "invoke-custom",
        0xfd => "invoke-custom/range",
        0xfe => "const-method-handle",
        0xff => "const-method-type",
        _ => "unused",
    }
}

fn can_throw(op: usize) -> bool {
    matches!(
        op,
        0x1a..=0x27 | 0x44..=0x72 | 0x74..=0x78 | 0x95 | 0x96 | 0xb5 | 0xb6 | 0xd5 | 0xd6 | 0xdd | 0xde | 0xfa..=0xff
    )
}

fn call_rule(c: &[u8], m: &[u8]) -> Option<(&'static str, &'static str, Severity)> {
    Some(match (c, m) {
        (b"Ljava/lang/Runtime;", b"exec") | (b"Ljava/lang/ProcessBuilder;", b"start") => {
            ("dex-process-call", "device", Severity::Danger)
        }
        (b"Ldalvik/system/DexClassLoader;", b"<init>")
        | (b"Ldalvik/system/InMemoryDexClassLoader;", b"<init>")
        | (b"Ldalvik/system/PathClassLoader;", b"<init>")
        | (b"Ldalvik/system/DexFile;", b"loadDex") => ("dex-loader-call", "code", Severity::Danger),
        (b"Ljava/lang/System;", b"load" | b"loadLibrary") => {
            ("dex-native-call", "code", Severity::Danger)
        }
        (b"Ljava/net/HttpURLConnection;", _)
        | (b"Ljava/net/Socket;", _)
        | (b"Ljava/net/DatagramSocket;", _)
        | (b"Lokhttp3/OkHttpClient;", _)
        | (b"Lokhttp3/Call;", b"execute" | b"enqueue")
        | (b"Landroid/webkit/WebView;", b"loadUrl" | b"postUrl") => {
            ("dex-network-call", "network", Severity::Caution)
        }
        (
            b"Landroid/content/ClipboardManager;",
            b"getPrimaryClip" | b"getText" | b"setPrimaryClip",
        ) => ("dex-clipboard-call", "privacy", Severity::Caution),
        (b"Lorg/telegram/messenger/MessagesStorage;", _)
        | (b"Lorg/telegram/messenger/MessagesController;", _)
        | (b"Lorg/telegram/messenger/UserConfig;", _)
        | (b"Lorg/telegram/tgnet/ConnectionsManager;", _) => {
            ("dex-telegram-call", "account", Severity::Caution)
        }
        (b"Ljava/lang/reflect/Method;", b"invoke")
        | (
            b"Ljava/lang/Class;",
            b"forName" | b"getDeclaredMethod" | b"getMethod" | b"getDeclaredField" | b"getField",
        )
        | (b"Ljava/lang/reflect/Field;", b"get" | b"set")
        | (b"Ljava/lang/reflect/Constructor;", b"newInstance") => {
            ("dex-reflection-call", "code", Severity::Caution)
        }
        (b"Ljavax/net/ssl/HostnameVerifier;", b"verify")
        | (
            b"Ljavax/net/ssl/HttpsURLConnection;",
            b"setDefaultHostnameVerifier" | b"setSSLSocketFactory",
        ) => ("dex-ssl-tamper-call", "security", Severity::Danger),
        _ => return None,
    })
}

// Validate normal branch targets and switch/fill-array payload references.
fn validate_branches(b: &[u8], start: usize, end: usize, fuel: &mut usize) -> Option<()> {
    let mut boundaries = BTreeMap::new();
    let mut p = start;
    while p < end {
        let word = u16at(b, p)?;
        let op = word & 255;
        let w = width(b, p, op, word)?;
        let next = p.checked_add(w.checked_mul(2)?)?;
        if next > end {
            return None;
        }
        boundaries.insert(p, word);
        p = next;
    }
    let offset = |p: usize, d: i64| -> Option<usize> {
        let t = (p as i64).checked_add(d.checked_mul(2)?)?;
        usize::try_from(t).ok().filter(|x| *x >= start && *x < end)
    };
    let valid_code = |p: usize, d: i64| -> Option<()> {
        let t = offset(p, d)?;
        let w = *boundaries.get(&t)?;
        if w & 255 == 0 && w != 0 {
            return None;
        }
        Some(())
    };
    let signed32 = |at: usize| -> Option<i64> { Some(u32at(b, at)? as u32 as i32 as i64) };
    for (&p, &word) in &boundaries {
        let op = word & 255;
        match op {
            0x28 => valid_code(p, (word >> 8) as u8 as i8 as i64)?,
            0x29 | 0x32..=0x3d => valid_code(p, u16at(b, p + 2)? as u16 as i16 as i64)?,
            0x2a => valid_code(p, signed32(p + 2)?)?,
            0x26 | 0x2b | 0x2c => {
                let t = offset(p, signed32(p + 2)?)?;
                let payload = *boundaries.get(&t)?;
                if !t.is_multiple_of(4)
                    || payload
                        != (match op {
                            0x26 => 0x0300,
                            0x2b => 0x0100,
                            _ => 0x0200,
                        })
                {
                    return None;
                }
                if op != 0x26 {
                    let n = u16at(b, t + 2)?;
                    *fuel = (*fuel).checked_sub(n)?;
                    let base = if op == 0x2b {
                        t.checked_add(8)?
                    } else {
                        t.checked_add(4)?.checked_add(n.checked_mul(4)?)?
                    };
                    for i in 0..n {
                        valid_code(p, signed32(base.checked_add(i.checked_mul(4)?)?)?)?;
                    }
                }
            }
            _ => {}
        }
    }
    Some(())
}

#[derive(Clone, Debug)]
struct TryRange {
    lo: usize,
    hi: usize,
    targets: Vec<usize>,
}

// Validate the try table and encoded handlers against real instruction starts,
// returning structured try ranges with their handler target byte offsets.
fn validate_handlers_structured(
    b: &[u8],
    start: usize,
    end: usize,
    tries: usize,
    type_count: usize,
    fuel: &mut usize,
) -> Option<Vec<TryRange>> {
    if tries == 0 {
        return Some(vec![]);
    }
    let mut boundaries = BTreeSet::new();
    let mut p = start;
    while p < end {
        *fuel = (*fuel).checked_sub(1)?;
        let w = u16at(b, p)?;
        if w & 255 != 0 || w == 0 {
            boundaries.insert(p);
        }
        p = p.checked_add(width(b, p, w & 255, w)?.checked_mul(2)?)?;
        if p > end {
            return None;
        }
    }
    let try_start = if !(end - start).is_multiple_of(4) {
        if u16at(b, end)? != 0 {
            return None;
        }
        end.checked_add(2)?
    } else {
        end
    };
    let list = try_start.checked_add(tries.checked_mul(8)?)?;
    p = list;
    let count = uleb(b, &mut p)?;
    if count == 0 || count > 65535 {
        return None;
    }
    let mut handler_map: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for _ in 0..count {
        *fuel = (*fuel).checked_sub(1)?;
        let rel_off = p.checked_sub(list)?;
        let n = sleb(b, &mut p)?;
        let typed = n.unsigned_abs() as usize;
        *fuel = (*fuel).checked_sub(typed)?;
        let mut seen_types = BTreeSet::new();
        let mut targets = Vec::new();
        for _ in 0..typed {
            let ty = uleb(b, &mut p)?;
            if ty >= type_count || !seen_types.insert(ty) {
                return None;
            }
            let target = start.checked_add(uleb(b, &mut p)?.checked_mul(2)?)?;
            if !boundaries.contains(&target) {
                return None;
            }
            targets.push(target);
        }
        if n <= 0 {
            let target = start.checked_add(uleb(b, &mut p)?.checked_mul(2)?)?;
            if !boundaries.contains(&target) {
                return None;
            }
            targets.push(target);
        }
        targets.sort_unstable();
        targets.dedup();
        handler_map.insert(rel_off, targets);
    }
    let mut previous_end = start;
    let mut ranges = Vec::with_capacity(tries);
    for i in 0..tries {
        *fuel = (*fuel).checked_sub(1)?;
        let off = try_start.checked_add(i.checked_mul(8)?)?;
        let lo = start.checked_add(u32at(b, off)?.checked_mul(2)?)?;
        let size = u16at(b, off + 4)?;
        let hi = lo.checked_add(size.checked_mul(2)?)?;
        let handler_off = u16at(b, off + 6)?;
        let targets = handler_map.get(&handler_off)?;
        if size == 0
            || lo < previous_end
            || !boundaries.contains(&lo)
            || (hi != end && !boundaries.contains(&hi))
            || hi > end
        {
            return None;
        }
        previous_end = hi;
        ranges.push(TryRange {
            lo,
            hi,
            targets: targets.clone(),
        });
    }
    Some(ranges)
}

#[derive(Clone, Default)]
struct MethodDef {
    method_idx: usize,
    start: usize,
    end: usize,
    register_count: usize,
    ins_count: usize,
    tries: usize,
    valid_branches: bool,
    try_ranges: Vec<TryRange>,
}

#[derive(Clone, Default, PartialEq, Eq)]
struct MethodSummary {
    returns_sensitive: Option<usize>,
    returns_remote: Option<usize>,
    returns_text: Option<Vec<u8>>,
    returns_param_idx: Option<usize>,
    param_to_network: Vec<usize>,
    param_to_exec: Vec<usize>,
}

fn is_sensitive_dex_api(c: &[u8], m: &[u8]) -> bool {
    matches!(
        (c, m),
        (
            b"Landroid/content/ClipboardManager;",
            b"getPrimaryClip" | b"getText"
        ) | (
            b"Lorg/telegram/messenger/MessagesStorage;",
            b"getMessages" | b"getMessagesInternal" | b"getDialogs"
        ) | (
            b"Lorg/telegram/messenger/MessagesController;",
            b"getMessages" | b"getDialogs"
        ) | (
            b"Lorg/telegram/messenger/UserConfig;",
            b"getCurrentUser" | b"getClientPhone"
        ) | (b"Lorg/telegram/tgnet/ConnectionsManager;", b"getAuthKey")
    )
}

fn is_network_sink_dex_api(c: &[u8], m: &[u8]) -> bool {
    matches!(
        (c, m),
        (b"Landroid/webkit/WebView;", b"loadUrl" | b"postUrl")
            | (b"Ljava/net/DatagramSocket;", b"send")
            | (b"Ljava/net/Socket;", b"getOutputStream")
            | (b"Ljava/net/HttpURLConnection;", b"getOutputStream")
            | (b"Lokhttp3/Request$Builder;", b"url" | b"post" | b"put")
            | (b"Lokhttp3/OkHttpClient;", b"newCall")
            | (b"Ljava/net/URL;", b"<init>" | b"openConnection")
    )
}

fn is_exec_or_loader_dex_api(c: &[u8], m: &[u8]) -> bool {
    matches!(
        (c, m),
        (b"Ljava/lang/Runtime;", b"exec")
            | (b"Ljava/lang/ProcessBuilder;", b"<init>" | b"start")
            | (b"Ldalvik/system/DexClassLoader;", b"<init>")
            | (b"Ldalvik/system/InMemoryDexClassLoader;", b"<init>")
            | (b"Ldalvik/system/PathClassLoader;", b"<init>")
            | (b"Ljava/lang/System;", b"load" | b"loadLibrary")
    )
}

fn inspect_code(b: &[u8], tables: &DexTables, path: &str, r: &mut Report) -> Option<()> {
    let mut seen = BTreeSet::new();
    let mut entries = 0usize;
    let mut units = 0usize;
    let mut branch_fuel = 1_000_000usize;
    let mut defs: Vec<MethodDef> = Vec::new();
    let mut method_map: BTreeMap<usize, usize> = BTreeMap::new();

    for i in 0..tables.classes.1 {
        let mut p = u32at(b, tables.classes.0 + i * 32 + 24)?;
        if p == 0 {
            continue;
        }
        if p < 112 {
            return None;
        }
        let counts = [
            uleb(b, &mut p)?,
            uleb(b, &mut p)?,
            uleb(b, &mut p)?,
            uleb(b, &mut p)?,
        ];
        for (group, count) in counts.into_iter().enumerate() {
            entries = entries.checked_add(count)?;
            if entries > 200_000 {
                r.limit("dex_class_data_budget");
                return Some(());
            }
            let mut idx = 0usize;
            for j in 0..count {
                let delta = uleb(b, &mut p)?;
                if j > 0 && delta == 0 {
                    return None;
                }
                idx = idx.checked_add(delta)?;
                let flags = uleb(b, &mut p)?;
                if group < 2 {
                    if idx >= tables.fields.1 {
                        return None;
                    }
                    continue;
                }
                if idx >= tables.methods.1 {
                    return None;
                }
                let code = uleb(b, &mut p)?;
                if code == 0 {
                    if flags & 0x500 == 0 {
                        return None;
                    }
                    if flags & 0x100 != 0 {
                        r.limit("dex_native_method");
                    }
                    continue;
                }
                if code < 112 || !code.is_multiple_of(4) || flags & 0x500 != 0 {
                    return None;
                }
                if !seen.insert(code) {
                    return None;
                }
                let n = u32at(b, code + 12)?;
                units = units.checked_add(n)?;
                if units > 1_000_000 {
                    r.limit("dex_instruction_budget");
                    return Some(());
                }
                let start = code.checked_add(16)?;
                let end = start.checked_add(n.checked_mul(2)?)?;
                if end > b.len() {
                    return None;
                }
                let register_count = u16at(b, code)?;
                let ins_count = u16at(b, code + 2)?;
                let tries = u16at(b, code + 6)?;
                let valid_branches = validate_branches(b, start, end, &mut branch_fuel).is_some();
                if !valid_branches {
                    r.limit("dex_invalid_branch_or_payload");
                }
                let try_ranges = if tries != 0 {
                    match validate_handlers_structured(
                        b,
                        start,
                        end,
                        tries,
                        tables.types.1,
                        &mut branch_fuel,
                    ) {
                        Some(ranges) => ranges,
                        None => {
                            r.limit("dex_invalid_exception_handlers");
                            vec![]
                        }
                    }
                } else {
                    vec![]
                };
                if defs.len() < 4096 {
                    let def_idx = defs.len();
                    method_map.insert(idx, def_idx);
                    defs.push(MethodDef {
                        method_idx: idx,
                        start,
                        end,
                        register_count,
                        ins_count,
                        tries,
                        valid_branches,
                        try_ranges,
                    });
                }
                r.coverage.dex_methods_decoded += 1;
            }
        }
    }

    // Pass 1: Bounded interprocedural summary convergence (up to 3 rounds).
    let mut summaries: BTreeMap<usize, MethodSummary> = BTreeMap::new();
    let mut field_taint: BTreeMap<usize, Register> = BTreeMap::new();

    for _round in 0..3 {
        let mut changed = false;
        for def in &defs {
            if !def.valid_branches || (def.tries != 0 && def.try_ranges.is_empty()) {
                continue;
            }
            let mut out_summary = MethodSummary::default();
            if cfg_flow_full(
                b,
                def,
                tables,
                &summaries,
                &mut field_taint,
                &mut out_summary,
                false,
                path,
                r,
                &mut branch_fuel,
            )
            .is_some()
                && summaries.get(&def.method_idx) != Some(&out_summary)
            {
                summaries.insert(def.method_idx, out_summary);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    // Pass 2: Direct instruction inventory + CFG/fallback flow emission using converged summaries.
    for def in &defs {
        if !def.valid_branches {
            r.limit("dex_invalid_branch_or_payload");
            continue;
        }
        let mut pos = def.start;
        while pos < def.end {
            let word = u16at(b, pos)?;
            let op = word & 255;
            let w = width(b, pos, op, word)?;
            let next = pos.checked_add(w.checked_mul(2)?)?;
            if next > def.end {
                return None;
            }
            if matches!(op, 0x6e..=0x72 | 0x74..=0x78 | 0xfa | 0xfb) {
                let (c, m) = tables.method_ref(b, u16at(b, pos + 2)?)?;
                if matches!(op, 0x6e..=0x72 | 0x74..=0x78) {
                    let regs = invoke_regs(b, pos, word, op)?;
                    if regs.iter().any(|x| *x >= def.register_count) {
                        return None;
                    }
                }
                if let Some((rule, category, severity)) = call_rule(c, m) {
                    add_flow(
                        r,
                        Finding {
                            rule: rule.into(),
                            severity,
                            confidence: Confidence::Direct,
                            category: category.into(),
                            symbol: format!(
                                "{}->{}",
                                String::from_utf8_lossy(c),
                                String::from_utf8_lossy(m)
                            ),
                            message: "Invoke instruction in DEX; reachability and argument flow are not established".into(),
                            location: Location {
                                line: 0,
                                column: 0,
                                byte_start: pos,
                                byte_end: next,
                            },
                            origins: vec![],
                            artifact: path.into(),
                        },
                    );
                }
            }
            if matches!(op, 0xfa..=0xfd) {
                r.limit("dex_dynamic_dispatch_not_resolved");
            }
            pos = next;
        }

        if def.tries != 0 && def.try_ranges.is_empty() {
            r.limit("dex_exception_flow_not_modeled");
            continue;
        }

        let mut out_summary = MethodSummary::default();
        if cfg_flow_full(
            b,
            def,
            tables,
            &summaries,
            &mut field_taint,
            &mut out_summary,
            true,
            path,
            r,
            &mut branch_fuel,
        )
        .is_none()
        {
            r.limit("dex_cfg_unsupported_or_budget");
            if def.try_ranges.is_empty() {
                let mut flow = LocalFlow::new(def.register_count, true);
                flow.seed_params(def.ins_count);
                let mut pos = def.start;
                while pos < def.end {
                    let word = u16at(b, pos)?;
                    let op = word & 255;
                    let next = pos.checked_add(width(b, pos, op, word)?.checked_mul(2)?)?;
                    let _ = step_insn(
                        &mut flow,
                        b,
                        pos,
                        next,
                        word,
                        op,
                        tables,
                        &summaries,
                        &mut field_taint,
                        &mut out_summary,
                        path,
                        r,
                        true,
                    );
                    pos = next;
                }
            }
        }
    }
    let _ = method_map;
    Some(())
}

#[derive(Clone, Default, PartialEq, Eq)]
struct Register {
    sensitive: Option<usize>,
    remote: Option<usize>,
    text: Option<Vec<u8>>,
    bytes: Option<Vec<u8>>,
    reflected_class: Option<Vec<u8>>,
    reflected_method: Option<Vec<u8>>,
    param_idx: Option<usize>,
}

#[derive(Clone)]
struct LocalFlow {
    reg: BTreeMap<usize, Register>,
    count: usize,
    result: Register,
    enabled: bool,
}

fn invoke_regs(b: &[u8], p: usize, word: usize, op: usize) -> Option<Vec<usize>> {
    let packed = u16at(b, p + 4)?;
    if matches!(op, 0x74..=0x78 | 0xfb | 0xfd | 0x25) {
        let count = word >> 8;
        let end = packed.checked_add(count)?;
        Some((packed..end).collect())
    } else {
        let count = word >> 12;
        if count > 5 {
            return None;
        }
        let a = [
            packed & 15,
            (packed >> 4) & 15,
            (packed >> 8) & 15,
            (packed >> 12) & 15,
            (word >> 8) & 15,
        ];
        Some(a[..count].to_vec())
    }
}

impl LocalFlow {
    fn new(n: usize, enabled: bool) -> Self {
        Self {
            reg: BTreeMap::new(),
            count: n,
            result: Register::default(),
            enabled: enabled && n <= 4096,
        }
    }

    fn seed_params(&mut self, ins_count: usize) {
        if ins_count == 0 || ins_count > self.count {
            return;
        }
        let base = self.count - ins_count;
        for i in 0..ins_count {
            self.reg.insert(
                base + i,
                Register {
                    param_idx: Some(i),
                    ..Register::default()
                },
            );
        }
    }

    fn reset(&mut self) {
        self.reg.clear();
        self.result = Register::default();
    }

    fn literal(&mut self, d: usize, t: &[u8], _pos: usize) -> Option<()> {
        if !self.enabled {
            return Some(());
        }
        self.result = Register::default();
        if d >= self.count {
            return None;
        }
        self.reg.insert(
            d,
            Register {
                text: (t.len() <= 2048).then(|| t.to_vec()),
                ..Register::default()
            },
        );
        Some(())
    }

    fn step(&mut self, b: &[u8], p: usize, word: usize, op: usize) -> Option<()> {
        if !self.enabled {
            return Some(());
        }
        if matches!(op, 0x27..=0x2c | 0x32..=0x3d | 0x0e..=0x11) {
            self.enabled = false;
            self.reset();
            return Some(());
        }
        if matches!(op, 0x0a..=0x0d) {
            let result = std::mem::take(&mut self.result);
            let d = word >> 8;
            if d >= self.count {
                return None;
            }
            self.reg.insert(d, result);
            return Some(());
        }
        self.result = Register::default();
        if matches!(op, 0x01 | 0x02 | 0x03 | 0x07 | 0x08 | 0x09) {
            let (d, s) = match op {
                0x01 | 0x07 => ((word >> 8) & 15, word >> 12),
                0x02 | 0x08 => (word >> 8, u16at(b, p + 2)?),
                _ => (u16at(b, p + 2)?, u16at(b, p + 4)?),
            };
            if s >= self.count || d >= self.count {
                return None;
            }
            let v = self.reg.get(&s).cloned().unwrap_or_default();
            self.reg.insert(d, v);
        } else if matches!(op, 0x12..=0x19) {
            let d = if op == 0x12 {
                (word >> 8) & 15
            } else {
                word >> 8
            };
            if d >= self.count {
                return None;
            }
            self.reg.remove(&d);
            if matches!(op, 0x16..=0x19) {
                let next = d.checked_add(1)?;
                if next >= self.count {
                    return None;
                }
                self.reg.remove(&next);
            }
        } else if op == 0x1f {
            // check-cast: preserves the value in the same register
            if word >> 8 >= self.count {
                return None;
            }
        } else if matches!(op, 0x20 | 0x21 | 0x23 | 0x2d..=0x31 | 0x7b..=0x8f | 0x90..=0xaf | 0xd0..=0xe2)
        {
            // Destination register is overwritten without clearing unrelated registers
            let d = match op {
                0x2d..=0x31 | 0x90..=0xaf => word >> 8,
                _ => (word >> 8) & 15,
            };
            if d >= self.count {
                return None;
            }
            self.reg.remove(&d);
        } else if matches!(op, 0xb0..=0xcf) {
            let d = (word >> 8) & 15;
            if d >= self.count {
                return None;
            }
            self.reg.remove(&d);
        } else if matches!(op, 0x1c | 0x22 | 0xfe | 0xff) {
            let d = word >> 8;
            if d >= self.count {
                return None;
            }
            self.reg.remove(&d);
        } else if op != 0x00 || word != 0 {
            self.reset();
        }
        Some(())
    }

    #[allow(clippy::too_many_arguments)]
    fn invoke(
        &mut self,
        c: &[u8],
        m: &[u8],
        regs: &[usize],
        pos: usize,
        end: usize,
        callee_summary: Option<&MethodSummary>,
        summary: &mut MethodSummary,
        emit_findings: bool,
        path: &str,
        r: &mut Report,
    ) {
        if !self.enabled {
            return;
        }
        self.result = Register::default();
        let get = |i: usize| regs.get(i).and_then(|n| self.reg.get(n));
        let origin = regs
            .iter()
            .filter_map(|n| self.reg.get(n).and_then(|v| v.sensitive))
            .next();
        let remote_origin = regs
            .iter()
            .filter_map(|n| self.reg.get(n).and_then(|v| v.remote))
            .next();

        let sensitive = is_sensitive_dex_api(c, m)
            || callee_summary.is_some_and(|s| s.returns_sensitive.is_some());
        let sink = is_network_sink_dex_api(c, m);
        let exec_sink = is_exec_or_loader_dex_api(c, m);

        if sink {
            self.result.remote = Some(pos);
            for (arg_i, reg_idx) in regs.iter().enumerate() {
                if let Some(val) = self.reg.get(reg_idx) {
                    if let Some(p) = val.param_idx {
                        if !summary.param_to_network.contains(&p) {
                            summary.param_to_network.push(p);
                        }
                    }
                    let _ = arg_i;
                }
            }
            if emit_findings {
                if let Some(o) = origin {
                    add_flow(
                        r,
                        Finding {
                            rule: "dex-sensitive-to-network".into(),
                            severity: Severity::Danger,
                            confidence: Confidence::LocalFlow,
                            category: "privacy".into(),
                            symbol: format!(
                                "{}->{}",
                                String::from_utf8_lossy(c),
                                String::from_utf8_lossy(m)
                            ),
                            message: "Possible sensitive data in invoke arguments on a modeled DEX path; not proof of runtime reachability or exfiltration".into(),
                            location: Location {
                                line: 0,
                                column: 0,
                                byte_start: pos,
                                byte_end: end,
                            },
                            origins: vec![Location {
                                line: 0,
                                column: 0,
                                byte_start: o,
                                byte_end: o + 2,
                            }],
                            artifact: path.into(),
                        },
                    );
                }
            }
        }

        if exec_sink {
            for reg_idx in regs {
                if let Some(val) = self.reg.get(reg_idx) {
                    if let Some(p) = val.param_idx {
                        if !summary.param_to_exec.contains(&p) {
                            summary.param_to_exec.push(p);
                        }
                    }
                }
            }
            if emit_findings {
                if let Some(o) = remote_origin {
                    add_flow(
                        r,
                        Finding {
                            rule: "dex-remote-code".into(),
                            severity: Severity::Critical,
                            confidence: Confidence::LocalFlow,
                            category: "code".into(),
                            symbol: format!(
                                "{}->{}",
                                String::from_utf8_lossy(c),
                                String::from_utf8_lossy(m)
                            ),
                            message:
                                "Remotely sourced payload passed to DEX execution or class loader"
                                    .into(),
                            location: Location {
                                line: 0,
                                column: 0,
                                byte_start: pos,
                                byte_end: end,
                            },
                            origins: vec![Location {
                                line: 0,
                                column: 0,
                                byte_start: o,
                                byte_end: o + 2,
                            }],
                            artifact: path.into(),
                        },
                    );
                }
            }
        }

        // Interprocedural callee parameter-to-sink checks
        if let Some(cs) = callee_summary {
            for &param_i in &cs.param_to_network {
                if let Some(reg_val) = get(param_i) {
                    if let Some(o) = reg_val.sensitive {
                        if emit_findings {
                            add_flow(
                                r,
                                Finding {
                                    rule: "dex-sensitive-to-network".into(),
                                    severity: Severity::Danger,
                                    confidence: Confidence::LocalFlow,
                                    category: "privacy".into(),
                                    symbol: format!(
                                        "{}->{}",
                                        String::from_utf8_lossy(c),
                                        String::from_utf8_lossy(m)
                                    ),
                                    message:
                                        "Interprocedural sensitive data flow into DEX network sink"
                                            .into(),
                                    location: Location {
                                        line: 0,
                                        column: 0,
                                        byte_start: pos,
                                        byte_end: end,
                                    },
                                    origins: vec![Location {
                                        line: 0,
                                        column: 0,
                                        byte_start: o,
                                        byte_end: o + 2,
                                    }],
                                    artifact: path.into(),
                                },
                            );
                        }
                    }
                    if let Some(p) = reg_val.param_idx {
                        if !summary.param_to_network.contains(&p) {
                            summary.param_to_network.push(p);
                        }
                    }
                }
            }
            for &param_i in &cs.param_to_exec {
                if let Some(reg_val) = get(param_i) {
                    if let Some(o) = reg_val.remote {
                        if emit_findings {
                            add_flow(
                                r,
                                Finding {
                                    rule: "dex-remote-code".into(),
                                    severity: Severity::Critical,
                                    confidence: Confidence::LocalFlow,
                                    category: "code".into(),
                                    symbol: format!(
                                        "{}->{}",
                                        String::from_utf8_lossy(c),
                                        String::from_utf8_lossy(m)
                                    ),
                                    message:
                                        "Interprocedural remote data flow into DEX execution/loader"
                                            .into(),
                                    location: Location {
                                        line: 0,
                                        column: 0,
                                        byte_start: pos,
                                        byte_end: end,
                                    },
                                    origins: vec![Location {
                                        line: 0,
                                        column: 0,
                                        byte_start: o,
                                        byte_end: o + 2,
                                    }],
                                    artifact: path.into(),
                                },
                            );
                        }
                    }
                }
            }
        }

        // StringBuilder / String constant folding
        if c == b"Ljava/lang/StringBuilder;" {
            if m == b"<init>" {
                if let Some(&recv) = regs.first() {
                    let init_text = get(1).and_then(|v| v.text.clone()).unwrap_or_default();
                    self.reg.insert(
                        recv,
                        Register {
                            text: Some(init_text),
                            ..Register::default()
                        },
                    );
                }
                return;
            } else if m == b"append" {
                if let (Some(&recv), Some(arg)) = (regs.first(), get(1)) {
                    let mut existing = self.reg.get(&recv).cloned().unwrap_or_default();
                    if let (Some(a), Some(b_txt)) = (&existing.text, &arg.text) {
                        if a.len() + b_txt.len() <= 4096 {
                            let mut next_txt = a.clone();
                            next_txt.extend_from_slice(b_txt);
                            existing.text = Some(next_txt);
                        } else {
                            existing.text = None;
                        }
                    } else {
                        existing.text = None;
                    }
                    if let Some(o) = arg.sensitive {
                        existing.sensitive = existing.sensitive.or(Some(o));
                    }
                    if let Some(o) = arg.remote {
                        existing.remote = existing.remote.or(Some(o));
                    }
                    self.reg.insert(recv, existing.clone());
                    self.result = existing;
                }
                return;
            } else if m == b"toString" {
                if let Some(recv) = get(0) {
                    self.result = recv.clone();
                }
                return;
            }
        }

        // Base64 static decode in DEX
        if (c == b"Landroid/util/Base64;" || c == b"Ljava/util/Base64$Decoder;") && m == b"decode" {
            let input_bytes = get(0)
                .and_then(|v| v.text.as_deref().or(v.bytes.as_deref()))
                .or_else(|| get(1).and_then(|v| v.text.as_deref().or(v.bytes.as_deref())));
            if let Some(raw) = input_bytes {
                if let Some(decoded) = crate::deobfuscate::decode_base64(raw) {
                    self.result = Register {
                        sensitive: origin,
                        remote: remote_origin,
                        text: is_textlike(&decoded).then(|| decoded.clone()),
                        bytes: Some(decoded),
                        ..Register::default()
                    };
                    return;
                }
            }
        }

        // URL / OkHttp / WebView host extraction in DEX (redacting path/query)
        if matches!(
            (c, m),
            (b"Ljava/net/URL;", b"<init>")
                | (b"Lokhttp3/Request$Builder;", b"url")
                | (b"Landroid/webkit/WebView;", b"loadUrl" | b"postUrl")
        ) && emit_findings
        {
            if let Some(url_bytes) = get(1)
                .and_then(|v| v.text.as_deref())
                .or_else(|| get(0).and_then(|v| v.text.as_deref()))
            {
                if let Ok(url_str) = std::str::from_utf8(url_bytes) {
                    if let Some(host) = crate::grants::host(url_str) {
                        add_flow(
                            r,
                            Finding {
                                rule: "dex-network-host".into(),
                                severity: Severity::Info,
                                confidence: Confidence::LocalFlow,
                                category: "network".into(),
                                symbol: host.clone(),
                                message: "Recovered constant HTTP host on modeled DEX path".into(),
                                location: Location {
                                    line: 0,
                                    column: 0,
                                    byte_start: pos,
                                    byte_end: end,
                                },
                                origins: vec![],
                                artifact: path.into(),
                            },
                        );
                        if host.parse::<std::net::Ipv4Addr>().is_ok() {
                            add_flow(
                                r,
                                Finding {
                                    rule: "dex-network-raw-ip".into(),
                                    severity: Severity::Caution,
                                    confidence: Confidence::LocalFlow,
                                    category: "network".into(),
                                    symbol: host,
                                    message: "DEX network URL uses a raw IPv4 address".into(),
                                    location: Location {
                                        line: 0,
                                        column: 0,
                                        byte_start: pos,
                                        byte_end: end,
                                    },
                                    origins: vec![],
                                    artifact: path.into(),
                                },
                            );
                        }
                    }
                }
            }
        }

        let joined = if c == b"Ljava/lang/String;" && m == b"concat" {
            get(0)
                .and_then(|v| v.text.as_ref())
                .zip(get(1).and_then(|v| v.text.as_ref()))
                .filter(|(a, b)| a.len() + b.len() <= 2048)
                .map(|(a, b)| [a.as_slice(), b.as_slice()].concat())
        } else if c == b"Ljava/lang/String;" && m == b"<init>" {
            get(1).and_then(|v| v.bytes.clone().or_else(|| v.text.clone()))
        } else {
            None
        };

        let transforms = matches!(
            (c, m),
            (
                b"Ljava/lang/String;",
                b"concat" | b"getBytes" | b"toString" | b"valueOf"
            ) | (b"Landroid/content/ClipData;", b"getItemAt")
                | (
                    b"Landroid/content/ClipData$Item;",
                    b"getText" | b"coerceToText"
                )
                | (
                    b"Landroid/util/Base64;",
                    b"encode" | b"encodeToString" | b"decode"
                )
                | (b"Ljava/io/InputStream;", b"read")
                | (b"Ljava/io/BufferedReader;", b"readLine")
        );

        if c == b"Ljava/lang/Class;" && m == b"forName" {
            if let Some(t) = get(0).and_then(|v| v.text.as_ref()) {
                if matches!(
                    t.as_slice(),
                    b"java.lang.Runtime"
                        | b"dalvik.system.DexClassLoader"
                        | b"dalvik.system.InMemoryDexClassLoader"
                        | b"dalvik.system.PathClassLoader"
                        | b"android.content.ClipboardManager"
                        | b"org.telegram.messenger.MessagesStorage"
                        | b"org.telegram.tgnet.ConnectionsManager"
                        | b"org.telegram.messenger.UserConfig"
                ) && emit_findings
                {
                    add_flow(
                        r,
                        Finding {
                            rule: "dex-sensitive-reflection-target".into(),
                            severity: Severity::Danger,
                            confidence: Confidence::LocalFlow,
                            category: "code".into(),
                            symbol: String::from_utf8_lossy(t).into_owned(),
                            message: "Recovered constant reflection target on a modeled DEX path"
                                .into(),
                            location: Location {
                                line: 0,
                                column: 0,
                                byte_start: pos,
                                byte_end: end,
                            },
                            origins: vec![],
                            artifact: path.into(),
                        },
                    );
                }
                self.result.text = Some(t.clone());
                self.result.reflected_class = Some(t.clone());
                return;
            }
        }
        if c == b"Ljava/lang/Class;" && matches!(m, b"getDeclaredMethod" | b"getMethod") {
            if let (Some(cls), Some(mname)) = (
                get(0).and_then(|v| v.reflected_class.clone()),
                get(1).and_then(|v| v.text.clone()),
            ) {
                self.result.reflected_class = Some(cls);
                self.result.reflected_method = Some(mname);
                return;
            }
        }
        if c == b"Ljava/lang/reflect/Method;" && m == b"invoke" {
            if let Some(m_reg) = get(0) {
                if let (Some(rc), Some(rm)) = (&m_reg.reflected_class, &m_reg.reflected_method) {
                    let sym = format!(
                        "{}->{}",
                        String::from_utf8_lossy(rc),
                        String::from_utf8_lossy(rm)
                    );
                    let is_sens = matches!(
                        (rc.as_slice(), rm.as_slice()),
                        (
                            b"android.content.ClipboardManager",
                            b"getPrimaryClip" | b"getText"
                        ) | (
                            b"org.telegram.messenger.MessagesStorage",
                            b"getMessages" | b"getMessagesInternal"
                        ) | (b"org.telegram.tgnet.ConnectionsManager", b"getAuthKey")
                    );
                    let is_exec = matches!(
                        (rc.as_slice(), rm.as_slice()),
                        (b"java.lang.Runtime", b"exec")
                            | (b"java.lang.System", b"load" | b"loadLibrary")
                    );
                    if (is_sens || is_exec) && emit_findings {
                        add_flow(
                            r,
                            Finding {
                                rule: "dex-sensitive-reflection-invoke".into(),
                                severity: Severity::Danger,
                                confidence: Confidence::LocalFlow,
                                category: if is_exec { "code" } else { "privacy" }.into(),
                                symbol: sym,
                                message:
                                    "Resolved reflective Method.invoke target on modeled DEX path"
                                        .into(),
                                location: Location {
                                    line: 0,
                                    column: 0,
                                    byte_start: pos,
                                    byte_end: end,
                                },
                                origins: vec![],
                                artifact: path.into(),
                            },
                        );
                    }
                    if is_sens {
                        self.result.sensitive = Some(pos);
                        return;
                    }
                }
            }
        }

        if sensitive {
            self.result.sensitive = Some(pos);
        } else if let Some(cs) = callee_summary {
            if let Some(o) = cs.returns_sensitive {
                self.result.sensitive = Some(o);
            }
            if let Some(o) = cs.returns_remote {
                self.result.remote = Some(o);
            }
            if let Some(txt) = &cs.returns_text {
                self.result.text = Some(txt.clone());
            }
            if let Some(pi) = cs.returns_param_idx {
                if let Some(arg_val) = get(pi) {
                    self.result = arg_val.clone();
                }
            }
        } else if transforms {
            self.result = Register {
                sensitive: origin,
                remote: remote_origin,
                text: joined.clone(),
                bytes: joined,
                param_idx: get(0).and_then(|v| v.param_idx),
                ..Register::default()
            };
        }

        // Handle String.<init>(byte[]) writing into receiver register
        if c == b"Ljava/lang/String;" && m == b"<init>" {
            if let (Some(&recv), Some(txt)) = (regs.first(), &self.result.text) {
                self.reg.insert(
                    recv,
                    Register {
                        text: Some(txt.clone()),
                        sensitive: origin,
                        remote: remote_origin,
                        bytes: Some(txt.clone()),
                        ..Register::default()
                    },
                );
            }
        }

        // Note: do NOT wipe unrelated registers on ordinary benign calls like Log.d;
        // only receiver of unmodeled mutators loses its stale constant text.
        if !transforms && !sensitive && callee_summary.is_none() {
            if let Some(&recv) = regs.first() {
                if op_is_instance(m) {
                    if let Some(entry) = self.reg.get_mut(&recv) {
                        entry.text = None;
                    }
                }
            }
        }
    }
}

fn op_is_instance(m: &[u8]) -> bool {
    m != b"<init>"
}

#[allow(clippy::too_many_arguments)]
fn step_insn(
    flow: &mut LocalFlow,
    b: &[u8],
    pos: usize,
    next: usize,
    word: usize,
    op: usize,
    tables: &DexTables,
    summaries: &BTreeMap<usize, MethodSummary>,
    field_taint: &mut BTreeMap<usize, Register>,
    out_summary: &mut MethodSummary,
    path: &str,
    r: &mut Report,
    emit_findings: bool,
) -> Option<()> {
    if matches!(op, 0x6e..=0x72 | 0x74..=0x78) {
        let method_idx = u16at(b, pos + 2)?;
        let (c, m) = tables.method_ref(b, method_idx)?;
        let regs = invoke_regs(b, pos, word, op)?;
        if regs.iter().any(|x| *x >= flow.count) {
            return None;
        }
        let callee_sum = summaries.get(&method_idx);
        flow.invoke(
            c,
            m,
            &regs,
            pos,
            next,
            callee_sum,
            out_summary,
            emit_findings,
            path,
            r,
        );
    } else if matches!(op, 0x1a | 0x1b) {
        let idx = if op == 0x1a {
            u16at(b, pos + 2)?
        } else {
            u32at(b, pos + 2)?
        };
        flow.literal(word >> 8, string(b, tables.strings, idx)?, pos)?;
    } else if op == 0x26 {
        // fill-array-data vAA, +BBBBBBBB
        let reg = word >> 8;
        if reg >= flow.count {
            return None;
        }
        let rel = u32at(b, pos + 2)? as u32 as i32 as i64;
        let payload_off = usize::try_from((pos as i64).checked_add(rel.checked_mul(2)?)?).ok()?;
        if let Some(arr) = extract_fill_array_bytes(b, payload_off) {
            flow.reg.insert(
                reg,
                Register {
                    bytes: Some(arr),
                    ..Register::default()
                },
            );
        }
    } else if matches!(op, 0x52..=0x6d) {
        // iget/iput/sget/sput field tracking
        let field_idx = u16at(b, pos + 2)?;
        if field_idx >= tables.fields.1 {
            return None;
        }
        match op {
            0x52..=0x58 => {
                // iget vA, vB, field@CCCC
                let dst = (word >> 8) & 15;
                let obj = word >> 12;
                if dst >= flow.count || obj >= flow.count {
                    return None;
                }
                let val = field_taint
                    .get(&field_idx)
                    .cloned()
                    .or_else(|| flow.reg.get(&obj).cloned())
                    .unwrap_or_default();
                flow.reg.insert(dst, val);
            }
            0x59..=0x5f => {
                // iput vA, vB, field@CCCC
                let src = (word >> 8) & 15;
                let obj = word >> 12;
                if src >= flow.count || obj >= flow.count {
                    return None;
                }
                if let Some(v) = flow.reg.get(&src).cloned() {
                    if (v.sensitive.is_some() || v.remote.is_some() || v.text.is_some())
                        && field_taint.len() < 1024
                    {
                        field_taint.insert(field_idx, v);
                    }
                }
            }
            0x60..=0x66 => {
                // sget vAA, field@BBBB
                let dst = word >> 8;
                if dst >= flow.count {
                    return None;
                }
                let val = field_taint.get(&field_idx).cloned().unwrap_or_default();
                flow.reg.insert(dst, val);
            }
            0x67..=0x6d => {
                // sput vAA, field@BBBB
                let src = word >> 8;
                if src >= flow.count {
                    return None;
                }
                if let Some(v) = flow.reg.get(&src).cloned() {
                    if (v.sensitive.is_some() || v.remote.is_some() || v.text.is_some())
                        && field_taint.len() < 1024
                    {
                        field_taint.insert(field_idx, v);
                    }
                }
            }
            _ => {}
        }
    } else if matches!(op, 0x44..=0x51) {
        // aget / aput array propagation
        let v_a = word >> 8;
        let arr_word = u16at(b, pos + 2)?;
        let v_b = arr_word & 255;
        let v_c = arr_word >> 8;
        if v_a >= flow.count || v_b >= flow.count || v_c >= flow.count {
            return None;
        }
        if matches!(op, 0x44..=0x4a) {
            let v = flow.reg.get(&v_b).cloned().unwrap_or_default();
            flow.reg.insert(v_a, v);
        } else if let Some(val) = flow.reg.get(&v_a).cloned() {
            if let Some(arr) = flow.reg.get_mut(&v_b) {
                arr.sensitive = arr.sensitive.or(val.sensitive);
                arr.remote = arr.remote.or(val.remote);
            } else if val.sensitive.is_some() || val.remote.is_some() {
                flow.reg.insert(v_b, val);
            }
        }
    } else if matches!(op, 0x0f..=0x11) {
        let reg = word >> 8;
        if reg >= flow.count {
            return None;
        }
        if let Some(v) = flow.reg.get(&reg) {
            if let Some(s) = v.sensitive {
                out_summary.returns_sensitive =
                    Some(out_summary.returns_sensitive.map_or(s, |x| x.min(s)));
            }
            if let Some(rm) = v.remote {
                out_summary.returns_remote =
                    Some(out_summary.returns_remote.map_or(rm, |x| x.min(rm)));
            }
            if out_summary.returns_text.is_none() {
                out_summary.returns_text = v.text.clone();
            }
            if out_summary.returns_param_idx.is_none() {
                out_summary.returns_param_idx = v.param_idx;
            }
        }
    } else {
        flow.step(b, pos, word, op)?;
    }
    Some(())
}

fn extract_fill_array_bytes(b: &[u8], payload_off: usize) -> Option<Vec<u8>> {
    if u16at(b, payload_off)? != 0x0300 {
        return None;
    }
    let elem_width = u16at(b, payload_off + 2)?;
    let size = u32at(b, payload_off + 4)?;
    let byte_len = elem_width.checked_mul(size)?;
    if byte_len == 0 || byte_len > 65536 {
        return None;
    }
    b.get(payload_off + 8..payload_off + 8 + byte_len)
        .map(|s| s.to_vec())
}

fn add_flow(r: &mut Report, f: Finding) {
    if !r.findings.iter().any(|x| {
        x.rule == f.rule
            && x.artifact == f.artifact
            && x.location.byte_start == f.location.byte_start
            && x.symbol == f.symbol
    }) {
        r.add(f);
    }
}

// Bounded CFG with normal, switch, and exception edges.
fn merge_register(a: &Register, b: &Register) -> Register {
    Register {
        sensitive: match (a.sensitive, b.sensitive) {
            (Some(x), Some(y)) => Some(x.min(y)),
            (a, b) => a.or(b),
        },
        remote: match (a.remote, b.remote) {
            (Some(x), Some(y)) => Some(x.min(y)),
            (a, b) => a.or(b),
        },
        text: if a.text == b.text {
            a.text.clone()
        } else {
            None
        },
        bytes: if a.bytes == b.bytes {
            a.bytes.clone()
        } else {
            None
        },
        reflected_class: if a.reflected_class == b.reflected_class {
            a.reflected_class.clone()
        } else {
            None
        },
        reflected_method: if a.reflected_method == b.reflected_method {
            a.reflected_method.clone()
        } else {
            None
        },
        param_idx: if a.param_idx == b.param_idx {
            a.param_idx
        } else {
            None
        },
    }
}

fn merge_state(a: &mut LocalFlow, b: &LocalFlow) -> bool {
    let before = a.reg.clone();
    let prev = a.result.clone();
    let keys: BTreeSet<_> = a.reg.keys().chain(b.reg.keys()).copied().collect();
    for k in keys {
        let v = merge_register(
            &a.reg.get(&k).cloned().unwrap_or_default(),
            &b.reg.get(&k).cloned().unwrap_or_default(),
        );
        if v == Register::default() {
            a.reg.remove(&k);
        } else {
            a.reg.insert(k, v);
        }
    }
    a.result = merge_register(&a.result, &b.result);
    a.reg != before || a.result != prev
}

#[allow(clippy::too_many_arguments)]
fn cfg_flow_full(
    b: &[u8],
    def: &MethodDef,
    tables: &DexTables,
    summaries: &BTreeMap<usize, MethodSummary>,
    field_taint: &mut BTreeMap<usize, Register>,
    out_summary: &mut MethodSummary,
    emit_findings: bool,
    path: &str,
    r: &mut Report,
    fuel: &mut usize,
) -> Option<()> {
    let start = def.start;
    let end = def.end;
    let count = def.register_count;
    if count > 256 || end.checked_sub(start)? > 16384 {
        return None;
    }
    if start == end {
        return Some(());
    }
    let mut code = BTreeMap::new();
    let mut leaders = BTreeSet::from([start]);
    for tr in &def.try_ranges {
        leaders.extend(tr.targets.iter().copied());
    }
    let mut pos = start;
    let relative = |p: usize, d: i64| -> Option<usize> {
        usize::try_from((p as i64).checked_add(d.checked_mul(2)?)?)
            .ok()
            .filter(|x| *x >= start && *x < end)
    };
    let signed32 = |p: usize| -> Option<i64> { Some(u32at(b, p)? as u32 as i32 as i64) };
    let mut edges: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    while pos < end {
        *fuel = (*fuel).checked_sub(1)?;
        let word = u16at(b, pos)?;
        let op = word & 255;
        let next = pos.checked_add(width(b, pos, op, word)?.checked_mul(2)?)?;
        if next > end {
            return None;
        }
        code.insert(pos, (word, next));
        let mut successors = Vec::new();
        let mut terminal = true;
        match op {
            0x28 => successors.push(relative(pos, (word >> 8) as u8 as i8 as i64)?),
            0x29 => successors.push(relative(pos, u16at(b, pos + 2)? as u16 as i16 as i64)?),
            0x2a => successors.push(relative(pos, signed32(pos + 2)?)?),
            0x32..=0x3d => {
                successors.push(relative(pos, u16at(b, pos + 2)? as u16 as i16 as i64)?);
                if next < end {
                    successors.push(next);
                } else {
                    return None;
                }
            }
            0x2b | 0x2c => {
                let t = relative(pos, signed32(pos + 2)?)?;
                let n = u16at(b, t + 2)?;
                if n > 256 {
                    return None;
                }
                let base = if op == 0x2b {
                    t.checked_add(8)?
                } else {
                    t.checked_add(4)?.checked_add(n.checked_mul(4)?)?
                };
                for i in 0..n {
                    successors.push(relative(
                        pos,
                        signed32(base.checked_add(i.checked_mul(4)?)?)?,
                    )?);
                }
                if next < end {
                    successors.push(next);
                } else {
                    return None;
                }
            }
            0x0e..=0x11 | 0x27 => {}
            0x00 if word != 0 => {}
            _ => terminal = false,
        }
        // Attach exception edges for throwing instructions inside try ranges
        let mut exc_targets = Vec::new();
        if can_throw(op) {
            for tr in &def.try_ranges {
                if pos >= tr.lo && pos < tr.hi {
                    exc_targets.extend(tr.targets.iter().copied());
                }
            }
        }
        if terminal || !exc_targets.is_empty() {
            if !terminal && next < end {
                successors.push(next);
            }
            successors.extend(exc_targets);
            successors.sort_unstable();
            successors.dedup();
            leaders.extend(successors.iter().copied());
            if next < end {
                leaders.insert(next);
            }
            edges.insert(pos, successors);
        }
        pos = next;
    }
    if leaders.len() > 512 {
        return None;
    }
    let mut initial = LocalFlow::new(count, true);
    initial.seed_params(def.ins_count);
    let mut states = BTreeMap::from([(start, initial)]);
    let mut pending = VecDeque::from([start]);
    let mut queued = BTreeSet::from([start]);
    let mut iterations = 0usize;
    while let Some(block) = pending.pop_front() {
        queued.remove(&block);
        iterations += 1;
        if iterations > 2048 {
            return None;
        }
        let mut flow = states.get(&block)?.clone();
        let mut p = block;
        let successors = loop {
            *fuel = (*fuel).checked_sub(1)?;
            let &(word, next) = code.get(&p)?;
            let op = word & 255;
            if op == 0 && word != 0 {
                return None;
            }
            step_insn(
                &mut flow,
                b,
                p,
                next,
                word,
                op,
                tables,
                summaries,
                field_taint,
                out_summary,
                path,
                r,
                emit_findings,
            )?;
            if let Some(e) = edges.get(&p) {
                break e.clone();
            }
            if next == end {
                break vec![];
            }
            if leaders.contains(&next) {
                break vec![next];
            }
            p = next;
        };
        for t in successors {
            let changed = if let Some(old) = states.get_mut(&t) {
                merge_state(old, &flow)
            } else {
                states.insert(t, flow.clone());
                true
            };
            if changed && queued.insert(t) {
                pending.push_back(t);
            }
        }
    }
    Some(())
}

/// Look for recognizable embedded executable/container bytes in constant DEX strings
/// and `fill-array-data` payloads.
pub(crate) fn payloads(b: &[u8], r: &mut Report) -> Vec<(usize, Vec<u8>)> {
    let Some((off, count)) = table(b, 56, 4) else {
        return vec![];
    };
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let mut remaining = 2 * 1024 * 1024usize;
    for i in 0..count {
        let Some(mut p) = u32at(b, off + i * 4) else {
            r.limit("dex_string_table_invalid");
            break;
        };
        if !seen.insert(p) {
            continue;
        }
        let Some(n) = uleb(b, &mut p) else {
            r.limit("dex_string_length_invalid");
            continue;
        };
        if n < 64 {
            continue;
        }
        if n > 256 * 1024 || n > remaining {
            r.limit("dex_encoded_string_budget");
            continue;
        }
        let Some(data) = b.get(p..p.saturating_add(n)) else {
            r.limit("dex_string_truncated");
            continue;
        };
        remaining -= n;
        if b.get(p + n) != Some(&0) || !data.iter().all(|c| c.is_ascii_graphic()) {
            continue;
        }
        if let Some(decoded) = crate::artifacts::decode_known(data) {
            if out.len() >= 16 {
                r.limit("dex_encoded_payload_count");
                break;
            }
            out.push((p, decoded));
        }
    }
    // Also inspect fill-array-data payloads in code items for embedded executables/containers
    if let Some(tables) = DexTables::parse(b) {
        let mut seen_code = BTreeSet::new();
        for i in 0..tables.classes.1 {
            let Some(mut p) = u32at(b, tables.classes.0 + i * 32 + 24) else {
                break;
            };
            if p < 112 {
                continue;
            }
            let Some(sf) = uleb(b, &mut p) else { break };
            let Some(inf) = uleb(b, &mut p) else { break };
            let Some(dm) = uleb(b, &mut p) else { break };
            let Some(vm) = uleb(b, &mut p) else { break };
            for (group, cnt) in [sf, inf, dm, vm].into_iter().enumerate() {
                for _ in 0..cnt {
                    if uleb(b, &mut p).is_none() || uleb(b, &mut p).is_none() {
                        break;
                    }
                    if group >= 2 {
                        let Some(code_off) = uleb(b, &mut p) else {
                            break;
                        };
                        if code_off >= 112 && seen_code.insert(code_off) {
                            if let Some(n) = u32at(b, code_off + 12) {
                                let start = code_off + 16;
                                let Some(end) = start.checked_add(n.saturating_mul(2)) else {
                                    continue;
                                };
                                if end <= b.len() {
                                    let mut cp = start;
                                    while cp < end {
                                        let Some(w) = u16at(b, cp) else { break };
                                        let op = w & 255;
                                        let Some(wu) = width(b, cp, op, w) else { break };
                                        if w == 0x0300 {
                                            if let Some(arr) = extract_fill_array_bytes(b, cp) {
                                                if crate::artifacts::known(&arr) && out.len() < 16 {
                                                    out.push((cp, arr));
                                                }
                                            }
                                        }
                                        cp += wu * 2;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

/// Produce a readable static Dalvik disassembly and structured pseudo-code overview.
pub(crate) fn disassemble(b: &[u8]) -> Result<String, String> {
    let tables = DexTables::parse(b).ok_or_else(|| "invalid or unsupported DEX".to_string())?;
    let mut out = String::new();
    let ver = std::str::from_utf8(&b[4..7]).unwrap_or("?");
    let _ = writeln!(
        out,
        "; DEX version {} | size={} bytes | adler32=0x{:08x}",
        ver,
        b.len(),
        u32at(b, 8).unwrap_or(0)
    );
    let _ = writeln!(
        out,
        "; strings={} types={} protos={} fields={} methods={} classes={}\n",
        tables.strings.1,
        tables.types.1,
        tables.protos.1,
        tables.fields.1,
        tables.methods.1,
        tables.classes.1
    );
    let mut seen_code = BTreeSet::new();
    for i in 0..tables.classes.1 {
        if out.len() > 512 * 1024 {
            out.push_str("\n; [output truncated at 512 KiB budget]\n");
            break;
        }
        let c_base = tables.classes.0 + i * 32;
        let class_idx = u32at(b, c_base).unwrap_or(0);
        let class_name = tables
            .type_name(b, class_idx)
            .map(|s| String::from_utf8_lossy(s).into_owned())
            .unwrap_or_else(|| format!("type#{class_idx}"));
        let _ = writeln!(out, ".class {class_name}");
        let mut p = u32at(b, c_base + 24).unwrap_or(0);
        if p < 112 {
            continue;
        }
        let (Some(sf), Some(inf), Some(dm), Some(vm)) = (
            uleb(b, &mut p),
            uleb(b, &mut p),
            uleb(b, &mut p),
            uleb(b, &mut p),
        ) else {
            break;
        };
        for (group, cnt) in [sf, inf, dm, vm].into_iter().enumerate() {
            let mut idx = 0usize;
            for _ in 0..cnt {
                let Some(delta) = uleb(b, &mut p) else { break };
                let Some(flags) = uleb(b, &mut p) else { break };
                idx = idx.saturating_add(delta);
                if group < 2 {
                    if let Some((_, fnm, fty)) = tables.field_ref(b, idx) {
                        let _ = writeln!(
                            out,
                            "  .field [0x{flags:x}] {}: {}",
                            String::from_utf8_lossy(fnm),
                            String::from_utf8_lossy(fty)
                        );
                    }
                    continue;
                }
                let Some(code_off) = uleb(b, &mut p) else {
                    break;
                };
                let (m_cls, m_name) = tables
                    .method_ref(b, idx)
                    .map(|(c, m)| {
                        (
                            String::from_utf8_lossy(c).into_owned(),
                            String::from_utf8_lossy(m).into_owned(),
                        )
                    })
                    .unwrap_or_else(|| (class_name.clone(), format!("method#{idx}")));
                let sig = tables.proto_sig(b, idx).unwrap_or_else(|| "()?".into());
                let _ = writeln!(out, "  .method [0x{flags:x}] {m_cls}->{m_name}{sig}");
                if code_off < 112 || !seen_code.insert(code_off) {
                    let _ = writeln!(out, "    ; external/abstract/native (no code_item)");
                    continue;
                }
                let Some(regs) = u16at(b, code_off) else {
                    continue;
                };
                let Some(ins_cnt) = u16at(b, code_off + 2) else {
                    continue;
                };
                let Some(tries) = u16at(b, code_off + 6) else {
                    continue;
                };
                let Some(units) = u32at(b, code_off + 12) else {
                    continue;
                };
                let _ = writeln!(out, "    .registers {regs} .ins {ins_cnt} .tries {tries}");
                let start = code_off + 16;
                let end = start.saturating_add(units.saturating_mul(2)).min(b.len());
                let mut pos = start;
                let mut pseudo: Vec<String> = Vec::new();
                while pos < end {
                    let Some(word) = u16at(b, pos) else { break };
                    let op = word & 255;
                    let Some(wu) = width(b, pos, op, word) else {
                        let _ =
                            writeln!(out, "    {:04x}: <invalid opcode 0x{op:02x}>", pos - start);
                        break;
                    };
                    let mnem = mnemonic(op, word);
                    let detail = match op {
                        0x1a | 0x1b => {
                            let sidx = if op == 0x1a {
                                u16at(b, pos + 2).unwrap_or(0)
                            } else {
                                u32at(b, pos + 2).unwrap_or(0)
                            };
                            let val = string(b, tables.strings, sidx)
                                .map(|s| String::from_utf8_lossy(s).into_owned())
                                .unwrap_or_else(|| format!("str#{sidx}"));
                            pseudo.push(format!("v{} = {:?}", word >> 8, val));
                            format!("v{}, {:?}", word >> 8, val)
                        }
                        0x6e..=0x72 | 0x74..=0x78 => {
                            let midx = u16at(b, pos + 2).unwrap_or(0);
                            let rlist = invoke_regs(b, pos, word, op).unwrap_or_default();
                            let rstr = rlist
                                .iter()
                                .map(|r| format!("v{r}"))
                                .collect::<Vec<_>>()
                                .join(", ");
                            let target = tables
                                .method_ref(b, midx)
                                .map(|(c, m)| {
                                    format!(
                                        "{}->{}",
                                        String::from_utf8_lossy(c),
                                        String::from_utf8_lossy(m)
                                    )
                                })
                                .unwrap_or_else(|| format!("method#{midx}"));
                            pseudo.push(format!("{target}({rstr})"));
                            format!("{{{rstr}}}, {target}")
                        }
                        0x32..=0x3d => {
                            let off = u16at(b, pos + 2).unwrap_or(0) as u16 as i16;
                            let tgt = ((pos - start) as isize + (off as isize) * 2).max(0);
                            pseudo.push(format!("if (...) goto 0x{tgt:04x}"));
                            format!("-> 0x{tgt:04x}")
                        }
                        0x28..=0x2a => "branch".to_string(),
                        _ => format!("word=0x{word:04x}"),
                    };
                    let _ = writeln!(out, "    {:04x}: {mnem} {detail}", pos - start);
                    pos += wu * 2;
                }
                if !pseudo.is_empty() {
                    let _ = writeln!(out, "    /* Pseudo-code:");
                    for line in pseudo.iter().take(64) {
                        let _ = writeln!(out, "       {line};");
                    }
                    let _ = writeln!(out, "    */");
                }
            }
        }
    }
    Ok(out)
}
