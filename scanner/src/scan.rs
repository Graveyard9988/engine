use crate::{rules::*, *};
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
};
use tree_sitter::{Node, Parser};

#[derive(Clone, Default)]
struct Value {
    path: Option<String>,
    constant: Option<String>,
    const_int: Option<i64>,
    int_items: Option<Vec<i64>>,
    items: Option<Vec<String>>,
    hosts: Vec<String>,
    rpc_method: Option<String>,
    sensitive: Vec<Location>,
    remote: Vec<Location>,
}
type Env = BTreeMap<String, Value>;
const RETURN: &str = "\0return";
fn bind(e: &mut Env, key: &str, mut v: Value, r: &mut Report) {
    if key.len() > 1024 || (!e.contains_key(key) && e.len() >= 512) {
        r.limit("binding_limit");
        return;
    }
    let total = e
        .iter()
        .filter(|(k, _)| k.as_str() != key)
        .filter_map(|(_, v)| v.constant.as_ref())
        .map(String::len)
        .sum::<usize>();
    if v.constant
        .as_ref()
        .is_some_and(|x| x.len() > 65536 || total.saturating_add(x.len()) > 512 * 1024)
    {
        v.constant = None;
        r.limit("constant_binding_budget");
    }
    if v.path.as_ref().is_some_and(|x| x.len() > 1024) {
        v.path = None;
        r.limit("binding_path_budget");
    }
    e.insert(key.into(), v);
}
fn call_key(n: Node<'_>) -> String {
    format!("\0call@{}", n.start_byte())
}
fn merge_return(a: &mut Value, b: &Value) {
    if a.path != b.path {
        a.path = None;
    }
    if a.constant != b.constant {
        a.constant = None;
    }
    if a.rpc_method != b.rpc_method {
        a.rpc_method = None;
    }
    merge(a, b);
}
fn join_env(a: &mut Env, b: &Env) {
    for (k, v) in a.iter_mut() {
        if let Some(w) = b.get(k) {
            if v.path != w.path {
                v.path = None;
            }
            if v.constant != w.constant {
                v.constant = None;
            }
            if v.rpc_method != w.rpc_method {
                v.rpc_method = None;
            }
            merge(v, w);
        } else {
            v.path = None;
            v.constant = None;
            v.rpc_method = None;
        }
    }
    for (k, v) in b {
        if !a.contains_key(k) && a.len() < 512 {
            let mut w = Value::default();
            merge(&mut w, v);
            a.insert(k.clone(), w);
        }
    }
}
fn text<'a>(n: Node<'_>, s: &'a str) -> &'a str {
    s.get(n.byte_range()).unwrap_or("")
}
fn loc(n: Node<'_>) -> Location {
    let p = n.start_position();
    Location {
        line: p.row + 1,
        column: p.column + 1,
        byte_start: n.start_byte(),
        byte_end: n.end_byte(),
    }
}
fn field<'a>(n: Node<'a>, k: &str) -> Option<Node<'a>> {
    n.child_by_field_name(k)
}
fn kids(n: Node<'_>) -> Vec<Node<'_>> {
    let mut c = n.walk();
    n.named_children(&mut c).collect()
}
fn args(n: Node<'_>) -> Vec<Node<'_>> {
    field(n, "arguments").map(kids).unwrap_or_default()
}
fn constant_return_function(n: Node<'_>) -> bool {
    if !matches!(
        n.kind(),
        "function_definition" | "function_declaration" | "function_expression" | "arrow_function"
    ) || field(n, "return_type").is_some()
    {
        return false;
    }
    let plain_params = if let Some(p) = field(n, "parameters") {
        kids(p).iter().all(|arg| arg.kind() == "identifier")
    } else {
        field(n, "parameter").is_some_and(|p| p.kind() == "identifier")
    };
    if !plain_params {
        return false;
    }
    let Some(body) = field(n, "body") else {
        return false;
    };
    let expression = if matches!(body.kind(), "block" | "statement_block") {
        let statements = kids(body);
        let [ret] = statements.as_slice() else {
            return false;
        };
        if ret.kind() != "return_statement" || ret.named_child_count() != 1 {
            return false;
        }
        ret.named_child(0)
    } else if n.kind() == "arrow_function" {
        Some(body)
    } else {
        None
    };
    expression.is_some_and(|expr| {
        matches!(
            expr.kind(),
            "true" | "false" | "none" | "null" | "number" | "integer" | "float"
        )
    })
}
fn literal(s: &str) -> Option<String> {
    crate::deobfuscate::parse_string_literal(s)
}
fn merge(v: &mut Value, x: &Value) {
    for p in &x.sensitive {
        if v.sensitive.len() < 16 && !v.sensitive.contains(p) {
            v.sensitive.push(p.clone());
        }
    }
    for p in &x.remote {
        if v.remote.len() < 16 && !v.remote.contains(p) {
            v.remote.push(p.clone());
        }
    }
    for h in &x.hosts {
        if v.hosts.len() < 8 && !v.hosts.contains(h) {
            v.hosts.push(h.clone());
        }
    }
}
fn parse_int_text(raw: &str) -> Option<i64> {
    let t = raw.trim();
    if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        i64::from_str_radix(h, 16).ok()
    } else if let Some(b) = t.strip_prefix("0b").or_else(|| t.strip_prefix("0B")) {
        i64::from_str_radix(b, 2).ok()
    } else {
        t.parse::<i64>().ok()
    }
}

fn eval_int_list(n: Node<'_>, s: &str, e: &Env, d: usize, fuel: &Cell<usize>) -> Option<Vec<i64>> {
    if !matches!(n.kind(), "list" | "tuple" | "array") {
        return value(n, s, e, d + 1, fuel).int_items;
    }
    let ch = kids(n);
    if ch.len() > 512 {
        return None;
    }
    ch.into_iter()
        .map(|k| value(k, s, e, d + 1, fuel).const_int)
        .collect()
}

fn eval_char_expr(expr: Node<'_>, var_name: &str, val: i64, s: &str) -> Option<String> {
    // Support chr(x), chr(x ^ K), chr(x + K), chr(x - K), String.fromCharCode(...)
    match expr.kind() {
        "call" | "call_expression" => {
            let f = field(expr, "function")?;
            let fname = text(f, s);
            if !matches!(
                fname,
                "chr" | "String.fromCharCode" | "String.fromCodePoint"
            ) {
                return None;
            }
            let arg = args(expr).into_iter().next()?;
            let code = eval_simple_int(arg, var_name, val, s)?;
            let cp = u32::try_from(code).ok()?;
            char::from_u32(cp).map(|c| c.to_string())
        }
        _ => None,
    }
}

fn eval_simple_int(n: Node<'_>, var_name: &str, val: i64, s: &str) -> Option<i64> {
    match n.kind() {
        "identifier" if text(n, s) == var_name => Some(val),
        "integer" | "number" => parse_int_text(text(n, s)),
        "parenthesized_expression" => eval_simple_int(n.named_child(0)?, var_name, val, s),
        "binary_operator" | "binary_expression" => {
            let l = eval_simple_int(field(n, "left")?, var_name, val, s)?;
            let r = eval_simple_int(field(n, "right")?, var_name, val, s)?;
            let op = s
                .get(field(n, "left")?.end_byte()..field(n, "right")?.start_byte())?
                .trim();
            match op {
                "^" => Some(l ^ r),
                "+" => l.checked_add(r),
                "-" => l.checked_sub(r),
                "*" => l.checked_mul(r),
                "&" => Some(l & r),
                "|" => Some(l | r),
                _ => None,
            }
        }
        _ => None,
    }
}

fn value(n: Node<'_>, s: &str, e: &Env, d: usize, fuel: &Cell<usize>) -> Value {
    if d > 32 || fuel.get() == 0 {
        fuel.set(0);
        return Value::default();
    }
    fuel.set(fuel.get() - 1);
    let sub = |x| value(x, s, e, d + 1, fuel);
    let mut v = Value::default();
    match n.kind() {
        "identifier" | "property_identifier" | "dotted_name" | "shorthand_property_identifier" => {
            let t = text(n, s);
            if t.len() > 1024 {
                fuel.set(0);
                return Value::default();
            }
            return e.get(t).cloned().unwrap_or_else(|| Value {
                path: Some(t.into()),
                ..Default::default()
            });
        }
        "integer" | "number" => {
            v.const_int = parse_int_text(text(n, s));
        }
        "string" => {
            let ch = kids(n);
            if ch.iter().any(|k| k.kind() == "interpolation") {
                let mut out = String::new();
                let mut prefix = String::new();
                let mut seen_interp = false;
                let mut ok = true;
                for k in ch {
                    match k.kind() {
                        "string_content" => {
                            let part = text(k, s);
                            if !seen_interp && prefix.len().saturating_add(part.len()) <= 4096 {
                                prefix.push_str(part);
                            }
                            if out.len().saturating_add(part.len()) <= 65536 {
                                out.push_str(part);
                            } else {
                                ok = false;
                            }
                        }
                        "interpolation" => {
                            seen_interp = true;
                            if let Some(expr) = k.named_child(0) {
                                let val = sub(expr);
                                merge(&mut v, &val);
                                if let Some(c) = val.constant {
                                    if out.len().saturating_add(c.len()) <= 65536 {
                                        out.push_str(&c);
                                    } else {
                                        ok = false;
                                    }
                                } else {
                                    ok = false;
                                }
                            } else {
                                ok = false;
                            }
                        }
                        _ => {}
                    }
                }
                if ok {
                    v.constant = Some(out);
                } else if let Some(h) = crate::grants::prefix_network_host(&prefix) {
                    if v.hosts.len() < 8 && !v.hosts.contains(&h) {
                        v.hosts.push(h);
                    }
                }
            } else {
                v.constant = literal(text(n, s)).filter(|x| x.len() <= MAX_BYTES);
            }
            if let Some(h) = v.constant.as_deref().and_then(crate::grants::network_host) {
                if v.hosts.len() < 8 && !v.hosts.contains(&h) {
                    v.hosts.push(h);
                }
            }
        }
        "template_string" => {
            let raw = text(n, s);
            if !raw.contains('\\') && raw.starts_with('`') && raw.ends_with('`') {
                let mut out = String::new();
                let mut cursor = n.start_byte() + 1;
                let mut ok = true;
                let mut first_prefix: Option<&str> = None;
                for k in kids(n)
                    .into_iter()
                    .filter(|k| k.kind() == "template_substitution")
                {
                    let Some(before) = s.get(cursor..k.start_byte()) else {
                        ok = false;
                        break;
                    };
                    if first_prefix.is_none() {
                        first_prefix = Some(before);
                    }
                    let Some(expr) = k.named_child(0) else {
                        ok = false;
                        break;
                    };
                    let val = sub(expr);
                    merge(&mut v, &val);
                    let Some(c) = val.constant else {
                        ok = false;
                        break;
                    };
                    if out
                        .len()
                        .saturating_add(before.len())
                        .saturating_add(c.len())
                        > 65536
                    {
                        ok = false;
                        break;
                    }
                    out.push_str(before);
                    out.push_str(&c);
                    cursor = k.end_byte();
                }
                if ok {
                    if let Some(tail) = s.get(cursor..n.end_byte() - 1) {
                        if out.len() + tail.len() <= 65536 {
                            out.push_str(tail);
                            v.constant = Some(out);
                        }
                    }
                } else if let Some(h) = first_prefix.and_then(crate::grants::prefix_network_host) {
                    if v.hosts.len() < 8 && !v.hosts.contains(&h) {
                        v.hosts.push(h);
                    }
                }
            }
            if let Some(h) = v.constant.as_deref().and_then(crate::grants::network_host) {
                if v.hosts.len() < 8 && !v.hosts.contains(&h) {
                    v.hosts.push(h);
                }
            }
            for k in kids(n) {
                merge(&mut v, &sub(k));
            }
        }
        "concatenated_string" => {
            let mut joined = String::new();
            let mut valid = true;
            for k in kids(n) {
                let a = sub(k);
                if let Some(c) = a.constant {
                    if joined.len().saturating_add(c.len()) > MAX_BYTES {
                        valid = false;
                        break;
                    }
                    joined.push_str(&c);
                } else {
                    valid = false;
                    break;
                }
            }
            if valid {
                v.constant = Some(joined);
            }
        }
        "parenthesized_expression" | "keyword_argument" => {
            if let Some(x) = field(n, "value").or_else(|| n.named_child(0)) {
                return sub(x);
            }
        }
        "attribute" | "member_expression" | "subscript" | "subscript_expression" => {
            let obj = field(n, "object").or_else(|| field(n, "value"));
            let prop = field(n, "attribute")
                .or_else(|| field(n, "property"))
                .or_else(|| field(n, "subscript"))
                .or_else(|| field(n, "index"));
            if let (Some(a), Some(b)) = (obj, prop) {
                let av = sub(a);
                let bv = sub(b);
                merge(&mut v, &av);
                // Python slice reversal idiom: s[::-1]
                if n.kind() == "subscript" && b.kind() == "slice" && text(b, s).trim() == "::-1" {
                    v.constant = av.constant.as_deref().map(crate::deobfuscate::reverse_str);
                }
                let key = if matches!(n.kind(), "attribute" | "member_expression") {
                    Some(text(b, s).to_string())
                } else {
                    bv.constant
                };
                v.path = if av.path.as_deref().is_some_and(|p| {
                    matches!(
                        p,
                        "globals"
                            | "locals"
                            | "vars"
                            | "builtins.__dict__"
                            | "globalThis"
                            | "window"
                    )
                }) {
                    key.filter(|k| k.len() <= 1024)
                } else {
                    av.path
                        .zip(key.clone())
                        .filter(|(a, b)| a.len() + b.len() <= 1024)
                        .map(|(a, b)| format!("{a}.{b}"))
                        .or_else(|| {
                            if !v.sensitive.is_empty() || !v.remote.is_empty() {
                                key.map(|k| format!("<value>.{k}"))
                            } else {
                                None
                            }
                        })
                };
                if let Some(full) = &v.path {
                    if let Some(bound) = e.get(full) {
                        return bound.clone();
                    }
                }
            }
        }
        "binary_operator" | "binary_expression" => {
            if let (Some(a), Some(b)) = (field(n, "left"), field(n, "right")) {
                let av = sub(a);
                let bv = sub(b);
                merge(&mut v, &av);
                merge(&mut v, &bv);
                let op = s.get(a.end_byte()..b.start_byte()).unwrap_or("").trim();
                if op == "+" {
                    v.constant = av
                        .constant
                        .zip(bv.constant)
                        .and_then(|(a, b)| (a.len() + b.len() <= crate::MAX_BYTES).then(|| a + &b));
                    if let (Some(ai), Some(bi)) = (av.const_int, bv.const_int) {
                        v.const_int = ai.checked_add(bi);
                    }
                } else if op == "^" {
                    if let (Some(ai), Some(bi)) = (av.const_int, bv.const_int) {
                        v.const_int = Some(ai ^ bi);
                    }
                } else if op == "%" {
                    if let Some(tmpl) = av.constant {
                        let count = tmpl.matches("%s").count();
                        if count == 1 {
                            if let Some(arg) = bv.constant {
                                let res = tmpl.replacen("%s", &arg, 1);
                                if res.len() <= 65536 {
                                    v.constant = Some(res);
                                }
                            }
                        } else if count > 1 && b.kind() == "tuple" {
                            let parts = kids(b);
                            if parts.len() == count && parts.len() <= 16 {
                                let mut res = tmpl;
                                let mut ok = true;
                                for part in parts {
                                    if let Some(arg) = sub(part).constant {
                                        if res.len().saturating_add(arg.len()) <= 65536 {
                                            res = res.replacen("%s", &arg, 1);
                                        } else {
                                            ok = false;
                                            break;
                                        }
                                    } else {
                                        ok = false;
                                        break;
                                    }
                                }
                                if ok {
                                    v.constant = Some(res);
                                }
                            }
                        }
                    }
                }
                if let Some(h) = v.constant.as_deref().and_then(crate::grants::network_host) {
                    if v.hosts.len() < 8 && !v.hosts.contains(&h) {
                        v.hosts.push(h);
                    }
                }
            }
        }
        "conditional_expression" | "ternary_expression" => {
            let ch = kids(n);
            for k in &ch {
                merge(&mut v, &sub(*k));
            }
            let a = field(n, "consequence")
                .or_else(|| ch.first().copied())
                .map(sub);
            let b = field(n, "alternative")
                .or_else(|| ch.get(2).copied())
                .map(sub);
            if let (Some(av), Some(bv)) = (a, b) {
                if av.constant == bv.constant {
                    v.constant = av.constant;
                }
                if av.path == bv.path {
                    v.path = av.path;
                }
            }
        }
        "list_comprehension" => {
            let ch = kids(n);
            for k in &ch {
                merge(&mut v, &sub(*k));
            }
            if let (Some(body), Some(clause)) = (
                field(n, "body").or_else(|| ch.first().copied()),
                ch.iter().find(|k| k.kind() == "for_in_clause"),
            ) {
                if let (Some(var_node), Some(iter_node)) =
                    (field(*clause, "left"), field(*clause, "right"))
                {
                    if var_node.kind() == "identifier" {
                        if let Some(nums) = eval_int_list(iter_node, s, e, d, fuel) {
                            let var_name = text(var_node, s);
                            if let Some(items) = nums
                                .into_iter()
                                .map(|val| eval_char_expr(body, var_name, val, s))
                                .collect::<Option<Vec<_>>>()
                            {
                                v.items = Some(items);
                            }
                        }
                    }
                }
            }
        }
        "call" | "call_expression" | "new_expression" => {
            if let Some(v) = e.get(&call_key(n)) {
                return v.clone();
            }
            let f = field(n, "function")
                .or_else(|| field(n, "constructor"))
                .map(sub)
                .unwrap_or_default();
            let p = f.path.as_deref().unwrap_or("");
            let av: Vec<_> = args(n).into_iter().map(sub).collect();
            if sensitive_source(p)
                || rpc_call(p)
                    && av
                        .first()
                        .and_then(|x| x.rpc_method.as_deref())
                        .is_some_and(rpc_sensitive)
            {
                v.sensitive.push(loc(n));
            }
            if network_sink(p) {
                v.remote.push(loc(n));
            }
            if is_open(p) {
                if let Some(arg0) = av.first().and_then(|a| a.constant.as_deref()) {
                    if secret_path(arg0) {
                        v.sensitive.push(loc(n));
                    }
                    let lower = arg0.to_ascii_lowercase();
                    if [
                        ".py", ".pyc", ".plugin", ".inu.js", ".dex", ".so", ".apk", ".jar",
                    ]
                    .iter()
                    .any(|ext| lower.ends_with(ext))
                    {
                        v.path = Some("codefile".into());
                    }
                }
            }
            if taint_pass_through(p)
                || matches!(
                    last(p),
                    "read"
                        | "read_text"
                        | "read_bytes"
                        | "json"
                        | "text"
                        | "encode"
                        | "decode"
                        | "getText"
                        | "toString"
                )
            {
                merge(&mut v, &f);
                for a in &av {
                    merge(&mut v, a);
                }
            }
            if matches!(p, "getattr" | "builtins.getattr") {
                if let [a, b, ..] = &av[..] {
                    v.path = a
                        .path
                        .clone()
                        .zip(b.constant.clone())
                        .filter(|(a, b)| a.len() + b.len() <= 1024)
                        .map(|(a, b)| format!("{a}.{b}"));
                }
            }
            if matches!(last(p), "find_class" | "jclass" | "cls")
                || matches!(
                    p,
                    "__import__" | "builtins.__import__" | "importlib.import_module"
                )
            {
                v.path = av
                    .first()
                    .and_then(|a| a.constant.clone())
                    .filter(|x| x.len() <= 1024);
            }
            if matches!(
                p,
                "globals" | "locals" | "vars" | "builtins.globals" | "builtins.locals"
            ) {
                v.path = Some(last(p).to_owned());
            }
            if p == "inu.account" || p == "inu.accounts" {
                v.path = Some("inu.account".into());
            }
            if matches!(
                p,
                "requests.Session"
                    | "requests.session"
                    | "httpx.Client"
                    | "httpx.AsyncClient"
                    | "aiohttp.ClientSession"
                    | "http.client.HTTPConnection"
                    | "http.client.HTTPSConnection"
                    | "urllib3.PoolManager"
                    | "urllib3.HTTPConnectionPool"
                    | "urllib3.HTTPSConnectionPool"
                    | "socket.socket"
                    | "socket.create_connection"
                    | "client_utils.get_user_config"
                    | "client_utils.get_connections_manager"
                    | "client_utils.get_messages_controller"
                    | "client_utils.get_messages_storage"
            ) {
                let mapped = match p {
                    "client_utils.get_user_config" => "org.telegram.messenger.UserConfig",
                    "client_utils.get_connections_manager" => {
                        "org.telegram.tgnet.ConnectionsManager"
                    }
                    "client_utils.get_messages_controller" => {
                        "org.telegram.messenger.MessagesController"
                    }
                    "client_utils.get_messages_storage" => "org.telegram.messenger.MessagesStorage",
                    _ => p,
                };
                v.path = Some(mapped.into());
            }
            if matches!(p, "atob" | "globalThis.atob") && av.len() == 1 {
                if let Some(c) = av[0].constant.as_ref().filter(|c| c.len() <= 65536) {
                    v.constant = crate::deobfuscate::decode_base64(c.as_bytes())
                        .filter(|b| b.is_ascii())
                        .and_then(|b| String::from_utf8(b).ok());
                }
            }
            if matches!(
                p,
                "base64.b64decode"
                    | "base64.urlsafe_b64decode"
                    | "base64.b32decode"
                    | "base64.b85decode"
                    | "bytes.fromhex"
                    | "binascii.unhexlify"
                    | "binascii.a2b_base64"
            ) && !av.is_empty()
            {
                if let Some(c) = av[0].constant.as_ref().filter(|c| c.len() <= 65536) {
                    let decoded = match p {
                        "bytes.fromhex" | "binascii.unhexlify" => {
                            crate::deobfuscate::decode_hex(c.as_bytes())
                        }
                        "base64.b32decode" => crate::deobfuscate::decode_base32(c.as_bytes()),
                        "base64.b85decode" => crate::deobfuscate::decode_base85(c.as_bytes()),
                        _ => crate::deobfuscate::decode_base64(c.as_bytes()),
                    };
                    v.constant = decoded.and_then(|b| String::from_utf8(b).ok());
                }
            }
            if p == "Buffer.from" && av.len() >= 2 {
                if let (Some(c), Some(enc)) = (av[0].constant.as_deref(), av[1].constant.as_deref())
                {
                    let decoded = match enc.to_ascii_lowercase().as_str() {
                        "base64" | "base64url" => crate::deobfuscate::decode_base64(c.as_bytes()),
                        "hex" => crate::deobfuscate::decode_hex(c.as_bytes()),
                        _ => None,
                    };
                    v.constant = decoded.and_then(|b| String::from_utf8(b).ok());
                }
            }
            if matches!(
                p,
                "decodeURIComponent"
                    | "decodeURI"
                    | "urllib.parse.unquote"
                    | "urllib.parse.unquote_plus"
            ) && !av.is_empty()
            {
                if let Some(c) = av[0].constant.as_deref() {
                    v.constant = crate::deobfuscate::decode_url(c);
                }
            }
            if p == "codecs.decode" && av.len() >= 2 {
                if let (Some(c), Some(enc)) = (av[0].constant.as_deref(), av[1].constant.as_deref())
                {
                    if matches!(enc.to_ascii_lowercase().as_str(), "rot_13" | "rot13") {
                        v.constant = Some(crate::deobfuscate::decode_rot13(c));
                    }
                }
            }
            if matches!(p, "bytes" | "bytearray") && av.len() == 1 {
                if let Some(first_arg) = args(n).into_iter().next() {
                    if matches!(first_arg.kind(), "list" | "tuple") {
                        let elems = kids(first_arg);
                        if elems.len() <= 4096 {
                            let bytes_opt: Option<Vec<u8>> = elems
                                .into_iter()
                                .map(|el| {
                                    let t = text(el, s).trim();
                                    let val = if let Some(h) =
                                        t.strip_prefix("0x").or_else(|| t.strip_prefix("0X"))
                                    {
                                        u32::from_str_radix(h, 16).ok()
                                    } else {
                                        t.parse::<u32>().ok()
                                    }?;
                                    u8::try_from(val).ok()
                                })
                                .collect();
                            if let Some(bytes) = bytes_opt {
                                v.constant = String::from_utf8(bytes).ok();
                            }
                        }
                    }
                }
            }
            if matches!(
                p,
                "zlib.decompress" | "gzip.decompress" | "bz2.decompress" | "lzma.decompress"
            ) && !av.is_empty()
            {
                if let Some(c) = av[0].constant.as_ref() {
                    let kind = match p {
                        "zlib.decompress" => {
                            let raw = args(n)
                                .get(1)
                                .map(|x| text(*x, s).trim().starts_with('-'))
                                .unwrap_or(false);
                            if raw {
                                crate::deobfuscate::CompressionKind::RawDeflate
                            } else {
                                crate::deobfuscate::CompressionKind::Zlib
                            }
                        }
                        "gzip.decompress" => crate::deobfuscate::CompressionKind::Gzip,
                        "bz2.decompress" => crate::deobfuscate::CompressionKind::Bzip2,
                        _ => crate::deobfuscate::CompressionKind::Xz,
                    };
                    if let Ok((out, _)) =
                        crate::deobfuscate::decompress_bounded(kind, c.as_bytes(), 512 * 1024)
                    {
                        v.constant = String::from_utf8(out).ok();
                    }
                }
            }
            let method_name = field(n, "function").and_then(|fun| {
                field(fun, "attribute")
                    .or_else(|| field(fun, "property"))
                    .map(|a| text(a, s))
            });
            if (matches!(last(p), "decode") || method_name == Some("decode")) && av.len() <= 1 {
                if let Some(obj) = field(n, "function").and_then(|f| field(f, "object")) {
                    let ov = sub(obj);
                    if let Some(c) = ov.constant {
                        v.constant = Some(c);
                    }
                }
            }
            if (matches!(last(p), "split") || method_name == Some("split")) && av.len() <= 1 {
                if let Some(obj) = field(n, "function").and_then(|f| field(f, "object")) {
                    if let Some(c) = sub(obj).constant {
                        let sep = av
                            .first()
                            .and_then(|a| a.constant.as_deref())
                            .unwrap_or(" ");
                        let parts: Vec<String> = if sep.is_empty() {
                            c.chars().take(257).map(|ch| ch.to_string()).collect()
                        } else {
                            c.split(sep).take(257).map(str::to_owned).collect()
                        };
                        if parts.len() <= 256 {
                            v.items = Some(parts);
                        }
                    }
                }
            }
            if (matches!(last(p), "reverse") || method_name == Some("reverse")) && av.is_empty() {
                if let Some(obj) = field(n, "function").and_then(|f| field(f, "object")) {
                    let ov = sub(obj);
                    if let Some(mut its) = ov.items {
                        its.reverse();
                        v.items = Some(its);
                    }
                    if let Some(c) = ov.constant {
                        v.constant = Some(crate::deobfuscate::reverse_str(&c));
                    }
                }
            }
            if matches!(
                method_name,
                Some("call" | "callStatic" | "getStaticField" | "getField")
            ) {
                if let (Some(obj), Some(m)) = (
                    field(n, "function").and_then(|f| field(f, "object")),
                    av.first().and_then(|a| a.constant.as_deref()),
                ) {
                    if let Some(op) = sub(obj).path.filter(|op| op.len() + m.len() <= 1024) {
                        let resolved = format!("{op}.{m}");
                        if sensitive_source(&resolved) {
                            v.sensitive.push(loc(n));
                        }
                        if network_sink(&resolved) {
                            v.remote.push(loc(n));
                        }
                        v.path = Some(resolved);
                    }
                }
            }
            if method_name == Some("format") && !av.is_empty() {
                if let Some(obj) = field(n, "function").and_then(|f| field(f, "object")) {
                    let ov = sub(obj);
                    merge(&mut v, &ov);
                    for a in &av {
                        merge(&mut v, a);
                    }
                    if let Some(mut tmpl) = ov.constant {
                        if tmpl.matches("{}").count() == av.len() {
                            let mut ok = true;
                            for a in &av {
                                if let Some(c) = &a.constant {
                                    if tmpl.len() + c.len() <= 65536 {
                                        tmpl = tmpl.replacen("{}", c, 1);
                                    } else {
                                        ok = false;
                                        break;
                                    }
                                } else {
                                    ok = false;
                                    break;
                                }
                            }
                            if ok {
                                v.constant = Some(tmpl);
                            }
                        }
                    }
                }
            }
            if method_name == Some("map") && args(n).len() == 1 {
                if let (Some(obj), Some(cb)) = (
                    field(n, "function").and_then(|f| field(f, "object")),
                    args(n).into_iter().next(),
                ) {
                    if cb.kind() == "arrow_function" {
                        if let (Some(params), Some(body), Some(nums)) = (
                            field(cb, "parameters").or_else(|| field(cb, "parameter")),
                            field(cb, "body"),
                            eval_int_list(obj, s, e, d, fuel),
                        ) {
                            let param_name = if params.kind() == "identifier" {
                                Some(text(params, s))
                            } else {
                                kids(params)
                                    .into_iter()
                                    .next()
                                    .filter(|p| p.kind() == "identifier")
                                    .map(|p| text(p, s))
                            };
                            if let Some(vn) = param_name {
                                if let Some(items) = nums
                                    .into_iter()
                                    .map(|val| eval_char_expr(body, vn, val, s))
                                    .collect::<Option<Vec<_>>>()
                                {
                                    v.items = Some(items);
                                }
                            }
                        }
                    }
                }
            }

            if matches!(p, "chr" | "String.fromCharCode" | "String.fromCodePoint") {
                let nodes = args(n);
                if nodes.len() <= 256 && (p != "chr" || nodes.len() == 1) {
                    v.constant = nodes
                        .into_iter()
                        .map(|node| {
                            let num = sub(node)
                                .const_int
                                .and_then(|n| u32::try_from(n).ok())
                                .or_else(|| {
                                    let t = text(node, s);
                                    if let Some(x) =
                                        t.strip_prefix("0x").or_else(|| t.strip_prefix("0X"))
                                    {
                                        u32::from_str_radix(x, 16).ok()
                                    } else {
                                        t.parse::<u32>().ok()
                                    }
                                })?;
                            if p == "String.fromCharCode" && num > 65535 {
                                return None;
                            }
                            char::from_u32(num)
                        })
                        .collect::<Option<String>>();
                }
            }
            if let Some((fun, obj)) =
                field(n, "function").and_then(|f| field(f, "object").map(|obj| (f, obj)))
            {
                if matches!(last(p), "join")
                    || field(fun, "attribute")
                        .or_else(|| field(fun, "property"))
                        .is_some_and(|a| text(a, s) == "join")
                {
                    let nodes = args(n);
                    let js_sep = if nodes.is_empty() {
                        Some(",".to_owned())
                    } else if nodes.len() == 1 {
                        sub(nodes[0]).constant
                    } else {
                        None
                    };
                    let (seq, seq_items, sep) = if matches!(obj.kind(), "array" | "list" | "tuple")
                    {
                        (Some(obj), None, js_sep)
                    } else {
                        let obj_val = sub(obj);
                        if obj_val.items.is_some() {
                            (None, obj_val.items, js_sep)
                        } else {
                            let arg0 = nodes.first().copied().filter(|_| nodes.len() == 1);
                            let its = arg0.and_then(|x| sub(x).items);
                            (arg0, its, obj_val.constant)
                        }
                    };
                    if let (Some(items), Some(sep)) = (seq_items, sep.as_deref()) {
                        let out = items.join(sep);
                        if out.len() <= 65536 {
                            v.constant = Some(out);
                        }
                    } else if let (Some(seq), Some(sep)) = (seq, sep) {
                        if matches!(seq.kind(), "array" | "list" | "tuple") {
                            let parts = kids(seq);
                            if parts.len() <= 256 {
                                let mut out = String::new();
                                let mut ok = true;
                                for (i, k) in parts.into_iter().enumerate() {
                                    if let Some(c) = sub(k).constant {
                                        if out
                                            .len()
                                            .saturating_add(c.len())
                                            .saturating_add(sep.len())
                                            > 65536
                                        {
                                            ok = false;
                                            break;
                                        }
                                        if i > 0 {
                                            out.push_str(&sep);
                                        }
                                        out.push_str(&c);
                                    } else {
                                        ok = false;
                                        break;
                                    }
                                }
                                if ok {
                                    v.constant = Some(out);
                                }
                            }
                        }
                    }
                }
            }
            if matches!(p, "str" | "String") {
                v.constant = av.first().and_then(|a| a.constant.clone());
            }
            if let Some(h) = v.constant.as_deref().and_then(crate::grants::network_host) {
                if v.hosts.len() < 8 && !v.hosts.contains(&h) {
                    v.hosts.push(h);
                }
            }
        }
        "pair" => {
            if let Some(x) = field(n, "value") {
                merge(&mut v, &sub(x));
            }
        }
        "object" => {
            let mut seen_method = false;
            let mut uncertain = false;
            for k in kids(n) {
                merge(&mut v, &sub(k));
                if k.kind() == "spread_element" {
                    uncertain = true;
                }
                if k.kind() == "pair" {
                    if let (Some(key), Some(val)) = (field(k, "key"), field(k, "value")) {
                        if key.kind() == "computed_property_name" {
                            uncertain = true;
                        }
                        if text(key, s) == "_" || literal(text(key, s)).as_deref() == Some("_") {
                            if seen_method {
                                uncertain = true;
                            }
                            seen_method = true;
                            v.rpc_method = sub(val).constant.filter(|x| x.len() <= 128);
                        }
                    }
                }
            }
            if uncertain {
                v.rpc_method = None;
            }
        }
        "named_expression" => {
            if let Some(val) = field(n, "value") {
                return sub(val);
            }
        }
        "array"
        | "list"
        | "tuple"
        | "dictionary"
        | "await_expression"
        | "await"
        | "template_substitution"
        | "interpolation"
        | "formatted_string" => {
            for k in kids(n) {
                merge(&mut v, &sub(k));
            }
        }
        _ => {}
    }
    v
}
struct FindingSpec<'a> {
    rule: &'a str,
    severity: Severity,
    confidence: Confidence,
    category: &'a str,
    symbol: &'a str,
    message: &'a str,
    origins: Vec<Location>,
}

