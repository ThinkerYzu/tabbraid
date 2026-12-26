//! The URL parser (GAPS B509, B545): the `url` crate, which is the URL Standard's, with the results
//! Firefox gives otherwise. `glue/prelude.js` calls it as `__mrtURL` (`Global_mrtURL` in mrt_js.cpp).
//! A query is encoded as UTF-8 here; bridge.js's `encodeSpec` encodes one for a document in another
//! encoding before it is parsed.

use std::cell::RefCell;
use std::ffi::c_char;
use url::{Host, Url, quirks};

/// What `mrt_url_set` sets, in the order of `URL_PARTS` in prelude.js.
const PROTOCOL: u32 = 0;
const USERNAME: u32 = 1;
const PASSWORD: u32 = 2;
const HOST: u32 = 3;
const HOSTNAME: u32 = 4;
const PORT: u32 = 5;
const PATHNAME: u32 = 6;
const SEARCH: u32 = 7;
const HASH: u32 = 8;

/// A valid URL as Firefox has it.
enum Parsed {
    Standard(Url),
    Simple(Simple),
    /// A `file:` URL, as the http URL with the same path, query and fragment ([`FILE_AS_HTTP`]):
    /// Firefox escapes and shortens these as an http URL's, and a `file:` URL has no other part.
    File(Url),
}

/// What stands for `file://` in the http URL of a [`Parsed::File`].
const FILE_AS_HTTP: &str = "http://h";

/// A URL Firefox keeps as it is written (`nsSimpleURI`): only the characters outside ASCII, control
/// characters and the fragment are escaped, and what follows the scheme is no host, whatever its
/// slashes. (A `javascript:` URL's path and query are its script.)
struct Simple {
    scheme: String,
    path: String,
    query: Option<String>,
    fragment: Option<String>,
}

/// The schemes of [`Simple`] URLs.
const SIMPLE: &[&str] = &["about", "blob", "data", "javascript"];

impl Simple {
    /// `spec`, a [`cleaned`] URL string of one of these schemes.
    fn new(spec: &str) -> Option<Simple> {
        let (scheme, rest) = spec.split_once(':')?;
        let (rest, fragment) = match rest.split_once('#') {
            Some((rest, fragment)) => (rest, Some(escape_fragment(fragment))),
            None => (rest, None),
        };
        let (path, query) = match rest.split_once('?') {
            Some((path, query)) => (path, Some(escape(query))),
            None => (rest, None),
        };
        Some(Simple { scheme: scheme.to_ascii_lowercase(), path: escape(path), query, fragment })
    }

    fn href(&self) -> String {
        let mut href = format!("{}:{}", self.scheme, self.path);
        for (mark, part) in [('?', &self.query), ('#', &self.fragment)] {
            if let Some(part) = part {
                href.push(mark);
                href += part;
            }
        }
        href
    }

    /// The path loses the spaces at its end once nothing follows it.
    fn trim(mut self) -> Simple {
        if self.query.is_none() && self.fragment.is_none() {
            self.path.truncate(self.path.trim_end_matches(' ').len());
        }
        self
    }
}

/// `s` with its characters outside ASCII, and control characters, percent-encoded.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii() && !c.is_ascii_control() {
            out.push(c);
        } else {
            for b in c.encode_utf8(&mut [0; 4]).bytes() {
                out += &format!("%{b:02X}");
            }
        }
    }
    out
}

/// A fragment escaped as in any URL.
fn escape_fragment(fragment: &str) -> String {
    let mut url = Url::parse("about:blank").expect("a valid URL");
    url.set_fragment(Some(fragment));
    url.fragment().unwrap_or("").to_string()
}

/// A URL string without the characters the parser drops: C0 controls and spaces at its ends, tabs and
/// line breaks anywhere; from a base64 `data:` URL, Firefox drops all white space.
fn cleaned(spec: &str) -> String {
    let mut spec: String = spec.trim_matches(|c| c <= ' ').chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
    let is_data = spec.get(..5).is_some_and(|scheme| scheme.eq_ignore_ascii_case("data:"));
    let header = if is_data { spec.split_once(',').map(|(header, _)| header) } else { None };
    let last = header.and_then(|header| header.rsplit_once(';')).map(|(_, last)| last.trim());
    if last.is_some_and(|last| last.eq_ignore_ascii_case("base64")) {
        spec.retain(|c| !c.is_ascii_whitespace());
    }
    spec
}

