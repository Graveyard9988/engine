//! Partial SDK manifest audit. The host remains authoritative about grants.
use crate::*;

/// Grants that let nothing leave the plugin on its own: no network, no account actions, no sandbox bypass.
/// A name missing here, unknown ones included, keeps the report conservative.
const CONTAINED: [&str; 9] = [
    "account.read",
    "clipboard.read",
    "filterMessages",
    "fs",
    "notifications.post",
    "notifications.suppress",
    "onAppVisibilityChange",
    "onUpdate",
    "sqlite",
];
const DATA: [&str; 8] = [
    "account.read",
    "clipboard.read",
    "filterMessages",
    "interceptRpc",
    "interceptSendMessage",
    "interceptUpdate",
    "onUpdate",
    "takeout",
];

// entiny: the host cuts the value at top-level commas, so one line may carry several grants.
fn split_tokens(value: &str) -> Vec<&str> {
    let mut depth = 0usize;
    value
        .split(|c: char| {
            match c {
                '(' => depth += 1,
                ')' => depth = depth.saturating_sub(1),
                _ => {}
            }
            c == ',' && depth == 0
        })
        .map(str::trim)
        .filter(|t| !t.is_empty() && !t.eq_ignore_ascii_case("none"))
        .collect()
}

#[derive(Default)]
pub(crate) struct Grants {
    tokens: Vec<(String, Location)>,
    pub present: bool,
    pub contained: bool,
}

fn location(start: usize, end: usize, line: usize) -> Location {
    Location {
        line,
        column: 1,
        byte_start: start,
        byte_end: end,
    }
}

impl Grants {
    pub fn parse(s: &str, path: &str, r: &mut Report) -> Self {
        let mut g = Self::default();
        let mut active = false;
        let mut ended = false;
        let mut offset = 0;
        let mut directives = 0;
        for (i, line) in s.split_inclusive('\n').enumerate() {
            let start = offset;
            offset += line.len();
            let t = line.trim().trim_start_matches('\u{feff}').trim();
            let Some(t) = t.strip_prefix("//").map(str::trim) else {
                if active {
                    r.limit("invalid_inu_manifest");
                    active = false;
                }
                if !t.is_empty() {
                    break;
                }
                continue;
            };
            if t == "==InuPlugin==" {
                if g.present {
                    r.limit("duplicate_inu_manifest");
                }
                g.present = true;
                active = true;
                continue;
            }
            if t == "==/InuPlugin==" && active {
                ended = true;
                break;
            }
            if !active {
                continue;
            }
            let Some(rest) = t
                .get(..6)
                .filter(|x| x.eq_ignore_ascii_case("@grant"))
                .map(|_| &t[6..])
                .filter(|x| x.starts_with(char::is_whitespace))
            else {
                continue;
            };
            directives += 1;
            if rest.trim().is_empty() {
                r.limit("invalid_or_excessive_grants");
            }
            for token in split_tokens(rest) {
                if token.len() > 512 || g.tokens.len() >= 256 {
                    r.limit("invalid_or_excessive_grants");
                    continue;
                }
                let loc = location(start, offset, i + 1);
                let name = token.split('(').next().unwrap_or(token).trim();
                if name.starts_with("unsafe.") {
                    r.add(Finding {
                        rule: "unsafe-grant".into(),
                        severity: Severity::Danger,
                        confidence: Confidence::Direct,
                        category: "permissions".into(),
                        symbol: name.into(),
                        message:
                            "Manifest requests a sandbox-bypassing capability; not proof of use"
                                .into(),
                        location: loc.clone(),
                        origins: vec![],
                        artifact: path.into(),
                    });
                }
                if token.contains('(')
                    && (!token.ends_with(')')
                        || token.matches('(').count() != 1
                        || token.matches(')').count() != 1)
                {
                    r.limit("invalid_grant_scope");
                    continue;
                }
                g.tokens.push((token.into(), loc));
            }
        }
        if g.present && !ended {
            r.limit("unterminated_inu_manifest");
        }
        // entiny: a grant only the host parser would see must not relax the report, so any other mention disqualifies.
        let mentions = s.to_ascii_lowercase().matches("@grant").count();
        g.contained = g.present
            && ended
            && mentions == directives
            && !r
                .limits
                .iter()
                .any(|x| x.contains("manifest") || x.contains("grant"))
            && g.names().all(|n| CONTAINED.contains(&n));
        g.report_data(path, r);
        g
    }

    fn names(&self) -> impl Iterator<Item = &str> {
        self.tokens
            .iter()
            .map(|(t, _)| t.split('(').next().unwrap_or(t).trim())
    }

