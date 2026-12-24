//! A loaded document's character encoding, as Gecko determines and decodes it (B282).
//!
//! HTML (`nsHTMLDocument::StartDocumentLoad` and `nsHtml5StreamParser`), highest priority first:
//!
//! | Source | Gecko |
//! |--------|-------|
//! | a byte order mark | `kCharsetFromByteOrderMark` (encoding_rs's `decode` sniffs it) |
//! | the Content-Type charset | `TryChannelCharset` |
//! | a `<meta charset>` or `<meta http-equiv=content-type>` early in the document | `internalEncodingDeclaration`, `PreferredForInternalEncodingDecl` |
//! | the parent frame's encoding, when same-origin and ASCII-compatible | `TryParentCharset` |
//! | chardetng's guess from the bytes and the host's top-level domain, never UTF-8 for a remote document | `nsHtml5StreamParser::GuessEncoding` |
//!
//! XML (`XMLDocument::StartDocumentLoad`, expat): BOM, Content-Type charset, the XML declaration's
//! `encoding`, else UTF-8.

pub use encoding_rs::UTF_8;
use encoding_rs::{EncoderResult, Encoding, REPLACEMENT, UTF_16BE, UTF_16LE, WINDOWS_1252, X_USER_DEFINED};

/// The `charset` parameter of a Content-Type value (MIME Sniffing's parameters, as Gecko's
/// `net_ParseContentType` reads them: the first charset wins, quotes removed).
pub fn charset_param(content_type: &str) -> Option<&str> {
    for param in content_type.split(';').skip(1) {
        let Some((name, value)) = param.split_once('=') else { continue };
        if name.trim().eq_ignore_ascii_case("charset") {
            let value = value.trim().trim_matches('"').trim();
            if !value.is_empty() {
                return Some(value);
            }
        }
    }
    None
}

/// The encoding a Content-Type's charset names, if it names one.
pub fn transport_encoding(content_type: &str) -> Option<&'static Encoding> {
    Encoding::for_label(charset_param(content_type)?.as_bytes())
}

/// The encoding of a `<meta>` declaration's label, as `PreferredForInternalEncodingDecl` takes it:
/// UTF-16 becomes UTF-8 and x-user-defined windows-1252 (HTML #prescan-a-byte-stream-to-determine-its-encoding).
fn meta_encoding(label: &[u8]) -> Option<&'static Encoding> {
    let e = Encoding::for_label(label)?;
    Some(if e == UTF_16BE || e == UTF_16LE {
        UTF_8
    } else if e == X_USER_DEFINED {
        WINDOWS_1252
    } else {
        e
    })
}

const WS: &[u8] = b"\t\n\x0c\r ";
fn is_ws(b: u8) -> bool {
    WS.contains(&b)
}

/// HTML's "get an attribute" step of the prescan: the attribute at `*i` (lowercased name, raw
/// value), advancing `*i`; None at the tag's end.
fn get_attribute(bytes: &[u8], i: &mut usize) -> Option<(Vec<u8>, Vec<u8>)> {
    let n = bytes.len();
    while *i < n && (is_ws(bytes[*i]) || bytes[*i] == b'/') {
        *i += 1;
    }
    if *i >= n || bytes[*i] == b'>' {
        return None;
    }
    let mut name = Vec::new();
    let mut value = Vec::new();
    // the name
    loop {
        if *i >= n {
            return None;
        }
        let c = bytes[*i];
        if c == b'=' && !name.is_empty() {
            *i += 1;
            break;
        }
        if is_ws(c) {
            // spaces, then maybe '='
            while *i < n && is_ws(bytes[*i]) {
                *i += 1;
            }
            if *i < n && bytes[*i] == b'=' {
                *i += 1;
                break;
            }
            return Some((name, value));
        }
        if c == b'/' || c == b'>' {
            return Some((name, value));
        }
        name.push(c.to_ascii_lowercase());
        *i += 1;
    }
    while *i < n && is_ws(bytes[*i]) {
        *i += 1;
    }
    if *i >= n {
        return None;
    }
    let c = bytes[*i];
    if c == b'"' || c == b'\'' {
        *i += 1;
        while *i < n && bytes[*i] != c {
            value.push(bytes[*i].to_ascii_lowercase());
            *i += 1;
        }
        if *i >= n {
            return None;
        }
        *i += 1;
        return Some((name, value));
    }
    if c == b'>' {
        return Some((name, value));
    }
    while *i < n && !is_ws(bytes[*i]) && bytes[*i] != b'>' {
        value.push(bytes[*i].to_ascii_lowercase());
        *i += 1;
    }
    Some((name, value))
}