/// The special schemes that have a host. (`file` is the other special scheme.)
fn has_special_host(scheme: &str) -> bool {
    matches!(scheme, "http" | "https" | "ws" | "wss" | "ftp")
}

/// The crate's URL with `^` percent-encoded in the path of a special URL, as Firefox has it.
fn with_escaped_carets(mut url: Url) -> Url {
    if url.path().contains('^') && has_special_host(url.scheme()) {
        let path = url.path().replace('^', "%5E");
        url.set_path(&path);
    }
    url
}

/// The scheme `spec` starts with, as written.
fn scheme_of(spec: &str) -> Option<&str> {
    let (scheme, _) = spec.split_once(':')?;
    let is_valid = scheme.starts_with(|c: char| c.is_ascii_alphabetic()) && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
    is_valid.then_some(scheme)
}

/// `s` with slashes for the backslashes before its query and fragment.
fn with_slashes(s: &str) -> String {
    let end = s.find(['?', '#']).unwrap_or(s.len());
    s[..end].replace('\\', "/") + &s[end..]
}

/// Whether `s` starts with a drive: a letter and a colon or `|`.
fn starts_with_drive(s: &str) -> bool {
    matches!(s.as_bytes(), [letter, b':' | b'|', ..] if letter.is_ascii_alphabetic())
}

/// `path`, which starts with a slash, without its `.` and `..` segments (`net_CoalesceDirs`). A query
/// and fragment stay as they are.
fn coalesced(path: &str) -> String {
    let (path, rest) = path.split_at(path.find(['?', '#']).unwrap_or(path.len()));
    let mut kept = Vec::new();
    let mut segments = path[1..].split('/').peekable();
    while let Some(segment) = segments.next() {
        let is_last = segments.peek().is_none();
        match segment.to_ascii_lowercase().replace("%2e", ".").as_str() {
            "." => {}
            ".." => drop(kept.pop()),
            _ => {
                kept.push(segment);
                continue;
            }
        }
        if is_last {
            kept.push("");
        }
    }
    format!("/{}{rest}", kept.join("/"))
}

/// The `file:` URL with `rest` after its colon (`nsNoAuthURLParser::ParseAfterScheme`). What stands
/// between two slashes and the next one is dropped, whether it is a valid host or not, unless it is a
/// drive. Of three slashes or more, all but the first two belong to the path.
fn parse_file(rest: &str) -> Option<Parsed> {
    let rest = with_slashes(rest);
    let path = match rest.bytes().take_while(|&b| b == b'/').count() {
        0 | 1 => &rest[..],
        2 if starts_with_drive(&rest[2..]) && matches!(rest.as_bytes().get(4), None | Some(b'/')) => &rest[1..],
        2 => rest[2..].find(['/', '?', '#']).map_or("", |at| &rest[2 + at..]),
        _ => &rest[2..],
    };
    let mut path = if path.starts_with('/') { path.to_string() } else { format!("/{path}") };
    // (`/C|/a` is `/C:/a`, the only thing a drive's letter changes here)
    if starts_with_drive(&path[1..]) && matches!(path.as_bytes().get(3), None | Some(b'/')) {
        path.replace_range(2..3, ":");
    }
    // (shortened here because the crate keeps a drive when `..` follows it)
    Url::parse(&format!("{FILE_AS_HTTP}{}", coalesced(&path))).ok().map(|url| Parsed::File(with_escaped_carets(url)))
}

