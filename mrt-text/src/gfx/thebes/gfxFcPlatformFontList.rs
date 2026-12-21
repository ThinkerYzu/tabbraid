//! Font lookup by CSS family list, weight and style, answered by `fc-match` and cached.
//! Stands in for gfxFcPlatformFontList (which talks to Fontconfig's library): same question, asked
//! through the command line so that no Fontconfig or FreeType code is linked.
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FontFile {
    pub mPath: String,
    /// Face number inside a .ttc collection (0 for a plain font file).
    pub mIndex: u32,
}

// Gecko: gfx/thebes/gfxFcPlatformFontList.cpp (FcWeightFromOpenType, via FcWeightFromOpenTypeDouble)
// Fontconfig's own weight scale: 0..=215 for CSS/OpenType 100..=1000 (400 is 80, 700 is 200).
pub fn FcWeightFromOpenType(aWeight: f32) -> i32 {
    const MAP: [(f32, f32); 12] = [
        (0.0, -1.0), (100.0, 0.0), (200.0, 40.0), (300.0, 50.0), (350.0, 55.0), (380.0, 75.0),
        (400.0, 80.0), (500.0, 100.0), (600.0, 180.0), (700.0, 200.0), (800.0, 205.0), (900.0, 210.0),
    ];
    let w = aWeight.clamp(1.0, 1000.0);
    for pair in MAP.windows(2) {
        let (x0, y0) = pair[0];
        let (x1, y1) = pair[1];
        if w <= x1 {
            return (y0 + (y1 - y0) * (w - x0) / (x1 - x0)).round() as i32;
        }
    }
    let (x0, y0) = MAP[MAP.len() - 1];
    (y0 + (215.0 - y0) * (w - x0) / (1000.0 - x0)).round() as i32
}

/// The output of `fc-match <aArgs>`, or `None` if it failed. On Android, which has no Fontconfig, the
/// same answers come from a table of the phone's fonts (AndroidFontTable.rs).
fn FcMatch(aArgs: &[&str]) -> Option<String> {
    sFcMatchRuns.with(|n| n.set(n.get() + 1));
    #[cfg(target_os = "android")]
    return crate::AndroidFontTable_rs::Run(aArgs);
    #[cfg(not(target_os = "android"))]
    {
        let out = std::process::Command::new("fc-match").args(aArgs).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }
}

static sCache: Mutex<Option<HashMap<String, Option<FontFile>>>> = Mutex::new(None);

thread_local! {
    static sFcMatchRuns: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many times this thread has asked `fc-match` (or, on Android, the font table) so far.
pub fn FcMatchRunsOnThisThread() -> usize {
    sFcMatchRuns.with(|n| n.get())
}

// Gecko: gfx/thebes/gfxFcPlatformFontList.cpp gfxFcPlatformFontList::FindAndAddFamiliesLocked (the idea)
// ADAPTER: Gecko looks a family name up in its list of installed families, and asks fontconfig only for the
// substitutes of a name it does not have (FcConfigSubstitute, in process and cached). A name that is neither
// installed nor substituted adds nothing. Here every family list is one `fc-match` run (10 to 25 ms), so a
// page that measures text in hundreds of made-up or absent families (a font fingerprint: Schwab's login,
// GAPS B445) ran one process per family. The names fontconfig knows are read once instead (one `fc-list`,
// one `fc-conflist` and the configuration files it lists), and the names that cannot change the answer are
// dropped from the list before the pattern is built (FamiliesToMatch), so such lists share one pattern and run.
/// Family names as fontconfig compares them (FcStrCmpIgnoreBlanksAndCase): case and spaces ignored.
fn FoldFamily(aFamily: &str) -> String {
    aFamily.chars().filter(|c| *c != ' ').flat_map(char::to_lowercase).collect()
}

/// The family names fontconfig can do something with, read from it once. `None` if it cannot be read (no
/// fontconfig, or Android's table), and then nothing is dropped.
struct KnownFamilyNames {
    /// each name of each installed family
    mInstalled: HashSet<String>,
    /// every `<string>` and `<family>` of the loaded configuration files: a superset of the names its rules
    /// test or substitute
    mConfigured: HashSet<String>,
    /// the names its rules can put a substitute right after (before the families that follow in the
    /// pattern): those an `<alias>` with `<prefer>` or `<accept>` is for, and those a `<match>` tests the
    /// family for. An `<alias>` with only `<default>` appends at the end of the pattern.
    mSubstituted: HashSet<String>,
}

static sKnownFamilyNames: OnceLock<Option<KnownFamilyNames>> = OnceLock::new();

fn KnownFamilies() -> Option<&'static KnownFamilyNames> {
    sKnownFamilyNames.get_or_init(ReadKnownFamilyNames).as_ref()
}

