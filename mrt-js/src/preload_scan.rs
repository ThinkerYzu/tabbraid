//! The loads an HTML document's source asks for, found before the document is parsed, as Firefox's
//! speculative parser finds them (nsHtml5TreeBuilder in speculative mode, nsHtml5SpeculativeLoad):
//! each `<script>` with a `src` and each `<link>` with an `href`, with its attributes, and each `<base>`
//! with an `href`, which the URLs after it resolve against. bridge.js starts
//! their fetches together (`__mrt.prefetchParsed`), and the parser takes each answer when it reaches
//! the element. Without it, the parser fetched each one when it got there, one round trip after
//! another: Discord's login page waited about 21 s for its 597 scripts and stylesheets (B415).
//!
//! The scan is a light tokenizer, not the parser: it skips comments, the contents of raw-text and
//! RCDATA elements and of `<template>`. What it gets wrong costs nothing but a fetch: an element it
//! misses is fetched when the parser reaches it, as before, and a load no element asks for is
//! cancelled once the document is parsed.
//!
//! What `document.write` puts behind a script that blocks the parser is scanned too, for its `blob:` URLs
//! (host.rs `mrt_dom_scan_pending`).

use serde_json::{Map, Value};

/// The elements whose contents are text up to their end tag (HTML's raw text and RCDATA elements,
/// and `<noscript>`, which is raw text with scripting enabled).
const TEXT_ELEMENTS: &[&str] = &["script", "style", "textarea", "title", "xmp", "iframe", "noembed", "noframes", "noscript"];

/// The `<script src>`, `<link href>` and `<base href>` start tags of `html` outside templates, in document order, as
/// `{"tag": "script"|"link"|"base", "attrs": {name: value}}` (names lowercase, the first of a repeated name).
/// It stops at a `<meta http-equiv=content-security-policy>`: the loads after it are subject to that
/// policy, which only the parser's path applies.
pub fn scan(html: &str) -> Vec<Value> {
    let s = html.as_bytes();
    let mut out = Vec::new();
    let mut template = 0usize;
    let mut i = 0;
    while let Some(off) = find(s, i, b"<") {
        i = off + 1;
        if s[i..].starts_with(b"!--") {
            // (`<!-->` and `<!--->` end at once)
            let body = i + 3;
            i = if s[body..].starts_with(b">") { body + 1 }
                else if s[body..].starts_with(b"->") { body + 2 }
                else { find(s, body, b"-->").map_or(s.len(), |e| e + 3) };
            continue;
        }
        if s[i..].starts_with(b"!") || s[i..].starts_with(b"?") {
            i = find(s, i, b">").map_or(s.len(), |e| e + 1);
            continue;
        }
        let end_tag = s[i..].starts_with(b"/");
        let name_at = if end_tag { i + 1 } else { i };
        if !s.get(name_at).is_some_and(u8::is_ascii_alphabetic) {
            continue;
        }
        let mut j = name_at;
        while j < s.len() && !matches!(s[j], b'\t' | b'\n' | b'\x0c' | b'\r' | b' ' | b'/' | b'>') { j += 1; }
        let name = String::from_utf8_lossy(&s[name_at..j]).to_ascii_lowercase();
        // (a tag that does not end makes no element, or its end is still to be written)
        let Some((attrs, after)) = attributes(s, j) else { break };
        i = after;
        if end_tag {
            if name == "template" { template = template.saturating_sub(1); }
            continue;
        }
        match name.as_str() {
            "template" => template += 1,
            "plaintext" => break,
            "meta" if attrs.get("http-equiv").and_then(Value::as_str)
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("content-security-policy")) => break,
            "script" if template == 0 && attrs.contains_key("src") => out.push(load("script", attrs)),
            "link" | "base" if template == 0 && attrs.contains_key("href") => out.push(load(&name, attrs)),
            _ => {}
        }
        if TEXT_ELEMENTS.contains(&name.as_str()) {
            i = end_of_text(s, i, &name);
        }
    }
    out
}

fn load(tag: &str, attrs: Map<String, Value>) -> Value {
    serde_json::json!({ "tag": tag, "attrs": attrs })
}

fn find(s: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    if from >= s.len() { return None; }
    s[from..].windows(needle.len()).position(|w| w == needle).map(|p| p + from)
}

/// Where the text of element `name`, starting at `from`, ends: at its end tag `</name` followed by
/// whitespace, `/` or `>`, ASCII case-insensitive (the end of the source without one).
fn end_of_text(s: &[u8], from: usize, name: &str) -> usize {
    let mut i = from;
    while let Some(lt) = find(s, i, b"</") {
        let at = lt + 2;
        let after = at + name.len();
        if after <= s.len() && s[at..after].eq_ignore_ascii_case(name.as_bytes())
            && s.get(after).is_none_or(|c| matches!(c, b'\t' | b'\n' | b'\x0c' | b'\r' | b' ' | b'/' | b'>')) {
            return lt;
        }
        i = at;
    }
    s.len()
}