/// `spec`, which has no scheme or is a `file:` URL, against the `file:` URL `base` (`nsStandardURL::Resolve`).
fn resolve_file(spec: &str, base: &Url) -> Option<Parsed> {
    let has_scheme = scheme_of(spec).is_some();
    let rest = with_slashes(if has_scheme { &spec["file:".len()..] } else { spec });
    if has_scheme && starts_with_drive(&rest) {
        return parse_file(&rest);
    }
    if let Some(after) = rest.strip_prefix("//") {
        // (Firefox shortens the path first, so that `..` stays below a drive: `//C:/../x` is `/C:/x`)
        return match after.find('/') {
            Some(at) => parse_file(&format!("//{}{}", &after[..at], coalesced(&after[at..]))),
            None => parse_file(&rest),
        };
    }
    let base = &base.as_str()[FILE_AS_HTTP.len()..];
    let up_to = |marks: &[char]| &base[..base.find(marks).unwrap_or(base.len())];
    let kept = match rest.as_bytes().first() {
        Some(b'/') => "",
        Some(b'?') => up_to(&['?', '#']),
        None | Some(b'#') => up_to(&['#']),
        Some(_) if !has_scheme && rest[1..].starts_with('|') && starts_with_drive(&rest) => "/",
        Some(_) => {
            let path = up_to(&['?', '#']);
            &path[..path.rfind('/').map_or(0, |at| at + 1)]
        }
    };
    let path = format!("{kept}{rest}");
    // (`..` stays below a drive here too, unless `spec` has a scheme)
    let drive = if !has_scheme && starts_with_drive(&path[1..]) { 3 } else { 0 };
    let (drive, below) = path.split_at(drive);
    parse_file(&if below.starts_with('/') { format!("//{drive}{}", coalesced(below)) } else { format!("//{path}") })
}

/// Whether the last label of the host `raw`, as it is written in a URL, is `0x`: no number in Firefox,
/// and 0 in the URL Standard.
fn ends_in_empty_hex(raw: &str) -> bool {
    // (with a label after it, the host is no IPv4 address, and the crate gives its labels)
    let url = Url::parse(&format!("http://{raw}.z/")).ok();
    let host = url.as_ref().and_then(Url::host_str).and_then(|host| host.strip_suffix(".z"));
    host.is_some_and(|host| host.strip_suffix('.').unwrap_or(host).rsplit('.').next() == Some("0x"))
}

/// Where the authority and the path are in `spec`, a URL with a special scheme and a host, or
/// relative to one with the scheme `base_scheme`. No authority when it is the base's.
fn authority_and_path<'a>(spec: &'a str, base_scheme: Option<&str>) -> (Option<&'a str>, &'a str) {
    let scheme = scheme_of(spec);
    let rest = scheme.map_or(spec, |scheme| &spec[scheme.len() + 1..]);
    let after_slashes = rest.trim_start_matches(['/', '\\']);
    let has_own_scheme = scheme.is_some_and(|scheme| base_scheme.is_none_or(|base| !base.eq_ignore_ascii_case(scheme)));
    if rest.len() - after_slashes.len() < 2 && !has_own_scheme {
        return (None, rest);
    }
    let (authority, path) = after_slashes.split_at(after_slashes.find(['/', '\\', '?', '#']).unwrap_or(after_slashes.len()));
    (Some(authority), path)
}

/// What [`with_marked_drives`] puts in a drive's name, and what the crate makes of it.
const DRIVE_MARK: &str = "\u{e000}\u{e001}";
const ESCAPED_DRIVE_MARK: &str = "%EE%80%80%EE%80%81";

/// `path` with a mark in each segment that is a drive (`C:`), up to its query and fragment. None when
/// it has no such segment.
///
/// The crate keeps a drive when `..` follows it, in http URLs too, where neither Firefox nor the URL
/// Standard does. With the mark it is a segment like any other; [`without_drive_marks`] takes it away.
fn with_marked_drives(path: &str) -> Option<String> {
    let (path, rest) = path.split_at(path.find(['?', '#']).unwrap_or(path.len()));
    let is_drive = |segment: &str| segment.len() == 2 && starts_with_drive(segment);
    if !path.split(['/', '\\']).any(is_drive) {
        return None;
    }
    let mut marked = String::new();
    for segment in path.split_inclusive(['/', '\\']) {
        if is_drive(segment.trim_end_matches(['/', '\\'])) {
            marked += &segment[..1];
            marked += DRIVE_MARK;
            marked += &segment[1..];
        } else {
            marked += segment;
        }
    }
    Some(marked + rest)
}