#[cfg(target_os = "android")]
fn ReadKnownFamilyNames() -> Option<KnownFamilyNames> {
    None
}

#[cfg(not(target_os = "android"))]
fn ReadKnownFamilyNames() -> Option<KnownFamilyNames> {
    let run = |aCommand: &str, aArgs: &[&str]| -> Option<String> {
        let out = std::process::Command::new(aCommand).args(aArgs).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let families = run("fc-list", &["--format", "%{family}\n"])?;
    let installed: HashSet<String> = families.lines().flat_map(|l| l.split(',')).map(FoldFamily).filter(|f| !f.is_empty()).collect();
    // `fc-conflist`: one line per configuration file, "+ PATH: description" for the files in use
    let files = run("fc-conflist", &[])?;
    let (mut configured, mut substituted) = (HashSet::new(), HashSet::new());
    for line in files.lines() {
        let Some(rest) = line.strip_prefix("+ ") else { continue };
        let path = rest.split_once(": ").map_or(rest.trim_end_matches(':'), |(path, _)| path);
        // a file that cannot be read leaves its rules unknown: then no name may be dropped
        let text = std::fs::read_to_string(path).ok()?;
        ReadConfigurationNames(&text, &mut configured, &mut substituted);
    }
    (!installed.is_empty()).then_some(KnownFamilyNames { mInstalled: installed, mConfigured: configured, mSubstituted: substituted })
}

/// The names of one fontconfig configuration file: every `<string>` and `<family>` into aConfigured, the
/// names its rules substitute right after into aSubstituted (see KnownFamilyNames).
fn ReadConfigurationNames(aText: &str, aConfigured: &mut HashSet<String>, aSubstituted: &mut HashSet<String>) {
    let text = WithoutXmlComments(aText);
    let name = |aContent: &str| FoldFamily(&UnescapeXml(aContent.trim()));
    for tag in ["string", "family"] {
        for (_, content) in XmlElements(&text, tag) {
            aConfigured.insert(name(content));
        }
    }
    for (_, alias) in XmlElements(&text, "alias") {
        let lists = ["<prefer", "<accept", "<default"].iter().filter_map(|t| alias.find(t)).min().unwrap_or(alias.len());
        if alias.contains("<prefer") || alias.contains("<accept") {
            for (_, family) in XmlElements(&alias[..lists], "family") {
                aSubstituted.insert(name(family));
            }
        }
    }
    for (_, rule) in XmlElements(&text, "match") {
        for (start, test) in XmlElements(rule, "test") {
            if start.contains("name=\"family\"") || start.contains("name='family'") {
                for (_, value) in XmlElements(test, "string") {
                    aSubstituted.insert(name(value));
                }
            }
        }
    }
}

fn WithoutXmlComments(aText: &str) -> String {
    let mut out = String::new();
    let mut rest = aText;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        rest = rest[start..].find("-->").map_or("", |end| &rest[start + end + 3..]);
    }
    out.push_str(rest);
    out
}

