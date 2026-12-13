//! CPython bytecode (3.10–3.13, primary 3.11) marshal reader, CFG + exception-table
//! abstract stack analyzer, interprocedural call-graph tracker, and disassembler.
//! Never executes input bytecode or invokes CPython's marshal.loads.
use crate::*;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;

const MAX_ITEMS: usize = 65_536;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PyVersion {
    Py310,
    Py311,
    Py312,
    Py313,
}

impl PyVersion {
    fn from_magic(b: &[u8]) -> Option<Self> {
        let prefix = b.get(0..4)?;
        match prefix {
            b"\x6f\x0d\x0d\x0a" => Some(Self::Py310),
            b"\xa7\x0d\x0d\x0a" => Some(Self::Py311),
            b"\xcb\x0d\x0d\x0a" => Some(Self::Py312),
            b"\xf3\x0d\x0d\x0a" => Some(Self::Py313),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Py310 => "3.10",
            Self::Py311 => "3.11",
            Self::Py312 => "3.12",
            Self::Py313 => "3.13",
        }
    }
}

#[derive(Clone, Copy)]
enum Item<'a> {
    Other,
    Null,
    NoneVal,
    Bool(bool),
    Int(i64),
    Bytes(&'a [u8], usize),
    Text(&'a [u8]),
    Tuple(usize, usize),
    Code(usize),
}

#[derive(Clone, Copy)]
struct CodeInfo {
    code_item: usize,
    names_item: usize,
    consts_item: usize,
    locals_item: usize,
    name_item: usize,
    qual_item: usize,
    exceptions_item: usize,
    argcount: usize,
}

struct Reader<'a> {
    version: PyVersion,
    b: &'a [u8],
    p: usize,
    items: Vec<Item<'a>>,
    refs: Vec<usize>,
    edges: Vec<usize>,
    codes: Vec<CodeInfo>,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.p.checked_add(n)?;
        let v = self.b.get(self.p..end)?;
        self.p = end;
        Some(v)
    }

    fn byte(&mut self) -> Option<u8> {
        Some(*self.take(1)?.first()?)
    }

    fn int(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn count(&mut self) -> Option<usize> {
        usize::try_from(self.int()?).ok()
    }

    fn seq(&mut self, n: usize, d: usize) -> Option<Item<'a>> {
        if n > MAX_ITEMS || self.edges.len().checked_add(n)? > MAX_ITEMS {
            return None;
        }
        let mut ids = Vec::with_capacity(n.min(1024));
        for _ in 0..n {
            let id = self.read(d + 1)?;
            if matches!(self.items[id], Item::Null) {
                return None;
            }
            ids.push(id);
        }
        let start = self.edges.len();
        if start.checked_add(n)? > MAX_ITEMS {
            return None;
        }
        self.edges.extend(ids);
        Some(Item::Tuple(start, n))
    }

    fn read(&mut self, d: usize) -> Option<usize> {
        if d > 64 || self.items.len() >= MAX_ITEMS {
            return None;
        }
        let tag = self.byte()?;
        let kind = tag & 127;
        let flag = tag & 128 != 0;
        if kind == b'r' {
            if flag {
                return None;
            }
            let i = self.count()?;
            return self.refs.get(i).copied();
        }
        let id = self.items.len();
        self.items.push(Item::Other);
        if flag {
            self.refs.push(id);
        }
        let item = match kind {
            b'0' if !flag => Item::Null,
            b'N' => Item::NoneVal,
            b'F' => Item::Bool(false),
            b'T' => Item::Bool(true),
            b'S' | b'.' => Item::Other,
            b'i' => Item::Int(i64::from(self.int()?)),
            b'I' => {
                let raw = self.take(8)?;
                Item::Int(i64::from_le_bytes(raw.try_into().ok()?))
            }
            b'g' => {
                self.take(8)?;
                Item::Other
            }
            b'y' => {
                self.take(16)?;
                Item::Other
            }
            b'l' => {
                let n = self.int()?.unsigned_abs() as usize;
                self.take(n.checked_mul(2)?)?;
                Item::Other
            }
            b'f' | b'x' => {
                let n = self.byte()? as usize;
                self.take(n)?;
                if kind == b'x' {
                    let n = self.byte()? as usize;
                    self.take(n)?;
                }
                Item::Other
            }
            b's' | b't' | b'u' | b'a' | b'A' | b'z' | b'Z' => {
                let n = if matches!(kind, b'z' | b'Z') {
                    self.byte()? as usize
                } else {
                    self.count()?
                };
                let pos = self.p;
                let b = self.take(n)?;
                if kind == b's' {
                    Item::Bytes(b, pos)
                } else {
                    std::str::from_utf8(b).ok()?;
                    Item::Text(b)
                }
            }
            b'(' | b'[' | b'<' | b'>' | b')' => {
                let n = if kind == b')' {
                    self.byte()? as usize
                } else {
                    self.count()?
                };
                self.seq(n, d)?
            }
            b'{' => {
                loop {
                    let k = self.read(d + 1)?;
                    if matches!(self.items[k], Item::Null) {
                        break;
                    }
                    let v = self.read(d + 1)?;
                    if matches!(self.items[v], Item::Null) {
                        return None;
                    }
                }
                Item::Other
            }
            b'c' => {
                let code_idx = match self.version {
                    PyVersion::Py310 => {
                        let argcount = usize::try_from(self.int()?).ok()?;
                        for _ in 0..5 {
                            self.int()?;
                        }
                        let code = self.read(d + 1)?;
                        let constants = self.read(d + 1)?;
                        let names = self.read(d + 1)?;
                        let varnames = self.read(d + 1)?;
                        let freevars = self.read(d + 1)?;
                        let cellvars = self.read(d + 1)?;
                        let file = self.read(d + 1)?;
                        let name = self.read(d + 1)?;
                        self.int()?;
                        let lnotab = self.read(d + 1)?;
                        if !matches!(self.items[code], Item::Bytes(..))
                            || ![constants, names, varnames, freevars, cellvars]
                                .iter()
                                .all(|i| matches!(self.items[*i], Item::Tuple(..)))
                            || !matches!(self.items[lnotab], Item::Bytes(..))
                            || ![file, name]
                                .iter()
                                .all(|i| matches!(self.items[*i], Item::Text(..)))
                        {
                            return None;
                        }
                        let idx = self.codes.len();
                        self.codes.push(CodeInfo {
                            code_item: code,
                            names_item: names,
                            consts_item: constants,
                            locals_item: varnames,
                            name_item: name,
                            qual_item: name,
                            exceptions_item: 0,
                            argcount,
                        });
                        idx
                    }
                    PyVersion::Py311 | PyVersion::Py312 | PyVersion::Py313 => {
                        let argcount = usize::try_from(self.int()?).ok()?;
                        for _ in 0..4 {
                            self.int()?;
                        }
                        let code = self.read(d + 1)?;
                        let constants = self.read(d + 1)?;
                        let names = self.read(d + 1)?;
                        let locals = self.read(d + 1)?;
                        let kinds = self.read(d + 1)?;
                        let file = self.read(d + 1)?;
                        let name = self.read(d + 1)?;
                        let qual = self.read(d + 1)?;
                        self.int()?;
                        let lines = self.read(d + 1)?;
                        let exceptions = self.read(d + 1)?;
                        if !matches!(self.items[code], Item::Bytes(..))
                            || ![constants, names, locals]
                                .iter()
                                .all(|i| matches!(self.items[*i], Item::Tuple(..)))
                            || ![kinds, lines, exceptions]
                                .iter()
                                .all(|i| matches!(self.items[*i], Item::Bytes(..)))
                            || ![file, name, qual]
                                .iter()
                                .all(|i| matches!(self.items[*i], Item::Text(..)))
                        {
                            return None;
                        }
                        let idx = self.codes.len();
                        self.codes.push(CodeInfo {
                            code_item: code,
                            names_item: names,
                            consts_item: constants,
                            locals_item: locals,
                            name_item: name,
                            qual_item: qual,
                            exceptions_item: exceptions,
                            argcount,
                        });
                        idx
                    }
                };
                Item::Code(code_idx)
            }
            _ => return None,
        };
        self.items[id] = item;
        Some(id)
    }
}