fn without_drive_marks(url: Url) -> Url {
    if url.path().contains(ESCAPED_DRIVE_MARK) { Url::parse(&url.as_str().replace(ESCAPED_DRIVE_MARK, "")).unwrap_or(url) } else { url }
}

/// `spec` parsed by the crate, against `base`, a URL with a special scheme and a host, if given.
fn parse_special(spec: &str, base: Option<Url>) -> Option<Url> {
    let (authority, path) = authority_and_path(spec, base.as_ref().map(Url::scheme));
    let marked = with_marked_drives(path).map(|marked| format!("{}{marked}", &spec[..spec.len() - path.len()]));
    let marked = marked.as_deref().unwrap_or(spec);
    let url = match base {
        None => Url::parse(marked),
        Some(mut base) => {
            if let Some(path) = with_marked_drives(base.path()) {
                base.set_path(&path);
            }
            base.join(marked)
        }
    };
    let url = without_drive_marks(url.ok()?);
    let host = authority.map(|authority| authority.rsplit('@').next().unwrap_or("").split(':').next().unwrap_or(""));
    let is_refused = matches!(url.host(), Some(Host::Ipv4(_))) && host.is_some_and(ends_in_empty_hex);
    (!is_refused).then(|| with_escaped_carets(url))
}

/// Sets the path of `url`, whose scheme is special, as the URL class's setter does.
fn set_special_path(url: &mut Url, value: &str) {
    // (the crate takes a tab at the start for part of the path; Firefox does so too in other URLs)
    let value = without_breaks(value);
    // (`?` and `#` are part of the path here)
    let value = value.replace('?', "%3F").replace('#', "%23");
    quirks::set_pathname(url, with_marked_drives(&value).as_deref().unwrap_or(&value));
    *url = without_drive_marks(url.clone());
}

/// `spec` parsed, against `base` when there is one. None for a URL, or a base, that is not valid.
fn parse(spec: &str, base: Option<&str>) -> Option<Parsed> {
    let mut spec = cleaned(spec);
    let base = match base {
        Some(base) => Some(parse(base, None)?),
        None => None,
    };
    let scheme = scheme_of(&spec);
    let is_file = scheme.is_some_and(|scheme| scheme.eq_ignore_ascii_case("file"));
    let url = match base {
        Some(Parsed::File(base)) if is_file || scheme.is_none() => return resolve_file(&spec, &base),
        _ if is_file => return parse_file(&spec["file:".len()..]),
        Some(Parsed::Simple(mut base)) if spec.starts_with('#') => {
            base.fragment = Some(escape_fragment(&spec[1..]));
            return Some(Parsed::Simple(base));
        }
        Some(Parsed::Standard(base)) if has_special_host(base.scheme()) && scheme.is_none_or(|scheme| has_special_host(&scheme.to_ascii_lowercase())) => {
            // (more than two slashes before a host, which the crate takes only after a scheme)
            let slashes = spec.bytes().take_while(|b| matches!(b, b'/' | b'\\')).count();
            if slashes > 2 {
                spec.replace_range(..slashes, "//");
            }
            return parse_special(&spec, Some(base)).map(Parsed::Standard);
        }
        _ if scheme.is_some_and(|scheme| has_special_host(&scheme.to_ascii_lowercase())) => return parse_special(&spec, None).map(Parsed::Standard),
        Some(Parsed::Standard(base)) => base.join(&spec),
        None | Some(Parsed::Simple(_) | Parsed::File(_)) => Url::parse(&spec),
    };
    // (the crate says whether a simple URL is valid too)
    let url = url.ok()?;
    if SIMPLE.contains(&url.scheme()) { Simple::new(&spec).map(Parsed::Simple) } else { Some(Parsed::Standard(url)) }
}