/// HTML #algorithm-for-extracting-a-character-encoding-from-a-meta-element: the label after
/// `charset=` in a content attribute's value.
fn charset_from_content(content: &[u8]) -> Option<Vec<u8>> {
    let mut i = 0;
    let n = content.len();
    loop {
        let at = content[i..].windows(7).position(|w| w == b"charset")?;
        i += at + 7;
        while i < n && is_ws(content[i]) {
            i += 1;
        }
        if i < n && content[i] == b'=' {
            i += 1;
            break;
        }
    }
    while i < n && is_ws(content[i]) {
        i += 1;
    }
    if i >= n {
        return None;
    }
    let c = content[i];
    if c == b'"' || c == b'\'' {
        let end = content[i + 1..].iter().position(|&b| b == c)?;
        return Some(content[i + 1..i + 1 + end].to_vec());
    }
    let end = content[i..].iter().position(|&b| is_ws(b) || b == b';').map_or(n, |e| i + e);
    Some(content[i..end].to_vec())
}

/// Where Gecko stops honouring a `<meta>` charset: one that starts in the first 1024 bytes, or later
/// while the head has not ended and no template started (`nsHtml5StreamParser`'s
/// `UNCONDITIONAL_META_SCAN_BOUNDARY` and `TemplatePushedOrHeadPopped`). The head's end is taken at
/// the first `</head`, `<body` or `<template` after the 1024 bytes.
fn meta_scan_limit(bytes: &[u8]) -> usize {
    const BOUNDARY: usize = 1024;
    if bytes.len() <= BOUNDARY {
        return bytes.len();
    }
    let lower: Vec<u8> = bytes.iter().map(u8::to_ascii_lowercase).collect();
    // the head ended (or a template started) before the boundary: the boundary
    for pat in [&b"</head"[..], b"<body", b"<template"] {
        if lower[..BOUNDARY].windows(pat.len()).any(|w| w == pat) {
            return BOUNDARY;
        }
    }
    [&b"</head"[..], b"<body", b"<template"]
        .iter()
        .filter_map(|pat| lower[BOUNDARY..].windows(pat.len()).position(|w| w == *pat).map(|p| BOUNDARY + p))
        .min()
        .unwrap_or(bytes.len())
}

/// The encoding a `<meta>` near the start of an HTML document declares (HTML #prescan-a-byte-stream-to-determine-its-encoding,
/// over the part Gecko honours).
pub fn prescan(bytes: &[u8]) -> Option<&'static Encoding> {
    let limit = meta_scan_limit(bytes);
    let n = bytes.len();
    let mut i = 0;
    while i < limit {
        let rest = &bytes[i..];
        if rest.starts_with(b"<!--") {
            // to the end of the comment: "-->" whose "--" may be the opening one's
            i = match bytes[i + 2..].windows(3).position(|w| w == b"-->") {
                Some(p) => i + 2 + p + 3,
                None => return None,
            };
            continue;
        }
        let tag5 = rest.len() >= 6 && rest[..5].eq_ignore_ascii_case(b"<meta") && (is_ws(rest[5]) || rest[5] == b'/');
        if tag5 {
            i += 6;
            let mut seen: Vec<Vec<u8>> = Vec::new();
            let mut got_pragma = false;
            let mut need_pragma: Option<bool> = None;
            let mut charset: Option<&'static Encoding> = None;
            while let Some((name, value)) = get_attribute(bytes, &mut i) {
                if seen.contains(&name) {
                    continue;
                }
                seen.push(name.clone());
                match name.as_slice() {
                    b"http-equiv" if value == b"content-type" => got_pragma = true,
                    b"content" if charset.is_none() => {
                        if let Some(label) = charset_from_content(&value) {
                            if let Some(e) = Encoding::for_label(&label) {
                                charset = Some(e);
                                need_pragma = Some(true);
                            }
                        }
                    }
                    b"charset" => {
                        charset = Encoding::for_label(&value);
                        need_pragma = Some(false);
                    }
                    _ => {}
                }
            }
            match (need_pragma, charset) {
                (Some(true), Some(_)) if !got_pragma => {}
                (Some(_), Some(e)) => return meta_encoding(e.name().as_bytes()),
                _ => {}
            }
            continue;
        }
        let is_tag = rest.len() >= 2 && rest[0] == b'<' && (rest[1].is_ascii_alphabetic() || (rest[1] == b'/' && rest.len() >= 3 && rest[2].is_ascii_alphabetic()));
        if is_tag {
            // past the name, then its attributes
            i += if rest[1] == b'/' { 2 } else { 1 };
            while i < n && !is_ws(bytes[i]) && bytes[i] != b'>' {
                i += 1;
            }
            while get_attribute(bytes, &mut i).is_some() {}
            i += 1;
            continue;
        }
        if rest.starts_with(b"<!") || rest.starts_with(b"</") || rest.starts_with(b"<?") {
            i = match rest.iter().position(|&b| b == b'>') {
                Some(p) => i + p + 1,
                None => return None,
            };
            continue;
        }
        i += 1;
    }
    None
}