pub(crate) fn recognizes(b: &[u8]) -> bool {
    PyVersion::from_magic(b).is_some()
}

fn candidate(s: &str) -> Option<(&'static str, &'static str, Severity)> {
    Some(match s {
        "exec" | "eval" | "compile" | "marshal" | "pickle" | "ctypes" => {
            ("pyc-code-name", "code", Severity::Danger)
        }
        "subprocess" | "system" | "popen" | "execve" => {
            ("pyc-process-name", "device", Severity::Danger)
        }
        "requests" | "urllib" | "socket" | "httpx" | "aiohttp" => {
            ("pyc-network-name", "network", Severity::Caution)
        }
        "getPrimaryClip" | "getAuthKey" | "getMessages" | "getDialogs" => {
            ("pyc-sensitive-name", "privacy", Severity::Caution)
        }
        "DexClassLoader" | "InMemoryDexClassLoader" | "loadLibrary" => {
            ("pyc-loader-name", "code", Severity::Danger)
        }
        _ => return None,
    })
}

fn emit(r: &mut Report, path: &str, s: &str, pos: usize, rule: &str, cat: &str, sev: Severity) {
    r.add(Finding {
        rule: rule.into(),
        category: cat.into(),
        severity: sev,
        confidence: Confidence::Heuristic,
        symbol: s.into(),
        message: "Name referenced by CPython bytecode; not proof of invocation or reachability"
            .into(),
        location: Location {
            line: 0,
            column: 0,
            byte_start: pos,
            byte_end: pos.saturating_add(2),
        },
        origins: vec![],
        artifact: path.into(),
    });
}

#[derive(Clone, Debug)]
struct PyExcEntry {
    start: usize,
    end: usize,
    target: usize,
}

/// Decode CPython 3.11+ `co_exceptiontable` varints into byte-offset ranges.
fn decode_exception_table(raw: &[u8], code_len: usize) -> Option<Vec<PyExcEntry>> {
    if raw.is_empty() {
        return Some(vec![]);
    }
    let read_varint = |i: &mut usize| -> Option<usize> {
        let mut val = 0usize;
        for shift_idx in 0..6 {
            let b = *raw.get(*i)?;
            *i += 1;
            val = (val << 6) | usize::from(b & 0x3f);
            if b & 0x40 == 0 {
                return Some(val);
            }
            if shift_idx == 5 {
                return None;
            }
        }
        None
    };
    let mut i = 0usize;
    let mut entries = Vec::new();
    while i < raw.len() {
        if entries.len() > 2048 {
            return None;
        }
        let start = read_varint(&mut i)?.checked_mul(2)?;
        let size = read_varint(&mut i)?.checked_mul(2)?;
        let target = read_varint(&mut i)?.checked_mul(2)?;
        let _depth_lasti = read_varint(&mut i)?;
        let end = start.checked_add(size)?;
        if end > code_len || target >= code_len {
            return None;
        }
        entries.push(PyExcEntry { start, end, target });
    }
    Some(entries)
}

fn opname_311(op: u8) -> &'static str {
    match op {
        0 => "CACHE",
        1 => "POP_TOP",
        2 => "PUSH_NULL",
        9 => "NOP",
        10 => "UNARY_POSITIVE",
        11 => "UNARY_NEGATIVE",
        12 => "UNARY_NOT",
        15 => "UNARY_INVERT",
        25 => "BINARY_SUBSCR",
        30 => "GET_LEN",
        35 => "PUSH_EXC_INFO",
        36 => "CHECK_EXC_MATCH",
        49 => "WITH_EXCEPT_START",
        53 => "BEFORE_WITH",
        60 => "STORE_SUBSCR",
        61 => "DELETE_SUBSCR",
        68 => "GET_ITER",
        71 => "LOAD_BUILD_CLASS",
        83 => "RETURN_VALUE",
        89 => "POP_EXCEPT",
        90 => "STORE_NAME",
        91 => "DELETE_NAME",
        93 => "FOR_ITER",
        95 => "STORE_ATTR",
        96 => "DELETE_ATTR",
        97 => "STORE_GLOBAL",
        99 => "SWAP",
        100 => "LOAD_CONST",
        101 => "LOAD_NAME",
        102 => "BUILD_TUPLE",
        103 => "BUILD_LIST",
        104 => "BUILD_SET",
        105 => "BUILD_MAP",
        106 => "LOAD_ATTR",
        107 => "COMPARE_OP",
        108 => "IMPORT_NAME",
        109 => "IMPORT_FROM",
        110 => "JUMP_FORWARD",
        114 => "POP_JUMP_FORWARD_IF_FALSE",
        115 => "POP_JUMP_FORWARD_IF_TRUE",
        116 => "LOAD_GLOBAL",
        119 => "RERAISE",
        120 => "COPY",
        122 => "BINARY_OP",
        124 => "LOAD_FAST",
        125 => "STORE_FAST",
        126 => "DELETE_FAST",
        128 => "POP_JUMP_FORWARD_IF_NONE",
        129 => "POP_JUMP_FORWARD_IF_NOT_NONE",
        130 => "RAISE_VARARGS",
        132 => "MAKE_FUNCTION",
        133 => "BUILD_SLICE",
        134 => "JUMP_BACKWARD_NO_INTERRUPT",
        135 => "MAKE_CELL",
        136 => "LOAD_CLOSURE",
        137 => "LOAD_DEREF",
        138 => "STORE_DEREF",
        140 => "JUMP_BACKWARD",
        142 => "CALL_FUNCTION_EX",
        144 => "EXTENDED_ARG",
        145 => "LIST_APPEND",
        146 => "SET_ADD",
        147 => "MAP_ADD",
        149 => "COPY_FREE_VARS",
        151 => "RESUME",
        155 => "FORMAT_VALUE",
        156 => "BUILD_CONST_KEY_MAP",
        157 => "BUILD_STRING",
        160 => "LOAD_METHOD",
        162 => "LIST_EXTEND",
        164 => "DICT_MERGE",
        165 => "DICT_UPDATE",
        166 => "PRECALL",
        171 => "CALL",
        172 => "KW_NAMES",
        173 => "POP_JUMP_BACKWARD_IF_NONE",
        174 => "POP_JUMP_BACKWARD_IF_NOT_NONE",
        175 => "POP_JUMP_BACKWARD_IF_FALSE",
        176 => "POP_JUMP_BACKWARD_IF_TRUE",
        _ => "OP",
    }
}