/// Whether `spec` is a URL without a base.
pub(crate) fn is_url(spec: &str) -> bool {
    parse(spec, None).is_some()
}

/// Whether `value`, given to a URL's protocol setter, names the scheme `file`.
fn is_file_scheme(value: &str) -> bool {
    without_breaks(value.split(':').next().unwrap_or("")).eq_ignore_ascii_case("file")
}

/// `value` without the tabs and line breaks that a URL's setters ignore.
fn without_breaks(value: &str) -> String {
    value.replace(['\t', '\n', '\r'], "")
}

/// Whether Firefox refuses `value` for `part`, HOST or HOSTNAME, where the crate does not: a second
/// colon outside an IPv6 address, or its [last label](ends_in_empty_hex).
fn is_refused_host(part: u32, value: &str) -> bool {
    let value = without_breaks(value);
    let host = value.split(['/', '\\', '?', '#']).next().unwrap_or("");
    if part == HOST && !host.starts_with('[') && host.matches(':').count() > 1 {
        return true;
    }
    ends_in_empty_hex(if part == HOST { host.split(':').next().unwrap_or("") } else { host })
}

/// The URL `href` with one part changed as the URL class's setter does it. None when the setter
/// changes nothing.
fn set_part(href: &str, part: u32, value: &str) -> Option<Parsed> {
    let mut url = match parse(href, None)? {
        Parsed::Standard(url) => url,
        Parsed::Simple(mut url) => {
            match part {
                PROTOCOL => {
                    let mut other = Url::parse(href).ok()?;
                    quirks::set_protocol(&mut other, value).ok()?;
                    return parse(other.as_str(), None);
                }
                SEARCH => url.query = (!value.is_empty()).then(|| escape(value.strip_prefix('?').unwrap_or(value))),
                // (`nsSimpleURI::SetFilePath`: the query and the fragment go too)
                PATHNAME if url.path.starts_with('/') => {
                    url.path = escape(value.split(['?', '#']).next().unwrap_or(""));
                    (url.query, url.fragment) = (None, None);
                    if url.scheme == "javascript" {
                        return Some(Parsed::Simple(url));
                    }
                }
                HASH => url.fragment = (!value.is_empty()).then(|| escape_fragment(value.strip_prefix('#').unwrap_or(value))),
                _ => return None,
            }
            return Some(Parsed::Simple(url.trim()));
        }
        Parsed::File(mut url) => {
            match part {
                PATHNAME => set_special_path(&mut url, value),
                SEARCH => quirks::set_search(&mut url, value),
                HASH => quirks::set_hash(&mut url, value),
                _ => return None,
            }
            return parse_file(&format!("//{}", &url.as_str()[FILE_AS_HTTP.len()..]));
        }
    };
    let done = match part {
        // (`TryChangeProtocol`: only a URL without credentials and port becomes a `file:` URL, and it
        // loses its host)
        PROTOCOL if is_file_scheme(value) && has_special_host(url.scheme()) => {
            let has_more = !url.username().is_empty() || url.password().is_some() || url.port().is_some();
            return if has_more { None } else { parse_file(&url.as_str()[url.scheme().len() + 1..]) };
        }
        PROTOCOL => {
            quirks::set_protocol(&mut url, value).ok()?;
            return parse(url.as_str(), None);
        }
        USERNAME => quirks::set_username(&mut url, value),
        PASSWORD => quirks::set_password(&mut url, value),
        HOST | HOSTNAME if has_special_host(url.scheme()) && is_refused_host(part, value) => Err(()),
        HOST => quirks::set_host(&mut url, value),
        HOSTNAME => quirks::set_hostname(&mut url, value),
        PORT => quirks::set_port(&mut url, value),
        PATHNAME if url.cannot_be_a_base() => Err(()),
        PATHNAME if has_special_host(url.scheme()) => Ok(set_special_path(&mut url, value)),
        PATHNAME => Ok(quirks::set_pathname(&mut url, value)),
        SEARCH => Ok(quirks::set_search(&mut url, value)),
        HASH => Ok(quirks::set_hash(&mut url, value)),
        _ => Err(()),
    };
    done.ok().map(|()| Parsed::Standard(with_escaped_carets(url)))
}

