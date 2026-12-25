//! The URL parser (GAPS B509): the `url` crate, which is the URL Standard's, with the few results
//! Firefox gives otherwise. `glue/prelude.js` calls it as `__mrtURL` (`Global_mrtURL` in mrt_js.cpp).
//! A query is encoded as UTF-8 here; bridge.js's `encodeSpec` encodes one for a document in another
//! encoding before it is parsed.

use std::cell::RefCell;
use std::ffi::c_char;
use url::{Url, quirks};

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
}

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

/// The crate's URL with the parts Firefox has otherwise: no host in a `file:` URL (`file://h.example/a`
/// is `file:///a`), and `^` percent-encoded in the path of a special URL.
fn as_in_firefox(mut url: Url) -> Parsed {
    if url.scheme() == "file" && url.has_host() {
        let _ = url.set_host(None);
    }
    if url.path().contains('^') && matches!(url.scheme(), "http" | "https" | "ws" | "wss" | "ftp" | "file") {
        let path = url.path().replace('^', "%5E");
        url.set_path(&path);
    }
    Parsed::Standard(url)
}

/// `spec` parsed, against `base` when there is one. None for a URL, or a base, that is not valid.
fn parse(spec: &str, base: Option<&str>) -> Option<Parsed> {
    let mut spec = cleaned(spec);
    let url = match base.map(|base| parse(base, None)) {
        Some(None) => return None,
        Some(Some(Parsed::Simple(mut base))) if spec.starts_with('#') => {
            base.fragment = Some(escape_fragment(&spec[1..]));
            return Some(Parsed::Simple(base));
        }
        None | Some(Some(Parsed::Simple(_))) => Url::parse(&spec),
        Some(Some(Parsed::Standard(base))) => {
            // (more than two slashes before a host, which the crate takes only after a scheme)
            let slashes = spec.bytes().take_while(|b| matches!(b, b'/' | b'\\')).count();
            if slashes > 2 && matches!(base.scheme(), "http" | "https" | "ws" | "wss" | "ftp") {
                spec.replace_range(..slashes, "//");
            }
            base.join(&spec)
        }
    };
    // (the crate says whether a simple URL is valid too)
    let url = url.ok()?;
    if SIMPLE.contains(&url.scheme()) { Simple::new(&spec).map(Parsed::Simple) } else { Some(as_in_firefox(url)) }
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
                HASH => url.fragment = (!value.is_empty()).then(|| escape_fragment(value.strip_prefix('#').unwrap_or(value))),
                _ => return None,
            }
            return Some(Parsed::Simple(url.trim()));
        }
    };
    let done = match part {
        PROTOCOL => quirks::set_protocol(&mut url, value),
        USERNAME => quirks::set_username(&mut url, value),
        PASSWORD => quirks::set_password(&mut url, value),
        HOST | HOSTNAME | PORT if url.scheme() == "file" => Err(()),
        HOST => quirks::set_host(&mut url, value),
        HOSTNAME => quirks::set_hostname(&mut url, value),
        PORT => quirks::set_port(&mut url, value),
        PATHNAME if url.cannot_be_a_base() => Err(()),
        PATHNAME => Ok(quirks::set_pathname(&mut url, value)),
        SEARCH => Ok(quirks::set_search(&mut url, value)),
        HASH => Ok(quirks::set_hash(&mut url, value)),
        _ => Err(()),
    };
    done.ok().map(|()| as_in_firefox(url))
}

/// The origin's serialization. Firefox's own schemes with a host have one too, and a `blob:` URL has
/// its path's when that is an http(s) URL.
fn origin(url: &Parsed) -> String {
    match url {
        Parsed::Simple(url) if url.scheme == "blob" => match Url::parse(&url.path) {
            Ok(inner) if matches!(inner.scheme(), "http" | "https") => inner.origin().ascii_serialization(),
            _ => "null".to_string(),
        },
        Parsed::Simple(_) => "null".to_string(),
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