    fn report_data(&self, path: &str, r: &mut Report) {
        let severity = if self.contained {
            Severity::Info
        } else {
            Severity::Caution
        };
        for ((token, loc), name) in self.tokens.iter().zip(self.names()) {
            if !DATA.contains(&name) {
                continue;
            }
            r.add(Finding {
                rule: "data-grant".into(),
                severity,
                confidence: Confidence::Direct,
                category: "privacy".into(),
                symbol: token.chars().take(256).collect(),
                message: if self.contained {
                    "Manifest lets the plugin read private data; no declared grant sends it anywhere"
                } else {
                    "Manifest lets the plugin read private data"
                }
                .into(),
                location: loc.clone(),
                origins: vec![],
                artifact: path.into(),
            });
        }
    }

    fn has(&self, name: &str) -> bool {
        self.tokens
            .iter()
            .any(|(t, _)| t == name || t.split_once('(').is_some_and(|(n, _)| n.trim() == name))
    }

    fn has_scope(&self, name: &str, scope: &str) -> bool {
        self.tokens.iter().any(|(t, _)| {
            t == name
                || t.split_once('(').is_some_and(|(n, rest)| {
                    n.trim() == name
                        && rest
                            .strip_suffix(')')
                            .is_some_and(|v| v.split(',').any(|x| x.trim() == scope))
                })
        })
    }

    fn fetch_allowed(&self, host: &str) -> bool {
        self.tokens.iter().any(|(t, _)| {
            if t == "fetch" {
                return true;
            }
            let Some(scope) = t.strip_prefix("fetch(").and_then(|v| v.strip_suffix(')')) else {
                return false;
            };
            scope
                .split(',')
                .map(|x| x.trim().to_ascii_lowercase())
                .filter(|x| !x.is_empty())
                .any(|x| {
                    host == x.as_str()
                        || host
                            .strip_suffix(x.as_str())
                            .is_some_and(|p| p.ends_with('.'))
                })
        })
    }

    pub fn check_rpc(&self, method: Option<&str>, loc: Location, path: &str, r: &mut Report) {
        if !self.present {
            return;
        }
        let Some(method) = method else {
            r.limit("rpc_grant_scope_unresolved");
            return;
        };
        if !self.has_scope("invokeRpc", method) {
            r.add(Finding {
                rule: "rpc-outside-grant".into(),
                severity: Severity::Caution,
                confidence: Confidence::Direct,
                category: "permissions".into(),
                symbol: method.into(),
                message: "Resolved RPC method is not covered by declared invokeRpc grant; host policy remains authoritative".into(),
                location: loc,
                origins: vec![],
                artifact: path.into(),
            });
        }
    }

    pub fn check(
        &self,
        symbol: &str,
        arg: Option<&str>,
        loc: Location,
        path: &str,
        r: &mut Report,
    ) {
        if !self.present {
            return;
        }
        let account = crate::rules::account_grant(symbol);
        let expected = match symbol {
            _ if account.is_some() => account.map_or("", |(grant, _)| grant),
            "fetch" | "globalThis.fetch" | "inu.fetch" => "fetch",
            "inu.clipboard.read" | "inu.clipboard.getText" => "clipboard.read",
            "inu.clipboard.write" => "clipboard.write",
            "inu.invokeRaw" | "inu.account.invokeRaw" => "unsafe.invokeRaw",
            "inu.openUrl" => "openUrl",
            "inu.onNewMessage"
            | "inu.onMessageEdited"
            | "inu.onMessageDeleted"
            | "inu.onUpdate" => "onUpdate",
            "inu.interceptUpdate" => "interceptUpdate",
            "inu.interceptRpc" => "interceptRpc",
            "inu.interceptSendMessage" => "interceptSendMessage",
            "inu.filterMessages" => "filterMessages",
            "inu.onAppVisibilityChange" => "onAppVisibilityChange",
            _ if crate::rules::prefix(symbol, "inu.sqlite") => "sqlite",
            _ if crate::rules::prefix(symbol, "inu.jvm") => "unsafe.jvm",
            _ if crate::rules::prefix(symbol, "inu.xposed") => "unsafe.xposed",
            _ if crate::rules::prefix(symbol, "inu.fs") => "fs",
            _ => return,
        };
        let missing = !(self.has(expected) || (expected == "fs" && self.has("unsafe.fs")))
            || (expected == "unsafe.xposed" && !self.has("unsafe.jvm"));
        let mut scope_mismatch = false;
        if expected == "fetch" && !missing {
            if let Some(url) = arg {
                if let Some(host) = host(url) {
                    scope_mismatch = !self.fetch_allowed(&host);
                } else if !self.tokens.iter().any(|(t, _)| t == "fetch") {
                    r.limit("fetch_scope_not_resolved");
                }
            } else if !self.tokens.iter().any(|(t, _)| t == "fetch") {
                r.limit("fetch_scope_not_resolved");
            }
        }
        // Exact, documented scopes for these methods. Unknown/dynamic methods
        // remain the host's responsibility; a bare grant covers all its scopes.
        let dynamic_scope;
        let required_scope = match symbol {
            _ if account.is_some() => account.and_then(|(_, scope)| scope),
            "inu.onNewMessage" => Some("new_message"),
            "inu.onMessageEdited" => Some("edit_message"),
            "inu.onMessageDeleted" => Some("delete_message"),
            "inu.onUpdate" | "inu.interceptUpdate" | "inu.interceptRpc" => {
                if let Some(a) = arg {
                    dynamic_scope = a.to_owned();
                    Some(dynamic_scope.as_str())
                } else {
                    None
                }
            }
            _ => None,
        };
        if !missing {
            if let Some(scope) = required_scope {
                if !self.has_scope(expected, scope) {
                    r.add(Finding {
                        rule: "api-outside-grant-scope".into(),
                        severity: Severity::Caution,
                        confidence: Confidence::Direct,
                        category: "permissions".into(),
                        symbol: format!("{expected}({scope})"),
                        message: "Resolved API requires a scope not declared by the manifest; host policy is authoritative".into(),
                        location: loc.clone(),
                        origins: vec![],
                        artifact: path.into(),
                    });
                }
            }
        }
        if missing || scope_mismatch {
            r.add(Finding {
                rule: (if missing {
                    "missing-grant"
                } else {
                    "fetch-outside-grant"
                })
                .into(),
                severity: Severity::Caution,
                confidence: Confidence::Direct,
                category: "permissions".into(),
                symbol: expected.into(),
                message: "API use appears outside declared grants; host should reject it".into(),
                location: loc,
                origins: vec![],
                artifact: path.into(),
            });
        }
    }
}