/// The top-level domain chardetng is given (`nsHtml5StreamParser`: the last label of the URL's
/// host, lowercased; none for a host without a dot).
fn tld_of(url: &str) -> Option<String> {
    let after = url.split_once("://")?.1;
    let host_port = after.split(['/', '?', '#']).next()?;
    let host_port = host_port.rsplit('@').next()?;
    if host_port.starts_with('[') {
        return None;
    }
    let host = host_port.split(':').next()?.trim_end_matches('.');
    let (_, tld) = host.rsplit_once('.')?;
    Some(tld.to_ascii_lowercase())
}

/// chardetng's guess for an unlabelled HTML or text document: UTF-8 only for a file: URL, as
/// Gecko allows it only when decoding a local file.
fn guess(bytes: &[u8], url: &str) -> &'static Encoding {
    // (ISO-2022-JP denied, as nsHtml5StreamParser's EncodingDetector::Create(false))
    let mut detector = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Deny);
    detector.feed(bytes, true);
    let tld = tld_of(url);
    let utf8 = if url.starts_with("file:") { chardetng::Utf8Detection::Allow } else { chardetng::Utf8Detection::Deny };
    detector.guess(tld.as_deref().map(str::as_bytes), utf8)
}

/// The encoding of an HTML document's bytes, from its response's Content-Type, its URL and its
/// parent frame's encoding when the frame is same-origin with it (`parent`). A BOM overrides it at
/// decoding.
pub fn html_encoding(bytes: &[u8], content_type: &str, url: &str, parent: Option<&'static Encoding>) -> &'static Encoding {
    if let Some((e, _)) = Encoding::for_bom(bytes) {
        return e;
    }
    if let Some(e) = transport_encoding(content_type) {
        return e;
    }
    if let Some(e) = prescan(bytes) {
        return e;
    }
    if let Some(p) = parent.filter(|p| p.is_ascii_compatible()) {
        return p;
    }
    guess(bytes, url)
}

/// The encoding of an HTML document an `XMLHttpRequest` response makes (XHR #document-response):
/// BOM, the (overridden) Content-Type's charset, a `<meta>`, else UTF-8; no detector, no parent.
pub fn xhr_html_encoding(bytes: &[u8], content_type: &str) -> &'static Encoding {
    if let Some((e, _)) = Encoding::for_bom(bytes) {
        return e;
    }
    transport_encoding(content_type).or_else(|| prescan(bytes)).unwrap_or(UTF_8)
}