/// The attributes of the start tag whose name ends at `from`, and where the tag ends (after its `>`); None
/// when the source ends before the tag does.
fn attributes(s: &[u8], from: usize) -> Option<(Map<String, Value>, usize)> {
    let mut attrs = Map::new();
    let mut i = from;
    loop {
        while i < s.len() && matches!(s[i], b'\t' | b'\n' | b'\x0c' | b'\r' | b' ' | b'/') { i += 1; }
        if i >= s.len() { return None; }
        if s[i] == b'>' { return Some((attrs, i + 1)); }
        // (a name may start with `=`, as the tokenizer's attribute name state allows)
        let name_at = i;
        i += 1;
        while i < s.len() && !matches!(s[i], b'\t' | b'\n' | b'\x0c' | b'\r' | b' ' | b'/' | b'>' | b'=') { i += 1; }
        let name = String::from_utf8_lossy(&s[name_at..i]).to_ascii_lowercase();
        while i < s.len() && matches!(s[i], b'\t' | b'\n' | b'\x0c' | b'\r' | b' ') { i += 1; }
        let mut value = String::new();
        if i < s.len() && s[i] == b'=' {
            i += 1;
            while i < s.len() && matches!(s[i], b'\t' | b'\n' | b'\x0c' | b'\r' | b' ') { i += 1; }
            let raw = match s.get(i) {
                Some(&q @ (b'"' | b'\'')) => {
                    let end = s[i + 1..].iter().position(|&c| c == q).map_or(s.len(), |p| p + i + 1);
                    let raw = &s[i + 1..end];
                    i = (end + 1).min(s.len());
                    raw
                }
                _ => {
                    let at = i;
                    while i < s.len() && !matches!(s[i], b'\t' | b'\n' | b'\x0c' | b'\r' | b' ' | b'>') { i += 1; }
                    &s[at..i]
                }
            };
            value = decode(&String::from_utf8_lossy(raw));
        }
        attrs.entry(name).or_insert(Value::String(value));
    }
}

/// An attribute value with its character references decoded: numeric ones and the named ones URLs
/// and types use. Another named one stays as written (the element's real URL then differs, and the
/// parser fetches it itself).
fn decode(v: &str) -> String {
    if !v.contains('&') { return v.to_owned(); }
    let mut out = String::with_capacity(v.len());
    let mut rest = v;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let semi = rest[1..].find(';').map(|p| p + 1).filter(|&p| p <= 10);
        let decoded = semi.and_then(|p| {
            let body = &rest[1..p];
            let c = match body {
                "amp" => Some('&'), "lt" => Some('<'), "gt" => Some('>'), "quot" => Some('"'), "apos" => Some('\''),
                _ if body.starts_with("#x") || body.starts_with("#X") => u32::from_str_radix(&body[2..], 16).ok().and_then(char::from_u32),
                _ if body.starts_with('#') => body[1..].parse().ok().and_then(char::from_u32),
                _ => None,
            };
            c.map(|c| (c, p + 1))
        });
        match decoded {
            Some((c, len)) => { out.push(c); rest = &rest[len..]; }
            None => { out.push('&'); rest = &rest[1..]; }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(html: &str) -> Vec<String> {
        scan(html).iter().map(|v| {
            let a = v["attrs"].as_object().unwrap();
            format!("{} {}", v["tag"].as_str().unwrap(), a.get("src").or(a.get("href")).unwrap().as_str().unwrap())
        }).collect()
    }

    #[test]
    fn finds_scripts_and_links_in_order() {
        let html = r#"<!doctype html><html><head><LINK rel=stylesheet href="a.css"><script src='b.js'></script>
            <script>var s = "<script src=x.js></script>";</script><link rel="preload" href=c.js as=script>
            </head><body><SCRIPT type="text/javascript" SRC=d.js?a=1&amp;b=2&#x26;c=3></SCRIPT></body></html>"#;
        assert_eq!(tags(html), ["link a.css", "script b.js", "link c.js", "script d.js?a=1&b=2&c=3"]);
    }

    #[test]
    fn skips_comments_text_elements_and_templates() {
        let html = r#"<!-- <script src=a.js></script> --><!--><script src=b.js></script>
            <textarea><script src=c.js></script></textarea><title><link href=d.css></title>
            <noscript><link rel=stylesheet href=e.css></noscript><template><script src=f.js></script></template>
            <style>/* </styles> <link href=g.css> */</style><script src=h.js></script>"#;
        assert_eq!(tags(html), ["script b.js", "script h.js"]);
    }

    #[test]
    fn finds_bases_where_they_are() {
        assert_eq!(tags(r#"<script src=a.js></script><template><base href=/t/></template><base target=_top><base href="/app/"><link href=b.css>"#),
            ["script a.js", "base /app/", "link b.css"]);
    }

    #[test]
    fn leaves_out_a_tag_that_does_not_end() {
        assert_eq!(tags("<script src=a.js></script><script src=b.js"), ["script a.js"]);
        assert_eq!(tags(r#"<script src=a.js></script><link href="b.css>"#), ["script a.js"]);
    }

    #[test]
    fn stops_at_a_meta_csp_and_plaintext() {
        assert_eq!(tags(r#"<script src=a.js></script><meta http-equiv="Content-Security-Policy" content="script-src 'none'"><script src=b.js></script>"#), ["script a.js"]);
        assert_eq!(tags("<script src=a.js></script><plaintext><script src=b.js></script>"), ["script a.js"]);
    }

    #[test]
    fn first_attribute_wins_and_bare_attributes_are_empty() {
        let v = scan("<script src=a.js src=b.js nomodule async></script>");
        assert_eq!(v[0]["attrs"]["src"], "a.js");
        assert_eq!(v[0]["attrs"]["nomodule"], "");
        assert_eq!(v[0]["attrs"]["async"], "");
    }
}