/// Each `<aTag ...>content</aTag>` of aText, not nested in one of its own kind, as (start tag, content); a
/// self-closing `<aTag .../>` has no content.
fn XmlElements<'a>(aText: &'a str, aTag: &str) -> Vec<(&'a str, &'a str)> {
    let (open, close) = (format!("<{aTag}"), format!("</{aTag}>"));
    let mut out = Vec::new();
    let mut rest = aText;
    while let Some(start) = rest.find(&open) {
        let after = &rest[start + open.len()..];
        // `<test` is not `<testx`
        if !after.starts_with(|c: char| c == '>' || c == '/' || c.is_whitespace()) {
            rest = after;
            continue;
        }
        let Some(end) = after.find('>') else { break };
        let startTag = &after[..end];
        let body = &after[end + 1..];
        if startTag.ends_with('/') {
            out.push((startTag, ""));
            rest = body;
            continue;
        }
        let Some(stop) = body.find(&close) else { break };
        out.push((startTag, &body[..stop]));
        rest = &body[stop + close.len()..];
    }
    out
}

/// The text of an XML element with the five predefined entities and character references decoded.
fn UnescapeXml(aText: &str) -> String {
    let mut out = String::new();
    let mut rest = aText;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let Some(semi) = rest.find(';') else { break };
        let entity = &rest[1..semi];
        let ch = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => entity
                .strip_prefix("#x")
                .map(|h| u32::from_str_radix(h, 16))
                .or_else(|| entity.strip_prefix('#').map(|d| d.parse::<u32>()))
                .and_then(|n| n.ok())
                .and_then(char::from_u32),
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &rest[semi + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The CSS generic families, which fontconfig resolves by its own aliases and which are always kept.
const kGenericFamilies: [&str; 11] =
    ["serif", "sans-serif", "monospace", "cursive", "fantasy", "system-ui", "emoji", "math", "fangsong", "ui-monospace", "ui-sans-serif"];

fn IsGenericFamily(aFamily: &str) -> bool {
    let name = aFamily.trim_matches(|c| c == '"' || c == '\'');
    kGenericFamilies.iter().any(|g| g.eq_ignore_ascii_case(name))
}

static sSubstituteCache: Mutex<Option<HashMap<String, bool>>> = Mutex::new(None);

// Gecko: gfx/thebes/gfxFcPlatformFontList.cpp gfxFcPlatformFontList::FindAndAddFamiliesLocked (the sentinel)
/// Whether a family that is not installed has an installed substitute in fontconfig's configuration: the
/// families its rules put between the name and a sentinel family after it (`fc-pattern -c`), as Gecko takes
/// them. The defaults fontconfig appends at the end of every pattern come after the sentinel and do not count.
/// No run for a name no rule substitutes right after (KnownFamilyNames::mSubstituted), one per other name, cached. True if `fc-pattern` fails, so that the name is kept.
fn HasInstalledSubstitute(aFamily: &str, aKnown: &KnownFamilyNames) -> bool {
    let folded = FoldFamily(aFamily);
    if !aKnown.mSubstituted.contains(&folded) {
        return false;
    }
    if let Some(hit) = sSubstituteCache.lock().unwrap().get_or_insert_with(HashMap::new).get(&folded) {
        return *hit;
    }
    const kSentinel: &str = "MrtSentinelFamily";
    let substituted = {
        #[cfg(target_os = "android")]
        let out: Option<String> = None;
        #[cfg(not(target_os = "android"))]
        let out = std::process::Command::new("fc-pattern")
            .args(["-c", "-f", "%{family}", &format!("{},{kSentinel}", EscapeFamily(aFamily))])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
        out
    };
    let found = match substituted {
        Some(families) if families.split(',').any(|f| f == kSentinel) => families
            .split(',')
            .take_while(|f| *f != kSentinel)
            .any(|f| aKnown.mInstalled.contains(&FoldFamily(f))),
        _ => true,
    };
    sSubstituteCache.lock().unwrap().get_or_insert_with(HashMap::new).insert(folded, found);
    found
}

/// The part of a family list that decides fontconfig's answer, so that lists which differ only in names
/// that resolve to nothing share one pattern (and one `fc-match` run):
/// - a name that fontconfig neither has installed nor mentions in its configuration is left out: it matches
///   no font and no rule substitutes it, so the answer is the same without it;
/// - when a generic family comes later in the list, a name that is not installed and has no installed
///   substitute (HasInstalledSubstitute) is left out too, as Gecko skips it and uses the next family. This
///   is also what Firefox reports to a font fingerprint (Schwab's list of 64: the same 15 detected);
/// - when only generic families follow a name that is installed or has an installed substitute, they are
///   left out: that name's family is matched before theirs, which fontconfig binds weakly.
fn FamiliesToMatch<'a>(aFamilies: &[&'a str]) -> Vec<&'a str> {
    let Some(known) = KnownFamilies() else {
        return aFamilies.to_vec();
    };
    let mut out = Vec::new();
    for (i, family) in aFamilies.iter().copied().enumerate() {
        if IsGenericFamily(family) {
            out.push(family);
            continue;
        }
        let name = family.trim_matches(|c| c == '"' || c == '\'');
        let folded = FoldFamily(name);
        let installed = known.mInstalled.contains(&folded);
        if !installed && !known.mConfigured.contains(&folded) {
            continue;
        }
        let rest = &aFamilies[i + 1..];
        if !installed && rest.iter().any(|f| IsGenericFamily(f)) && !HasInstalledSubstitute(name, known) {
            continue;
        }
        out.push(family);
        if !rest.is_empty() && rest.iter().all(|f| IsGenericFamily(f)) && (installed || HasInstalledSubstitute(name, known)) {
            break;
        }
    }
    out
}