/// The origin's serialization. Firefox's own schemes with a host have one too, and a `blob:` URL has
/// its path's when that is an http(s) URL.
fn origin(url: &Parsed) -> String {
    match url {
        Parsed::Simple(url) if url.scheme == "blob" => match Url::parse(&url.path) {
            Ok(inner) if matches!(inner.scheme(), "http" | "https") => inner.origin().ascii_serialization(),
            _ => "null".to_string(),
        },
        Parsed::Simple(_) | Parsed::File(_) => "null".to_string(),
        Parsed::Standard(url) => match url.scheme() {
            "resource" | "chrome" | "moz-extension" if !quirks::host(url).is_empty() => format!("{}://{}", url.scheme(), quirks::host(url)),
            _ => url.origin().ascii_serialization(),
        },
    }
}

/// The parts of a URL, one a line, in the order of `URL_PARTS` in prelude.js, then its origin and
/// its href. (No part of a parsed URL has a line break.)
fn parts(parsed: &Parsed) -> String {
    let origin = origin(parsed);
    match parsed {
        Parsed::File(url) => {
            let (path, search, hash) = (quirks::pathname(url), quirks::search(url), quirks::hash(url));
            format!("file:\n\n\n\n\n\n{path}\n{search}\n{hash}\n{origin}\nfile://{}", &url.as_str()[FILE_AS_HTTP.len()..])
        }
        Parsed::Standard(url) => [
            quirks::protocol(url),
            quirks::username(url),
            quirks::password(url),
            quirks::host(url),
            quirks::hostname(url),
            quirks::port(url),
            quirks::pathname(url),
            quirks::search(url),
            quirks::hash(url),
            &origin,
            quirks::href(url),
        ]
        .join("\n"),
        Parsed::Simple(url) => {
            // (an empty query or fragment reads as "")
            let part = |mark: char, part: &Option<String>| part.as_ref().filter(|part| !part.is_empty()).map_or(String::new(), |part| format!("{mark}{part}"));
            let (search, hash) = (part('?', &url.query), part('#', &url.fragment));
            format!("{}:\n\n\n\n\n\n{}\n{search}\n{hash}\n{origin}\n{}", url.scheme, url.path, url.href())
        }
    }
}

/// Gives C++ the parts of `url`, valid until this thread's next call; false, and nothing, for None.
fn give(url: Option<Parsed>, out: *mut *const c_char, len: *mut usize) -> bool {
    thread_local!(static PARTS: RefCell<String> = const { RefCell::new(String::new()) });
    let Some(url) = url else { return false };
    PARTS.with_borrow_mut(|kept| {
        *kept = parts(&url);
        unsafe {
            *out = kept.as_ptr() as *const c_char;
            *len = kept.len();
        }
    });
    true
}

/// The UTF-8 string of `len` bytes at `p`.
unsafe fn text<'a>(p: *const c_char, len: usize) -> std::borrow::Cow<'a, str> {
    if len == 0 { "".into() } else { String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p as *const u8, len) }) }
}

/// [`parse`] for `__mrtURL`; `base` is null for none.
#[unsafe(no_mangle)]
extern "C" fn mrt_url_parse(spec: *const c_char, spec_len: usize, base: *const c_char, base_len: usize, out: *mut *const c_char, len: *mut usize) -> bool {
    let spec = unsafe { text(spec, spec_len) };
    let base = (!base.is_null()).then(|| unsafe { text(base, base_len) });
    give(parse(&spec, base.as_deref()), out, len)
}

/// [`set_part`] for `__mrtURL`.
#[unsafe(no_mangle)]
extern "C" fn mrt_url_set(href: *const c_char, href_len: usize, part: u32, value: *const c_char, value_len: usize, out: *mut *const c_char, len: *mut usize) -> bool {
    let (href, value) = unsafe { (text(href, href_len), text(value, value_len)) };
    give(set_part(&href, part, &value), out, len)
}
