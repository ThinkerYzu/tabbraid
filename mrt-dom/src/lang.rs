//! Languages for `:lang()` and number inputs: whether a language tag is in a range, and each document's
//! content language, which counts for an element that no `lang` is around.
//!
//! Gecko: nsStyleUtil::LangTagCompare, the `oxilangtag` crate it parses tags with, and
//! Document::GetContentLanguage.

use std::borrow::Cow;

use crate::{Dom, Kind, NodeId, NONE, NS_HTML};

/// Tags that are well-formed although the grammar does not make them (RFC 5646's "grandfathered").
const GRANDFATHERED: [&str; 26] = [
    "art-lojban", "cel-gaulish", "en-GB-oed", "i-ami", "i-bnn", "i-default", "i-enochian", "i-hak", "i-klingon",
    "i-lux", "i-mingo", "i-navajo", "i-pwn", "i-tao", "i-tay", "i-tsu", "no-bok", "no-nyn", "sgn-BE-FR", "sgn-BE-NL",
    "sgn-CH-DE", "zh-guoyu", "zh-hakka", "zh-min", "zh-min-nan", "zh-xiang",
];

/// Whether `tag` is well-formed as `oxilangtag::LanguageTag::parse` checks it (RFC 5646 section 2.1).
fn is_well_formed(tag: &str) -> bool {
    /// What the last subtag was; a later kind may follow an earlier one.
    #[derive(Clone, Copy, PartialEq, PartialOrd)]
    enum Last {
        ShortLanguage,
        Language,
        Script,
        RegionOrVariant,
        /// An extension's or private use's single character, which needs a subtag after it.
        Singleton,
        Extension,
    }
    let alphabetic = |s: &str| s.bytes().all(|b| b.is_ascii_alphabetic());
    let numeric = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if GRANDFATHERED.iter().any(|g| g.eq_ignore_ascii_case(tag)) {
        return true;
    }
    if !tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return false;
    }
    // a private use tag: the crate looks no closer at what follows the x
    if tag.starts_with("x-") || tag.starts_with("X-") {
        return tag.len() > 2;
    }
    let mut subtags = tag.split('-');
    let language = subtags.next().unwrap_or("");
    if !(2..=8).contains(&language.len()) || !alphabetic(language) {
        return false;
    }
    let mut last = if language.len() < 4 { Last::ShortLanguage } else { Last::Language };
    let (mut extended, mut private) = (0, false);
    for s in subtags {
        if s.is_empty() || s.len() > 8 {
            return false;
        }
        last = if private {
            Last::Extension
        } else if s.len() == 1 {
            if last == Last::Singleton {
                return false;
            }
            private = s.eq_ignore_ascii_case("x");
            Last::Singleton
        } else if last >= Last::Singleton {
            Last::Extension
        } else if last == Last::ShortLanguage && s.len() == 3 && alphabetic(s) {
            extended += 1;
            if extended > 3 {
                return false;
            }
            last
        } else if last <= Last::Language && s.len() == 4 && alphabetic(s) {
            Last::Script
        } else if last <= Last::Script && (s.len() == 2 && alphabetic(s) || s.len() == 3 && numeric(s)) {
            Last::RegionOrVariant
        } else if s.len() >= 5 && alphabetic(&s[..1]) || s.len() >= 4 && numeric(&s[..1]) {
            Last::RegionOrVariant
        } else {
            return false;
        };
    }
    last != Last::Singleton
}

/// Whether the language tag `tag` is in `range`, one range of a `:lang()`.
///
/// A tag that is not well-formed is in no range, not even `*`. Underscores in it count as hyphens
/// when that makes it well-formed (`en_US`); in the range they do not.
pub fn lang_matches(tag: &str, range: &str) -> bool {
    if tag.is_empty() || range.is_empty() {
        return false;
    }
    if is_well_formed(tag) {
        return in_range(tag, range);
    }
    let hyphens = tag.replace('_', "-");
    hyphens != tag && is_well_formed(&hyphens) && in_range(&hyphens, range)
}