fn parse_authority_host(authority: &str) -> Option<String> {
    if authority.is_empty()
        || !authority.is_ascii()
        || authority.contains(['@', '\\', '%', '[', ']'])
        || authority
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        return None;
    }
    let host_part = match authority.split_once(':') {
        Some((h, port)) => {
            if port.is_empty()
                || port.len() > 5
                || !port.bytes().all(|b| b.is_ascii_digit())
                || port.parse::<u16>().is_err()
            {
                return None;
            }
            h
        }
        None => authority,
    };
    let h = host_part.trim_end_matches('.').to_ascii_lowercase();
    if h.is_empty()
        || !h
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
    {
        return None;
    }
    Some(h)
}

fn host_for_schemes(url: &str, schemes: &[&str]) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    if !schemes.iter().any(|s| scheme.eq_ignore_ascii_case(s)) {
        return None;
    }
    if !url.is_ascii()
        || url
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    parse_authority_host(authority)
}

// Conservative ASCII HTTP(S) host extraction. Unusual URL forms remain unknown.
pub(crate) fn host(url: &str) -> Option<String> {
    host_for_schemes(url, &["http", "https"])
}

pub(crate) fn network_host(url: &str) -> Option<String> {
    host_for_schemes(url, &["http", "https", "ws", "wss"])
}

// entiny: Only extract a host from an interpolated URL prefix when authority is closed by /, ? or #.
pub(crate) fn prefix_network_host(prefix: &str) -> Option<String> {
    let (scheme, rest) = prefix.split_once("://")?;
    if !["http", "https", "ws", "wss"]
        .iter()
        .any(|s| scheme.eq_ignore_ascii_case(s))
    {
        return None;
    }
    let delim = rest.find(['/', '?', '#'])?;
    parse_authority_host(&rest[..delim])
}

pub(crate) fn bare_host(raw: &str) -> Option<String> {
    if raw.contains("://") || raw.contains(['/', '?', '#']) {
        return None;
    }
    let h = parse_authority_host(raw)?;
    (h == "localhost" || h.contains('.')).then_some(h)
}

pub(crate) fn extract_embedded_hosts(s: &str) -> Vec<String> {
    let mut hosts = Vec::new();
    let lower = s.to_ascii_lowercase();
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find("://") {
        let sep = pos + rel;
        let scheme_start = [5usize, 4, 3, 2].into_iter().find_map(|len| {
            let start = sep.checked_sub(len)?;
            let cand = lower.get(start..sep)?;
            if matches!(cand, "https" | "http" | "wss" | "ws")
                && (start == 0 || !lower.as_bytes()[start - 1].is_ascii_alphanumeric())
            {
                Some(start)
            } else {
                None
            }
        });
        if let Some(start) = scheme_start {
            let tail = &s[start..];
            let end = tail
                .find(|c: char| {
                    c.is_ascii_whitespace()
                        || c.is_ascii_control()
                        || matches!(c, '"' | '\'' | '<' | '>' | ')' | ']' | '}' | ',' | ';')
                })
                .unwrap_or(tail.len());
            if let Some(h) = network_host(&tail[..end]) {
                if !hosts.contains(&h) {
                    hosts.push(h);
                }
            }
        }
        pos = sep + 3;
    }
    hosts
}