/// Quote one family for a Fontconfig pattern: backslash-escape the characters that mean something
/// in the pattern syntax.
fn EscapeFamily(aFamily: &str) -> String {
    let mut out = String::new();
    for c in aFamily.chars() {
        if matches!(c, '\\' | '-' | ':' | ',' | '=') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Pattern text for `fc-match`: `family1,family2:weight=80:slant=0`.
pub fn BuildPattern(aFamilies: &[&str], aWeight: f32, aItalic: bool) -> String {
    BuildPatternForLanguage(aFamilies, aWeight, aItalic, None)
}

/// BuildPattern with the language of the text (`family1,family2:lang=my:weight=80:slant=0`): fontconfig
/// prefers the fonts of the families that cover the language, which is how a generic family such as `serif`
/// becomes a different font for a different language.
pub fn BuildPatternForLanguage(aFamilies: &[&str], aWeight: f32, aItalic: bool, aLanguage: Option<&str>) -> String {
    let families: Vec<String> = aFamilies.iter().map(|f| EscapeFamily(f.trim_matches(|c| c == '"' || c == '\''))).collect();
    let lang = match aLanguage {
        // a language tag has letters, digits and hyphens; anything else is left out rather than quoted
        Some(l) if !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') => format!(":lang={l}"),
        _ => String::new(),
    };
    format!(
        "{}{}:weight={}:slant={}",
        families.join(","),
        lang,
        FcWeightFromOpenType(aWeight),
        if aItalic { 100 } else { 0 }
    )
}

// Gecko: gfx/thebes/gfxPlatformFontList.cpp gfxPlatformFontList::FindAndAddFamilies (the idea)
/// Find the font file for a CSS family list ("Helvetica, sans-serif"), weight and style. Fontconfig
/// always answers with its best substitute, so `None` only means `fc-match` itself failed (not
/// installed, no fonts). The names that cannot change the answer are left out of the pattern (FamiliesToMatch), and
/// results are cached by pattern.
pub fn FindFontFile(aFamilies: &[&str], aWeight: f32, aItalic: bool) -> Option<FontFile> {
    FindFontFileForLanguage(aFamilies, aWeight, aItalic, None)
}

/// FindFontFile for text of a language (see BuildPatternForLanguage).
pub fn FindFontFileForLanguage(aFamilies: &[&str], aWeight: f32, aItalic: bool, aLanguage: Option<&str>) -> Option<FontFile> {
    let families = FamiliesToMatch(aFamilies);
    let aFamilies = families.as_slice();
    if aLanguage.is_some() {
        PrefetchLanguages(aFamilies, aWeight, aItalic);
    }
    let pattern = BuildPatternForLanguage(aFamilies, aWeight, aItalic, aLanguage);
    {
        let mut cache = sCache.lock().unwrap();
        if let Some(hit) = cache.get_or_insert_with(HashMap::new).get(&pattern) {
            return hit.clone();
        }
    }
    let result = RunFcMatch(&pattern);
    sCache.lock().unwrap().get_or_insert_with(HashMap::new).insert(pattern, result.clone());
    result
}

fn RunFcMatch(aPattern: &str) -> Option<FontFile> {
    let text = FcMatch(&["-f", "%{file}\n%{index}\n", aPattern])?;
    let mut lines = text.lines();
    let path = lines.next()?.trim().to_string();
    if path.is_empty() {
        return None;
    }
    let index = lines.next().and_then(|l| l.trim().parse::<u32>().ok()).unwrap_or(0);
    Some(FontFile { mPath: path, mIndex: index })
}

static sKnownLanguages: Mutex<Vec<String>> = Mutex::new(Vec::new());
// per family list, weight and slant: how many languages were asked for, and whether the rest were fetched
static sPrefetched: Mutex<Option<HashMap<String, (u32, bool)>>> = Mutex::new(None);

/// The languages of the page (the values of its `lang` attributes). The first lookup of a family list for a
/// language runs fc-match for the same family list and every language of the page at once, in parallel,
/// because a page can have hundreds (the language list of a Wikimedia page has 300) and a run takes 20 ms.
pub fn SetKnownLanguages(aLanguages: Vec<String>) {
    *sKnownLanguages.lock().unwrap() = aLanguages;
    // a new page: what was prefetched for the last one stays valid (the cache is by pattern), the set of
    // shapes asked for is forgotten so that the new languages are fetched too
    *sPrefetched.lock().unwrap() = None;
}

fn PrefetchLanguages(aFamilies: &[&str], aWeight: f32, aItalic: bool) {
    // the same family list, weight and slant, whatever the language
    let shape = BuildPatternForLanguage(aFamilies, aWeight, aItalic, None);
    {
        // a few languages are fetched one by one; the 24th asked for in the same shape starts the rest
        let mut done = sPrefetched.lock().unwrap();
        let entry = done.get_or_insert_with(Default::default).entry(shape).or_insert((0, false));
        if entry.1 {
            return;
        }
        entry.0 += 1;
        if entry.0 < 24 {
            return;
        }
        entry.1 = true;
    }
    let patterns: Vec<String> = {
        let langs = sKnownLanguages.lock().unwrap();
        let cache = sCache.lock().unwrap();
        langs
            .iter()
            .map(|l| BuildPatternForLanguage(aFamilies, aWeight, aItalic, Some(l)))
            .filter(|p| !cache.as_ref().map_or(false, |c| c.contains_key(p)))
            .collect()
    };
    if patterns.len() < 2 {
        return;
    }
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results: Mutex<Vec<(String, Option<FontFile>)>> = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(pattern) = patterns.get(i) else { break };
                let found = RunFcMatch(pattern);
                results.lock().unwrap().push((pattern.clone(), found));
            });
        }
    });
    let mut cache = sCache.lock().unwrap();
    let cache = cache.get_or_insert_with(HashMap::new);
    for (pattern, found) in results.into_inner().unwrap() {
        cache.insert(pattern, found);
    }
}