/// The encoding of a plain text document (`nsHtml5StreamParser` in `PLAIN_TEXT` mode: no meta
/// scan). JSON, text/cache-manifest and text/vtt are always UTF-8 (`IsUtf8OnlyPlainTextType`).
pub fn text_encoding(bytes: &[u8], content_type: &str, essence: &str, url: &str, parent: Option<&'static Encoding>) -> &'static Encoding {
    if let Some((e, _)) = Encoding::for_bom(bytes) {
        return e;
    }
    if is_json_type(essence) || essence == "text/cache-manifest" || essence == "text/vtt" {
        return UTF_8;
    }
    if let Some(e) = transport_encoding(content_type) {
        return e;
    }
    if let Some(p) = parent.filter(|p| p.is_ascii_compatible()) {
        return p;
    }
    guess(bytes, url)
}

/// The encoding of an XML document: BOM, Content-Type charset, the XML declaration's encoding, else
/// UTF-8 (XML 1.0 #sec-guessing; expat in Gecko).
pub fn xml_encoding(bytes: &[u8], content_type: &str) -> &'static Encoding {
    if let Some((e, _)) = Encoding::for_bom(bytes) {
        return e;
    }
    if let Some(e) = transport_encoding(content_type) {
        return e;
    }
    if bytes.starts_with(b"<?xml") {
        let end = bytes.iter().position(|&b| b == b'>').unwrap_or(bytes.len());
        let decl = &bytes[..end];
        if let Some(at) = decl.windows(8).position(|w| w == b"encoding") {
            let mut i = at + 8;
            while i < decl.len() && is_ws(decl[i]) {
                i += 1;
            }
            if i < decl.len() && decl[i] == b'=' {
                i += 1;
                while i < decl.len() && is_ws(decl[i]) {
                    i += 1;
                }
                if i < decl.len() && (decl[i] == b'"' || decl[i] == b'\'') {
                    let q = decl[i];
                    if let Some(len) = decl[i + 1..].iter().position(|&b| b == q) {
                        if let Some(e) = Encoding::for_label(&decl[i + 1..i + 1 + len]) {
                            // a declaration cannot switch to UTF-16 from bytes that read as ASCII
                            if e != UTF_16BE && e != UTF_16LE && e != REPLACEMENT {
                                return e;
                            }
                        }
                    }
                }
            }
        }
    }
    UTF_8
}

/// The text of `bytes` in `encoding` (a BOM overriding it, and dropped), and the encoding used.
pub fn decode(bytes: &[u8], encoding: &'static Encoding) -> (String, &'static Encoding) {
    let (text, used, _) = encoding.decode(bytes);
    (text.into_owned(), used)
}

/// An encoding by its name (a saved document's), None for an unknown one.
pub fn by_name(name: &str) -> Option<&'static Encoding> {
    Encoding::for_label(name.as_bytes()).filter(|e| e.name() == name)
}

/// The encoding a form is submitted in for a label of its accept-charset or its document's encoding
/// (`HTMLFormElement::GetSubmitEncoding` and `OutputEncoding`: UTF-8 for UTF-16); None for an
/// unknown label and for the labels of the replacement encoding.
pub fn submit_encoding(label: &str) -> Option<&'static Encoding> {
    Encoding::for_label_no_replacement(label.as_bytes()).map(|e| e.output_encoding())
}

/// `text` in `encoding`, a character outside it as `&#N;` (`EncodingFormSubmission::EncodeVal`).
pub fn encode_form_text(text: &str, encoding: &'static Encoding) -> Vec<u8> {
    encoding.encode(text).0.into_owned()
}