fn opname_for(version: PyVersion, op: u8) -> &'static str {
    match version {
        PyVersion::Py310 => match op {
            113 => "JUMP_ABSOLUTE",
            114 => "POP_JUMP_IF_FALSE",
            115 => "POP_JUMP_IF_TRUE",
            131 => "CALL_FUNCTION",
            141 => "CALL_FUNCTION_KW",
            161 => "CALL_METHOD",
            _ => opname_311(op),
        },
        PyVersion::Py312 => match op {
            114 => "POP_JUMP_IF_FALSE",
            115 => "POP_JUMP_IF_TRUE",
            121 => "RETURN_CONST",
            128 => "POP_JUMP_IF_NONE",
            129 => "POP_JUMP_IF_NOT_NONE",
            173 => "CALL_INTRINSIC_1",
            174 => "CALL_INTRINSIC_2",
            _ => opname_311(op),
        },
        PyVersion::Py311 => opname_311(op),
        PyVersion::Py313 => "OP",
    }
}

/// Return bounded byte constants for recursive artifact inspection.
pub(crate) fn scan(b: &[u8], path: &str, r: &mut Report) -> Vec<(usize, Vec<u8>)> {
    r.limit("python_bytecode_no_full_control_flow_analysis");
    let Some(version) = PyVersion::from_magic(b) else {
        r.limit("unsupported_pyc_version");
        return vec![];
    };
    if b.len() < 16
        || !matches!(
            u32::from_le_bytes(b[4..8].try_into().unwrap_or([255; 4])),
            0 | 1 | 3
        )
    {
        r.limit("invalid_pyc_header");
        return vec![];
    }
    let mut a = Reader {
        version,
        b,
        p: 16,
        items: vec![],
        refs: vec![],
        edges: vec![],
        codes: vec![],
    };
    let Some(root) = a.read(0) else {
        r.limit("malformed_or_unsupported_pyc_marshal");
        return vec![];
    };
    if !matches!(a.items[root], Item::Code(_)) {
        r.limit("invalid_pyc_root");
        return vec![];
    }
    if a.p != b.len() {
        r.limit("pyc_trailing_bytes");
    }

    r.coverage.pyc_codes_decoded += a.codes.len();

    // Name-reference scan across all code objects
    let mut seen = BTreeSet::new();
    let mut steps = 0usize;
    for info in &a.codes {
        let (Item::Bytes(ins, base), Item::Tuple(start, n)) =
            (a.items[info.code_item], a.items[info.names_item])
        else {
            continue;
        };
        if !ins.len().is_multiple_of(2) {
            r.limit("invalid_pyc_wordcode");
            continue;
        }
        let mut ext = 0usize;
        let mut ext_count = 0;
        for (i, w) in ins.as_chunks::<2>().0.iter().enumerate() {
            steps += 1;
            if steps > 500_000 {
                r.limit("pyc_instruction_budget");
                break;
            }
            let op = w[0];
            let arg = ext | w[1] as usize;
            if op == 144 {
                ext_count += 1;
                if ext_count > 3 {
                    r.limit("invalid_pyc_extended_arg");
                    break;
                }
                ext = arg << 8;
                continue;
            }
            ext = 0;
            ext_count = 0;
            let is_name_op = match version {
                PyVersion::Py311 => matches!(op, 101 | 106 | 108 | 109 | 116 | 160),
                PyVersion::Py310 => matches!(op, 101 | 106 | 108 | 109 | 116 | 160),
                PyVersion::Py312 | PyVersion::Py313 => {
                    matches!(op, 101 | 106 | 108 | 109 | 116)
                }
            };
            if !is_name_op {
                continue;
            }
            let idx = if (op == 116 && version != PyVersion::Py310)
                || (op == 106 && matches!(version, PyVersion::Py312 | PyVersion::Py313))
            {
                arg >> 1
            } else {
                arg
            };
            if idx >= n {
                r.limit("invalid_pyc_name_index");
                continue;
            }
            let Item::Text(t) = a.items[a.edges[start + idx]] else {
                r.limit("invalid_pyc_name");
                continue;
            };
            let Ok(s) = std::str::from_utf8(t) else {
                continue;
            };
            if let Some((rule, cat, sev)) = candidate(s) {
                if seen.insert((base + i * 2, rule)) {
                    emit(r, path, s, base + i * 2, rule, cat, sev);
                }
            }
        }
        if steps > 500_000 {
            break;
        }
    }

    // Bounded CFG + interprocedural abstract stack analysis (CPython 3.10–3.12; 3.11 primary).
    if matches!(
        version,
        PyVersion::Py310 | PyVersion::Py311 | PyVersion::Py312
    ) {
        let mut summaries: BTreeMap<usize, PySummary> = BTreeMap::new();
        for _round in 0..3 {
            let mut changed = false;
            for code_idx in (0..a.codes.len()).rev() {
                let mut sum = PySummary::default();
                if analyze_code_cfg_311(&a, code_idx, &summaries, &mut sum, false, path, r)
                    .is_some()
                    && summaries.get(&code_idx) != Some(&sum)
                {
                    summaries.insert(code_idx, sum);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        for code_idx in 0..a.codes.len() {
            let mut sum = PySummary::default();
            let _ = analyze_code_cfg_311(&a, code_idx, &summaries, &mut sum, true, path, r);
        }
    }

    let mut payloads = vec![];
    let mut size = 0usize;
    for item in a.items {
        if let Item::Bytes(v, pos) = item {
            if crate::artifacts::known(v) {
                if payloads.len() >= 32 || size.saturating_add(v.len()) > MAX_BYTES {
                    r.limit("pyc_payload_budget");
                    break;
                }
                size += v.len();
                payloads.push((pos, v.to_vec()));
            }
        }
    }
    payloads
}

#[derive(Clone, Default, PartialEq, Eq)]
struct Fact {
    path: Option<String>,
    constant: Option<String>,
    code_obj: Option<usize>,
    param_idx: Option<usize>,
    sensitive: Option<usize>,
    remote: Option<usize>,
    null: bool,
}

impl Fact {
    fn named(p: &str) -> Self {
        Self {
            path: Some(p.to_owned()),
            ..Self::default()
        }
    }

    fn merge(&mut self, x: &Self) {
        self.sensitive = self.sensitive.or(x.sensitive);
        self.remote = self.remote.or(x.remote);
    }

    fn join(&self, x: &Self) -> Self {
        Self {
            path: if self.path == x.path {
                self.path.clone()
            } else {
                None
            },
            constant: if self.constant == x.constant {
                self.constant.clone()
            } else {
                None
            },
            code_obj: if self.code_obj == x.code_obj {
                self.code_obj
            } else {
                None
            },
            param_idx: if self.param_idx == x.param_idx {
                self.param_idx
            } else {
                None
            },
            sensitive: match (self.sensitive, x.sensitive) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            },
            remote: match (self.remote, x.remote) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            },
            null: self.null && x.null,
        }
    }

    fn member(mut self, n: &str) -> Self {
        self.path = self
            .path
            .take()
            .and_then(|p| (p.len() + n.len() < 512).then(|| format!("{p}.{n}")));
        self.constant = None;
        self.code_obj = None;
        self.null = false;
        self
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
struct PySummary {
    returns_sensitive: Option<usize>,
    returns_remote: Option<usize>,
    returns_const: Option<String>,
    returns_param_idx: Option<usize>,
    param_to_network: Vec<usize>,
    param_to_exec: Vec<usize>,
}

#[derive(Clone, Default, PartialEq, Eq)]
struct VmState {
    stack: Vec<Fact>,
    env: BTreeMap<String, Fact>,
    fast: BTreeMap<String, Fact>,
    fn_map: BTreeMap<String, usize>,
}

fn merge_vm(dst: &mut VmState, src: &VmState) -> bool {
    let before = dst.clone();
    let len = dst.stack.len().min(src.stack.len());
    dst.stack.truncate(len);
    for (d, s) in dst.stack.iter_mut().zip(src.stack.iter()) {
        *d = d.join(s);
    }
    for (k, v) in dst.env.iter_mut() {
        if let Some(w) = src.env.get(k) {
            *v = v.join(w);
        } else {
            v.constant = None;
            v.path = None;
            v.code_obj = None;
        }
    }
    for (k, v) in &src.env {
        if !dst.env.contains_key(k) && dst.env.len() < 256 {
            let mut w = v.clone();
            w.constant = None;
            dst.env.insert(k.clone(), w);
        }
    }
    for (k, v) in dst.fast.iter_mut() {
        if let Some(w) = src.fast.get(k) {
            *v = v.join(w);
        } else {
            v.constant = None;
            v.path = None;
            v.code_obj = None;
        }
    }
    for (k, v) in &src.fast {
        if !dst.fast.contains_key(k) && dst.fast.len() < 256 {
            let mut w = v.clone();
            w.constant = None;
            dst.fast.insert(k.clone(), w);
        }
    }
    for (k, &cid) in &src.fn_map {
        dst.fn_map.entry(k.clone()).or_insert(cid);
    }
    *dst != before
}

fn tuple_item<'a>(a: &Reader<'a>, tuple: usize, i: usize) -> Option<Item<'a>> {
    let Item::Tuple(start, n) = *a.items.get(tuple)? else {
        return None;
    };
    if i >= n {
        return None;
    }
    a.items.get(*a.edges.get(start + i)?).copied()
}

fn name_at<'a>(a: &Reader<'a>, tuple: usize, i: usize) -> Option<&'a str> {
    let Item::Text(b) = tuple_item(a, tuple, i)? else {
        return None;
    };
    if b.len() > 256 {
        return None;
    }
    std::str::from_utf8(b).ok()
}

