use crate::Result;
use indexmap::IndexMap;
use regex::{Captures, Regex};
use std::sync::LazyLock;

use super::{line_endings, linebreak, utf8};

static TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?s)^<([A-Za-z_][\w.:-]*)((?:\s+[\w.:-]+\s*=\s*(?:"[^"]*"|'[^']*'))*)\s*(/?)>"#)
        .unwrap()
});
static ATTR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"([\w.:-]+)\s*=\s*(?:"([^"]*)"|'([^']*)')"#).unwrap());
static ENTITY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"&(#x[0-9a-fA-F]+|#[0-9]+|[a-zA-Z]+);?").unwrap());
static INDENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n([ \t]+)<").unwrap());

#[derive(Debug, PartialEq, Eq)]
struct Node {
    tag: String,
    attrs: Vec<(String, String)>,
    text: String,
    children: Vec<(Node, String)>,
}

impl Node {
    fn normalize(&mut self) {
        self.attrs
            .sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
        self.text = trim(&self.text).to_owned();
        for (_, tail) in &mut self.children {
            *tail = trim(tail).to_owned();
        }
    }
}

fn trim(text: &str) -> &str {
    text.trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
}

fn entities(raw: &str) -> Result<String> {
    let mut result = String::new();
    let mut last = 0;
    for matched in ENTITY.captures_iter(raw) {
        let whole = matched.get(0).unwrap();
        if !whole.as_str().ends_with(';') {
            return Err(format!("malformed entity in resource XML: {}", whole.as_str()).into());
        }
        let name = &matched[1];
        let decoded = match name {
            "lt" => '<',
            "gt" => '>',
            "amp" => '&',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                let code = if let Some(hex) = name.strip_prefix("#x") {
                    u32::from_str_radix(hex, 16)?
                } else if let Some(decimal) = name.strip_prefix('#') {
                    decimal.parse()?
                } else {
                    return Err(
                        format!("undefined entity in resource XML: {}", whole.as_str()).into(),
                    );
                };
                char::from_u32(code).ok_or("invalid scalar in resource XML")?
            }
        };
        result.push_str(&raw[last..whole.start()]);
        result.push(decoded);
        last = whole.end();
    }
    result.push_str(&raw[last..]);
    Ok(result)
}

fn add_text(stack: &mut [(Node, usize)], text: String) -> Result<()> {
    if let Some((node, _)) = stack.last_mut() {
        if let Some((_, tail)) = node.children.last_mut() {
            tail.push_str(&text);
        } else {
            node.text.push_str(&text);
        }
    } else if !trim(&text).is_empty() {
        return Err("text outside the resource XML root".into());
    }
    Ok(())
}

struct Resources<'a> {
    entries: IndexMap<String, (Node, &'a str)>,
    closing: usize,
}

fn record<'a>(
    entries: &mut IndexMap<String, (Node, &'a str)>,
    node: Node,
    raw: &'a str,
) -> Result<()> {
    let name = node
        .attrs
        .iter()
        .find_map(|(key, name)| (key == "name").then_some(name));
    let Some(name) = name.filter(|n| !n.is_empty()) else {
        return Err("resource XML contains missing or duplicate name".into());
    };
    if entries.contains_key(name) {
        return Err(format!("resource XML contains missing or duplicate name: {name}").into());
    }
    entries.insert(name.clone(), (node, raw));
    Ok(())
}

fn attributes(caps: Captures<'_>) -> Result<Vec<(String, String)>> {
    ATTR.captures_iter(&caps[2])
        .map(|a| {
            Ok((
                a[1].to_owned(),
                entities(a.get(2).or_else(|| a.get(3)).unwrap().as_str())?,
            ))
        })
        .collect()
}