static sInstalledCache: Mutex<Option<HashMap<(String, i32, bool), Option<FontFile>>>> = Mutex::new(None);

// Gecko: gfx/thebes/gfxPlatformFontList.cpp gfxPlatformFontList::FindFamilyByCanonicalName (the idea)
/// The font file of a face of the family named aFamily (the closest face to the weight and slant), or `None`
/// if no installed family has that name: `fc-match` always answers with its best substitute, so the answer
/// is checked against the family names it gives.
pub fn FindInstalledFamilyFontFile(aFamily: &str, aWeight: f32, aItalic: bool) -> Option<FontFile> {
    // a name no installed family has needs no run (fontconfig's answer would be a substitute, refused below)
    if KnownFamilies().is_some_and(|known| !known.mInstalled.contains(&FoldFamily(aFamily))) {
        return None;
    }
    let key = (aFamily.to_string(), FcWeightFromOpenType(aWeight), aItalic);
    {
        let mut cache = sInstalledCache.lock().unwrap();
        if let Some(hit) = cache.get_or_insert_with(HashMap::new).get(&key) {
            return hit.clone();
        }
    }
    let result = RunFcMatchFamily(&BuildPattern(&[aFamily], aWeight, aItalic), aFamily);
    sInstalledCache.lock().unwrap().get_or_insert_with(HashMap::new).insert(key, result.clone());
    result
}