fn const_to_fact(a: &Reader<'_>, consts: usize, idx: usize) -> Option<Fact> {
    let item = tuple_item(a, consts, idx)?;
    Some(match item {
        Item::Text(b) => Fact {
            constant: std::str::from_utf8(b)
                .ok()
                .filter(|s| s.len() <= 65536)
                .map(str::to_owned),
            ..Fact::default()
        },
        Item::Bytes(b, _) => Fact {
            constant: std::str::from_utf8(b)
                .ok()
                .filter(|s| s.len() <= 65536)
                .map(str::to_owned),
            ..Fact::default()
        },
        Item::Code(cid) => Fact {
            code_obj: Some(cid),
            ..Fact::default()
        },
        _ => Fact::default(),
    })
}

fn add_pyc_finding(r: &mut Report, f: Finding) {
    if !r.findings.iter().any(|x| {
        x.rule == f.rule
            && x.artifact == f.artifact
            && x.location.byte_start == f.location.byte_start
            && x.symbol == f.symbol
    }) {
        r.add(f);
    }
}

fn analyze_code_cfg_311(
    a: &Reader<'_>,
    code_idx: usize,
    summaries: &BTreeMap<usize, PySummary>,
    out_summary: &mut PySummary,
    emit_findings: bool,
    path: &str,
    r: &mut Report,
) -> Option<()> {
    let info = a.codes.get(code_idx)?;
    let Item::Bytes(ins, base) = a.items[info.code_item] else {
        return None;
    };
    if ins.len() > 32768 || !ins.len().is_multiple_of(2) || ins.is_empty() {
        return None;
    }
    let exc_bytes = match a.items.get(info.exceptions_item) {
        Some(Item::Bytes(v, _)) => *v,
        _ => &[],
    };
    let exc_entries = decode_exception_table(exc_bytes, ins.len())?;

    // Decode instruction boundaries (taking EXTENDED_ARG into account)
    let mut insns: BTreeMap<usize, (u8, usize, usize)> = BTreeMap::new();
    let mut edges: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut leaders = BTreeSet::from([0usize]);
    for e in &exc_entries {
        leaders.insert(e.target);
    }
    let mut i = 0usize;
    let words = ins.as_chunks::<2>().0;
    while i < words.len() {
        let start_off = i * 2;
        let mut ext = 0usize;
        let mut ext_count = 0usize;
        let mut op = words[i][0];
        let mut arg = usize::from(words[i][1]);
        while op == 144 {
            ext_count += 1;
            if ext_count > 3 || i + 1 >= words.len() {
                return None;
            }
            ext = (ext | arg) << 8;
            i += 1;
            op = words[i][0];
            arg = usize::from(words[i][1]);
        }
        let full_arg = ext | arg;
        let next_off = (i + 1) * 2;
        insns.insert(start_off, (op, full_arg, next_off));

        let mut succs = Vec::new();
        let mut terminal = true;
        match op {
            110 => {
                // JUMP_FORWARD
                let tgt = next_off.checked_add(full_arg.checked_mul(2)?)?;
                if tgt >= ins.len() {
                    return None;
                }
                succs.push(tgt);
            }
            134 | 140 => {
                // JUMP_BACKWARD_NO_INTERRUPT / JUMP_BACKWARD
                let tgt = next_off.checked_sub(full_arg.checked_mul(2)?)?;
                succs.push(tgt);
            }
            114 | 115 | 128 | 129 => {
                // POP_JUMP_FORWARD_IF_*
                let tgt = next_off.checked_add(full_arg.checked_mul(2)?)?;
                if tgt >= ins.len() || next_off >= ins.len() {
                    return None;
                }
                succs.push(tgt);
                succs.push(next_off);
            }
            173..=176 if a.version == PyVersion::Py311 => {
                // POP_JUMP_BACKWARD_IF_*
                let tgt = next_off.checked_sub(full_arg.checked_mul(2)?)?;
                if next_off >= ins.len() {
                    return None;
                }
                succs.push(tgt);
                succs.push(next_off);
            }
            113 if a.version == PyVersion::Py310 => {
                // JUMP_ABSOLUTE (word offset)
                let tgt = full_arg.checked_mul(2)?;
                if tgt >= ins.len() {
                    return None;
                }
                succs.push(tgt);
            }
            93 => {
                // FOR_ITER
                let tgt = next_off.checked_add(full_arg.checked_mul(2)?)?;
                if tgt >= ins.len() || next_off >= ins.len() {
                    return None;
                }
                succs.push(tgt);
                succs.push(next_off);
            }
            83 | 119 | 130 => {
                // RETURN_VALUE / RERAISE / RAISE_VARARGS
            }
            121 if a.version == PyVersion::Py312 => {
                // RETURN_CONST
            }
            _ => terminal = false,
        }

        let mut exc_targets = Vec::new();
        for e in &exc_entries {
            if start_off >= e.start && start_off < e.end {
                exc_targets.push(e.target);
            }
        }
        if terminal || !exc_targets.is_empty() {
            if !terminal && next_off < ins.len() {
                succs.push(next_off);
            }
            succs.extend(exc_targets);
            succs.sort_unstable();
            succs.dedup();
            leaders.extend(succs.iter().copied());
            if next_off < ins.len() {
                leaders.insert(next_off);
            }
            edges.insert(start_off, succs);
        }
        i += 1;
    }

    if leaders.len() > 512 {
        return None;
    }

    let mut init = VmState::default();
    for p_idx in 0..info.argcount.min(32) {
        if let Some(pname) = name_at(a, info.locals_item, p_idx) {
            init.fast.insert(
                pname.to_owned(),
                Fact {
                    param_idx: Some(p_idx),
                    ..Fact::default()
                },
            );
        }
    }

    let mut states = BTreeMap::from([(0usize, init)]);
    let mut pending = VecDeque::from([0usize]);
    let mut queued = BTreeSet::from([0usize]);
    let mut iterations = 0usize;

    while let Some(block) = pending.pop_front() {
        queued.remove(&block);
        iterations += 1;
        if iterations > 1024 {
            return None;
        }
        let mut st = states.get(&block)?.clone();
        let mut off = block;

        let succs = loop {
            if st.stack.len() > 256 || st.env.len() > 256 || st.fast.len() > 256 {
                return None;
            }
            let &(op, arg, next_off) = insns.get(&off)?;
            let pos = base + off;

            match op {
                0 | 9 | 91 | 126 | 135 | 149 | 151 | 166 => {} // CACHE, NOP, DELETE_*, MAKE_CELL, COPY_FREE_VARS, RESUME, PRECALL
                172 => {
                    if !matches!(tuple_item(a, info.consts_item, arg)?, Item::Tuple(..)) {
                        return None;
                    }
                }
                1 | 89 | 96 | 119 => {
                    st.stack.pop();
                }
                2 => st.stack.push(Fact {
                    null: true,
                    ..Fact::default()
                }),
                10 | 11 | 12 | 15 => {
                    if let Some(top) = st.stack.last_mut() {
                        top.constant = None;
                    }
                }
                35 | 49 | 53 => {
                    // PUSH_EXC_INFO, WITH_EXCEPT_START, BEFORE_WITH
                    let top = st.stack.last().cloned().unwrap_or_default();
                    st.stack.push(Fact {
                        sensitive: top.sensitive,
                        remote: top.remote,
                        ..Fact::default()
                    });
                }
                36 => {} // CHECK_EXC_MATCH
                60 => {
                    // STORE_SUBSCR: val, container, key
                    st.stack.pop();
                    st.stack.pop();
                    st.stack.pop();
                }
                61 => {
                    // DELETE_SUBSCR
                    st.stack.pop();
                    st.stack.pop();
                }
                68 => {} // GET_ITER: keep iterable facts on stack
                71 => st.stack.push(Fact::default()), // LOAD_BUILD_CLASS
                133 => {
                    // BUILD_SLICE
                    let n = if arg == 3 { 3 } else { 2 };
                    for _ in 0..n {
                        st.stack.pop();
                    }
                    st.stack.push(Fact::default());
                }
                136 => {
                    let n = name_at(a, info.locals_item, arg).unwrap_or("closure");
                    st.stack.push(st.fast.get(n).cloned().unwrap_or_default());
                }
                145 | 146 | 162 | 164 | 165 => {
                    // LIST_APPEND / SET_ADD / LIST_EXTEND / DICT_MERGE / DICT_UPDATE
                    let val = st.stack.pop().unwrap_or_default();
                    if st.stack.len() >= arg {
                        let idx = st.stack.len() - arg;
                        st.stack[idx].merge(&val);
                    }
                }
                147 => {
                    // MAP_ADD
                    let val = st.stack.pop().unwrap_or_default();
                    let key = st.stack.pop().unwrap_or_default();
                    if st.stack.len() >= arg {
                        let idx = st.stack.len() - arg;
                        st.stack[idx].merge(&val);
                        st.stack[idx].merge(&key);
                    }
                }
                142 => {
                    // CALL_FUNCTION_EX
                    if arg & 1 != 0 {
                        st.stack.pop();
                    }
                    let args_f = st.stack.pop().unwrap_or_default();
                    let callable = st.stack.pop().unwrap_or_default();
                    if let Some(top) = st.stack.last() {
                        if top.null {
                            st.stack.pop();
                        }
                    }
                    let mut res = Fact::default();
                    res.merge(&callable);
                    res.merge(&args_f);
                    st.stack.push(res);
                }
                83 => {
                    if let Some(ret) = st.stack.pop() {
                        if let Some(s) = ret.sensitive {
                            out_summary.returns_sensitive =
                                Some(out_summary.returns_sensitive.map_or(s, |x| x.min(s)));
                        }
                        if let Some(rm) = ret.remote {
                            out_summary.returns_remote =
                                Some(out_summary.returns_remote.map_or(rm, |x| x.min(rm)));
                        }
                        if out_summary.returns_const.is_none() {
                            out_summary.returns_const = ret.constant.clone();
                        }
                        if out_summary.returns_param_idx.is_none() {
                            out_summary.returns_param_idx = ret.param_idx;
                        }
                    }
                }
                121 if a.version == PyVersion::Py312 => {
                    let ret = const_to_fact(a, info.consts_item, arg)?;
                    if out_summary.returns_const.is_none() {
                        out_summary.returns_const = ret.constant;
                    }
                }
                100 => {
                    st.stack.push(const_to_fact(a, info.consts_item, arg)?);
                }
                101 | 116 => {
                    let idx = if op == 116 && a.version != PyVersion::Py310 {
                        arg >> 1
                    } else {
                        arg
                    };
                    let n = name_at(a, info.names_item, idx)?;
                    if op == 116 && a.version != PyVersion::Py310 && arg & 1 == 1 {
                        st.stack.push(Fact {
                            null: true,
                            ..Fact::default()
                        });
                    }
                    let mut f = st.env.get(n).cloned().unwrap_or_else(|| Fact::named(n));
                    if let Some(&cid) = st.fn_map.get(n) {
                        f.code_obj = Some(cid);
                    }
                    st.stack.push(f);
                }
                90 | 97 => {
                    let n = name_at(a, info.names_item, arg)?;
                    if let Some(v) = st.stack.pop() {
                        if let Some(cid) = v.code_obj {
                            st.fn_map.insert(n.to_owned(), cid);
                        }
                        st.env.insert(n.into(), v);
                    }
                }
                124 => {
                    let n = name_at(a, info.locals_item, arg)?;
                    st.stack.push(st.fast.get(n).cloned().unwrap_or_default());
                }
                125 => {
                    let n = name_at(a, info.locals_item, arg)?;
                    if let Some(v) = st.stack.pop() {
                        if let Some(cid) = v.code_obj {
                            st.fn_map.insert(n.to_owned(), cid);
                        }
                        st.fast.insert(n.into(), v);
                    }
                }
                137 => {
                    let n = name_at(a, info.locals_item, arg).unwrap_or("deref");
                    st.stack.push(st.fast.get(n).cloned().unwrap_or_default());
                }
                138 => {
                    let n = name_at(a, info.locals_item, arg).unwrap_or("deref");
                    if let Some(v) = st.stack.pop() {
                        st.fast.insert(n.into(), v);
                    }
                }
                108 => {
                    st.stack.pop();
                    st.stack.pop();
                    st.stack
                        .push(Fact::named(name_at(a, info.names_item, arg)?));
                }
                109 => {
                    let top = st.stack.last()?.clone();
                    st.stack.push(top.member(name_at(a, info.names_item, arg)?));
                }
                106 | 160 => {
                    let base_fact = st.stack.pop()?;
                    let idx = if op == 106 && a.version == PyVersion::Py312 {
                        arg >> 1
                    } else {
                        arg
                    };
                    let attr = name_at(a, info.names_item, idx)?;
                    let f = base_fact.member(attr);
                    if op == 160 || (op == 106 && a.version == PyVersion::Py312 && arg & 1 == 1) {
                        st.stack.push(Fact {
                            null: true,
                            ..Fact::default()
                        });
                    }
                    st.stack.push(f);
                }
                95 => {
                    st.stack.pop();
                    st.stack.pop();
                }
                122 => {
                    // BINARY_OP: op 0 is '+' (concat constants, merge taint)
                    let rhs = st.stack.pop().unwrap_or_default();
                    let lhs = st.stack.pop().unwrap_or_default();
                    let mut res = Fact::default();
                    res.merge(&lhs);
                    res.merge(&rhs);
                    if matches!(arg, 0 | 13) {
                        if let (Some(a_s), Some(b_s)) = (&lhs.constant, &rhs.constant) {
                            if a_s.len() + b_s.len() <= 65536 {
                                res.constant = Some(format!("{a_s}{b_s}"));
                            }
                        }
                    }
                    st.stack.push(res);
                }
                120 => {
                    // COPY(arg): 1-based from top
                    if arg >= 1 && arg <= st.stack.len() {
                        let idx = st.stack.len() - arg;
                        let item = st.stack[idx].clone();
                        st.stack.push(item);
                    }
                }
                99 => {
                    // SWAP(arg)
                    if arg >= 2 && arg <= st.stack.len() {
                        let top = st.stack.len() - 1;
                        let other = st.stack.len() - arg;
                        st.stack.swap(top, other);
                    }
                }
                132 => {
                    // MAKE_FUNCTION(flags) — 3.10 pops qualname first; 3.11+ pops code_obj directly
                    if a.version == PyVersion::Py310 {
                        let _qual = st.stack.pop();
                    }
                    let code_fact = st.stack.pop().unwrap_or_default();
                    if arg & 0x08 != 0 {
                        st.stack.pop();
                    }
                    if arg & 0x04 != 0 {
                        st.stack.pop();
                    }
                    if arg & 0x02 != 0 {
                        st.stack.pop();
                    }
                    if arg & 0x01 != 0 {
                        st.stack.pop();
                    }
                    st.stack.push(code_fact);
                }
                102 | 103 | 104 | 105 | 156 | 157 => {
                    let n = match op {
                        105 => arg.checked_mul(2)?,
                        156 => arg.checked_add(1)?,
                        _ => arg,
                    };
                    if n > st.stack.len() {
                        return None;
                    }
                    let mut f = Fact::default();
                    let mut joined = String::new();
                    let mut all_const = op == 157;
                    for v in st.stack.drain(st.stack.len() - n..) {
                        f.merge(&v);
                        if all_const {
                            if let Some(c) = &v.constant {
                                if joined.len() + c.len() <= 65536 {
                                    joined.push_str(c);
                                } else {
                                    all_const = false;
                                }
                            } else {
                                all_const = false;
                            }
                        }
                    }
                    if all_const {
                        f.constant = Some(joined);
                    }
                    st.stack.push(f);
                }
                155 => {
                    // FORMAT_VALUE
                    if arg & 0x04 != 0 {
                        st.stack.pop();
                    }
                    let v = st.stack.pop().unwrap_or_default();
                    st.stack.push(v);
                }
                173..=176 if a.version == PyVersion::Py311 => {
                    st.stack.pop();
                }
                173 | 174 if a.version == PyVersion::Py312 => {
                    if op == 174 {
                        st.stack.pop();
                    }
                    let arg_f = st.stack.pop().unwrap_or_default();
                    st.stack.push(arg_f);
                }
                114 | 115 | 128 | 129 => {
                    st.stack.pop();
                }
                93 => {
                    // FOR_ITER: pushes next item on fallthrough; pops iter on jump
                }
                107 | 25 => {
                    let rhs = st.stack.pop().unwrap_or_default();
                    let lhs = st.stack.pop().unwrap_or_default();
                    let mut f = Fact::default();
                    f.merge(&lhs);
                    f.merge(&rhs);
                    st.stack.push(f);
                }
                131 | 141 | 161 | 171 if op == 171 || a.version == PyVersion::Py310 => {
                    if op == 141 {
                        st.stack.pop()?;
                    }
                    let pops_null = op == 171 || op == 161;
                    let need = arg + usize::from(pops_null) + 1;
                    if arg > 128 || st.stack.len() < need {
                        return None;
                    }
                    let arg_vals: Vec<Fact> = st.stack.drain(st.stack.len() - arg..).collect();
                    let mut combined = Fact::default();
                    for v in &arg_vals {
                        if v.null {
                            return None;
                        }
                        combined.merge(v);
                    }
                    let callable = st.stack.pop()?;
                    if pops_null && !st.stack.pop()?.null {
                        return None;
                    }
                    let p = callable.path.as_deref().unwrap_or("");
                    let mut out = Fact::default();

                    if crate::rules::sensitive_source(p) {
                        out.sensitive = Some(pos);
                    }
                    if crate::rules::network_sink(p) {
                        out.remote = Some(pos);
                        for av in &arg_vals {
                            if let Some(pi) = av.param_idx {
                                if !out_summary.param_to_network.contains(&pi) {
                                    out_summary.param_to_network.push(pi);
                                }
                            }
                        }
                        if emit_findings {
                            if let Some(origin) = combined.sensitive {
                                add_pyc_finding(
                                    r,
                                    Finding {
                                        rule: "pyc-sensitive-to-network".into(),
                                        severity: Severity::Critical,
                                        confidence: Confidence::LocalFlow,
                                        category: "privacy".into(),
                                        symbol: p.to_owned(),
                                        message: "Potential sensitive data passed to network sink in CPython bytecode".into(),
                                        location: Location { line: 0, column: 0, byte_start: pos, byte_end: pos + 2 },
                                        origins: vec![Location { line: 0, column: 0, byte_start: origin, byte_end: origin + 2 }],
                                        artifact: path.into(),
                                    },
                                );
                            }
                            if let Some(host) = arg_vals
                                .first()
                                .and_then(|v| v.constant.as_deref())
                                .and_then(crate::grants::host)
                            {
                                add_pyc_finding(
                                    r,
                                    Finding {
                                        rule: "pyc-network-host".into(),
                                        severity: Severity::Info,
                                        confidence: Confidence::LocalFlow,
                                        category: "network".into(),
                                        symbol: host,
                                        message: "Recovered constant HTTP host in CPython bytecode"
                                            .into(),
                                        location: Location {
                                            line: 0,
                                            column: 0,
                                            byte_start: pos,
                                            byte_end: pos + 2,
                                        },
                                        origins: vec![],
                                        artifact: path.into(),
                                    },
                                );
                            }
                        }
                    }
                    if crate::rules::execute(p) {
                        for av in &arg_vals {
                            if let Some(pi) = av.param_idx {
                                if !out_summary.param_to_exec.contains(&pi) {
                                    out_summary.param_to_exec.push(pi);
                                }
                            }
                        }
                        if emit_findings {
                            if let Some(origin) = combined.remote {
                                add_pyc_finding(
                                    r,
                                    Finding {
                                        rule: "pyc-remote-code".into(),
                                        severity: Severity::Critical,
                                        confidence: Confidence::LocalFlow,
                                        category: "code".into(),
                                        symbol: p.to_owned(),
                                        message: "Potential remotely supplied code passed to dynamic evaluation in CPython bytecode".into(),
                                        location: Location { line: 0, column: 0, byte_start: pos, byte_end: pos + 2 },
                                        origins: vec![Location { line: 0, column: 0, byte_start: origin, byte_end: origin + 2 }],
                                        artifact: path.into(),
                                    },
                                );
                            }
                        }
                    }

                    // Constant folding in PYC: base64.b64decode, getattr, chr
                    if matches!(p, "base64.b64decode" | "base64.urlsafe_b64decode") {
                        if let Some(c) = arg_vals.first().and_then(|v| v.constant.as_deref()) {
                            if let Some(decoded) = crate::deobfuscate::decode_base64(c.as_bytes()) {
                                out.constant = String::from_utf8(decoded).ok();
                            }
                        }
                    }
                    if matches!(p, "getattr" | "builtins.getattr") && arg_vals.len() >= 2 {
                        if let (Some(obj_p), Some(attr_c)) =
                            (&arg_vals[0].path, &arg_vals[1].constant)
                        {
                            if obj_p.len() + attr_c.len() <= 512 {
                                out.path = Some(format!("{obj_p}.{attr_c}"));
                            }
                        }
                    }
                    if p == "chr" {
                        if let Some(c) = arg_vals.first().and_then(|v| v.constant.as_deref()) {
                            if let Ok(n) = c.parse::<u32>() {
                                if let Some(ch) = char::from_u32(n) {
                                    out.constant = Some(ch.to_string());
                                }
                            }
                        }
                    }

                    // Interprocedural summary lookup for nested/local Python functions
                    if let Some(cid) = callable.code_obj {
                        if let Some(cs) = summaries.get(&cid) {
                            for &pi in &cs.param_to_network {
                                if let Some(av) = arg_vals.get(pi) {
                                    if let Some(origin) = av.sensitive {
                                        if emit_findings {
                                            add_pyc_finding(
                                                r,
                                                Finding {
                                                    rule: "pyc-sensitive-to-network".into(),
                                                    severity: Severity::Critical,
                                                    confidence: Confidence::LocalFlow,
                                                    category: "privacy".into(),
                                                    symbol: p.to_owned(),
                                                    message: "Interprocedural sensitive data flow to network sink in CPython bytecode".into(),
                                                    location: Location { line: 0, column: 0, byte_start: pos, byte_end: pos + 2 },
                                                    origins: vec![Location { line: 0, column: 0, byte_start: origin, byte_end: origin + 2 }],
                                                    artifact: path.into(),
                                                },
                                            );
                                        }
                                    }
                                    if let Some(caller_pi) = av.param_idx {
                                        if !out_summary.param_to_network.contains(&caller_pi) {
                                            out_summary.param_to_network.push(caller_pi);
                                        }
                                    }
                                }
                            }
                            for &pi in &cs.param_to_exec {
                                if let Some(av) = arg_vals.get(pi) {
                                    if let Some(origin) = av.remote {
                                        if emit_findings {
                                            add_pyc_finding(
                                                r,
                                                Finding {
                                                    rule: "pyc-remote-code".into(),
                                                    severity: Severity::Critical,
                                                    confidence: Confidence::LocalFlow,
                                                    category: "code".into(),
                                                    symbol: p.to_owned(),
                                                    message: "Interprocedural remote code flow to execution sink in CPython bytecode".into(),
                                                    location: Location { line: 0, column: 0, byte_start: pos, byte_end: pos + 2 },
                                                    origins: vec![Location { line: 0, column: 0, byte_start: origin, byte_end: origin + 2 }],
                                                    artifact: path.into(),
                                                },
                                            );
                                        }
                                    }
                                }
                            }
                            if let Some(s) = cs.returns_sensitive {
                                out.sensitive = out.sensitive.or(Some(s));
                            }
                            if let Some(rm) = cs.returns_remote {
                                out.remote = out.remote.or(Some(rm));
                            }
                            if out.constant.is_none() {
                                out.constant = cs.returns_const.clone();
                            }
                            if let Some(pi) = cs.returns_param_idx {
                                if let Some(av) = arg_vals.get(pi) {
                                    out.merge(av);
                                }
                            }
                        }
                    }

                    if crate::rules::taint_pass_through(p)
                        || matches!(
                            crate::rules::last(p),
                            "read" | "text" | "json" | "decode" | "encode" | "toString"
                        )
                    {
                        out.merge(&callable);
                        out.merge(&combined);
                    }
                    st.stack.push(out);
                }
                _ => return None,
            }

            if let Some(e) = edges.get(&off) {
                break e.clone();
            }
            if next_off >= ins.len() {
                break vec![];
            }
            if leaders.contains(&next_off) {
                break vec![next_off];
            }
            off = next_off;
        };

        for t in succs {
            let changed = if let Some(old) = states.get_mut(&t) {
                merge_vm(old, &st)
            } else {
                states.insert(t, st.clone());
                true
            };
            if changed && queued.insert(t) {
                pending.push_back(t);
            }
        }
    }
    Some(())
}