/// The language tag for the locale that ICU makes of `tag`, any text, for a number input.
///
/// ICU takes an underscore for a hyphen, and does not know a list: of one it keeps the language before
/// the first hyphen (`de-CH, fr` is `de`), and for `de, fr` or an empty text it has its root locale, whose
/// numbers are as the English ones.
fn number_locale(tag: &str) -> Cow<'_, str> {
    if is_well_formed(tag) {
        return tag.into();
    }
    let hyphens = tag.replace('_', "-");
    if is_well_formed(&hyphens) {
        return hyphens.into();
    }
    match hyphens.split_once('-') {
        Some((language, _)) if matches!(language.len(), 2 | 3) && is_well_formed(language) => language.to_string().into(),
        _ => "en".into(),
    }
}

/// RFC 4647's extended filtering (section 3.3.2).
fn in_range(tag: &str, range: &str) -> bool {
    let (mut tag, mut range) = (tag.split('-'), range.split('-'));
    let (first, wanted) = (tag.next().unwrap_or(""), range.next().unwrap_or(""));
    if wanted != "*" && !wanted.eq_ignore_ascii_case(first) {
        return false;
    }
    // each other subtag of the range is found in order; the tag's between them are passed over,
    // but none after a single character (an extension's or private use's)
    range.filter(|&wanted| wanted != "*").all(|wanted| {
        for subtag in tag.by_ref() {
            if wanted.eq_ignore_ascii_case(subtag) {
                return true;
            }
            if subtag.len() == 1 {
                return false;
            }
        }
        false
    })
}

impl Dom {
    /// Whether `:lang(range)` matches element `id`: by the nearest language around it, else by its
    /// document's.
    // Gecko: Gecko_MatchLang
    pub fn matches_lang(&self, id: NodeId, range: &str) -> bool {
        match self.language(id) {
            Some(tag) => lang_matches(tag, range),
            None => self.content_language_matches(self.node_document(id), range),
        }
    }