fn resources(xml: &str) -> Result<Resources<'_>> {
    if xml.contains("<!DOCTYPE") || xml.contains("<!ENTITY") {
        return Err("resource XML must not declare entities or a doctype".into());
    }
    let mut entries = IndexMap::new();
    let mut stack: Vec<(Node, usize)> = Vec::new();
    let mut root_seen = false;
    let mut closing = None;
    let mut i = 0;
    while i < xml.len() {
        let Some(lt) = xml[i..].find('<').map(|n| i + n) else {
            add_text(&mut stack, entities(&xml[i..])?)?;
            break;
        };
        add_text(&mut stack, entities(&xml[i..lt])?)?;
        let tail = &xml[lt..];
        if let Some(comment) = tail.strip_prefix("<!--") {
            i = lt
                + 7
                + comment
                    .find("-->")
                    .ok_or("unterminated comment in resource XML")?;
        } else if let Some(cdata) = tail.strip_prefix("<![CDATA[") {
            let end = cdata
                .find("]]>")
                .ok_or("unterminated CDATA in resource XML")?;
            add_text(&mut stack, cdata[..end].to_owned())?;
            i = lt + 12 + end;
        } else if let Some(pi) = tail.strip_prefix("<?") {
            i = lt
                + 4
                + pi.find("?>")
                    .ok_or("unterminated processing instruction in resource XML")?;
        } else if let Some(tag) = tail.strip_prefix("</") {
            let end = tag
                .find('>')
                .ok_or("unterminated closing tag in resource XML")?;
            let tag = trim(&tag[..end]);
            let (mut node, start) = stack
                .pop()
                .ok_or_else(|| format!("mismatched tag in resource XML: {tag}"))?;
            if node.tag != tag {
                return Err(format!("mismatched tag in resource XML: {tag}").into());
            }
            i = lt + end + 3;
            node.normalize();
            match stack.len() {
                0 => closing = Some(lt),
                1 => record(&mut entries, node, &xml[start..i])?,
                _ => stack
                    .last_mut()
                    .unwrap()
                    .0
                    .children
                    .push((node, String::new())),
            }
        } else {
            let end = tail.find('>').ok_or("malformed tag in resource XML")?;
            let tag = TAG
                .captures(&tail[..=end])
                .ok_or("malformed tag in resource XML")?;
            let top = stack.is_empty();
            if top {
                if root_seen {
                    return Err("resource XML has more than one root".into());
                }
                if &tag[1] != "resources" {
                    return Err("resource XML root must be resources".into());
                }
                root_seen = true;
            }
            let self_closing = &tag[3] == "/";
            let mut node = Node {
                tag: tag[1].to_owned(),
                attrs: attributes(tag)?,
                text: String::new(),
                children: Vec::new(),
            };
            i = lt + end + 1;
            if self_closing {
                node.normalize();
                match stack.len() {
                    0 => closing = Some(lt),
                    1 => record(&mut entries, node, &xml[lt..i])?,
                    _ => stack
                        .last_mut()
                        .unwrap()
                        .0
                        .children
                        .push((node, String::new())),
                }
            } else {
                stack.push((node, lt));
            }
        }
    }
    if !root_seen || !stack.is_empty() {
        return Err("resource XML is not well-formed".into());
    }
    Ok(Resources {
        entries,
        closing: closing.ok_or("resource XML is not well-formed")?,
    })
}

pub(super) fn merge(current: &[u8], payload: &[u8], target: &str) -> Result<Vec<u8>> {
    let current_text = utf8(current)?;
    let incoming = resources(utf8(payload)?)?;
    let present = resources(current_text)?;
    let mut missing = Vec::new();
    for (name, (node, raw)) in incoming.entries {
        match present.entries.get(&name) {
            Some((have, _)) if *have != node => {
                return Err(format!("resource conflict in {target}: {name}").into());
            }
            None => missing.push(raw),
            _ => {}
        }
    }
    if missing.is_empty() {
        return Ok(current.to_vec());
    }
    let closing = present.closing;
    if !current_text[closing..].starts_with("</") {
        return Err(format!("resource target needs an explicit closing tag: {target}").into());
    }
    let eol = linebreak(current);
    let indent = INDENT
        .captures(current_text)
        .and_then(|caps| caps.get(1))
        .map_or("    ", |m| m.as_str());
    let head = &current_text[..closing];
    let mut result = String::with_capacity(current.len() + payload.len());
    result.push_str(head);
    if !head.is_empty() && !head.ends_with(['\n', '\r']) {
        result.push_str(eol);
    }
    for raw in missing {
        result.push_str(indent);
        result.push_str(&line_endings(raw, eol));
        result.push_str(eol);
    }
    result.push_str(&current_text[closing..]);
    resources(&result)?;
    Ok(result.into_bytes())
}