/// Produce a readable static CPython bytecode disassembly (no code execution).
pub(crate) fn disassemble(b: &[u8]) -> Result<String, String> {
    let version =
        PyVersion::from_magic(b).ok_or_else(|| "unsupported PYC magic number".to_string())?;
    if b.len() < 16 {
        return Err("truncated PYC header".into());
    }
    let mut a = Reader {
        version,
        b,
        p: 16,
        items: vec![],
        refs: vec![],
        edges: vec![],
        codes: vec![],
    };
    let root = a
        .read(0)
        .ok_or_else(|| "malformed or unsupported PYC marshal stream".to_string())?;
    if !matches!(a.items[root], Item::Code(_)) {
        return Err("PYC root object is not a code object".into());
    }
    let mut out = String::new();
    let _ = writeln!(
        out,
        "; PYC CPython {} | size={} bytes | code_objects={}",
        version.label(),
        b.len(),
        a.codes.len()
    );
    for (idx, info) in a.codes.iter().enumerate() {
        if out.len() > 512 * 1024 {
            out.push_str("\n; [output truncated at 512 KiB budget]\n");
            break;
        }
        let cname = match a
            .items
            .get(info.qual_item)
            .or_else(|| a.items.get(info.name_item))
        {
            Some(Item::Text(t)) => String::from_utf8_lossy(t).into_owned(),
            _ => format!("code#{idx}"),
        };
        let _ = writeln!(
            out,
            "\n; === CodeObject #{idx}: {cname} (argcount={}) ===",
            info.argcount
        );
        let Item::Bytes(ins, _) = a.items[info.code_item] else {
            continue;
        };
        let exc_bytes = match a.items.get(info.exceptions_item) {
            Some(Item::Bytes(v, _)) => *v,
            _ => &[],
        };
        if let Some(excs) = decode_exception_table(exc_bytes, ins.len()) {
            for e in excs {
                let _ = writeln!(
                    out,
                    ";   exception: [{:04x}..{:04x}) -> {:04x}",
                    e.start, e.end, e.target
                );
            }
        }
        let mut ext = 0usize;
        for (wi, w) in ins.as_chunks::<2>().0.iter().enumerate() {
            let op = w[0];
            let arg = ext | usize::from(w[1]);
            if op == 144 {
                ext = arg << 8;
                let _ = writeln!(out, "  {:04x}: {:<28} {}", wi * 2, "EXTENDED_ARG", arg);
                continue;
            }
            ext = 0;
            if op == 0 {
                continue;
            }
            let opname = opname_for(version, op);
            let resolved = match op {
                100 => match tuple_item(&a, info.consts_item, arg) {
                    Some(Item::Text(t)) => format!(" ({:?})", String::from_utf8_lossy(t)),
                    Some(Item::Int(v)) => format!(" ({v})"),
                    Some(Item::NoneVal) => " (None)".into(),
                    Some(Item::Bool(v)) => format!(" ({v})"),
                    Some(Item::Code(c)) => format!(" (<code #{c}>)"),
                    _ => String::new(),
                },
                121 if version == PyVersion::Py312 => match tuple_item(&a, info.consts_item, arg) {
                    Some(Item::Text(t)) => format!(" ({:?})", String::from_utf8_lossy(t)),
                    Some(Item::Int(v)) => format!(" ({v})"),
                    Some(Item::NoneVal) => " (None)".into(),
                    Some(Item::Bool(v)) => format!(" ({v})"),
                    _ => String::new(),
                },
                101 | 90 | 97 | 108 | 109 | 160 => name_at(&a, info.names_item, arg)
                    .map(|s| format!(" ({s})"))
                    .unwrap_or_default(),
                106 => {
                    let ni = if matches!(version, PyVersion::Py312 | PyVersion::Py313) {
                        arg >> 1
                    } else {
                        arg
                    };
                    name_at(&a, info.names_item, ni)
                        .map(|s| format!(" ({s})"))
                        .unwrap_or_default()
                }
                116 => {
                    let ni = if version == PyVersion::Py310 {
                        arg
                    } else {
                        arg >> 1
                    };
                    name_at(&a, info.names_item, ni)
                        .map(|s| format!(" ({s})"))
                        .unwrap_or_default()
                }
                124 | 125 => name_at(&a, info.locals_item, arg)
                    .map(|s| format!(" ({s})"))
                    .unwrap_or_default(),
                _ => String::new(),
            };
            let _ = writeln!(out, "  {:04x}: {opname:<28} {arg}{resolved}", wi * 2);
        }
    }
    Ok(out)
}