    /// The languages a number input `id` reads numbers in, in turn: the nearest `lang` around it, also an
    /// empty one, then its document's content language. It writes them in the first. When neither
    /// says, or no language reads the text, it is the browser's language.
    // Gecko: ICUUtils::LanguageTagIterForContent
    pub fn number_languages(&self, id: NodeId) -> impl Iterator<Item = Cow<'_, str>> {
        let document = self.content_languages.get(&self.node_document(id));
        self.language(id).into_iter().chain(document.map(|l| &**l)).map(number_locale)
    }

    /// Whether one of the languages of document `doc`, a list with commas, is in `range`.
    pub fn content_language_matches(&self, doc: NodeId, range: &str) -> bool {
        self.content_languages.get(&doc).is_some_and(|list| {
            let list: String = list.chars().filter(|c| !matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c')).collect();
            list.split(',').any(|tag| lang_matches(tag, range))
        })
    }

    /// The content language of document `doc`, a language tag or a list of them with commas; "" for none.
    pub fn content_language(&self, doc: NodeId) -> &str {
        self.content_languages.get(&doc).map_or("", |list| list)
    }

    /// Give document `doc` the language of its response's `Content-Language` header.
    ///
    /// Call it before or after the document is parsed: a `<meta>` in it comes first either way.
    pub fn set_language_from_header(&mut self, doc: NodeId, value: &str) {
        if !value.is_empty() {
            self.content_languages.entry(doc).or_insert_with(|| value.into());
        }
    }

    /// Call after `node` was put into the tree: each `<meta http-equiv=content-language>` in it gives
    /// its document its language.
    ///
    /// Only that moment counts, as in Gecko: the document keeps the language when the element's
    /// attributes change or it leaves.
    // Gecko: HTMLMetaElement::BindToTree, Document::ProcessMETATag
    pub(crate) fn content_language_follows_insertion(&mut self, node: NodeId) {
        // (first what costs nothing: the parser and most scripts insert one node at a time)
        if self.node(node).first_child == NONE && !self.is_html_element(node, "meta") {
            return;
        }
        let mut root = node;
        while self.node(root).parent != NONE {
            root = self.node(root).parent;
        }
        if self.node(root).kind != Kind::Document {
            return;
        }
        let mut found = None;
        let mut stack = vec![node];
        while let Some(n) = stack.pop() {
            if self.node(n).ns == NS_HTML && self.is_html_element(n, "meta") {
                let names_language = self.attr_in(n, 0, "http-equiv").is_some_and(|v| v.eq_ignore_ascii_case("content-language"));
                if let Some(content) = self.attr_in(n, 0, "content").filter(|c| names_language && !c.is_empty()) {
                    found = Some(content.into());
                }
            }
            // (in tree order, so the last one stands)
            let children = stack.len();
            stack.extend(self.children(n));
            stack[children..].reverse();
        }
        if let Some(language) = found {
            self.content_languages.insert(root, language);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DOCUMENT;

    #[test]
    fn well_formed_tags() {
        for tag in ["de", "de-CH", "de-Latn-DE-1996", "de-x-CH", "de-a-foo-CH", "x-private", "I-KLINGON", "french", "zh-min-nan",
            "zh-cmn-Hans-CN", "de-DE-u-co-phonebk", "de-1996", "sl-rozaj-biske", "en-GB-oed", "de-a-bc-x-y"] {
            assert!(is_well_formed(tag), "{tag}");
        }
        for tag in ["", "a", "a-b", "de-", "-de", "de--CH", "de_CH", "de CH", "*", "x-", "de-x", "de-a-b-cd", "de-CH-CH", "abcd-efg",
            "toolonglang", "de-toolongsubtag", "d\u{e9}", "zh-abc-abc-abc-abc"] {
            assert!(!is_well_formed(tag), "{tag}");
        }
    }

    #[test]
    fn ranges() {
        for (tag, range) in [("de-CH", "DE"), ("de-Latn-CH", "de-CH"), ("de-CH", "*-CH"), ("de-CH", "de-*-CH"), ("de", "de-*"), ("en_US", "en-us"),
            ("de", "*"), ("de-x-CH", "*-x")] {
            assert!(lang_matches(tag, range), "{tag} {range}");
        }
        for (tag, range) in [("de", "de-CH"), ("de-x-CH", "de-CH"), ("de-a-foo-CH", "*-CH"), ("en_US", "en_US"), ("de", ""), ("", "*"), ("de-", "de"),
            ("de", "de-")] {
            assert!(!lang_matches(tag, range), "{tag} {range}");
        }
    }

    #[test]
    fn number_locales() {
        for (tag, locale) in [("de", "de"), ("de_DE", "de-DE"), ("de-CH, fr", "de"), ("de, fr", "en"), ("de,fr-CH", "en"), (" de", "en"), ("", "en"), ("hi-u-nu-deva", "hi-u-nu-deva")] {
            assert_eq!(number_locale(tag), locale, "{tag}");
        }
    }

    #[test]
    fn document_language() {
        let mut dom = Dom::parse("<!DOCTYPE html><meta http-equiv=Content-Language content='pt, nl-CH'><body><p lang=''><b></b></p>");
        let find = |dom: &Dom, tag: &str| (1..dom.nodes.len() as NodeId).find(|&n| dom.is_html_element(n, tag)).unwrap();
        let (body, b) = (find(&dom, "body"), find(&dom, "b"));
        dom.set_language_from_header(DOCUMENT, "fr");
        assert_eq!((dom.content_language(DOCUMENT), dom.content_language(body)), ("pt, nl-CH", ""));
        assert!(dom.matches_lang(body, "pt") && dom.matches_lang(body, "*-CH") && !dom.matches_lang(body, "fr"));
        assert!(!dom.matches_lang(b, "pt"));
        dom.set_attribute(body, "lang", "de_CH");
        assert_eq!(dom.number_languages(body).collect::<Vec<_>>(), ["de-CH", "en"]);
        dom.remove_attribute(body, "lang");
        assert_eq!(dom.number_languages(body).collect::<Vec<_>>(), ["en"]);

        // kept with the page, and by a clone
        let saved = Dom::from_bytes(&dom.to_bytes()).unwrap();
        assert!(saved.matches_lang(body, "nl"));
        let copy = dom.clone_node(DOCUMENT, false);
        assert!(dom.content_language_matches(copy, "nl"));

        // a meta counts when it enters the document, in a subtree too, and not when it changes
        let (div, meta) = (dom.create_element("div"), dom.create_element("meta"));
        dom.set_attribute(meta, "http-equiv", "content-language");
        dom.set_attribute(meta, "content", "de");
        dom.insert_child(div, meta, NONE);
        assert!(!dom.matches_lang(body, "de"));
        dom.insert_child(body, div, NONE);
        assert!(dom.matches_lang(body, "de"));
        dom.set_attribute(meta, "content", "es");
        dom.remove_child(body, div);
        assert!(dom.matches_lang(body, "de"));
        dom.insert_child(body, div, NONE);
        assert!(dom.matches_lang(body, "es"));
    }
}