fn sev_rank(s: Severity) -> u8 {
    match s {
        Severity::Info => 0,
        Severity::Caution => 1,
        Severity::Danger => 2,
        Severity::Critical => 3,
    }
}

fn finding(r: &mut Report, path: &str, n: Node<'_>, spec: FindingSpec<'_>) {
    if r.findings.iter().any(|f| {
        f.artifact == path && f.rule == spec.rule && f.location.byte_start == n.start_byte()
    }) {
        return;
    }
    if r.findings.len() >= 512 {
        r.limit("finding_limit");
        let incoming = sev_rank(spec.severity);
        // Never allow noisy Info/Caution findings to crowd out Critical/Danger threats.
        let evict_idx = r
            .findings
            .iter()
            .enumerate()
            .filter(|(_, f)| sev_rank(f.severity) < incoming)
            .min_by_key(|(_, f)| sev_rank(f.severity))
            .map(|(i, _)| i);
        let Some(idx) = evict_idx else {
            return;
        };
        r.findings.remove(idx);
    }
    r.findings.push(Finding {
        rule: spec.rule.into(),
        severity: spec.severity,
        confidence: spec.confidence,
        category: spec.category.into(),
        symbol: spec.symbol.chars().take(256).collect(),
        message: spec.message.into(),
        location: loc(n),
        origins: spec.origins,
        artifact: path.into(),
    });
}
fn imports(n: Node<'_>, s: &str, e: &mut Env) {
    let m = field(n, "module_name");
    for ch in kids(n) {
        if Some(ch) == m {
            continue;
        }
        let (name, alias) = if ch.kind() == "aliased_import" {
            (field(ch, "name"), field(ch, "alias"))
        } else if matches!(ch.kind(), "identifier" | "dotted_name") {
            (Some(ch), Some(ch))
        } else {
            continue;
        };
        if let (Some(a), Some(b)) = (name, alias) {
            let name = text(a, s);
            if name.len() > 1024 || e.len() >= 512 {
                continue;
            }
            let full = m.map_or_else(|| name.into(), |m| format!("{}.{}", text(m, s), name));
            let alias = if m.is_none() && a == b {
                name.split('.').next().unwrap_or(name)
            } else {
                text(b, s)
            };
            let full = if m.is_none() && a == b {
                alias.into()
            } else {
                full
            };
            if alias.len() <= 1024 && full.len() <= 1024 {
                e.insert(
                    alias.into(),
                    Value {
                        path: Some(full),
                        ..Default::default()
                    },
                );
            }
        }
    }
}
struct Walker<'a, 'b> {
    root: Node<'a>,
    functions: BTreeMap<String, (usize, usize)>,
    class_methods: BTreeMap<String, (usize, usize)>,
    current_class: Option<String>,
    active: BTreeSet<usize>,
    call_budget: usize,
    fuel: Cell<usize>,
    grants: crate::grants::Grants,
    s: &'a str,
    path: &'a str,
    r: &'b mut Report,
    payloads: &'b mut Vec<(String, Vec<u8>)>,
}
impl Walker<'_, '_> {
    fn walk(&mut self, n: Node<'_>, e: &mut Env, d: usize) {
        let outer = self.r.line;
        if self.path == "root" {
            self.r.line = n.start_position().row + 1;
        }
        self.visit(n, e, d);
        self.r.line = outer;
    }
    // entiny: reads the sandbox keeps on the device are worth naming, not warning about.
    fn read_severity(&self) -> Severity {
        if self.grants.contained {
            Severity::Info
        } else {
            Severity::Caution
        }
    }
    fn visit(&mut self, n: Node<'_>, e: &mut Env, d: usize) {
        self.r.nodes_visited += 1;
        if self.fuel.get() == 0 {
            self.r.limit("expression_budget");
            return;
        }
        if self.r.nodes_visited > 200_000 || d > 128 {
            self.r.limit("ast_budget");
            return;
        }
        let k = n.kind();
        if matches!(
            k,
            "function_definition"
                | "function_declaration"
                | "function_expression"
                | "arrow_function"
                | "lambda"
                | "method_definition"
        ) && !constant_return_function(n)
        {
            self.r.limit("interprocedural_flow_not_resolved");
        }
        if k == "comment" {
            self.extract_comment(n);
            return;
        }
        if k == "string" {
            if let Some(s) = literal(text(n, self.s)) {
                self.queue_encoded_literal(n, s);
            }
        }
        if k == "concatenated_string" {
            if let Some(s) = value(n, self.s, e, 0, &self.fuel).constant {
                if self.queue_encoded_literal(n, s) {
                    return;
                }
            }
        }
        if matches!(k, "import_statement" | "import_from_statement") {
            imports(n, self.s, e);
            if e.len() >= 512 {
                self.r.limit("binding_limit");
            }
            return;
        }
        if matches!(
            k,
            "assignment" | "assignment_expression" | "variable_declarator"
        ) {
            let left = field(n, "left").or_else(|| field(n, "name"));
            let right = field(n, "right").or_else(|| field(n, "value"));
            if let (Some(a), Some(b)) = (left, right) {
                self.walk(b, e, d + 1);
                let mut v = value(b, self.s, e, 0, &self.fuel);
                if v.constant.as_ref().is_some_and(|s| s.len() > 65536) {
                    v.constant = None;
                    self.r.limit("constant_binding_size");
                }
                if a.kind() == "identifier" {
                    let key_name = text(a, self.s);
                    if matches!(b.kind(), "arrow_function" | "function_expression")
                        && self.functions.contains_key(key_name)
                    {
                        v.path = Some("\0fn".into());
                    }
                    if e.len() < 512 || e.contains_key(key_name) {
                        bind(e, key_name, v, self.r);
                    } else {
                        self.r.limit("binding_limit");
                    }
                } else if a.kind() == "object_pattern" {
                    for ch in kids(a) {
                        let (key, target) = if ch.kind() == "pair_pattern" {
                            (field(ch, "key"), field(ch, "value"))
                        } else if ch.kind() == "shorthand_property_identifier_pattern" {
                            (Some(ch), Some(ch))
                        } else {
                            self.r.limit("destructuring_not_resolved");
                            continue;
                        };
                        if let (Some(key), Some(target)) = (key, target) {
                            if e.len() >= 512
                                || !matches!(
                                    target.kind(),
                                    "identifier" | "shorthand_property_identifier_pattern"
                                )
                            {
                                self.r.limit("destructuring_not_resolved");
                                continue;
                            }
                            let mut item = v.clone();
                            item.constant = None;
                            item.path = v
                                .path
                                .as_ref()
                                .map(|p| format!("{p}.{}", text(key, self.s)));
                            bind(e, text(target, self.s), item, self.r);
                        }
                    }
                } else if matches!(a.kind(), "array_pattern" | "tuple_pattern" | "pattern_list") {
                    for ch in kids(a).into_iter().take(32) {
                        if e.len() >= 512 || ch.kind() != "identifier" {
                            self.r.limit("destructuring_not_resolved");
                            continue;
                        }
                        let mut item = v.clone();
                        item.constant = None;
                        item.path = None;
                        bind(e, text(ch, self.s), item, self.r);
                    }
                } else {
                    let p = value(a, self.s, e, 0, &self.fuel).path.unwrap_or_default();
                    if p.starts_with("self.") || p.starts_with("this.") {
                        bind(e, &p, v, self.r);
                    } else {
                        self.r.limit("nonlocal_assignment_not_resolved");
                        let sys_mod_sub = a.kind() == "subscript"
                            && field(a, "value")
                                .and_then(|o| value(o, self.s, e, 0, &self.fuel).path)
                                .as_deref()
                                == Some("sys.modules");
                        if p.starts_with("sys.modules.") || sys_mod_sub {
                            let sym = if p.starts_with("sys.modules.") {
                                p.as_str()
                            } else {
                                "sys.modules"
                            };
                            self.emit(
                                n,
                                FindingSpec {
                                    rule: "module-mutation",
                                    severity: Severity::Danger,
                                    confidence: Confidence::Direct,
                                    category: "app",
                                    symbol: sym,
                                    message: "Mutation of Python module registry",
                                    origins: vec![],
                                },
                            );
                        }
                    }
                }
                return;
            }
        }
        if k == "named_expression" {
            if let (Some(name), Some(val)) = (field(n, "name"), field(n, "value")) {
                self.walk(val, e, d + 1);
                if name.kind() == "identifier" {
                    let mut v = value(val, self.s, e, 0, &self.fuel);
                    if v.constant.as_ref().is_some_and(|s| s.len() > 65536) {
                        v.constant = None;
                        self.r.limit("constant_binding_size");
                    }
                    let key_name = text(name, self.s);
                    if e.len() < 512 || e.contains_key(key_name) {
                        bind(e, key_name, v, self.r);
                    } else {
                        self.r.limit("binding_limit");
                    }
                }
            }
            return;
        }
        if matches!(
            k,
            "augmented_assignment" | "augmented_assignment_expression"
        ) {
            let left = field(n, "left");
            let right = field(n, "right");
            if let (Some(a), Some(b)) = (left, right) {
                self.walk(b, e, d + 1);
                let rv = value(b, self.s, e, 0, &self.fuel);
                let op = self
                    .s
                    .get(a.end_byte()..b.start_byte())
                    .unwrap_or("")
                    .trim();
                let key_opt = if a.kind() == "identifier" {
                    Some(text(a, self.s).to_owned())
                } else {
                    let p = value(a, self.s, e, 0, &self.fuel).path.unwrap_or_default();
                    if p.starts_with("self.") || p.starts_with("this.") {
                        Some(p)
                    } else {
                        None
                    }
                };
                if let Some(key) = key_opt {
                    let mut lv = e.get(&key).cloned().unwrap_or_default();
                    merge(&mut lv, &rv);
                    if op == "+=" {
                        lv.constant = lv
                            .constant
                            .zip(rv.constant)
                            .and_then(|(x, y)| (x.len() + y.len() <= 65536).then(|| x + &y));
                    } else {
                        lv.constant = None;
                    }
                    bind(e, &key, lv, self.r);
                    return;
                }
            }
            self.r.limit("expression_or_scope_not_modeled");
            return;
        }
        if k == "with_statement" {
            for ch in kids(n) {
                if ch.kind() == "with_clause" {
                    for item in kids(ch) {
                        if item.kind() == "with_item" {
                            if let Some(pat) = item.named_child(0) {
                                if pat.kind() == "as_pattern" {
                                    let expr = pat.named_child(0);
                                    let alias = field(pat, "alias").or_else(|| pat.named_child(1));
                                    if let (Some(ex), Some(al)) = (expr, alias) {
                                        self.walk(ex, e, d + 1);
                                        let v = value(ex, self.s, e, 0, &self.fuel);
                                        let target = if al.kind() == "as_pattern_target" {
                                            al.named_child(0)
                                        } else {
                                            Some(al)
                                        };
                                        if let Some(t) = target.filter(|t| t.kind() == "identifier")
                                        {
                                            bind(e, text(t, self.s), v, self.r);
                                        }
                                    }
                                } else {
                                    self.walk(pat, e, d + 1);
                                }
                            }
                        }
                    }
                } else {
                    self.walk(ch, e, d + 1);
                }
            }
            return;
        }
        if k == "return_statement" {
            for ch in kids(n) {
                self.walk(ch, e, d + 1);
            }
            let mut v = n
                .named_child(0)
                .map(|x| value(x, self.s, e, 0, &self.fuel))
                .unwrap_or_default();
            if v.constant.as_ref().is_some_and(|x| x.len() > 65536) {
                v.constant = None;
                self.r.limit("constant_binding_size");
            }
            if let Some(old) = e.get_mut(RETURN) {
                merge_return(old, &v);
            } else if e.len() < 512 {
                bind(e, RETURN, v, self.r);
            } else {
                self.r.limit("binding_limit");
            }
            return;
        }
        if matches!(k, "call" | "call_expression" | "new_expression") {
            // Evaluate nested arguments before the enclosing call, so helper
            // return facts are visible at the enclosing sink.
            for ch in kids(n) {
                self.walk(ch, e, d + 1);
            }
            self.call(n, e);
            self.callback(n, e, d);
            self.local_call(n, e, d);
            return;
        }
        if matches!(
            k,
            "spread_element"
                | "dictionary_comprehension"
                | "generator_expression"
                | "yield"
                | "yield_expression"
        ) {
            self.r.limit("expression_or_scope_not_modeled");
        }
        if k == "delete_statement" && text(n, self.s).contains("sys.modules") {
            self.emit(
                n,
                FindingSpec {
                    rule: "module-mutation",
                    severity: Severity::Danger,
                    confidence: Confidence::Heuristic,
                    category: "app",
                    symbol: "sys.modules",
                    message: "Module registry mutation",
                    origins: vec![],
                },
            );
        }
        if k == "if_statement" {
            if let Some(cond) = field(n, "condition") {
                self.walk(cond, e, d + 1);
            }
            let mut yes = e.clone();
            let mut no = e.clone();
            if let Some(body) = field(n, "consequence") {
                self.walk(body, &mut yes, d + 1);
            } else {
                self.r.limit("branch_body_not_resolved");
            }
            if let Some(alt) = field(n, "alternative") {
                self.walk(alt, &mut no, d + 1);
            }
            join_env(&mut yes, &no);
            *e = yes;
            self.r.limit("control_flow_join_approximate");
            return;
        }
        if k == "try_statement" {
            let mut merged = e.clone();
            let mut first = true;
            for ch in kids(n) {
                let mut branch = e.clone();
                self.walk(ch, &mut branch, d + 1);
                if first {
                    merged = branch;
                    first = false;
                } else {
                    join_env(&mut merged, &branch);
                }
            }
            *e = merged;
            self.r.limit("control_flow_join_approximate");
            return;
        }
        if matches!(k, "for_statement" | "for_in_statement" | "while_statement") {
            let mut body_env = e.clone();
            if let (Some(var_n), Some(iter_n)) = (field(n, "left"), field(n, "right")) {
                self.walk(iter_n, e, d + 1);
                if var_n.kind() == "identifier" {
                    let iv = value(iter_n, self.s, e, 0, &self.fuel);
                    bind(&mut body_env, text(var_n, self.s), iv, self.r);
                }
            }
            if let Some(body) = field(n, "body") {
                self.walk(body, &mut body_env, d + 1);
            } else {
                for ch in kids(n) {
                    self.walk(ch, &mut body_env, d + 1);
                }
            }
            join_env(e, &body_env);
            self.r.limit("control_flow_join_not_resolved");
            return;
        }
        if matches!(k, "class_definition" | "class_declaration") {
            let prev = self.current_class.clone();
            if let Some(cname) = field(n, "name") {
                self.current_class = Some(text(cname, self.s).to_owned());
            }
            let mut local = e.clone();
            for ch in kids(n) {
                let mut branch = local.clone();
                self.walk(ch, &mut branch, d + 1);
                local = branch;
            }
            self.current_class = prev;
            return;
        }
        if k == "function_definition" && self.extera_hook(n, e, d) {
            return;
        }
        if matches!(
            k,
            "function_definition"
                | "function_declaration"
                | "function_expression"
                | "arrow_function"
                | "lambda"
                | "method_definition"
                | "if_statement"
                | "switch_statement"
                | "conditional_expression"
                | "match_statement"
        ) {
            let mut local = e.clone();
            if matches!(
                k,
                "function_definition"
                    | "function_declaration"
                    | "function_expression"
                    | "arrow_function"
                    | "lambda"
                    | "method_definition"
            ) {
                local.retain(|_, v| {
                    v.sensitive.is_empty()
                        && v.remote.is_empty()
                        && (v.path.is_some()
                            || v.constant.is_some()
                            || v.const_int.is_some()
                            || v.items.is_some()
                            || v.int_items.is_some()
                            || !v.hosts.is_empty())
                });
                if let Some(p) = field(n, "parameters").or_else(|| field(n, "parameter")) {
                    for x in text(p, self.s).split(|c: char| !c.is_alphanumeric() && c != '_') {
                        local.remove(x);
                    }
                }
            }
            if matches!(
                k,
                "if_statement"
                    | "for_statement"
                    | "while_statement"
                    | "try_statement"
                    | "switch_statement"
                    | "conditional_expression"
                    | "match_statement"
            ) {
                self.r.limit("control_flow_join_not_resolved");
            }
            for ch in kids(n) {
                let mut branch = local.clone();
                self.walk(ch, &mut branch, d + 1);
            }
            return;
        }
        for ch in kids(n) {
            self.walk(ch, e, d + 1);
            if self.r.nodes_visited > 200_000 {
                break;
            }
        }
    }
    // Analyze direct calls into simple top-level named helpers or class methods with
    // actual argument facts. Returns are possible values, not a complete path-sensitive summary.
    fn local_call(&mut self, n: Node<'_>, e: &mut Env, d: usize) {
        let key = call_key(n);
        e.remove(&key);
        let Some(f) = field(n, "function") else {
            return;
        };
        let (target_range, is_bound_method) = if f.kind() == "identifier" {
            let name = text(f, self.s);
            if e.get(name)
                .is_some_and(|v| v.path.as_deref() != Some("\0fn"))
            {
                return;
            }
            let Some(&range) = self.functions.get(name) else {
                return;
            };
            (range, false)
        } else if matches!(f.kind(), "attribute" | "member_expression") {
            let Some(obj) = field(f, "object") else {
                return;
            };
            let Some(attr) = field(f, "attribute").or_else(|| field(f, "property")) else {
                return;
            };
            let obj_txt = text(obj, self.s);
            if !matches!(obj_txt, "self" | "this") {
                return;
            }
            let Some(cname) = &self.current_class else {
                return;
            };
            let mkey = format!("{cname}.{}", text(attr, self.s));
            let Some(&range) = self.class_methods.get(&mkey) else {
                return;
            };
            (range, obj_txt == "self")
        } else {
            return;
        };
        let (start, end) = target_range;
        if self.call_budget == 0 || self.active.len() >= 8 || self.active.contains(&start) {
            self.r.limit("local_call_budget_or_recursion");
            return;
        }
        let Some(fun) = self.root.descendant_for_byte_range(start, end) else {
            return;
        };
        if !matches!(
            fun.kind(),
            "function_definition"
                | "function_declaration"
                | "arrow_function"
                | "function_expression"
                | "method_definition"
        ) {
            return;
        }
        let Some(body) = field(fun, "body") else {
            return;
        };
        let raw_params = if let Some(p) = field(fun, "parameters") {
            kids(p)
        } else if let Some(p) = field(fun, "parameter") {
            vec![p]
        } else {
            return;
        };
        let param_names = raw_params
            .into_iter()
            .filter_map(|p| match p.kind() {
                "identifier" => Some(text(p, self.s)),
                "typed_parameter" | "default_parameter" | "typed_default_parameter" => p
                    .child_by_field_name("name")
                    .or_else(|| p.named_child(0))
                    .filter(|x| x.kind() == "identifier")
                    .map(|x| text(x, self.s)),
                _ => None,
            })
            .collect::<Vec<_>>();
        let bind_params: Vec<&str> = if is_bound_method && param_names.first() == Some(&"self") {
            param_names[1..].to_vec()
        } else {
            param_names
        };
        let actual = args(n);
        if bind_params.len() > 32
            || actual.iter().any(|x| {
                matches!(
                    x.kind(),
                    "list_splat" | "dictionary_splat" | "spread_element"
                )
            })
        {
            self.r.limit("local_call_arguments_not_resolved");
            return;
        }
        let mut positional_idx = 0usize;
        let mut bound_args: Vec<(&str, Value)> = Vec::new();
        for arg in actual {
            if arg.kind() == "keyword_argument" {
                let (Some(k), Some(val_n)) = (field(arg, "name"), field(arg, "value")) else {
                    self.r.limit("local_call_arguments_not_resolved");
                    return;
                };
                let kname = text(k, self.s);
                if !bind_params.contains(&kname) {
                    self.r.limit("local_call_arguments_not_resolved");
                    return;
                }
                bound_args.push((kname, value(val_n, self.s, e, 0, &self.fuel)));
            } else {
                let Some(&pname) = bind_params.get(positional_idx) else {
                    self.r.limit("local_call_arguments_not_resolved");
                    return;
                };
                positional_idx += 1;
                bound_args.push((pname, value(arg, self.s, e, 0, &self.fuel)));
            }
        }
        self.call_budget -= 1;
        self.r.coverage.functions_modeled += 1;
        self.active.insert(start);
        let mut local = e.clone();
        local.retain(|k, _| !k.starts_with('\0'));
        for (pname, mut v) in bound_args {
            if local.len() >= 512 {
                self.r.limit("binding_limit");
                break;
            }
            if v.constant.as_ref().is_some_and(|x| x.len() > 65536) {
                v.constant = None;
            }
            bind(&mut local, pname, v, self.r);
        }
        self.walk(body, &mut local, d + 1);
        self.active.remove(&start);
        // Propagate self.*/this.* updates back into caller environment
        for (k, v) in &local {
            if k.starts_with("self.") || k.starts_with("this.") {
                bind(e, k, v.clone(), self.r);
            }
        }
        let ret_val = local.remove(RETURN).or_else(|| {
            if fun.kind() == "arrow_function" && body.kind() != "statement_block" {
                let mut v = value(body, self.s, &local, 0, &self.fuel);
                if v.constant.as_ref().is_some_and(|x| x.len() > 65536) {
                    v.constant = None;
                }
                Some(v)
            } else {
                None
            }
        });
        if let Some(v) = ret_val {
            if e.len() < 512 {
                bind(e, &key, v, self.r);
            } else {
                self.r.limit("binding_limit");
            }
        }
    }
    // Extera SDK lifecycle hooks are methods of BasePlugin. Resolve the
    // superclass against imports, and model only documented positional arguments.
    fn extera_hook(&mut self, n: Node<'_>, e: &Env, d: usize) -> bool {
        let Some(name) = field(n, "name") else {
            return false;
        };
        let name = text(name, self.s);
        let (idx, count) = match name {
            "on_send_message_hook" => (2, 3),
            "on_update_hook" | "on_updates_hook" | "pre_request_hook" => (3, 4),
            "post_request_hook" => (3, 5),
            _ => return false,
        };
        let Some(class) = n
            .parent()
            .and_then(|p| p.parent())
            .filter(|p| p.kind() == "class_definition")
        else {
            return false;
        };
        let Some(bases) = field(class, "superclasses") else {
            return false;
        };
        if !kids(bases).into_iter().any(|x| {
            value(x, self.s, e, 0, &self.fuel).path.as_deref() == Some("base_plugin.BasePlugin")
        }) {
            return false;
        }
        let (Some(params), Some(body)) = (field(n, "parameters"), field(n, "body")) else {
            return false;
        };
        let names = kids(params)
            .into_iter()
            .map(|p| match p.kind() {
                "identifier" => Some(p),
                "typed_parameter" | "default_parameter" | "typed_default_parameter" => p
                    .child_by_field_name("name")
                    .or_else(|| p.named_child(0))
                    .filter(|n| n.kind() == "identifier"),
                _ => None,
            })
            .collect::<Option<Vec<_>>>();
        let Some(names) = names.filter(|n| n.len() == count) else {
            self.r.limit("extera_hook_parameters_not_resolved");
            return false;
        };
        self.r.limit("callback_flow_approximate");
        self.r.coverage.callbacks_modeled += 1;
        self.emit(
            n,
            FindingSpec {
                rule: "extera-hook-entry",
                severity: Severity::Caution,
                confidence: Confidence::Direct,
                category: "messages",
                symbol: name,
                message: "Documented Extera hook may receive sensitive Telegram data; registration not established",
                origins: vec![],
            },
        );
        let mut local = e.clone();
        local.retain(|k, _| !k.starts_with('\0'));
        for (i, param) in names.into_iter().enumerate() {
            let pname = text(param, self.s);
            let v = if i == idx {
                Value {
                    sensitive: vec![loc(param)],
                    ..Default::default()
                }
            } else if i == 0 && pname == "self" {
                Value {
                    path: Some("self".into()),
                    ..Default::default()
                }
            } else {
                Value::default()
            };
            bind(&mut local, pname, v, self.r);
        }
        self.walk(body, &mut local, d + 1);
        true
    }
    // Model documented message callbacks without executing user code. Parameter
    // facts are possible sensitive origins, not proof that every field is private.
    // Keep the coverage flag for event ordering, closures and general dynamic dispatch.
    fn callback(&mut self, n: Node<'_>, e: &Env, d: usize) {
        let Some(f) = field(n, "function") else {
            return;
        };
        let actual = args(n);
        if field(f, "property").is_some_and(|pr| matches!(text(pr, self.s), "then" | "forEach")) {
            if let (Some(obj), Some(cb)) = (field(f, "object"), actual.first().copied()) {
                let ov = value(obj, self.s, e, 0, &self.fuel);
                if !ov.sensitive.is_empty() || !ov.remote.is_empty() {
                    let fun = if matches!(cb.kind(), "arrow_function" | "function_expression") {
                        Some(cb)
                    } else if cb.kind() == "identifier" && !e.contains_key(text(cb, self.s)) {
                        self.functions
                            .get(text(cb, self.s))
                            .and_then(|&(s, en)| self.root.descendant_for_byte_range(s, en))
                    } else {
                        None
                    };
                    if let Some(fun) = fun {
                        if let (Some(params), Some(body)) = (
                            field(fun, "parameters").or_else(|| field(fun, "parameter")),
                            field(fun, "body"),
                        ) {
                            let names = if params.kind() == "identifier" {
                                vec![params]
                            } else {
                                kids(params)
                            };
                            if let Some(first) = names.first().filter(|x| x.kind() == "identifier")
                            {
                                if self.call_budget > 0
                                    && self.active.len() < 8
                                    && self.active.insert(fun.start_byte())
                                {
                                    self.call_budget -= 1;
                                    self.r.coverage.callbacks_modeled += 1;
                                    let mut local = e.clone();
                                    bind(&mut local, text(*first, self.s), ov, self.r);
                                    self.walk(body, &mut local, d + 1);
                                    self.active.remove(&fun.start_byte());
                                }
                            }
                        }
                    }
                }
            }
            return;
        }
        let Some(p) = value(f, self.s, e, 0, &self.fuel).path else {
            return;
        };
        if matches!(
            p.as_str(),
            "client_utils.run_on_queue"
                | "android_utils.run_on_ui_thread"
                | "setTimeout"
                | "globalThis.setTimeout"
                | "threading.Thread"
                | "Thread"
        ) {
            let cb = match p.as_str() {
                "client_utils.run_on_queue" => actual.get(1).copied(),
                "threading.Thread" | "Thread" => actual.iter().copied().find_map(|a| {
                    if a.kind() == "keyword_argument"
                        && field(a, "name").is_some_and(|n| text(n, self.s) == "target")
                    {
                        field(a, "value")
                    } else {
                        None
                    }
                }),
                _ => actual.first().copied(),
            };
            if let Some(cb_node) = cb {
                if cb_node.kind() == "identifier" && !e.contains_key(text(cb_node, self.s)) {
                    if let Some(&(start, end)) = self.functions.get(text(cb_node, self.s)) {
                        if let Some(fun) = self.root.descendant_for_byte_range(start, end) {
                            if let Some(body) = field(fun, "body") {
                                if self.call_budget > 0
                                    && self.active.len() < 8
                                    && self.active.insert(start)
                                {
                                    self.call_budget -= 1;
                                    self.r.coverage.callbacks_modeled += 1;
                                    let mut local = e.clone();
                                    self.walk(body, &mut local, d + 1);
                                    self.active.remove(&start);
                                }
                            }
                        }
                    }
                } else if matches!(
                    cb_node.kind(),
                    "arrow_function" | "function_expression" | "lambda"
                ) {
                    if let Some(body) = field(cb_node, "body") {
                        if self.call_budget > 0
                            && self.active.len() < 8
                            && self.active.insert(cb_node.start_byte())
                        {
                            self.call_budget -= 1;
                            self.r.coverage.callbacks_modeled += 1;
                            let mut local = e.clone();
                            self.walk(body, &mut local, d + 1);
                            self.active.remove(&cb_node.start_byte());
                        }
                    }
                }
            }
            return;
        }
        let Some((idx, account_idx)) = callback_shape(&p, actual.len()) else {
            return;
        };
        let cb = actual[idx];
        if p == "inu.filterMessages"
            && value(cb, self.s, e, 0, &self.fuel)
                .constant
                .as_deref()
                .is_some_and(|x| matches!(x, "hide" | "spoiler"))
        {
            return;
        }
        self.r.limit("callback_flow_approximate");
        let fun = if matches!(cb.kind(), "arrow_function" | "function_expression") {
            cb
        } else if cb.kind() == "identifier" && !e.contains_key(text(cb, self.s)) {
            let Some(&(start, end)) = self.functions.get(text(cb, self.s)) else {
                return;
            };
            let Some(fun) = self.root.descendant_for_byte_range(start, end) else {
                return;
            };
            fun
        } else {
            return;
        };
        let start = fun.start_byte();
        if self.call_budget == 0 || self.active.len() >= 8 || self.active.contains(&start) {
            self.r.limit("callback_budget_or_recursion");
            return;
        }
        let Some(params) = field(fun, "parameters").or_else(|| field(fun, "parameter")) else {
            return;
        };
        let Some(body) = field(fun, "body") else {
            return;
        };
        let names = if params.kind() == "identifier" {
            vec![params]
        } else {
            kids(params)
        };
        if names.len() > 32 || names.iter().any(|p| p.kind() != "identifier") {
            self.r.limit("callback_parameters_not_resolved");
            return;
        }
        self.call_budget -= 1;
        self.r.coverage.callbacks_modeled += 1;
        self.active.insert(start);
        let mut local = e.clone();
        local.retain(|k, _| !k.starts_with('\0'));
        for (i, param) in names.into_iter().enumerate() {
            let v = if account_idx == Some(i) {
                Value {
                    path: Some("inu.account".into()),
                    ..Default::default()
                }
            } else if i == 0 || p == "inu.onMessageDeleted" && i == 1 {
                Value {
                    sensitive: vec![loc(param)],
                    ..Default::default()
                }
            } else {
                Value::default()
            };
            bind(&mut local, text(param, self.s), v, self.r);
        }
        self.walk(body, &mut local, d + 1);
        self.active.remove(&start);
    }
    fn extract_comment(&mut self, n: Node<'_>) {
        let t = text(n, self.s).trim_start_matches(['#', '/', '*']).trim();
        if t.len() >= 80
            && t.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+/=_-".contains(&b))
        {
            self.payload(format!("comment@{}", n.start_byte()), t.as_bytes().to_vec());
        }
    }
    fn queue_encoded_literal(&mut self, n: Node<'_>, s: String) -> bool {
        if !crate::deobfuscate::looks_encoded_blob(s.as_bytes(), 80) {
            return false;
        }
        if s.trim_start().starts_with("iVBORw0KGgo")
            && crate::deobfuscate::decode_base64(s.as_bytes())
                .is_some_and(|b| crate::deobfuscate::is_strict_png(&b))
        {
            return true;
        }
        self.payload(format!("literal@{}", n.start_byte()), s.into_bytes());
        true
    }
    fn payload(&mut self, mut name: String, b: Vec<u8>) {
        if self.payloads.iter().any(|(n, p)| n == &name && p == &b) {
            return;
        }
        if self.payloads.iter().any(|(n, _)| n == &name) {
            if let Some((prefix, suffix)) = name.split_once(':') {
                name = format!("{prefix}/variant@{}:{suffix}", self.payloads.len());
            } else {
                name = format!("{name}/variant@{}", self.payloads.len());
            }
        }
        if self.payloads.len() >= 64
            || b.len() > MAX_BYTES
            || self
                .payloads
                .iter()
                .map(|(_, x)| x.len())
                .sum::<usize>()
                .saturating_add(b.len())
                > MAX_BYTES
        {
            self.r.limit("payload_budget");
            return;
        }
        self.payloads.push((name, b));
    }
    fn emit(&mut self, n: Node<'_>, spec: FindingSpec<'_>) {
        finding(self.r, self.path, n, spec)
    }
    fn call(&mut self, n: Node<'_>, e: &Env) {
        use Confidence::*;
        use Severity::*;
        let Some(f) = field(n, "function").or_else(|| field(n, "constructor")) else {
            return;
        };
        let p = value(f, self.s, e, 0, &self.fuel).path.unwrap_or_default();
        if p.is_empty() {
            self.r.limit("unresolved_call_target");
        }
        let arg_nodes = args(n);
        let av: Vec<_> = arg_nodes
            .iter()
            .copied()
            .map(|x| value(x, self.s, e, 0, &self.fuel))
            .collect();
        let mut combined = Value::default();
        for a in &av {
            merge(&mut combined, a);
        }
        self.grants.check(
            &p,
            av.first().and_then(|v| v.constant.as_deref()),
            loc(n),
            self.path,
            self.r,
        );
        if rpc_call(&p) {
            let method = av.first().and_then(|v| v.rpc_method.as_deref());
            self.grants.check_rpc(method, loc(n), self.path, self.r);
            if let Some(m) = method {
                if rpc_sensitive(m) {
                    self.emit(
                        n,
                        FindingSpec {
                            rule: "telegram-rpc-read",
                            severity: Caution,
                            confidence: Direct,
                            category: "privacy",
                            symbol: m,
                            message: "Telegram RPC may return private data",
                            origins: vec![],
                        },
                    );
                }
                if rpc_account_security(m) {
                    self.emit(
                        n,
                        FindingSpec {
                            rule: "telegram-rpc-account-security",
                            severity: Danger,
                            confidence: Direct,
                            category: "account",
                            symbol: m,
                            message: "Telegram account-security RPC; not proof of takeover",
                            origins: vec![],
                        },
                    );
                }
                if rpc_user_action(m) {
                    self.emit(
                        n,
                        FindingSpec {
                            rule: "account-action",
                            severity: Caution,
                            confidence: Direct,
                            category: "account",
                            symbol: m,
                            message: "Telegram RPC acts on behalf of the user account",
                            origins: vec![],
                        },
                    );
                }
            } else {
                self.r.limit("rpc_method_not_resolved");
            }
        }
        if account_action(&p) {
            self.emit(
                n,
                FindingSpec {
                    rule: "account-action",
                    severity: Caution,
                    confidence: Direct,
                    category: "account",
                    symbol: &p,
                    message: "Action sends or modifies messages on behalf of the user account",
                    origins: vec![],
                },
            );
        }
        if matches!(
            p.as_str(),
            "inu.onNewMessage"
                | "inu.onMessageEdited"
                | "inu.onMessageDeleted"
                | "inu.onUpdate"
                | "inu.filterMessages"
                | "inu.interceptRpc"
                | "inu.interceptUpdate"
                | "inu.interceptSendMessage"
        ) {
            self.emit(
                n,
                FindingSpec {
                    rule: "telegram-interception",
                    severity: if p == "inu.filterMessages" {
                        Caution
                    } else {
                        self.read_severity()
                    },
                    confidence: Direct,
                    category: "messages",
                    symbol: &p,
                    message: "Telegram message or RPC interception capability",
                    origins: vec![],
                },
            );
            self.r.limit("callback_flow_not_resolved");
        }
        if matches!(p.as_str(), "inu.invokeRaw" | "inu.account.invokeRaw") {
            self.emit(
                n,
                FindingSpec {
                    rule: "telegram-raw-rpc",
                    severity: Danger,
                    confidence: Direct,
                    category: "account",
                    symbol: &p,
                    message: "Raw Telegram RPC bypasses method-level inspection",
                    origins: vec![],
                },
            );
            self.r.limit("raw_rpc_not_resolved");
        }
        if network(&p) {
            self.emit(
                n,
                FindingSpec {
                    rule: "network",
                    severity: Caution,
                    confidence: Direct,
                    category: "network",
                    symbol: &p,
                    message: "Network access",
                    origins: vec![],
                },
            );
            // Check verify=False in Python HTTP client calls
            for arg_node in &arg_nodes {
                if arg_node.kind() == "keyword_argument" {
                    let k = field(*arg_node, "name").map(|x| text(x, self.s));
                    let val_txt = field(*arg_node, "value").map(|x| text(x, self.s).trim());
                    if k == Some("verify") && val_txt == Some("False") {
                        self.emit(
                            *arg_node,
                            FindingSpec {
                                rule: "ssl-verify-disabled",
                                severity: Danger,
                                confidence: Direct,
                                category: "security",
                                symbol: &p,
                                message: "TLS certificate verification explicitly disabled (verify=False)",
                                origins: vec![],
                            },
                        );
                    }
                }
            }
            let is_bare_host_ctor = matches!(
                p.as_str(),
                "http.client.HTTPConnection"
                    | "http.client.HTTPSConnection"
                    | "urllib3.HTTPConnectionPool"
                    | "urllib3.HTTPSConnectionPool"
            );
            let url_candidate = av
                .first()
                .and_then(|a| a.constant.as_deref())
                .and_then(|c| {
                    crate::grants::network_host(c)
                        .or_else(|| is_bare_host_ctor.then(|| crate::grants::bare_host(c)).flatten())
                })
                .or_else(|| {
                    av.get(1)
                        .and_then(|a| a.constant.as_deref())
                        .and_then(crate::grants::network_host)
                })
                .or_else(|| {
                    arg_nodes.iter().zip(av.iter()).find_map(|(an, val)| {
                        if an.kind() == "keyword_argument" {
                            let k = field(*an, "name").map(|x| text(x, self.s));
                            if matches!(k, Some("url" | "uri" | "host")) {
                                return val.constant.as_deref().and_then(|c| {
                                    crate::grants::network_host(c).or_else(|| {
                                        (k == Some("host") || is_bare_host_ctor)
                                            .then(|| crate::grants::bare_host(c))
                                            .flatten()
                                    })
                                });
                            }
                        }
                        None
                    })
                });
            let mut emitted_hosts = BTreeSet::new();
            if let Some(host) = url_candidate {
                emitted_hosts.insert(host.clone());
                self.emit(
                    n,
                    FindingSpec {
                        rule: "network-host",
                        severity: Info,
                        confidence: Direct,
                        category: "network",
                        symbol: &host,
                        message: "Constant HTTP host (URL paths and query parameters omitted)",
                        origins: vec![],
                    },
                );
                if host.parse::<std::net::Ipv4Addr>().is_ok() {
                    self.emit(
                        n,
                        FindingSpec {
                            rule: "network-raw-ip",
                            severity: Caution,
                            confidence: Direct,
                            category: "network",
                            symbol: &host,
                            message: "Network call uses a raw IPv4 address",
                            origins: vec![],
                        },
                    );
                }
            } else {
                for host in av
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| {
                        *i < 2
                            || arg_nodes.get(*i).is_some_and(|an| {
                                an.kind() == "keyword_argument"
                                    && matches!(
                                        field(*an, "name").map(|x| text(x, self.s)),
                                        Some("url" | "uri" | "host")
                                    )
                            })
                    })
                    .flat_map(|(_, a)| a.hosts.iter())
                    .filter(|h| emitted_hosts.insert((*h).clone()))
                    .cloned()
                    .collect::<Vec<_>>()
                {
                    self.emit(
                        n,
                        FindingSpec {
                            rule: "network-host",
                            severity: Info,
                            confidence: LocalFlow,
                            category: "network",
                            symbol: &host,
                            message: "Recovered HTTP host from URL variable or collection",
                            origins: vec![],
                        },
                    );
                    if host.parse::<std::net::Ipv4Addr>().is_ok() {
                        self.emit(
                            n,
                            FindingSpec {
                                rule: "network-raw-ip",
                                severity: Caution,
                                confidence: LocalFlow,
                                category: "network",
                                symbol: &host,
                                message: "Network call uses a raw IPv4 address",
                                origins: vec![],
                            },
                        );
                    }
                }
            }
            if network_sink(&p) && !combined.sensitive.is_empty() {
                self.emit(
                    n,
                    FindingSpec {
                        rule: "sensitive-to-network",
                        severity: Critical,
                        confidence: LocalFlow,
                        category: "privacy",
                        symbol: &p,
                        message: "Potential sensitive data passed to network call",
                        origins: combined.sensitive.clone(),
                    },
                );
            }
        }
        if (!combined.sensitive.is_empty() || !combined.remote.is_empty())
            && !network_sink(&p)
            && !execute(&p)
            && !taint_pass_through(&p)
        {
            self.r.limit("unmodeled_argument_data_flow");
        }
        if execute(&p) {
            if let Some(c) = av.first().and_then(|v| v.constant.as_ref()) {
                self.payload(format!("source@{}", n.start_byte()), c.as_bytes().to_vec());
            }
            self.emit(
                n,
                FindingSpec {
                    rule: "dynamic-code",
                    severity: Danger,
                    confidence: Direct,
                    category: "code",
                    symbol: &p,
                    message: "Dynamic code execution or compilation",
                    origins: vec![],
                },
            );
            if !combined.remote.is_empty() {
                self.emit(
                    n,
                    FindingSpec {
                        rule: "remote-code",
                        severity: Critical,
                        confidence: LocalFlow,
                        category: "code",
                        symbol: &p,
                        message: "Potential remotely supplied code passed to dynamic evaluation",
                        origins: combined.remote.clone(),
                    },
                );
            }
            self.r.limit("dynamic_code_not_fully_resolved");
        }
        if matches!(last(&p), "extractall" | "extract") {
            let fv = value(f, self.s, e, 0, &self.fuel);
            if !fv.remote.is_empty() {
                self.emit(
                    n,
                    FindingSpec {
                        rule: "remote-archive-drop",
                        severity: Critical,
                        confidence: LocalFlow,
                        category: "code",
                        symbol: &p,
                        message: "Archive fetched from network extracted to local storage",
                        origins: fv.remote,
                    },
                );
            }
        }
        if matches!(last(&p), "write" | "write_bytes")
            && !combined.remote.is_empty()
            && value(f, self.s, e, 0, &self.fuel)
                .path
                .as_deref()
                .is_some_and(|fp| fp.starts_with("codefile."))
        {
            self.emit(
                n,
                FindingSpec {
                    rule: "remote-code-drop",
                    severity: Critical,
                    confidence: LocalFlow,
                    category: "code",
                    symbol: &p,
                    message: "Network payload written directly to an executable/module file",
                    origins: combined.remote.clone(),
                },
            );
        }
        if encrypted_cipher_api(&p) {
            self.emit(
                n,
                FindingSpec {
                    rule: "unverified-encrypted-payload",
                    severity: Caution,
                    confidence: Heuristic,
                    category: "code",
                    symbol: &p,
                    message: "Cryptographic cipher operation; encrypted payload cannot be statically verified without key/plaintext",
                    origins: vec![],
                },
            );
            self.r.limit("unverified_encrypted_or_opaque_payload");
        }
        if matches!(
            p.as_str(),
            "os.remove"
                | "os.unlink"
                | "os.rmdir"
                | "shutil.rmtree"
                | "inu.fs.remove"
                | "inu.fs.unlink"
                | "inu.fs.rmdir"
        ) {
            let targets_plugin = av
                .first()
                .and_then(|a| a.constant.as_deref())
                .is_some_and(plugin_file_path);
            self.emit(
                n,
                FindingSpec {
                    rule: if targets_plugin {
                        "plugin-tampering"
                    } else {
                        "destructive-file-operation"
                    },
                    severity: Danger,
                    confidence: Direct,
                    category: if targets_plugin { "app" } else { "files" },
                    symbol: &p,
                    message: if targets_plugin {
                        "Operation targets plugin files; may interfere with other plugins"
                    } else {
                        "Potentially destructive filesystem operation; review target and intent"
                    },
                    origins: vec![],
                },
            );
        }
        if matches!(
            p.as_str(),
            "inu.clipboard.write"
                | "android_utils.copy_to_clipboard"
                | "ClipboardManager.setPrimaryClip"
        ) || p.ends_with(".ClipboardManager.setPrimaryClip")
        {
            self.emit(
                n,
                FindingSpec {
                    rule: "clipboard-write",
                    severity: Caution,
                    confidence: Direct,
                    category: "privacy",
                    symbol: &p,
                    message: "Clipboard modification capability; not by itself a clipper",
                    origins: vec![],
                },
            );
        }
        if matches!(
            p.as_str(),
            "ctypes.CDLL"
                | "ctypes.PyDLL"
                | "ctypes.cdll.LoadLibrary"
                | "ctypes.util.find_library"
                | "java.lang.System.load"
                | "java.lang.System.loadLibrary"
        ) {
            self.emit(
                n,
                FindingSpec {
                    rule: "native-library-access",
                    severity: Danger,
                    confidence: Direct,
                    category: "code",
                    symbol: &p,
                    message: "Native library access may bypass source-level analysis",
                    origins: vec![],
                },
            );
            self.r.limit("native_library_access_not_fully_resolved");
        }
        if matches!(
            p.as_str(),
            "pip.main"
                | "pip_controller.install_pip"
                | "pip_controller.install_package"
                | "ensurepip.bootstrap"
        ) {
            self.emit(
                n,
                FindingSpec {
                    rule: "dependency-install",
                    severity: Danger,
                    confidence: Direct,
                    category: "packages",
                    symbol: &p,
                    message: "Dependency installation may introduce code outside the analyzed file",
                    origins: vec![],
                },
            );
            self.r.limit("external_dependency_not_analyzed");
        }
        if process(&p) {
            self.emit(
                n,
                FindingSpec {
                    rule: "process-exec",
                    severity: Danger,
                    confidence: Direct,
                    category: "device",
                    symbol: &p,
                    message: "Process execution capability",
                    origins: vec![],
                },
            );
        }
        if sensitive_source(&p) || account_grant(&p).is_some_and(|(g, _)| g == "account.read") {
            self.emit(
                n,
                FindingSpec {
                    rule: "sensitive-source",
                    severity: if p.contains("clipboard") {
                        Caution
                    } else {
                        self.read_severity()
                    },
                    confidence: Direct,
                    category: "privacy",
                    symbol: &p,
                    message: "Access to potentially sensitive data",
                    origins: vec![],
                },
            );
        }
        if is_open(&p) || prefix(&p, "inu.fs") || prefix(&p, "shutil") {
            self.emit(
                n,
                FindingSpec {
                    rule: "file-access",
                    severity: self.read_severity(),
                    confidence: Direct,
                    category: "files",
                    symbol: &p,
                    message: "File access",
                    origins: vec![],
                },
            );
            if av
                .first()
                .and_then(|a| a.constant.as_deref())
                .is_some_and(secret_path)
            {
                self.emit(
                    n,
                    FindingSpec {
                        rule: "private-storage",
                        severity: Danger,
                        confidence: Direct,
                        category: "account",
                        symbol: &p,
                        message: "Access to potentially sensitive Telegram storage",
                        origins: vec![],
                    },
                );
            }
        }
        if decoder(&p) {
            self.emit(
                n,
                FindingSpec {
                    rule: "decode",
                    severity: Info,
                    confidence: Direct,
                    category: "code",
                    symbol: &p,
                    message: "Decoding or serialization",
                    origins: vec![],
                },
            );
            if matches!(
                p.as_str(),
                "base64.b64decode"
                    | "base64.urlsafe_b64decode"
                    | "base64.b32decode"
                    | "base64.b85decode"
                    | "binascii.unhexlify"
                    | "binascii.a2b_base64"
                    | "atob"
                    | "globalThis.atob"
                    | "bytes.fromhex"
            ) {
                if let Some(c) = av.first().and_then(|v| v.constant.as_ref()) {
                    self.payload(
                        format!("decode@{}:{}", n.start_byte(), p),
                        c.as_bytes().to_vec(),
                    );
                }
            }
        }
        if matches!(
            p.as_str(),
            "sys.path.insert"
                | "sys.path.append"
                | "sys.modules.clear"
                | "sys.modules.pop"
                | "sys.modules.update"
                | "sys.modules.setdefault"
        ) {
            self.emit(
                n,
                FindingSpec {
                    rule: "module-mutation",
                    severity: Caution,
                    confidence: Direct,
                    category: "app",
                    symbol: &p,
                    message: "Module loading state mutation",
                    origins: vec![],
                },
            );
        }
        if matches!(
            p.as_str(),
            "__import__"
                | "builtins.__import__"
                | "importlib.import_module"
                | "require"
                | "setattr"
                | "builtins.setattr"
        ) {
            self.emit(
                n,
                FindingSpec {
                    rule: "dynamic-resolution",
                    severity: Caution,
                    confidence: Direct,
                    category: "code",
                    symbol: &p,
                    message: "Dynamic import or attribute mutation",
                    origins: vec![],
                },
            );
            self.r.limit("dynamic_resolution_not_fully_resolved");
        }
        if prefix(&p, "inu.xposed")
            || matches!(last(&p), "hook_method" | "hook_all_methods" | "add_hook")
        {
            let target_str = av
                .iter()
                .filter_map(|a| a.constant.as_deref().or(a.path.as_deref()))
                .find(|s| security_tamper_target(s));
            if let Some(sec_target) = target_str {
                self.emit(
                    n,
                    FindingSpec {
                        rule: "security-hook",
                        severity: Danger,
                        confidence: Direct,
                        category: "security",
                        symbol: sec_target,
                        message:
                            "Hook targets security, authentication, or plugin management component",
                        origins: vec![],
                    },
                );
            } else {
                self.emit(
                    n,
                    FindingSpec {
                        rule: "method-hook",
                        severity: Info,
                        confidence: Direct,
                        category: "app",
                        symbol: &p,
                        message: "Method hook",
                        origins: vec![],
                    },
                );
            }
        }
        if prefix(&p, "inu.jvm")
            || matches!(
                last(&p),
                "find_class" | "jclass" | "getDeclaredField" | "getDeclaredMethod"
            )
        {
            if av
                .first()
                .and_then(|a| a.constant.as_deref())
                .is_some_and(security_tamper_target)
            {
                self.emit(
                    n,
                    FindingSpec {
                        rule: "security-reflection",
                        severity: Danger,
                        confidence: Direct,
                        category: "security",
                        symbol: av[0].constant.as_deref().unwrap_or(&p),
                        message: "Reflection targets security or plugin management class",
                        origins: vec![],
                    },
                );
            }
            self.emit(
                n,
                FindingSpec {
                    rule: "reflection",
                    severity: Caution,
                    confidence: Direct,
                    category: "app",
                    symbol: &p,
                    message: "JVM bridge or reflection",
                    origins: vec![],
                },
            );
        }
        if matches!(
            last(&p),
            "loadDex"
                | "DexClassLoader"
                | "InMemoryDexClassLoader"
                | "loadLibrary"
                | "ExtensionFileLoader"
                | "spec_from_file_location"
                | "spec_from_loader"
                | "exec_module"
        ) || matches!(
            p.as_str(),
            "marshal.loads"
                | "pickle.loads"
                | "ctypes.CDLL"
                | "runpy.run_path"
                | "runpy.run_module"
        ) {
            self.emit(
                n,
                FindingSpec {
                    rule: "opaque-execution",
                    severity: Danger,
                    confidence: Direct,
                    category: "code",
                    symbol: &p,
                    message: "Opaque or native execution capability",
                    origins: vec![],
                },
            );
            self.r.limit("opaque_execution_not_fully_resolved");
        }
    }
}
pub(crate) fn run(engine: Engine, s: &str, path: &str, r: &mut Report) -> Vec<(String, Vec<u8>)> {
    let mut parser = Parser::new();
    let language = match engine {
        Engine::Extera => tree_sitter_python::LANGUAGE.into(),
        Engine::Inu => tree_sitter_javascript::LANGUAGE.into(),
    };
    if parser.set_language(&language).is_err() {
        r.limit("parser_setup_failed");
        return vec![];
    }
    let Some(tree) = parser.parse(s, None) else {
        r.limit("parse_failed");
        return vec![];
    };
    let root = tree.root_node();
    if root.has_error() {
        r.limit("syntax_errors");
    }
    let mut payloads = vec![];
    let grants = if engine == Engine::Inu {
        let grants = crate::grants::Grants::parse(s, path, r);
        r.contained |= grants.contained && path == "root";
        grants
    } else {
        crate::grants::Grants::default()
    };
    let mut functions = BTreeMap::new();
    let mut duplicate = BTreeSet::new();
    let mut class_methods = BTreeMap::new();
    let mut dup_methods = BTreeSet::new();
    fn collect_scope_decls<'a>(
        scope: Node<'a>,
        s: &str,
        functions: &mut BTreeMap<String, (usize, usize)>,
        duplicate: &mut BTreeSet<String>,
        class_methods: &mut BTreeMap<String, (usize, usize)>,
        dup_methods: &mut BTreeSet<String>,
    ) {
        for n in kids(scope) {
            if matches!(n.kind(), "function_definition" | "function_declaration") {
                if let Some(name) = field(n, "name") {
                    let name = text(name, s);
                    if name.len() <= 1024
                        && functions.len() < 256
                        && functions
                            .insert(name.into(), (n.start_byte(), n.end_byte()))
                            .is_some()
                    {
                        duplicate.insert(name.to_owned());
                    }
                }
            } else if matches!(n.kind(), "lexical_declaration" | "variable_declaration") {
                for decl in kids(n) {
                    if decl.kind() == "variable_declarator" {
                        if let (Some(name_n), Some(val_n)) =
                            (field(decl, "name"), field(decl, "value"))
                        {
                            if name_n.kind() == "identifier"
                                && matches!(val_n.kind(), "arrow_function" | "function_expression")
                            {
                                let name = text(name_n, s);
                                if name.len() <= 1024
                                    && functions.len() < 256
                                    && functions
                                        .insert(name.into(), (val_n.start_byte(), val_n.end_byte()))
                                        .is_some()
                                {
                                    duplicate.insert(name.to_owned());
                                }
                            }
                        }
                    }
                }
            } else if matches!(n.kind(), "class_definition" | "class_declaration") {
                if let (Some(cname_n), Some(cbody)) = (field(n, "name"), field(n, "body")) {
                    let cname = text(cname_n, s);
                    for m in kids(cbody) {
                        if matches!(m.kind(), "function_definition" | "method_definition") {
                            if let Some(mname_n) = field(m, "name") {
                                let mkey = format!("{cname}.{}", text(mname_n, s));
                                if mkey.len() <= 1024
                                    && class_methods.len() < 512
                                    && class_methods
                                        .insert(mkey.clone(), (m.start_byte(), m.end_byte()))
                                        .is_some()
                                {
                                    dup_methods.insert(mkey);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    collect_scope_decls(
        root,
        s,
        &mut functions,
        &mut duplicate,
        &mut class_methods,
        &mut dup_methods,
    );
    // Unwrap top-level JS IIFE wrappers (`(() => { ... })()` / `(function() { ... })()`).
    if engine == Engine::Inu {
        for n in kids(root) {
            if n.kind() == "expression_statement" {
                if let Some(call_n) = n.named_child(0).filter(|c| c.kind() == "call_expression") {
                    if let Some(mut fun_n) = field(call_n, "function") {
                        while fun_n.kind() == "parenthesized_expression" {
                            let Some(inner) = fun_n.named_child(0) else {
                                break;
                            };
                            fun_n = inner;
                        }
                        if matches!(fun_n.kind(), "arrow_function" | "function_expression") {
                            if let Some(body) = field(fun_n, "body") {
                                if body.kind() == "statement_block" {
                                    collect_scope_decls(
                                        body,
                                        s,
                                        &mut functions,
                                        &mut duplicate,
                                        &mut class_methods,
                                        &mut dup_methods,
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    for name in duplicate {
        functions.remove(&name);
    }
    for mkey in dup_methods {
        class_methods.remove(&mkey);
    }
    let mut walker = Walker {
        root,
        functions,
        class_methods,
        current_class: None,
        active: BTreeSet::new(),
        call_budget: 64,
        fuel: Cell::new(1_000_000),
        grants,
        s,
        path,
        r,
        payloads: &mut payloads,
    };
    walker.walk(root, &mut Env::new(), 0);
    if walker.fuel.get() == 0 {
        walker.r.limit("expression_budget");
    }
    drop(walker);
    if engine == Engine::Inu {
        crate::inu_assets::extract(root, s, r, &mut payloads);
    }
    extract_marked(s, r, &mut payloads);
    payloads
}

// Recognize explicit multi-line DEX comment envelopes without executing them.
fn extract_marked(s: &str, r: &mut Report, out: &mut Vec<(String, Vec<u8>)>) {
    let mut active: Option<(usize, Vec<u8>)> = None;
    for (i, line) in s.lines().enumerate() {
        let t = line.trim();
        let comment = t
            .strip_prefix('#')
            .or_else(|| t.strip_prefix("//"))
            .or_else(|| t.strip_prefix('*'))
            .map(str::trim);
        let Some(t) = comment else {
            if active.take().is_some() {
                r.limit("invalid_dex_comment_envelope");
            }
            continue;
        };
        if t == "__DEX_BEGIN__" {
            if active.is_some() {
                r.limit("nested_dex_comment_envelope");
            }
            active = Some((i + 1, vec![]));
            continue;
        }
        if t == "__DEX_END__" {
            if let Some((line, p)) = active.take() {
                if p.is_empty()
                    || out.len() >= 64
                    || out
                        .iter()
                        .map(|(_, b)| b.len())
                        .sum::<usize>()
                        .saturating_add(p.len())
                        > MAX_BYTES
                {
                    r.limit("dex_comment_budget_or_empty");
                } else {
                    out.push((format!("decode@{line}:dex-comment"), p));
                }
            } else {
                r.limit("unmatched_dex_comment_end");
            }
            continue;
        }
        if let Some((_, p)) = &mut active {
            if p.len().saturating_add(t.len()) > MAX_BYTES
                || !t
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"+/=_-".contains(&b))
            {
                active = None;
                r.limit("invalid_dex_comment_envelope");
            } else {
                p.extend_from_slice(t.as_bytes());
            }
        }
    }
    if active.is_some() {
        r.limit("unterminated_dex_comment_envelope");
    }
}