fn RunFcMatchFamily(aPattern: &str, aFamily: &str) -> Option<FontFile> {
    let text = FcMatch(&["-f", "%{family}|%{file}|%{index}\n", aPattern])?;
    let mut parts = text.trim_end().splitn(3, '|');
    let (families, path, index) = (parts.next()?, parts.next()?, parts.next()?);
    // the family names of the face, comma separated, any of which may be the one asked for
    if !families.split(',').any(|f| f.trim().eq_ignore_ascii_case(aFamily)) || path.is_empty() {
        return None;
    }
    Some(FontFile { mPath: path.to_string(), mIndex: index.trim().parse::<u32>().unwrap_or(0) })
}

static sFallbackCache: Mutex<Option<HashMap<(u32, i32, bool), Vec<FontFile>>>> = Mutex::new(None);

/// Does a fontconfig `%{charset}` string ("20-7e a0-377 1000-109f 2026 ...": hex ranges and single
/// code points) contain the code point?
pub(crate) fn CharsetHasChar(aCharset: &str, aCh: u32) -> bool {
    aCharset.split_whitespace().any(|part| match part.split_once('-') {
        Some((lo, hi)) => match (u32::from_str_radix(lo, 16), u32::from_str_radix(hi, 16)) {
            (Ok(lo), Ok(hi)) => lo <= aCh && aCh <= hi,
            _ => false,
        },
        None => u32::from_str_radix(part, 16).map_or(false, |c| c == aCh),
    })
}

// Gecko: gfx/thebes/gfxFcPlatformFontList.cpp gfxFcPlatformFontList::GlobalFontFallback (the idea)
/// The fonts that have a character that none of the fonts of the group has, best first: fontconfig's sorted
/// list of fonts for `sans-serif` with the character's charset in the pattern (FcFontSort, which is what
/// `fc-match -s` prints), without the fonts whose charset lacks the character. Empty if no installed font has
/// it. Results are cached by character, weight and slant.
/// NOT PORTED: the `lang` of the pattern (the language of the text), Gecko's pref fonts tried before
/// the system fallback, and the font visibility levels.
pub fn FindFallbackFontFiles(aCh: u32, aWeight: f32, aItalic: bool) -> Vec<FontFile> {
    let key = (aCh, FcWeightFromOpenType(aWeight), aItalic);
    {
        let mut cache = sFallbackCache.lock().unwrap();
        if let Some(hit) = cache.get_or_insert_with(HashMap::new).get(&key) {
            return hit.clone();
        }
    }
    let pattern = format!("sans-serif:charset={:x}:weight={}:slant={}", aCh, key.1, if aItalic { 100 } else { 0 });
    let result = RunFcMatchSorted(&pattern, aCh);
    sFallbackCache.lock().unwrap().get_or_insert_with(HashMap::new).insert(key, result.clone());
    result
}