/// A URL's query with its characters in `encoding`, percent-encoded, a character outside it as
/// `%26%23N%3B` (`nsStandardURL::nsSegmentEncoder::EncodeSegmentCount` with `esc_Query`). An ASCII
/// query is returned as it is.
pub fn encode_query(query: &str, encoding: &'static Encoding) -> String {
    if query.is_ascii() {
        return query.to_string();
    }
    // (the URL parser drops tabs and line breaks)
    let query: String = query.chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
    let mut encoder = encoding.output_encoding().new_encoder();
    let (mut out, mut rest, mut buffer) = (String::with_capacity(query.len() * 3), query.as_str(), [0u8; 512]);
    loop {
        let (result, read, written) = encoder.encode_from_utf8_without_replacement(rest, &mut buffer, true);
        rest = &rest[read..];
        for &b in &buffer[..written] {
            if b.is_ascii_alphanumeric() || b"!$&()*+,-_~./:;=?@[\\]^`{|}%".contains(&b) {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
        match result {
            EncoderResult::InputEmpty => return out,
            EncoderResult::OutputFull => {}
            EncoderResult::Unmappable(c) => out.push_str(&format!("%26%23{}%3B", c as u32)),
        }
    }
}

/// MIME Sniffing's JSON MIME type: a `+json` subtype, application/json or text/json.
pub fn is_json_type(essence: &str) -> bool {
    essence == "application/json" || essence == "text/json" || (essence.ends_with("+json") && essence.contains('/'))
}

/// MIME Sniffing's JavaScript MIME type essences (`nsContentUtils::IsJavascriptMIMEType`).
pub fn is_javascript_type(essence: &str) -> bool {
    matches!(
        essence,
        "text/javascript" | "text/ecmascript" | "application/javascript" | "application/ecmascript" | "application/x-javascript"
            | "application/x-ecmascript" | "text/javascript1.0" | "text/javascript1.1" | "text/javascript1.2"
            | "text/javascript1.3" | "text/javascript1.4" | "text/javascript1.5" | "text/jscript" | "text/livescript"
            | "text/x-ecmascript" | "text/x-javascript"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn submissions() {
        let name = |label| submit_encoding(label).map(|e| e.name());
        assert_eq!([name("latin1"), name("utf-16"), name("iso-2022-kr"), name("x")], [Some("windows-1252"), Some("UTF-8"), None, None]);
        let sjis = encoding_rs::SHIFT_JIS;
        assert_eq!(encode_form_text("a\u{3042}\u{1f600}", sjis), b"a\x82\xa0&#128512;");
        assert_eq!(encode_query("?a=\u{3042} '\u{1f600}%41&b\n=\u{8868}", sjis), "?a=%82%A0%20%27%26%23128512%3B%41&b=%95\\");
        // the escape sequences back to ASCII, and output over the buffer's size
        assert_eq!(encode_query("\u{3042}a", encoding_rs::ISO_2022_JP), "%1B$B$%22%1B(Ba");
        assert_eq!(encode_query(&"\u{e9}".repeat(2000), WINDOWS_1252), "%E9".repeat(2000));
        assert_eq!(encode_query("?a 'b", sjis), "?a 'b");
    }

    #[test]
    fn meta_labels() {
        assert_eq!(prescan(b"<!doctype html><meta charset=\"latin2\">").map(|e| e.name()), Some("ISO-8859-2"));
        assert_eq!(prescan(b"<meta charset=utf-16le>").map(|e| e.name()), Some("UTF-8"));
        assert_eq!(prescan(b"<meta charset=x-user-defined>").map(|e| e.name()), Some("windows-1252"));
        assert_eq!(prescan(b"<meta charset=iso-2022-kr>").map(|e| e.name()), Some("replacement"));
        assert_eq!(prescan(b"<meta http-equiv=Content-Type content='text/html; charset=gbk'>").map(|e| e.name()), Some("GBK"));
        // content without the pragma does not count
        assert_eq!(prescan(b"<meta content='text/html; charset=gbk'>"), None);
        assert_eq!(prescan(b"<!-- <meta charset=gbk> --><meta charset=koi8-r>").map(|e| e.name()), Some("KOI8-R"));
        assert_eq!(prescan(b"<meta charset=bogus>"), None);
        // after the head, past 1024 bytes: ignored
        let mut late = b"<head></head>".to_vec();
        late.extend(std::iter::repeat_n(b' ', 1100));
        late.extend_from_slice(b"<meta charset=gbk>");
        assert_eq!(prescan(&late), None);
    }

    #[test]
    fn order() {
        let parent = Some(encoding_rs::SHIFT_JIS);
        assert_eq!(html_encoding(b"<p>x", "text/html; charset=euc-kr", "http://a.test/", parent).name(), "EUC-KR");
        assert_eq!(html_encoding(b"<meta charset=gbk>", "text/html", "http://a.test/", parent).name(), "GBK");
        assert_eq!(html_encoding(b"<p>x", "text/html", "http://a.test/", parent).name(), "Shift_JIS");
        assert_eq!(html_encoding(b"<p>x", "text/html", "http://localhost/", None).name(), "windows-1252");
        assert_eq!(html_encoding(b"\xef\xbb\xbf<p>x", "text/html; charset=gbk", "http://a.test/", None).name(), "UTF-8");
        assert_eq!(xml_encoding(b"<?xml version='1.0' encoding='iso-8859-2'?><a/>", "application/xml").name(), "ISO-8859-2");
        assert_eq!(xml_encoding(b"<a/>", "application/xml").name(), "UTF-8");
        assert_eq!(tld_of("https://www.example.co.jp:8443/x").as_deref(), Some("jp"));
        assert_eq!(tld_of("http://localhost:8000/"), None);
    }
}
