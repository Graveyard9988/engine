//! InuAssets footer, based on entinyGram's PluginAssets.kt. Strict subset:
//! reject malformed/noncanonical data, never trust a MIME label as safety proof.
use crate::{Report, MAX_BYTES};
use base64::{
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
    Engine as _,
};
use std::collections::BTreeSet;
use tree_sitter::Node;
const START: &str = "/* ==InuAssets==";
const END: &str = "==/InuAssets== */";

pub(crate) fn extract(root: Node<'_>, s: &str, r: &mut Report, out: &mut Vec<(String, Vec<u8>)>) {
    let trimmed = s.trim_end();
    let Some(start) = trimmed.rfind(START) else {
        if trimmed.ends_with(END) {
            r.limit("invalid_inu_assets_footer");
        }
        return;
    };
    if !trimmed.ends_with(END) {
        // An actual footer comment not at EOF cannot be accepted by this parser.
        if (start == 0 || s.as_bytes()[start - 1] == b'\n')
            && root
                .descendant_for_byte_range(start, start + START.len())
                .is_some_and(|n| n.kind() == "comment")
        {
            r.limit("invalid_inu_assets_footer");
        }
        return;
    }
    if start != 0 && s.as_bytes()[start - 1] != b'\n' {
        r.limit("invalid_inu_assets_footer");
        return;
    }
    // Do not interpret a marker in a JS string or template as a footer.
    let Some(last) = root
        .named_child_count()
        .checked_sub(1)
        .and_then(|i| root.named_child(i))
    else {
        r.limit("invalid_inu_assets_footer");
        return;
    };
    if last.kind() != "comment" || last.start_byte() != start || last.end_byte() != trimmed.len() {
        r.limit("invalid_inu_assets_footer");
        return;
    }
    let mut lines = trimmed[start..].lines();
    if lines.next().map(str::trim) != Some(START) {
        r.limit("invalid_inu_assets_footer");
        return;
    }
    let mut seen = BTreeSet::new();
    let mut current: Option<String> = None;
    let mut encoded = Vec::new();
    let mut ended = false;
    for line in lines {
        let t = line.trim();
        if t == END || t.starts_with("@asset ") {
            if let Some(name) = current.take() {
                if out.len() >= 64 {
                    r.limit("inu_asset_count_limit");
                    return;
                }
                let data = STANDARD
                    .decode(&encoded)
                    .or_else(|_| STANDARD_NO_PAD.decode(&encoded));
                let Ok(data) = data else {
                    r.limit("invalid_inu_asset_base64");
                    return;
                };
                if out
                    .iter()
                    .map(|(_, b)| b.len())
                    .sum::<usize>()
                    .saturating_add(data.len())
                    > MAX_BYTES
                {
                    r.limit("inu_asset_byte_budget");
                    return;
                }
                out.push((format!("asset@{}:{name}", seen.len()), data));
                encoded.clear();
            }
            if t == END {
                ended = true;
                break;
            }
            let mut parts = t.split_whitespace();
            let _ = parts.next();
            let (Some(name), Some(mime), None) = (parts.next(), parts.next(), parts.next()) else {
                r.limit("invalid_inu_asset_directive");
                return;
            };
            let mime_ok = mime.split_once('/').is_some_and(|(a, b)| {
                [a, b].iter().all(|p| {
                    !p.is_empty()
                        && p.bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"_.+-".contains(&c))
                })
            });
            if name.len() > 160
                || name.chars().any(char::is_control)
                || name.contains(['\\', ':'])
                || name.starts_with('/')
                || name
                    .split('/')
                    .any(|p| p.is_empty() || p == "." || p == "..")
                || !mime_ok
                || !seen.insert(name)
            {
                r.limit("invalid_or_duplicate_inu_asset");
                return;
            }
            current = Some(name.to_owned());
        } else if !t.is_empty() {
            if current.is_none()
                || !t
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"+/=".contains(&c))
                || encoded.len().saturating_add(t.len()) > MAX_BYTES
            {
                r.limit("invalid_inu_asset_payload");
                return;
            }
            encoded.extend_from_slice(t.as_bytes());
        }
    }
    if !ended {
        r.limit("invalid_inu_assets_footer");
    }
}