fn RunFcMatchSorted(aPattern: &str, aCh: u32) -> Vec<FontFile> {
    let Some(text) = FcMatch(&["-s", "-f", "%{file}|%{index}|%{charset}\n", aPattern]) else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for line in text.lines() {
        let mut parts = line.splitn(3, '|');
        let (Some(path), Some(index), Some(charset)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        if CharsetHasChar(charset, aCh) {
            files.push(FontFile { mPath: path.to_string(), mIndex: index.trim().parse::<u32>().unwrap_or(0) });
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    // written from fontconfig's documented %{charset} format
    #[test]
    fn a_charset_string_is_ranges_and_single_code_points() {
        let cs = "20-7e a0-377 2026 1000-109f";
        assert!(CharsetHasChar(cs, 0x20) && CharsetHasChar(cs, 0x7e) && CharsetHasChar(cs, 0x2026) && CharsetHasChar(cs, 0x1050));
        assert!(!CharsetHasChar(cs, 0x7f) && !CharsetHasChar(cs, 0x2027) && !CharsetHasChar(cs, 0x10a0) && !CharsetHasChar(cs, 0x1f));
        assert!(!CharsetHasChar("", 0x20));
    }

    // a font fingerprint's lists (GAPS B445): made-up families before a generic one share the generic's
    // pattern, so they cost no run after the first; an installed family is kept
    #[test]
    fn unknown_families_share_the_generics_run() {
        let Some(known) = KnownFamilies() else { return };
        let mono = FindFontFile(&["monospace"], 400.0, false);
        let before = FcMatchRunsOnThisThread();
        for i in 0..40 {
            let name = format!("'NoSuchFamilyB445 {i}'");
            assert_eq!(FindFontFile(&[&name, "monospace"], 400.0, false), mono);
        }
        assert_eq!(FcMatchRunsOnThisThread(), before);
        assert_eq!(FamiliesToMatch(&["NoSuchFamilyB445", "serif"]), ["serif"]);
        assert_eq!(FamiliesToMatch(&["NoSuchFamilyB445"]), Vec::<&str>::new());
        // an installed family decides the answer before the generics that follow it, not before another name
        let installed = known.mInstalled.iter().next().unwrap().clone();
        assert_eq!(FamiliesToMatch(&[&installed, "serif", "monospace"]), [installed.as_str()]);
        assert_eq!(FamiliesToMatch(&["serif", &installed]), ["serif", installed.as_str()]);
        assert_eq!(FamiliesToMatch(&[&installed, "NoSuchFamilyB445", &installed]), [installed.as_str(), installed.as_str()]);
        assert!(FindInstalledFamilyFontFile("NoSuchFamilyB445", 400.0, false).is_none());
        assert_eq!(FcMatchRunsOnThisThread(), before);
    }

    #[test]
    fn configuration_names_and_substituted_names() {
        let conf = r#"<fontconfig><!-- <alias><family>Commented</family><prefer><family>X</family></prefer></alias> -->
          <alias binding="same"><family>Prefers</family><prefer><family>Target A</family></prefer></alias>
          <alias><family>Accepts</family><accept><family>Target B</family></accept></alias>
          <alias><family>Defaults Only</family><default><family>monospace</family></default></alias>
          <match target="pattern"><test qual="any" name="family"><string>Tested &amp; Co</string></test>
            <edit name="family" mode="prepend"><string>Target C</string></edit></match>
          <match target="font"><test name="weight" compare="more"><const>medium</const></test><test name="fontformat"/></match>
        </fontconfig>"#;
        let (mut configured, mut substituted) = (HashSet::new(), HashSet::new());
        ReadConfigurationNames(conf, &mut configured, &mut substituted);
        let mut s: Vec<_> = substituted.into_iter().collect();
        s.sort();
        assert_eq!(s, ["accepts", "prefers", "tested&co"]);
        assert!(configured.contains("defaultsonly") && configured.contains("targeta") && !configured.contains("commented"));
    }

    #[test]
    fn xml_text_is_unescaped() {
        assert_eq!(UnescapeXml("A &amp; B &#x41;&#66; &bogus; &"), "A & B AB &bogus; &");
    }

    // the Myanmar letter KA is in no font of the Latin text but fontconfig knows one; skipped where none is installed
    #[test]
    fn a_fallback_font_has_the_character() {
        if let Some(file) = FindFallbackFontFiles(0x1000, 400.0, false).into_iter().next() {
            let entry = crate::gfxFontEntry::new(file).expect("font file");
            let font = crate::gfxFont::new(entry, crate::gfxFontStyle { size: 16.0, ..Default::default() });
            assert!(font.HasCharacter(0x1000));
        }
    }
}
