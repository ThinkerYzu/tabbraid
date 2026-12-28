//! The arena DOM: a page's tree kept in a few flat arrays, with 32-bit node ids instead of pointers.
//! Firefox's HTML parser builds it through the `MrtSink` callbacks in `sink.rs`.

mod bases;
mod dimension;
pub mod encoding;
mod forms;
mod images;
mod lang;
pub mod loaded;
mod sink;
mod validity;
mod xml;
pub use bases::BaseUrls;
pub use dimension::{parse_html_dimension, parse_html_integer, parse_legacy_font_size, HtmlDimension};
pub use forms::*;
pub use images::ImageState;
pub use lang::lang_matches;
pub use sink::{DocumentParser, ParserObserver};
pub use validity::{ValueChecks, VALUE_CHECKS};
pub use xml::XmlParser;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

/// Node id. 0 means "no node"; 1 is the document.
pub type NodeId = u32;
pub const NONE: NodeId = 0;
pub const DOCUMENT: NodeId = 1;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Kind {
    Document = 0,
    Element = 1,
    Text = 2,
    Comment = 3,
    Doctype = 4,
    /// Holds the contents of a `<template>`; never a child of anything.
    Fragment = 5,
    /// A shadow root (Gecko's `ShadowRoot`, a `DocumentFragment`): no parent; `Node::data` is its
    /// host and `Node::flags` its `SR_*` options. The host finds it through `Dom::shadow_roots`.
    ShadowRoot = 6,
}

/// Namespace numbers match the parser's (`MrtAttr::ns`).
pub const NS_HTML: u8 = 3;
/// A text node that is a `CDATASection` (DOM #interface-cdatasection), in `Node::flags`: it is a
/// `Text` node to every DOM algorithm but its interface, name, type and serialization.
pub const TEXT_CDATA: u8 = 1;
/// A comment node that is a `ProcessingInstruction` (DOM #interface-processinginstruction), in
/// `Node::flags`; its target is `Node::name`, its data the node's text, as a comment's.
pub const COMMENT_PI: u8 = 1;
/// A document's type and content type (DOM #concept-document-type, #concept-document-content-type),
/// in its `Node::flags`: `DOC_XML` for an XML document, the content type in the bits of
/// `DOC_CONTENT_TYPE` (one of the `CT_*`). 0 is an HTML document of type text/html, as every
/// document the parser makes.
pub const DOC_XML: u8 = 1;
pub const DOC_CONTENT_TYPE: u8 = 0b1110;
/// A document whose interface is `XMLDocument` (made by `createDocument`); `new Document()` makes
/// an XML document whose interface is `Document`.
pub const DOC_XML_INTERFACE: u8 = 16;
/// A document whose URL is about:blank, as every document `createHTMLDocument`, `createDocument` and
/// `new Document()` make (DOM #concept-document-url's default); other documents have their
/// window's URL.
pub const DOC_ABOUT_BLANK: u8 = 32;
/// A document whose "allow declarative shadow roots" is false (DOM
/// #concept-document-allow-declarative-shadow-roots, Gecko's `Document::mAllowDeclarativeShadowRoots`):
/// every document a script makes (`new Document()`, `createDocument`, `createHTMLDocument`,
/// `DOMParser`) and a response's document. A loaded document, a frame's (its initial `about:blank`
/// too) has it true and this bit clear, as Gecko's nsContentDLF sets it; a clone keeps it (Gecko's
/// `Document::CloneDocHelper`). `document.write` parses with it.
pub const DOC_NO_DECLARATIVE_SHADOW_ROOTS: u8 = 64;
pub const CT_HTML: u8 = 0;
pub const CT_XML: u8 = 2;
pub const CT_XHTML: u8 = 4;
pub const CT_SVG: u8 = 6;
/// A loaded `text/xml` response's document (its type is the response's, HTML #read-xml).
pub const CT_TEXT_XML: u8 = 8;
/// The content types of the `CT_*` numbers, by number / 2.
pub const CONTENT_TYPES: [&str; 5] = ["text/html", "application/xml", "application/xhtml+xml", "image/svg+xml", "text/xml"];

/// The `DOC_*` flags of a document loaded from a response of MIME type `mime` (its essence or the
/// whole header value), when it is an XML MIME type (MIME Sniffing #xml-mime-type: text/xml,
/// application/xml or a `+xml` subtype): `DOC_XML` and the content type. None for any other
/// type, which the HTML parser reads. A `+xml` type other than XHTML and SVG is recorded as
/// application/xml (B282).
pub fn xml_document_flags(mime: &str) -> Option<u8> {
    let essence = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    let ct = match essence.as_str() {
        "application/xhtml+xml" => CT_XHTML,
        "image/svg+xml" => CT_SVG,
        "text/xml" => CT_TEXT_XML,
        "application/xml" => CT_XML,
        e if e.ends_with("+xml") && e.contains('/') => CT_XML,
        _ => return None,
    };
    Some(DOC_XML | ct)
}

/// Attribute namespaces the HTML parser sets on foreign attributes (the shim's numbers).
pub const NS_XMLNS: u8 = 1;
pub const NS_XML: u8 = 2;
pub const NS_XLINK: u8 = 4;
pub const NS_MATHML: u8 = 5;
pub const NS_SVG: u8 = 6;
/// The URIs of the fixed namespace numbers, by number (0 is no namespace).
pub const FIXED_NAMESPACES: [&str; 7] = [
    "",
    "http://www.w3.org/2000/xmlns/",
    "http://www.w3.org/XML/1998/namespace",
    "http://www.w3.org/1999/xhtml",
    "http://www.w3.org/1999/xlink",
    "http://www.w3.org/1998/Math/MathML",
    "http://www.w3.org/2000/svg",
];
/// The first number of a namespace a script named (`setAttributeNS`): number `NS_FIRST_DYNAMIC + i`
/// is `Dom::namespaces[i]`.
pub const NS_FIRST_DYNAMIC: u8 = 16;

/// An element's custom element state, Gecko's `CustomElementData::State`, in the low three bits of
/// `Node::flags`. Uncustomized (0) is every element whose name is not a valid custom element name;
/// an HTML element whose name is one starts undefined and becomes custom when it is upgraded.
pub const CE_UNCUSTOMIZED: u8 = 0;
pub const CE_UNDEFINED: u8 = 1;
pub const CE_FAILED: u8 = 2;
pub const CE_PRECUSTOMIZED: u8 = 3;
pub const CE_CUSTOM: u8 = 4;
const CE_STATE_MASK: u8 = 0b111;
/// A `<script>` (HTML or SVG) whose "already started" flag is set (HTML #already-started, Gecko's
/// ScriptElement::mAlreadyStarted), in `Node::flags` above the custom element state. A clone keeps
/// it (HTML's script cloning steps), so a copy of a script that ran never runs; it is saved with
/// the node.
pub const EL_SCRIPT_STARTED: u8 = 8;

/// A shadow root's options, in `Node::flags` (`ShadowRootInit` and the root's declarative bit).
pub const SR_CLOSED: u8 = 1;
pub const SR_CLONABLE: u8 = 2;
pub const SR_SERIALIZABLE: u8 = 4;
pub const SR_DELEGATES_FOCUS: u8 = 8;
/// `slotAssignment: "manual"`; named otherwise.
pub const SR_MANUAL_SLOTS: u8 = 16;
/// Attached by the parser from `<template shadowrootmode>` and not yet taken over by
/// `attachShadow` (`ShadowRoot::IsDeclarative`).
pub const SR_DECLARATIVE: u8 = 32;
/// `ElementInternals.shadowRoot` gives it (`ShadowRoot::IsAvailableToElementInternals`): attached by
/// the parser, or when the host was already custom or its constructor was running.
pub const SR_FOR_INTERNALS: u8 = 64;

/// The local names `attachShadow` accepts besides custom element names
/// (`nsContentUtils::IsValidShadowHostName`).
pub fn is_valid_shadow_host_name(name: &str) -> bool {
    is_custom_element_name(name)
        || matches!(
            name,
            "article" | "aside" | "blockquote" | "body" | "div" | "footer" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "header" | "main" | "nav" | "p" | "section" | "span"
        )
}

/// The value of pseudo-attribute `name` in a ProcessingInstruction's data, e.g. `href` in
/// `href="a.css" type="text/css"` (`nsContentUtils::GetPseudoAttributeValue`). The data must be
/// `name="value"` pairs up to the one asked for, with single or double quotes; a value's character
/// references and the five predefined entities are replaced. None when the pseudo-attribute is
/// missing, when the data stops being pairs before it, or when its value has a `<` or a reference
/// that is not well-formed.
pub fn pi_pseudo_attribute(data: &str, name: &str) -> Option<String> {
    // (nsCRT::IsAsciiSpace)
    let space = |c: char| matches!(c, ' ' | '\t' | '\n' | '\r');
    let mut rest = data;
    loop {
        rest = rest.trim_start_matches(space);
        if rest.is_empty() {
            return None;
        }
        let name_end = rest.find(|c: char| space(c) || c == '=').unwrap_or(rest.len());
        if name_end == 0 {
            return None;
        }
        let attr_name = &rest[..name_end];
        rest = rest[name_end..].trim_start_matches(space);
        rest = rest.strip_prefix('=')?.trim_start_matches(space);
        let quote = rest.chars().next().filter(|&q| q == '"' || q == '\'')?;
        rest = &rest[1..];
        let value_end = rest.find(quote)?;
        let value = &rest[..value_end];
        rest = &rest[value_end + 1..];
        if attr_name != name {
            continue;
        }
        let mut out = String::with_capacity(value.len());
        let mut v = value;
        while let Some(i) = v.find(['<', '&']) {
            out.push_str(&v[..i]);
            if v.as_bytes()[i] == b'<' {
                return None;
            }
            // (MOZ_XMLTranslateEntity: a character reference or a predefined entity, up to its `;`)
            let after = &v[i + 1..];
            let semi = after.find(';')?;
            let reference = &after[..semi];
            let c = if let Some(number) = reference.strip_prefix('#') {
                let (digits, radix) = match number.strip_prefix('x') {
                    Some(hex) => (hex, 16),
                    None => (number, 10),
                };
                if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
                    return None;
                }
                // (expat's checkCharRefNumber: only characters XML allows)
                let n = u32::from_str_radix(digits, radix).ok()?;
                let c = char::from_u32(n)?;
                if (n < 0x20 && !matches!(n, 0x9 | 0xA | 0xD)) || n == 0xFFFE || n == 0xFFFF {
                    return None;
                }
                c
            } else {
                match reference {
                    "lt" => '<',
                    "gt" => '>',
                    "amp" => '&',
                    "quot" => '"',
                    "apos" => '\'',
                    _ => return None,
                }
            };
            out.push(c);
            v = &after[semi + 1..];
        }
        out.push_str(v);
        return Some(out);
    }
}

/// Whether `name` matches PotentialCustomElementName: an ASCII lower alpha first, a dash, no
/// ASCII upper alpha, nothing that cannot be in an element's local name (`nsContentUtils::IsNameWithDash`).
pub fn is_name_with_dash(name: &str) -> bool {
    let b = name.as_bytes();
    if b.is_empty() || !b[0].is_ascii_lowercase() {
        return false;
    }
    let mut has_dash = false;
    for &c in &b[1..] {
        if c.is_ascii_uppercase() || matches!(c, 0 | b'\t' | b'\n' | 0x0c | b'\r' | b' ' | b'/' | b'>') {
            return false;
        }
        if c == b'-' {
            has_dash = true;
        }
    }
    has_dash
}

/// A valid custom element name in the HTML namespace (`nsContentUtils::IsCustomElementName`): a
/// name with a dash, except the eight names SVG and MathML already use.
pub fn is_custom_element_name(name: &str) -> bool {
    is_name_with_dash(name)
        && !matches!(
            name,
            "annotation-xml" | "color-profile" | "font-face" | "font-face-src" | "font-face-uri" | "font-face-format" | "font-face-name" | "missing-glyph"
        )
}

/// 36 bytes. Nothing here points at heap memory.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Node {
    pub kind: Kind,
    pub flags: u8,
    pub ns: u8,
    /// Elements: interned tag name. Doctypes: interned doctype name.
    pub name: u32,
    pub parent: NodeId,
    pub first_child: NodeId,
    pub last_child: NodeId,
    pub next_sibling: NodeId,
    pub prev_sibling: NodeId,
    /// Elements: index of the first attribute. Text and comments: offset into the text arena.
    pub data: u32,
    /// Elements: attribute count. Text and comments: byte length.
    pub len: u32,
}

/// An attribute: interned local name, value in the text arena, namespace number (`FIXED_NAMESPACES`
/// or `NS_FIRST_DYNAMIC` and up) and prefix (0 for none, else `Dom::prefixes[prefix - 1]`). 16 bytes.
/// Gecko's mozilla::dom::NodeInfo holds the same three names of an attribute (DOM #concept-attribute).
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Attr {
    pub name: u32,
    pub value_off: u32,
    pub value_len: u32,
    pub ns: u8,
    pub prefix: u16,
}

#[derive(Default, Clone)]
pub struct Names {
    list: Vec<Box<str>>,
    index: HashMap<Box<str>, u32>,
}

impl Names {
    pub fn intern(&mut self, s: &str) -> u32 {
        if let Some(&id) = self.index.get(s) {
            return id;
        }
        let id = self.list.len() as u32;
        self.list.push(s.into());
        self.index.insert(s.into(), id);
        id
    }
    pub fn get(&self, id: u32) -> &str {
        &self.list[id as usize]
    }
    /// The number of `s`, if it was interned.
    pub fn find(&self, s: &str) -> Option<u32> {
        self.index.get(s).copied()
    }
    pub fn len(&self) -> usize {
        self.list.len()
    }
}

/// What selectors and `getComputedStyle` need of a document's active view transition, which
/// bridge.js runs (Gecko's `ViewTransition`): `:active-view-transition` matches the root element, and
/// the `::view-transition-*` pseudo-elements are there once `captured` has their names.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ActiveViewTransition {
    /// The active types, which `:active-view-transition-type()` matches.
    pub types: Vec<Box<str>>,
    /// The named elements, once the transition is animating; empty before.
    pub captured: Vec<CapturedElement>,
    /// The animations on its pseudo-elements that have a value now, each above those before it.
    pub animations: Vec<PseudoAnimation>,
}

/// An animation that bridge.js runs on a pseudo-element of a view transition, or a script's
/// `Element.animate()` animation, at one time.
#[derive(Clone, Debug, PartialEq)]
pub struct PseudoAnimation {
    /// The pseudo-element as `getComputedStyle` takes it, "" for the element itself.
    pub pseudo: Box<str>,
    /// A CSS animation's name; None for a script's animation, which has its own keyframes.
    pub name: Option<Box<str>>,
    /// How far its current iteration is, from 0 to 1.
    pub progress: f64,
    /// A script's animation: its effect's `composite`, and its keyframes by offset.
    pub composite: Box<str>,
    pub keyframes: Vec<ScriptKeyframe>,
}

/// A keyframe of a script's animation.
#[derive(Clone, Debug, PartialEq)]
pub struct ScriptKeyframe {
    pub offset: f64,
    pub easing: Box<str>,
    pub composite: Box<str>,
    /// Its values, as declarations.
    pub css: Box<str>,
}

/// An element, or two, that a view transition captured under one `view-transition-name`.
#[derive(Clone, Debug, PartialEq)]
pub struct CapturedElement {
    pub name: Box<str>,
    /// Its `view-transition-class`.
    pub classes: Vec<Box<str>>,
    /// Whether it was there before the update callback (`::view-transition-old()`), and after it
    /// (`::view-transition-new()`).
    pub old: bool,
    pub new: bool,
    /// The declarations that the old and the new element give the `::view-transition-group()`: its size,
    /// its place and some styles.
    pub old_style: Box<str>,
    pub new_style: Box<str>,
}

/// `Clone` is for a layout flush while script runs (mrt-js), which lays out a copy.
#[derive(Clone)]
pub struct Dom {
    pub nodes: Vec<Node>,
    pub attrs: Vec<Attr>,
    /// UTF-8 bytes of all text, comment and attribute values.
    pub text: Vec<u8>,
    pub names: Names,
    /// The namespaces of attributes beyond the fixed ones, as `names` ids (see `NS_FIRST_DYNAMIC`).
    pub namespaces: Vec<u32>,
    /// Attribute and element prefixes, as `names` ids (`Attr::prefix` 1 is the first).
    pub prefixes: Vec<u32>,
    /// The prefix number (as `Attr::prefix`, never 0) of each element that has a prefix: only
    /// `createElementNS` with a qualified name gives one (the HTML parser never does), so nearly no
    /// element has an entry, and `Node` keeps its 36 bytes (Gecko keeps it in the element's NodeInfo).
    pub element_prefixes: HashMap<NodeId, u16>,
    /// Each document's target element (HTML #target-element, Gecko's Document::mTargetElement),
    /// which `:target` matches: set by the fragment navigations script runs (`set_target_element`).
    pub target_elements: HashMap<NodeId, NodeId>,
    /// `<template>` element id to the fragment node that holds its contents.
    pub template_contents: HashMap<NodeId, NodeId>,
    /// Shadow host to its shadow root (Gecko keeps it on the host, `Element::GetShadowRoot`); the
    /// root keeps its host in `Node::data`.
    pub shadow_roots: HashMap<NodeId, NodeId>,
    /// 0 no-quirks, 1 almost-standards, 2 quirks.
    pub mode: i32,
    /// Constructed style sheets (`new CSSStyleSheet()`, Gecko's StyleSheet with a constructor
    /// document), by sheet id. A page's script owns them; they are page state.
    pub constructed_sheets: Vec<ConstructedSheet>,
    /// What script made of the sheet of a `<style>` or stylesheet `<link>` element that its text no
    /// longer says, by element: the rules after an `insertRule` or `deleteRule`, and the `disabled`
    /// flag. Page state (SPEC decision 13); an element whose sheet is untouched has no entry.
    pub owner_sheets: HashMap<NodeId, OwnerSheet>,
    /// `adoptedStyleSheets` of the document (`DOCUMENT`) and of shadow roots, as sheet ids in order
    /// (Gecko's DocumentOrShadowRoot::mAdoptedStyleSheets).
    pub adopted_sheets: HashMap<NodeId, Vec<u32>>,
    /// The node document of each node that does not belong to the page's document (`DOCUMENT`): the
    /// nodes of a frame's document, of `createHTMLDocument` and `DOMParser` documents, and the nodes
    /// they made (Gecko's `nsINode::OwnerDoc`, a pointer in every node). The page's nodes, nearly
    /// all of them, have no entry. A document is its own node document.
    pub node_documents: HashMap<NodeId, NodeId>,
    /// The compatibility mode of each document other than the page's (`mode` is the page's): a
    /// frame's initial `about:blank` is in quirks mode, a parsed one has its doctype's.
    pub document_modes: HashMap<NodeId, i32>,
    /// A parser-made `<script>`'s place in its document's source, the line and the one-based column
    /// its text starts at (Gecko's `nsIScriptElement::mLineNumber` and `mColumnNumber`), until the
    /// script runs and takes it (`take_script_position`). Not kept through hibernation: by then the
    /// page's scripts have run.
    pub script_positions: HashMap<NodeId, (u32, u32)>,
    /// The public and system ids of each doctype that has one (`DocumentType.publicId`, `systemId`);
    /// nearly every doctype is `<!DOCTYPE html>`, with neither, so `Node` keeps its 36 bytes.
    pub doctype_ids: HashMap<NodeId, (Box<str>, Box<str>)>,
    /// Each slot's manually assigned nodes, in the order `slot.assign()` gave them (HTML
    /// #manually-assigned-nodes, Gecko's `HTMLSlotElement::mManuallyAssignedNodes`). Only slots a
    /// script called `assign()` on have an entry. Page state, kept through hibernation.
    pub manual_slot_nodes: HashMap<NodeId, Vec<NodeId>>,
    /// Each node's manual slot assignment (DOM #slottable-manual-slot-assignment, Gecko's
    /// `nsIContent::GetManualSlotAssignment`): the slot whose `manual_slot_nodes` has it. Made from
    /// `manual_slot_nodes`; not saved.
    pub manual_slot_of: HashMap<NodeId, NodeId>,
    /// Form controls' `FORM_*` bits (forms.rs): what selectors need of the state bridge.js keeps (a
    /// dirty value's emptiness, checkedness, a custom error, option selectedness). Only elements with
    /// a bit set have an entry. Page state, kept through hibernation.
    pub form_state: HashMap<NodeId, u32>,
    /// The dirty values that validity.rs checks: of each input that has one, and of a textarea someone typed
    /// in. Page state, kept through hibernation.
    pub(crate) dirty_values: HashMap<NodeId, Box<str>>,
    /// The open popovers and modal dialogs of all documents: the elements with `FORM_SHOWN`, in the
    /// order of the top layer, the topmost last. Saved as the order of `form_state`'s entries.
    pub shown_elements: Vec<NodeId>,
    /// The dialogs with `FORM_OPEN_DIALOG`, for `shown_within`; bridge.js has their order. Made from
    /// `form_state`; not saved.
    pub open_dialogs: Vec<NodeId>,
    /// The documents that prefer a dark color scheme, as mrt-js's host tells (`keep_color_scheme`). Not
    /// saved: the layout that decides it is made again.
    pub dark_documents: HashSet<NodeId>,
    /// The viewport, in CSS px, that lengths in each document of a window go by, as mrt-js's host tells
    /// (`set_document_viewport`). A document that is not here has no window, or its first size is not known
    /// yet. Not saved, as `dark_documents`.
    pub(crate) document_viewports: HashMap<NodeId, (i32, i32)>,
    /// The viewport that the default value of a color input was computed with (`keep_color_scheme`), for
    /// values that can depend on it; None while its document's is not known. Page state, kept through
    /// hibernation.
    pub(crate) color_viewports: HashMap<NodeId, Option<(i32, i32)>>,
    /// The form owners only the parser knows (forms.rs). Page state, kept through hibernation.
    pub parser_forms: ParserForms,
    /// The names in each element's `ElementInternals.states`, which `:state()` matches; none empty.
    pub custom_states: HashMap<NodeId, Vec<Box<str>>>,
    /// The active view transition of each document that has one, by its root element. Not saved: hiding
    /// a page skips its transition, and a checkpoint refuses a page with one.
    pub view_transitions: HashMap<NodeId, ActiveViewTransition>,
    /// The `<img>` elements that have an image request, with what layout needs of it (images.rs). Page
    /// state, kept through hibernation.
    pub image_states: HashMap<NodeId, ImageState>,
    /// Each document's character encoding other than UTF-8 (`Document::mCharacterSet`): a document
    /// decoded from a response in another (loaded.rs, B282). Page state, kept through hibernation.
    pub document_encodings: HashMap<NodeId, &'static encoding_rs::Encoding>,
    /// The content language of each document that has one, as its `Content-Language` header or its
    /// last `<meta http-equiv=content-language>` gave it (lang.rs, Gecko's `mContentLanguage`): a
    /// language tag or a list of them with commas. Kept through hibernation.
    pub(crate) content_languages: HashMap<NodeId, Box<str>>,
    /// The `background` attribute of each element that maps it to style, as written, and its URL as it
    /// was resolved when the attribute was set; None for an invalid one (mrt-style's background.rs,
    /// GAPS B511). Not saved: a restored document resolves them again.
    pub background_urls: HashMap<NodeId, (String, Option<String>)>,
    /// The first `<base href>` of each document that has one, as `background_urls` needs it: the
    /// element, its href as written, and what that resolved to when it was set; None for one that gives
    /// no base URL. Not saved either.
    pub base_urls: HashMap<NodeId, (NodeId, String, Option<String>)>,
    /// What the relative URLs of style sheets and `style` attributes are resolved against (bases.rs,
    /// GAPS B546). Page state, kept through hibernation.
    pub bases: BaseUrls,
    /// The content type of each document whose type the `CT_*` bits do not name: a loaded image,
    /// text or media document's (its response's MIME type essence). Kept through hibernation.
    pub document_content_types: HashMap<NodeId, Box<str>>,
    /// Each document's template contents owner (HTML #appropriate-template-contents-owner-document,
    /// Gecko's `Document::mTemplateContentsOwner`): an inert document with no window that holds the
    /// contents of the document's `<template>`s, made the first time one needs it. An owner is its
    /// own owner, so nested templates' contents stay in it. Kept through hibernation.
    pub template_owners: HashMap<NodeId, NodeId>,
    /// The radio groups found (forms.rs), until a change they follow. Not saved.
    pub(crate) radio_groups: RadioGroups,
}

/// A change a script made to a sheet's rules through the CSSOM, kept as the script gave it: replayed
/// in order over the sheet's text, each insert parsed in the context of the rules before it, it
/// gives the rules Gecko's sheet has. (A rule's serialization is not kept instead: it does not
/// always parse back to the same rule; `font: var(--x); font-weight: bold` serializes the other
/// font longhands with empty values.)
#[derive(Clone, Debug, PartialEq)]
pub enum RuleOp {
    /// `insertRule(text, index)` that succeeded.
    Insert(u32, String),
    /// `deleteRule(index)` that succeeded.
    Delete(u32),
    /// An edit inside a rule (a style rule's or a keyframe's declarations, an `@keyframes` rule's
    /// keyframes or name), addressed after the preceding edits.
    Declaration(Box<DeclarationOp>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeclarationOp {
    /// The indexes that lead to the rule: in the sheet, then in each rule around it.
    pub path: Vec<u32>,
    /// On declarations: 0 value, 1 priority, 2 set, 3 remove, 4 text, 5 length, 6 item, 7 set text.
    /// On an `@keyframes` rule: 8 append the keyframe `value`, 9 delete the one with the selector
    /// `value`, 10 set the name, 12 find the one with the selector `value`. On a keyframe: 11 set
    /// its selector.
    pub kind: u8,
    pub name: String,
    pub value: String,
    pub important: bool,
}

impl DeclarationOp {
    /// Whether edits of this kind change the sheet, and so are kept in its operations.
    pub fn changes(kind: u8) -> bool {
        matches!(kind, 2 | 3 | 7..=11)
    }
}

/// A constructed style sheet: the text it was last given (`replace`, `replaceSync`), the changes
/// made to its rules since, the media list it was made with (`new CSSStyleSheet({media})`) and
/// whether it is disabled.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ConstructedSheet {
    pub text: String,
    pub ops: Vec<RuleOp>,
    pub media: String,
    pub disabled: bool,
}

/// The CSSOM's state of a `<style>` or `<link>` element's sheet (Gecko keeps it in the element's
/// StyleSheet object, which the mini runtime does not keep).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OwnerSheet {
    /// The changes a script made to the sheet's rules, in order (Gecko's StyleSheet::EnsureUniqueInner
    /// copies the rules out of the sheet the text made before the first change, so from then on
    /// the text does not say what the sheet holds).
    pub ops: Vec<RuleOp>,
    /// A link's sheet text once a script changed its rules: the ops apply to it, and a link's text
    /// is otherwise not page state (SPEC decision 13). None for a `<style>`, whose own text it is.
    pub base: Option<String>,
    pub disabled: bool,
}

/// A subtree outside the arenas (`Dom::snapshot`), for cloning and for moving nodes between DOMs.
enum Owned {
    /// `contents`: a `<template>`'s contents, copied with it in a deep copy (as Gecko's
    /// HTMLTemplateElement clones them).
    /// `shadow`: a clonable shadow root's options and children, copied with its host whether the
    /// copy is deep or not (the DOM's "clone a node", step 7).
    /// `controls`: the node copied and its form state bits that a copy keeps (`FORM_CLONED`), if any.
    Element { namespace: String, prefix: Option<String>, tag: String, attrs: Vec<OwnedAttr>, children: Vec<Owned>, contents: Vec<Owned>, shadow: Option<(u8, Vec<Owned>)>, started: bool, controls: Option<(NodeId, u32)> },
    Text(String),
    Comment(String),
    CData(String),
    ProcessingInstruction { target: String, data: String },
    Doctype { name: String, public_id: String, system_id: String },
    /// A document: its `Node::flags` (type and content type), compatibility mode and children.
    Document { flags: u8, mode: i32, children: Vec<Owned> },
    Fragment(Vec<Owned>),
}

/// An attribute outside the arenas: its names as strings, since another `Dom` numbers namespaces
/// and prefixes differently.
struct OwnedAttr {
    local: String,
    value: String,
    namespace: String,
    prefix: Option<String>,
}

/// Whether in-range links form trees (task 55c8e), checked in time linear in the nodes: each node's
/// children, from its first child by next sibling, name it as parent and the one before as previous
/// sibling, and end at its last child; a node is in its parent's children exactly when it has a
/// parent, a node without one has no siblings, the placeholder has no links, and no node is its own
/// ancestor. A damaged arena that broke any of these would send a walk of the tree round for ever.
fn tree_shaped(nodes: &[Node]) -> bool {
    let Some(placeholder) = nodes.first() else { return false };
    if [placeholder.parent, placeholder.first_child, placeholder.last_child, placeholder.next_sibling, placeholder.prev_sibling] != [NONE; 5] {
        return false;
    }
    let mut child = vec![false; nodes.len()];
    for (id, n) in nodes.iter().enumerate().skip(1) {
        let (mut prev, mut c) = (NONE, n.first_child);
        while c != NONE {
            let node = &nodes[c as usize];
            if child[c as usize] || node.parent as usize != id || node.prev_sibling != prev {
                return false;
            }
            child[c as usize] = true;
            (prev, c) = (c, node.next_sibling);
        }
        if n.last_child != prev {
            return false;
        }
    }
    if nodes.iter().enumerate().skip(1).any(|(id, n)| (n.parent != NONE) != child[id] || (n.parent == NONE && (n.next_sibling != NONE || n.prev_sibling != NONE))) {
        return false;
    }
    // (0: not reached yet, 1: on the path being walked up, 2: its ancestors end at a root)
    let mut state = vec![0u8; nodes.len()];
    for start in 1..nodes.len() {
        let mut at = start;
        while at != NONE as usize && state[at] == 0 {
            state[at] = 1;
            at = nodes[at].parent as usize;
        }
        if at != NONE as usize && state[at] == 1 {
            return false;
        }
        let mut at = start;
        while at != NONE as usize && state[at] == 1 {
            state[at] = 2;
            at = nodes[at].parent as usize;
        }
    }
    true
}

fn empty_node(kind: Kind) -> Node {
    Node {
        kind,
        flags: 0,
        ns: 0,
        name: 0,
        parent: NONE,
        first_child: NONE,
        last_child: NONE,
        next_sibling: NONE,
        prev_sibling: NONE,
        data: 0,
        len: 0,
    }
}

impl Dom {
    pub fn new() -> Dom {
        // Index 0 is the "no node" placeholder, index 1 the document.
        Dom {
            nodes: vec![empty_node(Kind::Document), empty_node(Kind::Document)],
            attrs: Vec::new(),
            text: Vec::new(),
            names: Names::default(),
            namespaces: Vec::new(),
            prefixes: Vec::new(),
            element_prefixes: HashMap::new(),
            target_elements: HashMap::new(),
            template_contents: HashMap::new(),
            shadow_roots: HashMap::new(),
            mode: 0,
            constructed_sheets: Vec::new(),
            owner_sheets: HashMap::new(),
            adopted_sheets: HashMap::new(),
            node_documents: HashMap::new(),
            document_modes: HashMap::new(),
            script_positions: HashMap::new(),
            doctype_ids: HashMap::new(),
            manual_slot_nodes: HashMap::new(),
            manual_slot_of: HashMap::new(),
            form_state: HashMap::new(),
            dirty_values: HashMap::new(),
            shown_elements: Vec::new(),
            open_dialogs: Vec::new(),
            dark_documents: HashSet::new(),
            document_viewports: HashMap::new(),
            color_viewports: HashMap::new(),
            parser_forms: ParserForms::default(),
            custom_states: HashMap::new(),
            view_transitions: HashMap::new(),
            image_states: HashMap::new(),
            document_encodings: HashMap::new(),
            content_languages: HashMap::new(),
            background_urls: HashMap::new(),
            base_urls: HashMap::new(),
            bases: BaseUrls::default(),
            document_content_types: HashMap::new(),
            template_owners: HashMap::new(),
            radio_groups: RadioGroups::default(),
        }
    }

    /// The compatibility mode of document `doc` (0 no-quirks, 1 almost-standards, 2 quirks).
    pub fn document_mode(&self, doc: NodeId) -> i32 {
        if doc == DOCUMENT { self.mode } else { self.document_modes.get(&doc).copied().unwrap_or(0) }
    }

    /// A frame's initial document: `about:blank` as Gecko's docshell makes it (nsDocShell's initial
    /// document, `<html><head></head><body></body></html>` with no doctype, so in quirks mode). Not
    /// connected to the page's document; its nodes belong to it.
    pub fn create_blank_document(&mut self) -> NodeId {
        let doc = self.add_node(empty_node(Kind::Document));
        self.document_modes.insert(doc, 2);
        let html = self.create_element("html");
        self.insert_child(doc, html, NONE);
        let head = self.create_element("head");
        self.insert_child(html, head, NONE);
        let body = self.create_element("body");
        self.insert_child(html, body, NONE);
        doc
    }

    /// A frame's document from its HTML (a `src` or `srcdoc` load): parsed as a document whose
    /// scripts run (scripting on, declarative shadow roots attached) into a new document of this
    /// arena, with its compatibility mode.
    pub fn parse_frame_document(&mut self, html: &str) -> NodeId {
        self.parse_scripted_document(html, true)
    }

    /// `html` parsed as a document whose scripts run (scripting on) into a new document of this
    /// arena, attaching declarative shadow roots only when `declarative_shadow_roots` (what
    /// `document.write` wrote, parsed with its document's "allow declarative shadow roots"). The new
    /// document has the same bit.
    pub fn parse_scripted_document(&mut self, html: &str, declarative_shadow_roots: bool) -> NodeId {
        let tmp = sink::parse(html, declarative_shadow_roots, true);
        let doc = self.adopt_parsed_document(tmp);
        if !declarative_shadow_roots {
            self.nodes[doc as usize].flags |= DOC_NO_DECLARATIVE_SHADOW_ROOTS;
        }
        doc
    }

    /// The node document of `id` (Gecko's `OwnerDoc`): itself for a document, else the document that
    /// made it or that it was adopted into.
    pub fn node_document(&self, id: NodeId) -> NodeId {
        if self.node(id).kind == Kind::Document {
            return id;
        }
        self.node_documents.get(&id).copied().unwrap_or(DOCUMENT)
    }

    /// Make `doc` the node document of `id` alone (one node moving with its subtree, see `adopt`).
    pub fn set_node_document(&mut self, id: NodeId, doc: NodeId) {
        // (a color still without a viewport was computed in a document that has none)
        if let Some(viewport @ None) = self.color_viewports.get_mut(&id) {
            *viewport = Some((0, 0));
        }
        if doc == DOCUMENT {
            self.node_documents.remove(&id);
        } else {
            self.node_documents.insert(id, doc);
        }
    }

    /// Make `doc` the node document of `id`, a node just made by `doc` with no children: a
    /// `<template>`'s contents, made with it, go into `doc`'s template contents owner, as Gecko's
    /// HTMLTemplateElement constructor makes them in its owner document's.
    pub fn set_new_node_document(&mut self, id: NodeId, doc: NodeId) {
        self.set_node_document(id, doc);
        if let Some(&contents) = self.template_contents.get(&id) {
            let owner = self.template_contents_owner(doc);
            self.set_node_document(contents, owner);
        }
    }

    /// The template contents owner of document `doc`, made now if it has none (Gecko's
    /// `Document::GetTemplateContentsOwner`): an inert document of the same flavor (HTML for an HTML
    /// document, else an `XMLDocument` of type application/xml), with no window and no children.
    /// An owner is its own owner.
    pub fn template_contents_owner(&mut self, doc: NodeId) -> NodeId {
        if let Some(&owner) = self.template_owners.get(&doc) {
            return owner;
        }
        let flags = if self.is_html_document(doc) { 0 } else { DOC_XML | CT_XML | DOC_XML_INTERFACE };
        let owner = self.create_document(flags);
        self.template_owners.insert(doc, owner);
        self.template_owners.insert(owner, owner);
        owner
    }

    /// The document whose template contents owner `doc` is, if `doc` is one (the document whose
    /// window its nodes' reflectors belong to: Gecko gives the owner that document's script handling
    /// object).
    pub fn template_owner_host(&self, doc: NodeId) -> Option<NodeId> {
        self.template_owners.iter().find(|&(&d, &o)| o == doc && d != doc).map(|(&d, _)| d)
    }

    /// Adopt `root` and everything under it, its shadow trees included, into `doc` (the DOM's
    /// "adopt", from Gecko's `nsNodeUtils::Adopt`; the reflectors keep their prototypes, as Gecko's
    /// do between same-origin windows). A template's contents stay where they are, in the template
    /// contents owner of the document that made them, as Gecko leaves them (it has no adopting steps
    /// for `<template>`).
    pub fn adopt(&mut self, root: NodeId, doc: NodeId) {
        let mut stack = vec![root];
        while let Some(n) = stack.pop() {
            if self.node(n).kind == Kind::Document {
                continue;
            }
            self.set_node_document(n, doc);
            stack.extend(self.children(n));
            if let Some(&shadow) = self.shadow_roots.get(&n) {
                stack.push(shadow);
            }
        }
    }

    /// Give `root` and its subtree, made in this arena for document `doc` (a copy, or a parsed
    /// tree), `doc` as node document, and each template's contents `doc`'s template contents owner,
    /// as Gecko makes a copy in its document (nsINode::CloneAndAdopt clones a template's children into
    /// the copy's contents owner). A document `root` is its own: its children are placed in it.
    ///
    /// The values of its color inputs are computed there, unless `root` is a document.
    pub fn place_in(&mut self, root: NodeId, doc: NodeId) {
        let is_document = self.node(root).kind == Kind::Document;
        let mut stack = vec![(root, doc)];
        while let Some((n, doc)) = stack.pop() {
            if self.node(n).kind == Kind::Document {
                if n == root {
                    stack.extend(self.children(n).map(|c| (c, n)));
                }
                continue;
            }
            self.set_node_document(n, doc);
            if is_document {
                self.keep_color_viewport(n);
            } else {
                self.keep_color_scheme(n);
            }
            stack.extend(self.children(n).map(|c| (c, doc)));
            if let Some(&contents) = self.template_contents.get(&n) {
                let owner = self.template_contents_owner(doc);
                stack.push((contents, owner));
            }
            if let Some(&shadow) = self.shadow_roots.get(&n) {
                stack.push((shadow, doc));
            }
        }
    }

    /// Parse a whole document with Firefox's HTML parser, as a document loaded in a tab is
    /// (declarative shadow roots attached).
    pub fn parse(html: &str) -> Dom {
        let mut dom = sink::parse(html, true, false);
        dom.shrink_to_fit();
        dom
    }

    /// Like `parse`, for a document whose scripts run: the parser's scripting flag on, so `<noscript>`
    /// holds its content as text (Gecko's nsHtml5StreamParser sets it from the executor's
    /// `IsScriptEnabled`).
    pub fn parse_with_scripting(html: &str) -> Dom {
        let mut dom = sink::parse(html, true, true);
        dom.shrink_to_fit();
        dom
    }

    /// Like `parse`, with `<template shadowrootmode>` left a plain template (Firefox's `innerHTML`
    /// and `DOMParser` without `parseHTMLUnsafe`).
    pub fn parse_without_shadow_roots(html: &str) -> Dom {
        let mut dom = sink::parse(html, false, false);
        dom.shrink_to_fit();
        dom
    }

    /// Vec growth leaves up to half of each array unused; a finished page does not need it. Called
    /// after parsing, and by mrt-js after the page's scripts and timers have run.
    pub fn shrink_to_fit(&mut self) {
        self.nodes.shrink_to_fit();
        self.attrs.shrink_to_fit();
        self.text.shrink_to_fit();
    }

    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id as usize]
    }

    pub fn children(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let mut next = self.node(id).first_child;
        std::iter::from_fn(move || {
            if next == NONE {
                return None;
            }
            let cur = next;
            next = self.node(cur).next_sibling;
            Some(cur)
        })
    }

    pub fn tag(&self, id: NodeId) -> &str {
        self.names.get(self.node(id).name)
    }

    pub fn text_of(&self, id: NodeId) -> &str {
        let n = self.node(id);
        std::str::from_utf8(&self.text[n.data as usize..(n.data + n.len) as usize]).unwrap()
    }

    pub fn attrs_of(&self, id: NodeId) -> &[Attr] {
        let n = self.node(id);
        &self.attrs[n.data as usize..(n.data + n.len) as usize]
    }

    pub fn attr_value(&self, a: &Attr) -> &str {
        std::str::from_utf8(&self.text[a.value_off as usize..(a.value_off + a.value_len) as usize]).unwrap()
    }

    /// The URI of namespace number `ns` ("" for none).
    pub fn namespace_uri(&self, ns: u8) -> &str {
        match FIXED_NAMESPACES.get(ns as usize) {
            Some(uri) => uri,
            None => self.namespaces.get((ns - NS_FIRST_DYNAMIC) as usize).map_or("", |&n| self.names.get(n)),
        }
    }

    /// The number of the namespace `uri` ("" for none), if it has one yet.
    pub fn find_namespace(&self, uri: &str) -> Option<u8> {
        if let Some(i) = FIXED_NAMESPACES.iter().position(|&f| f == uri) {
            return Some(i as u8);
        }
        self.namespaces.iter().position(|&n| self.names.get(n) == uri).map(|i| NS_FIRST_DYNAMIC + i as u8)
    }

    /// The number of the namespace `uri`, numbering it if it is new; `None` when the numbers are used
    /// up (240 namespaces other than the fixed ones in one arena).
    pub fn namespace_number(&mut self, uri: &str) -> Option<u8> {
        if let Some(ns) = self.find_namespace(uri) {
            return Some(ns);
        }
        let next = NS_FIRST_DYNAMIC as usize + self.namespaces.len();
        if next > u8::MAX as usize {
            return None;
        }
        let id = self.names.intern(uri);
        self.namespaces.push(id);
        Some(next as u8)
    }

    /// The value of the attribute in namespace `ns` with local name `local`.
    pub fn attr_in(&self, id: NodeId, ns: u8, local: &str) -> Option<&str> {
        self.find_attr_ns(id, ns, local).map(|i| self.attr_value(&self.attrs[i]))
    }

    pub fn is_html_element(&self, id: NodeId, tag: &str) -> bool {
        let n = self.node(id);
        n.kind == Kind::Element && n.ns == NS_HTML && self.tag(id) == tag
    }

    /// An element's language (HTML #language): the `lang_attribute` of the nearest inclusive ancestor
    /// that has one (Gecko's nsIContent::GetLang). None when no ancestor says.
    pub fn language(&self, id: NodeId) -> Option<&str> {
        let mut cur = id;
        while cur != NONE {
            if let Some(v) = self.lang_attribute(cur) {
                return Some(v);
            }
            cur = self.node(cur).parent;
        }
        None
    }

    /// The language an element's own attributes give: its `xml:lang`, or its `lang` when it is an
    /// HTML or SVG element. None for any other node.
    pub fn lang_attribute(&self, id: NodeId) -> Option<&str> {
        let n = self.node(id);
        if n.kind != Kind::Element {
            return None;
        }
        self.attr_in(id, NS_XML, "lang")
            .or_else(|| if matches!(n.ns, NS_HTML | NS_SVG) { self.attr_in(id, 0, "lang") } else { None })
    }

    /// For the elements `:enabled` and `:disabled` apply to (HTML #selector-enabled: button, input,
    /// select, textarea, optgroup, option, fieldset, a form-associated custom element), whether the element is disabled
    /// (#concept-fe-disabled, #concept-option-disabled, #concept-fieldset-disabled): it has a
    /// `disabled` attribute; or an option's optgroup parent has one; or, for the others, an
    /// ancestor fieldset has one and the element is not inside that fieldset's first legend child.
    /// None for any other node. Only attributes and the tree decide it.
    pub fn disabled_state(&self, id: NodeId) -> Option<bool> {
        let n = self.node(id);
        if n.kind != Kind::Element || n.ns != NS_HTML {
            return None;
        }
        let tag = self.tag(id);
        if !matches!(tag, "button" | "input" | "select" | "textarea" | "optgroup" | "option" | "fieldset") && !self.is_custom_control(id) {
            return None;
        }
        if self.attr_in(id, 0, "disabled").is_some() {
            return Some(true);
        }
        match tag {
            "optgroup" => return Some(false),
            "option" => return Some(self.is_html_element(n.parent, "optgroup") && self.attr_in(n.parent, 0, "disabled").is_some()),
            _ => {}
        }
        let (mut child, mut p) = (id, n.parent);
        while p != NONE && self.node(p).kind == Kind::Element {
            if self.is_html_element(p, "fieldset") && self.attr_in(p, 0, "disabled").is_some() {
                let first_legend = self.children(p).find(|&c| self.is_html_element(c, "legend"));
                if first_legend != Some(child) {
                    return Some(true);
                }
            }
            child = p;
            p = self.node(p).parent;
        }
        Some(false)
    }

    /// Document `doc`'s target element, `NONE` for none.
    pub fn target_element(&self, doc: NodeId) -> NodeId {
        self.target_elements.get(&doc).copied().unwrap_or(NONE)
    }

    /// Set (or, with `NONE`, clear) document `doc`'s target element.
    pub fn set_target_element(&mut self, doc: NodeId, element: NodeId) {
        if element == NONE {
            self.target_elements.remove(&doc);
        } else {
            self.target_elements.insert(doc, element);
        }
    }

    /// An attribute's prefix, if it has one.
    pub fn attr_prefix(&self, a: &Attr) -> Option<&str> {
        (a.prefix != 0).then(|| self.names.get(self.prefixes[a.prefix as usize - 1]))
    }

    /// An element's namespace prefix (DOM #concept-element-namespace-prefix), if it has one.
    pub fn element_prefix(&self, id: NodeId) -> Option<&str> {
        self.element_prefixes.get(&id).map(|&p| self.names.get(self.prefixes[p as usize - 1]))
    }

    /// An element's qualified name: its prefix, a colon and its local name, or the local name alone.
    pub fn qualified_name(&self, id: NodeId) -> std::borrow::Cow<'_, str> {
        match self.element_prefix(id) {
            Some(p) => format!("{p}:{}", self.tag(id)).into(),
            None => self.tag(id).into(),
        }
    }

    /// The `Attr::prefix` number of `prefix` (0 for none), numbering it if it is new. The numbers run
    /// out at 65535 distinct prefixes, after which the attribute keeps no prefix.
    pub fn prefix_number(&mut self, prefix: Option<&str>) -> u16 {
        let Some(p) = prefix else { return 0 };
        let id = self.names.intern(p);
        if let Some(i) = self.prefixes.iter().position(|&n| n == id) {
            return i as u16 + 1;
        }
        if self.prefixes.len() >= u16::MAX as usize {
            return 0;
        }
        self.prefixes.push(id);
        self.prefixes.len() as u16
    }

    // ---- building ----

    pub(crate) fn add_node(&mut self, node: Node) -> NodeId {
        self.nodes.push(node);
        (self.nodes.len() - 1) as NodeId
    }

    /// Store UTF-16 as UTF-8 at the end of the text arena, a lone surrogate in the private form
    /// ([`push_private_form`]); returns (offset, length).
    pub(crate) fn push_text(&mut self, units: &[u16]) -> (u32, u32) {
        let off = self.text.len();
        push_private_form(&mut self.text, units);
        (off as u32, (self.text.len() - off) as u32)
    }

    pub(crate) fn detach(&mut self, id: NodeId) {
        let Node { parent, prev_sibling: prev, next_sibling: next, .. } = *self.node(id);
        if parent == NONE {
            return;
        }
        self.radio_groups_follow_move(id);
        if prev != NONE {
            self.nodes[prev as usize].next_sibling = next;
        } else {
            self.nodes[parent as usize].first_child = next;
        }
        if next != NONE {
            self.nodes[next as usize].prev_sibling = prev;
        } else {
            self.nodes[parent as usize].last_child = prev;
        }
        let n = &mut self.nodes[id as usize];
        n.parent = NONE;
        n.prev_sibling = NONE;
        n.next_sibling = NONE;
        self.parser_forms_follow_removal(id);
    }

    pub(crate) fn append(&mut self, child: NodeId, parent: NodeId) {
        self.detach(child);
        self.radio_groups_follow_move(child);
        let last = self.node(parent).last_child;
        {
            let c = &mut self.nodes[child as usize];
            c.parent = parent;
            c.prev_sibling = last;
        }
        if last != NONE {
            self.nodes[last as usize].next_sibling = child;
        } else {
            self.nodes[parent as usize].first_child = child;
        }
        self.nodes[parent as usize].last_child = child;
        self.parser_forms_follow_insertion(child);
        self.content_language_follows_insertion(child);
    }

    /// Put `child` just before `before`, which must have a parent.
    pub(crate) fn insert_before(&mut self, child: NodeId, before: NodeId) {
        self.detach(child);
        self.radio_groups_follow_move(child);
        let parent = self.node(before).parent;
        let prev = self.node(before).prev_sibling;
        {
            let c = &mut self.nodes[child as usize];
            c.parent = parent;
            c.prev_sibling = prev;
            c.next_sibling = before;
        }
        self.nodes[before as usize].prev_sibling = child;
        if prev != NONE {
            self.nodes[prev as usize].next_sibling = child;
        } else {
            self.nodes[parent as usize].first_child = child;
        }
        self.parser_forms_follow_insertion(child);
        self.content_language_follows_insertion(child);
    }

    /// Add text at the end of `prev` (a text node): in place when its bytes are the last in the
    /// arena, otherwise by moving them to the end first.
    pub(crate) fn extend_text(&mut self, prev: NodeId, units: &[u16]) {
        let n = *self.node(prev);
        if (n.data + n.len) as usize != self.text.len() {
            let start = n.data as usize;
            let end = start + n.len as usize;
            let new_off = self.text.len();
            self.text.extend_from_within(start..end);
            self.nodes[prev as usize].data = new_off as u32;
        }
        // a pair the parser delivered in two parts is one character again
        let n = *self.node(prev);
        let end = (n.data + n.len) as usize;
        if let (Some(&low @ 0xDC00..=0xDFFF), Some(high)) = (units.first(), (n.len >= 8).then(|| private_surrogate(&self.text[end - 8..end])).flatten()) {
            if (0xD800..=0xDBFF).contains(&high) {
                self.text.truncate(end - 8);
                self.nodes[prev as usize].len -= 8;
                let (_, added) = self.push_text(&[high, low]);
                self.nodes[prev as usize].len += added;
                let (_, added) = self.push_text(&units[1..]);
                self.nodes[prev as usize].len += added;
                return;
            }
        }
        let (_, added) = self.push_text(units);
        self.nodes[prev as usize].len += added;
    }

    pub(crate) fn new_text(&mut self, units: &[u16]) -> NodeId {
        let (off, len) = self.push_text(units);
        let mut n = empty_node(Kind::Text);
        n.data = off;
        n.len = len;
        self.add_node(n)
    }

    /// Append text under `parent`, merging into a trailing text node as the DOM does.
    pub(crate) fn append_text(&mut self, parent: NodeId, units: &[u16]) {
        let last = self.node(parent).last_child;
        if last != NONE && self.node(last).kind == Kind::Text {
            self.extend_text(last, units);
        } else {
            let t = self.new_text(units);
            self.append(t, parent);
        }
    }

    /// Text that belongs before `table` (foster parenting), merging with a text node just before it.
    pub(crate) fn insert_text_before(&mut self, table: NodeId, units: &[u16]) {
        let prev = self.node(table).prev_sibling;
        if prev != NONE && self.node(prev).kind == Kind::Text {
            self.extend_text(prev, units);
        } else {
            let t = self.new_text(units);
            self.insert_before(t, table);
        }
    }

    /// Add attributes to an element, skipping names it already has.
    pub(crate) fn add_attributes(&mut self, id: NodeId, new: &[Attr]) {
        let n = *self.node(id);
        let mut fresh: Vec<Attr> = Vec::new();
        for a in new {
            let exists = self.attrs_of(id).iter().any(|e| e.name == a.name && e.ns == a.ns);
            if !exists && !fresh.iter().any(|e| e.name == a.name && e.ns == a.ns) {
                fresh.push(*a);
            }
        }
        if fresh.is_empty() {
            return;
        }
        // The attributes of one element must stay contiguous; if another element's come after,
        // move this element's to the end (this happens only for repeated <html> or <body> tags).
        if (n.data + n.len) as usize != self.attrs.len() {
            let start = n.data as usize;
            let end = start + n.len as usize;
            let new_start = self.attrs.len();
            self.attrs.extend_from_within(start..end);
            self.nodes[id as usize].data = new_start as u32;
        }
        self.attrs.extend_from_slice(&fresh);
        self.nodes[id as usize].len += fresh.len() as u32;
    }

    // ---- changes made by script (stage 3) ----
    //
    // Nothing here frees a node or arena bytes: a removed node stays in `nodes`, and replaced text or
    // moved attributes leave their old bytes behind. Node ids therefore stay valid for as long as the
    // `Dom` lives, which is what lets a JS reflector hold one.

    /// `document.createElement(tag)`: an HTML element with no attributes and no parent. The caller
    /// lowercases the name, as `Document::CreateElement` does for HTML documents.
    pub fn create_element(&mut self, tag: &str) -> NodeId {
        self.create_element_ns(NS_HTML, tag)
    }

    /// An element in namespace `ns` (a fixed number or one from `namespace_number`) with local name
    /// `local` and no prefix.
    pub fn create_element_ns(&mut self, ns: u8, local: &str) -> NodeId {
        let mut n = empty_node(Kind::Element);
        n.ns = ns;
        n.name = self.names.intern(local);
        n.data = self.attrs.len() as u32;
        let id = self.add_node(n);
        self.init_ce_state(id);
        if ns == NS_HTML && local == "template" {
            self.add_template_contents(id);
        }
        id
    }

    /// `document.createElementNS(namespace, qualifiedName)` once the name is validated and split
    /// (DOM #validate-and-extract): an element in namespace `namespace` ("" for none) with `prefix`
    /// and local name `local`. When the arena's namespace numbers are used up (see
    /// `namespace_number`) the element is in no namespace.
    pub fn create_element_qualified(&mut self, namespace: &str, prefix: Option<&str>, local: &str) -> NodeId {
        let ns = self.namespace_number(namespace).unwrap_or(0);
        let id = self.create_element_ns(ns, local);
        self.set_element_prefix(id, prefix);
        id
    }

    /// Give element `id` the prefix `prefix` (none for `None`; none either once the prefix numbers
    /// are used up, see `prefix_number`).
    pub fn set_element_prefix(&mut self, id: NodeId, prefix: Option<&str>) {
        match self.prefix_number(prefix) {
            0 => self.element_prefixes.remove(&id),
            p => self.element_prefixes.insert(id, p),
        };
    }

    /// A `<template>`'s contents node, made with the element as the DOM spec has it (the parser's sink
    /// does the same for parsed templates), in the template contents owner of the template's node
    /// document.
    pub(crate) fn add_template_contents(&mut self, template: NodeId) -> NodeId {
        let frag = self.add_node(empty_node(Kind::Fragment));
        self.template_contents.insert(template, frag);
        let owner = self.template_contents_owner(self.node_document(template));
        self.set_node_document(frag, owner);
        frag
    }

    /// Sets an element's custom element state as it is created: undefined for an HTML element with
    /// a valid custom element name or an is value (`nsContentUtils::NewXULOrHTMLElement`, step 6.3),
    /// uncustomized for any other. The is value of an element the parser made, or a copy of one, is
    /// its `is` attribute (HTML's "create an element for a token"; task 4881e, B276); that of
    /// `createElement(name, {is})` is the C++ layer's, which sets the state itself. Call once the
    /// namespace and the attributes are set.
    pub(crate) fn init_ce_state(&mut self, id: NodeId) {
        let n = &self.nodes[id as usize];
        let undefined = n.ns == NS_HTML && (is_custom_element_name(self.names.get(n.name)) || self.get_attribute_ns(id, "", "is").is_some());
        self.set_ce_state(id, if undefined { CE_UNDEFINED } else { CE_UNCUSTOMIZED });
    }

    /// The custom element state of an element (`CE_*`).
    pub fn ce_state(&self, id: NodeId) -> u8 {
        self.nodes[id as usize].flags & CE_STATE_MASK
    }

    /// Sets an element's `EL_SCRIPT_STARTED` (a script that started: it never runs again, nor
    /// does a clone of it).
    pub fn set_script_started(&mut self, id: NodeId) {
        self.nodes[id as usize].flags |= EL_SCRIPT_STARTED;
    }

    pub fn set_ce_state(&mut self, id: NodeId, state: u8) {
        let f = &mut self.nodes[id as usize].flags;
        *f = (*f & !CE_STATE_MASK) | (state & CE_STATE_MASK);
    }

    /// Gecko's `ElementState::DEFINED` (`:defined`): set on every element except a custom element
    /// that is not yet upgraded or failed to upgrade.
    pub fn is_defined(&self, id: NodeId) -> bool {
        matches!(self.ce_state(id), CE_UNCUSTOMIZED | CE_CUSTOM)
    }

    /// `document.createTextNode(text)`.
    pub fn create_text(&mut self, text: &str) -> NodeId {
        let off = self.text.len() as u32;
        self.text.extend_from_slice(text.as_bytes());
        let mut n = empty_node(Kind::Text);
        n.data = off;
        n.len = text.len() as u32;
        self.add_node(n)
    }

    /// `document.createComment(text)`.
    pub fn create_comment(&mut self, text: &str) -> NodeId {
        let id = self.create_text(text);
        self.nodes[id as usize].kind = Kind::Comment;
        id
    }

    /// `document.createCDATASection(text)`: a text node that is a CDATASection.
    pub fn create_cdata_section(&mut self, text: &str) -> NodeId {
        let id = self.create_text(text);
        self.nodes[id as usize].flags = TEXT_CDATA;
        id
    }

    /// `document.createProcessingInstruction(target, data)`: a comment node that is a
    /// ProcessingInstruction, its target in `Node::name`.
    pub fn create_processing_instruction(&mut self, target: &str, data: &str) -> NodeId {
        let id = self.create_comment(data);
        let name = self.names.intern(target);
        let n = &mut self.nodes[id as usize];
        n.flags = COMMENT_PI;
        n.name = name;
        id
    }

    /// `createDocumentType(name, publicId, systemId)`, and a parsed doctype: a doctype node with no
    /// parent.
    pub fn create_doctype(&mut self, name: &str, public_id: &str, system_id: &str) -> NodeId {
        let mut doctype = empty_node(Kind::Doctype);
        doctype.name = self.names.intern(name);
        let id = self.add_node(doctype);
        if !public_id.is_empty() || !system_id.is_empty() {
            self.doctype_ids.insert(id, (public_id.into(), system_id.into()));
        }
        id
    }

    /// A doctype's public and system ids ("" for none).
    pub fn doctype_ids(&self, id: NodeId) -> (&str, &str) {
        self.doctype_ids.get(&id).map_or(("", ""), |(p, s)| (p, s))
    }

    /// A new empty document of this arena with these `DOC_*` flags (`new Document()`,
    /// `createDocument`): no children, not connected, in no-quirks mode.
    pub fn create_document(&mut self, flags: u8) -> NodeId {
        let mut doc = empty_node(Kind::Document);
        doc.flags = flags | DOC_NO_DECLARATIVE_SHADOW_ROOTS;
        self.add_node(doc)
    }

    /// Whether the parser attaches declarative shadow roots in document `doc` (its "allow
    /// declarative shadow roots"; `DOC_NO_DECLARATIVE_SHADOW_ROOTS`).
    pub fn allows_declarative_shadow_roots(&self, doc: NodeId) -> bool {
        self.node(doc).flags & DOC_NO_DECLARATIVE_SHADOW_ROOTS == 0
    }

    /// Whether `doc` is an HTML document (DOM #html-document), not an XML one.
    pub fn is_html_document(&self, doc: NodeId) -> bool {
        self.node(doc).flags & DOC_XML == 0
    }

    /// The content type of document `doc`.
    pub fn content_type(&self, doc: NodeId) -> &str {
        if let Some(t) = self.document_content_types.get(&doc) {
            return t;
        }
        CONTENT_TYPES[((self.node(doc).flags & DOC_CONTENT_TYPE) >> 1) as usize]
    }

    /// `document.implementation.createHTMLDocument(title)`: another document in this arena, with the
    /// skeleton Gecko's DOMImplementation::CreateHTMLDocument gives it (a doctype, html, head, a title
    /// if one is given, body). Its nodes are not connected: only node 1 is the page's document.
    pub fn create_html_document(&mut self, title: Option<&str>) -> NodeId {
        let doc = self.create_document(DOC_ABOUT_BLANK);
        let mut doctype = empty_node(Kind::Doctype);
        doctype.name = self.names.intern("html");
        let doctype = self.add_node(doctype);
        self.insert_child(doc, doctype, NONE);
        let html = self.create_element("html");
        self.insert_child(doc, html, NONE);
        let head = self.create_element("head");
        self.insert_child(html, head, NONE);
        if let Some(title) = title {
            let t = self.create_element("title");
            self.insert_child(head, t, NONE);
            let text = self.create_text(title);
            self.insert_child(t, text, NONE);
        }
        let body = self.create_element("body");
        self.insert_child(html, body, NONE);
        doc
    }

    /// `DOMParser.parseFromString(html, "text/html")`: `html` parsed as a whole document into a new
    /// document of this arena, as Gecko's DOMParser does: scripting off (scripts are not run, a
    /// `<noscript>` is parsed as elements) and no declarative shadow roots. Not connected.
    pub fn parse_document(&mut self, html: &str) -> NodeId {
        let tmp = Dom::parse_without_shadow_roots(html);
        let doc = self.adopt_parsed_document(tmp);
        self.nodes[doc as usize].flags |= DOC_NO_DECLARATIVE_SHADOW_ROOTS;
        doc
    }

    /// The document `tmp` parsed, copied into a new document node of this arena.
    fn adopt_parsed_document(&mut self, tmp: Dom) -> NodeId {
        let doc = self.add_node(empty_node(Kind::Document));
        self.document_modes.insert(doc, tmp.mode);
        for c in tmp.children(DOCUMENT).collect::<Vec<_>>() {
            let id = if tmp.node(c).kind == Kind::Doctype {
                let (public_id, system_id) = tmp.doctype_ids(c);
                self.create_doctype(tmp.names.get(tmp.node(c).name), public_id, system_id)
            } else {
                let owned = tmp.snapshot_with(c, true, true);
                let id = self.build(&owned, &mut Vec::new());
                self.copy_script_positions(&tmp, c, id);
                id
            };
            self.insert_child(doc, id, NONE);
        }
        self.copy_parser_forms(&tmp, doc);
        self.place_in(doc, doc);
        doc
    }

    /// The form owners only the parser of `tmp` knows, given to its document's copy `doc` (`build`
    /// made its nodes in the same order).
    fn copy_parser_forms(&mut self, tmp: &Dom, doc: NodeId) {
        if tmp.parser_forms.owners.is_empty() {
            return;
        }
        let mut copies: HashMap<NodeId, NodeId> = HashMap::new();
        let mut stack = vec![(DOCUMENT, doc)];
        while let Some((a, b)) = stack.pop() {
            copies.insert(a, b);
            stack.extend(tmp.children(a).zip(self.children(b)));
        }
        for (control, form) in &tmp.parser_forms.owners {
            if let (Some(&control), Some(&form)) = (copies.get(control), copies.get(form)) {
                self.parser_forms.owners.insert(control, form);
            }
        }
    }

    /// The script positions of `from` and its descendants in `tmp`, given to their copies under `to`
    /// (`build` made them in the same order).
    fn copy_script_positions(&mut self, tmp: &Dom, from: NodeId, to: NodeId) {
        if tmp.script_positions.is_empty() {
            return;
        }
        let mut stack = vec![(from, to)];
        while let Some((a, b)) = stack.pop() {
            if let Some(&pos) = tmp.script_positions.get(&a) {
                self.script_positions.insert(b, pos);
            }
            stack.extend(tmp.children(a).zip(self.children(b)));
        }
    }

    /// The place in its document's source of a parser-made `<script>` that has not run yet, taken
    /// out (a script runs once): its line and one-based column, or None for any other script.
    pub fn take_script_position(&mut self, script: NodeId) -> Option<(u32, u32)> {
        self.script_positions.remove(&script)
    }

    // ---- constructed and adopted style sheets ----

    /// `new CSSStyleSheet()`: a sheet with this text, enabled, with no media list; returns its id.
    pub fn new_constructed_sheet(&mut self, css: &str) -> u32 {
        self.new_constructed_sheet_with(css, "", false)
    }

    /// `new CSSStyleSheet({media, disabled})`: as `new_constructed_sheet`, with the options.
    pub fn new_constructed_sheet_with(&mut self, css: &str, media: &str, disabled: bool) -> u32 {
        self.constructed_sheets.push(ConstructedSheet { text: css.to_string(), ops: Vec::new(), media: media.to_string(), disabled });
        (self.constructed_sheets.len() - 1) as u32
    }

    /// `replace` and `replaceSync` on a constructed sheet: its new text, and no changes since.
    pub fn set_constructed_sheet(&mut self, id: u32, css: &str) {
        if let Some(s) = self.constructed_sheets.get_mut(id as usize) {
            s.text.clear();
            s.text.push_str(css);
            s.ops.clear();
        }
    }

    /// What a script did to the sheet of `<style>` or `<link>` element `owner`, if anything.
    pub fn owner_sheet(&self, owner: NodeId) -> Option<&OwnerSheet> {
        self.owner_sheets.get(&owner)
    }

    /// A change to the rules of `owner`'s sheet; `base` is a link's sheet text, kept with the first
    /// change.
    pub fn push_owner_sheet_op(&mut self, owner: NodeId, base: Option<&str>, op: RuleOp) {
        let entry = self.owner_sheets.entry(owner).or_default();
        if entry.ops.is_empty() && entry.base.is_none() {
            entry.base = base.map(str::to_string);
        }
        entry.ops.push(op);
    }

    /// A change to the rules of constructed sheet `id`.
    pub fn push_constructed_sheet_op(&mut self, id: u32, op: RuleOp) {
        if let Some(s) = self.constructed_sheets.get_mut(id as usize) {
            s.ops.push(op);
        }
    }

    /// Whether a script disabled `owner`'s sheet (`sheet.disabled = true`).
    pub fn owner_sheet_disabled(&self, owner: NodeId) -> bool {
        self.owner_sheets.get(&owner).is_some_and(|s| s.disabled)
    }

    pub fn set_owner_sheet_disabled(&mut self, owner: NodeId, disabled: bool) {
        let entry = self.owner_sheets.entry(owner).or_default();
        entry.disabled = disabled;
        if *entry == OwnerSheet::default() {
            self.owner_sheets.remove(&owner);
        }
    }

    /// `owner` got a new sheet (Gecko's LinkStyle::UpdateStyleSheet made one: its text or media
    /// changed, it left the document, its link loaded again): what script did to the old one goes.
    /// Whether it had any.
    pub fn drop_owner_sheet(&mut self, owner: NodeId) -> bool {
        self.owner_sheets.remove(&owner).is_some()
    }

    /// Setting `adoptedStyleSheets` on the document or a shadow root. Ids out of range are dropped.
    pub fn set_adopted_sheets(&mut self, node: NodeId, ids: &[u32]) {
        let ids: Vec<u32> = ids.iter().copied().filter(|&i| (i as usize) < self.constructed_sheets.len()).collect();
        if ids.is_empty() {
            self.adopted_sheets.remove(&node);
        } else {
            self.adopted_sheets.insert(node, ids);
        }
    }

    /// The sheets a document or shadow root adopted, in order.
    pub fn adopted_sheets(&self, node: NodeId) -> &[u32] {
        self.adopted_sheets.get(&node).map(|v| v.as_slice()).unwrap_or(&[])
    }

    /// `document.createDocumentFragment()`.
    pub fn create_fragment(&mut self) -> NodeId {
        self.add_node(empty_node(Kind::Fragment))
    }

    // ---- shadow trees ----

    /// A shadow root for `host`, with no checks (Gecko's `AttachShadowWithoutNameChecks`).
    fn new_shadow_root(&mut self, host: NodeId, flags: u8) -> NodeId {
        let mut n = empty_node(Kind::ShadowRoot);
        n.flags = flags;
        n.data = host;
        let root = self.add_node(n);
        self.shadow_roots.insert(host, root);
        // the root's node document is its host's (DOM #dom-element-attachshadow)
        let doc = self.node_document(host);
        self.set_node_document(root, doc);
        root
    }

    /// The checks of `attachShadow` that the DOM can make (`Element::CanAttachShadowDOM`, steps 1
    /// and 2): an HTML element with a valid shadow host name. A custom element definition's
    /// `disabledFeatures: ["shadow"]` is the JS layer's to check.
    pub fn can_attach_shadow(&self, host: NodeId) -> bool {
        let n = self.node(host);
        n.kind == Kind::Element && n.ns == NS_HTML && is_valid_shadow_host_name(self.tag(host))
    }

    /// `element.attachShadow(init)` after `can_attach_shadow` (`Element::AttachShadow`, step 4 on):
    /// a host whose root is declarative and of the same mode gets that root back emptied and no longer
    /// declarative; any other host throws NotSupportedError. `flags` are `SR_*` without
    /// `SR_DECLARATIVE`.
    pub fn attach_shadow(&mut self, host: NodeId, flags: u8) -> Result<NodeId, &'static str> {
        if let Some(&root) = self.shadow_roots.get(&host) {
            let f = self.node(root).flags;
            if f & SR_DECLARATIVE == 0 || (f & SR_CLOSED) != (flags & SR_CLOSED) {
                return Err("NotSupportedError");
            }
            while self.node(root).first_child != NONE {
                let c = self.node(root).first_child;
                self.detach(c);
            }
            self.nodes[root as usize].flags = f & !SR_DECLARATIVE;
            return Ok(root);
        }
        Ok(self.new_shadow_root(host, flags & !SR_DECLARATIVE))
    }

    /// The parser's declarative shadow root (`nsContentUtils::AttachDeclarativeShadowRoot`): none
    /// when the host cannot have one or already has one.
    pub(crate) fn attach_declarative_shadow(&mut self, host: NodeId, flags: u8) -> NodeId {
        if !self.can_attach_shadow(host) || self.shadow_roots.contains_key(&host) {
            return NONE;
        }
        self.new_shadow_root(host, flags | SR_DECLARATIVE | SR_FOR_INTERNALS)
    }

    /// The names in an element's `ElementInternals.states`.
    pub fn custom_states(&self, id: NodeId) -> &[Box<str>] {
        self.custom_states.get(&id).map_or(&[], Vec::as_slice)
    }

    /// Adds `name` to an element's custom states, or removes it.
    pub fn set_custom_state(&mut self, id: NodeId, name: &str, on: bool) {
        let states = self.custom_states.entry(id).or_default();
        match states.iter().position(|s| &**s == name) {
            None if on => states.push(name.into()),
            Some(i) if !on => drop(states.remove(i)),
            _ => {}
        }
        if states.is_empty() {
            self.custom_states.remove(&id);
        }
    }

    /// An element's shadow root, or `NONE`.
    pub fn shadow_root(&self, host: NodeId) -> NodeId {
        self.shadow_roots.get(&host).copied().unwrap_or(NONE)
    }

    /// A shadow root's host, `NONE` for any other node.
    pub fn host(&self, root: NodeId) -> NodeId {
        let n = self.node(root);
        if n.kind == Kind::ShadowRoot { n.data } else { NONE }
    }

    /// The root of `node`'s tree (`getRootNode()`): the document, a shadow root, or a node with no
    /// parent.
    pub fn tree_root(&self, mut node: NodeId) -> NodeId {
        while self.node(node).parent != NONE {
            node = self.node(node).parent;
        }
        node
    }

    /// The shadow root `node` is in, or `NONE` (`nsINode::GetContainingShadow`).
    pub fn containing_shadow(&self, node: NodeId) -> NodeId {
        let root = self.tree_root(node);
        if self.node(root).kind == Kind::ShadowRoot { root } else { NONE }
    }

    /// The root of `node`'s tree after leaving every shadow tree through its host
    /// (`getRootNode({composed: true})`, `SubtreeRootOrShadowIncludingRoot`).
    pub fn shadow_including_root(&self, node: NodeId) -> NodeId {
        let mut root = self.tree_root(node);
        while self.node(root).kind == Kind::ShadowRoot {
            root = self.tree_root(self.node(root).data);
        }
        root
    }

    /// Whether `node` is in document `doc`'s tree: its shadow-including root is `doc` (a frame's
    /// document is laid out on its own, DESIGN "The frames' layout (S5)").
    pub fn is_connected_to(&self, node: NodeId, doc: NodeId) -> bool {
        self.shadow_including_root(node) == doc
    }

    /// `isConnected`: the shadow-including root is the page's document.
    pub fn is_connected(&self, node: NodeId) -> bool {
        self.shadow_including_root(node) == DOCUMENT
    }

    /// The parent in the shadow-including tree: a node's parent, a shadow root's host.
    pub fn shadow_including_parent(&self, node: NodeId) -> NodeId {
        let n = self.node(node);
        if n.kind == Kind::ShadowRoot { n.data } else { n.parent }
    }

    /// `node` and every node below it in shadow-including tree order: a host's shadow root comes
    /// right after the host, before its children (the DOM's shadow-including preorder).
    pub fn shadow_including_descendants(&self, node: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = vec![node];
        while let Some(id) = stack.pop() {
            out.push(id);
            let first = stack.len();
            if let Some(&root) = self.shadow_roots.get(&id) {
                stack.push(root);
            }
            stack.extend(self.children(id));
            stack[first..].reverse();
        }
        out
    }

    /// A slottable's slot name (`ShadowRoot::GetSlotNameFor`): an element's `slot` attribute, the
    /// empty string for text.
    pub fn slot_name(&self, node: NodeId) -> &str {
        match self.node(node).kind {
            Kind::Element => self.attr_in(node, 0, "slot").unwrap_or(""),
            _ => "",
        }
    }

    /// Whether `node` is a `<slot>` (an HTML `slot` element).
    pub fn is_slot(&self, node: NodeId) -> bool {
        let n = self.node(node);
        n.kind == Kind::Element && n.ns == NS_HTML && self.tag(node) == "slot"
    }

    /// A slot's name: its `name` attribute (`HTMLSlotElement::GetName`).
    fn slot_element_name(&self, slot: NodeId) -> &str {
        self.attr_in(slot, 0, "name").unwrap_or("")
    }

    /// The slots of a shadow tree in tree order, not entering nested shadow trees (Gecko's
    /// `ShadowRoot::mSlotMap` lists them per name in this order).
    pub fn slots(&self, root: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack: Vec<NodeId> = self.children(root).collect();
        stack.reverse();
        while let Some(id) = stack.pop() {
            if self.is_slot(id) {
                out.push(id);
            }
            let first = stack.len();
            stack.extend(self.children(id));
            stack[first..].reverse();
        }
        out
    }

    /// The slot `node` is assigned to, or `NONE` (`assignedSlot`, before the closed-root check;
    /// DOM #find-a-slot, `ShadowRoot::SlotInsertionPointFor`), for a child of a shadow host. With
    /// named slot assignment, the first slot of the host's shadow tree whose name is the child's slot
    /// name; with manual assignment, the node's manual slot assignment if that slot is in the host's
    /// shadow tree. Only elements and text are slottable.
    pub fn assigned_slot(&self, node: NodeId) -> NodeId {
        if !matches!(self.node(node).kind, Kind::Element | Kind::Text) {
            return NONE;
        }
        let root = self.shadow_root(self.node(node).parent);
        if root == NONE {
            return NONE;
        }
        if self.node(root).flags & SR_MANUAL_SLOTS != 0 {
            return match self.manual_slot_of.get(&node) {
                Some(&slot) if self.containing_shadow(slot) == root => slot,
                _ => NONE,
            };
        }
        let name = self.slot_name(node);
        self.slots(root).into_iter().find(|&s| self.slot_element_name(s) == name).unwrap_or(NONE)
    }

    /// A slot's assigned nodes (`HTMLSlotElement::AssignedNodes`, not flattened; DOM
    /// #find-slotables): with named assignment the host's children that take it, in tree order; with
    /// manual assignment its manually assigned nodes that are children of the host, in the order
    /// `assign()` gave them.
    pub fn assigned_nodes(&self, slot: NodeId) -> Vec<NodeId> {
        let root = self.containing_shadow(slot);
        if root == NONE || !self.is_slot(slot) {
            return Vec::new();
        }
        let host = self.node(root).data;
        if self.node(root).flags & SR_MANUAL_SLOTS != 0 {
            let Some(nodes) = self.manual_slot_nodes.get(&slot) else {
                return Vec::new();
            };
            return nodes.iter().copied().filter(|&n| self.node(n).parent == host).collect();
        }
        self.children(host).filter(|&c| self.assigned_slot(c) == slot).collect()
    }

    /// The nodes assigned to the slots in `node`'s subtree (`node` included), when `node` is in a
    /// shadow tree: children of that tree's host, in tree order. They lose their slots when `node`
    /// leaves the tree. Slots of shadow trees nested in the subtree are not looked at, as they stay
    /// with their hosts.
    pub fn nodes_slotted_under(&self, node: NodeId) -> Vec<NodeId> {
        let root = self.containing_shadow(node);
        if root == NONE || self.node(self.host(root)).first_child == NONE {
            return Vec::new();
        }
        let mut leaving = self.slots(node);
        if self.is_slot(node) {
            leaving.push(node);
        }
        if leaving.is_empty() {
            return Vec::new();
        }
        let leaving: HashSet<NodeId> = leaving.into_iter().collect();
        let children = self.children(self.host(root)).filter(|&c| matches!(self.node(c).kind, Kind::Element | Kind::Text));
        if self.node(root).flags & SR_MANUAL_SLOTS != 0 {
            return children.filter(|c| self.manual_slot_of.get(c).is_some_and(|s| leaving.contains(s))).collect();
        }
        // (the first slot of each name takes the nodes: one walk of the tree, not one for each child)
        let mut taker: HashMap<&str, NodeId> = HashMap::new();
        for s in self.slots(root) {
            taker.entry(self.slot_element_name(s)).or_insert(s);
        }
        children.filter(|&c| taker.get(self.slot_name(c)).is_some_and(|s| leaving.contains(s))).collect()
    }

    /// The nodes that the slots in `node`'s subtree (`node` included), just inserted into a shadow
    /// tree, took from another slot of that tree: one of the same name that comes later and had them
    /// until then. None with manual assignment, where a slot's place does not matter (Gecko:
    /// `ShadowRoot::AddSlot`).
    pub fn nodes_taken_by_slots(&self, node: NodeId) -> Vec<NodeId> {
        let root = self.containing_shadow(node);
        if root == NONE || self.node(root).flags & SR_MANUAL_SLOTS != 0 || self.node(self.host(root)).first_child == NONE {
            return Vec::new();
        }
        let mut inserted: HashSet<NodeId> = self.slots(node).into_iter().collect();
        if self.is_slot(node) {
            inserted.insert(node);
        }
        if inserted.is_empty() {
            return Vec::new();
        }
        // (for each name, whether its first slot is an inserted one, and whether another slot has it too)
        let mut names: HashMap<&str, (bool, bool)> = HashMap::new();
        for s in self.slots(root) {
            let is_inserted = inserted.contains(&s);
            names.entry(self.slot_element_name(s)).or_insert((is_inserted, false)).1 |= !is_inserted;
        }
        names.retain(|_, &mut (first, other)| first && other);
        if names.is_empty() {
            return Vec::new();
        }
        self.children(self.host(root))
            .filter(|&c| matches!(self.node(c).kind, Kind::Element | Kind::Text) && names.contains_key(self.slot_name(c)))
            .collect()
    }

    /// Whether `node` is the only node of its slot, and that slot has fallback content: the content is
    /// shown once `node` leaves the host, and was shown before `node` came (Gecko:
    /// `ShadowRoot::MaybeUnslotHostChild` and `MaybeSlotHostChild`).
    pub fn replaces_fallback_content(&self, node: NodeId) -> bool {
        let host = self.node(node).parent;
        if host == NONE || !matches!(self.node(node).kind, Kind::Element | Kind::Text) {
            return false;
        }
        let root = self.shadow_root(host);
        if root == NONE {
            return false;
        }
        if self.node(root).flags & SR_MANUAL_SLOTS != 0 {
            let slot = self.assigned_slot(node);
            return slot != NONE && self.node(slot).first_child != NONE && self.assigned_nodes(slot).len() == 1;
        }
        // (the siblings first, the nearest ones before the others: a host with many children for one
        // slot is answered at once, without a walk of its shadow tree)
        let name = self.slot_name(node);
        let shares_slot = |n: NodeId| matches!(self.node(n).kind, Kind::Element | Kind::Text) && self.slot_name(n) == name;
        let (mut prev, mut next) = (self.node(node).prev_sibling, self.node(node).next_sibling);
        while prev != NONE || next != NONE {
            if prev != NONE {
                if shares_slot(prev) {
                    return false;
                }
                prev = self.node(prev).prev_sibling;
            }
            if next != NONE {
                if shares_slot(next) {
                    return false;
                }
                next = self.node(next).next_sibling;
            }
        }
        let slot = self.assigned_slot(node);
        slot != NONE && self.node(slot).first_child != NONE
    }

    /// Whether a slot with fallback content has nodes of `host`: that content is shown once all of
    /// `host`'s children go.
    pub fn children_replace_fallback_content(&self, host: NodeId) -> bool {
        let root = self.shadow_root(host);
        root != NONE && self.node(host).first_child != NONE && self.slots(root).into_iter().any(|s| self.node(s).first_child != NONE && !self.assigned_nodes(s).is_empty())
    }

    /// `slot.assign(...nodes)` (HTML #dom-slot-assign, translated from Gecko's
    /// `HTMLSlotElement::Assign`); `nodes` are elements and text. The slot's manually assigned nodes
    /// become `nodes` without repeats (the first one wins), each taken from the slot that had it.
    /// Returns the slots to signal a slot change for, in Gecko's order: those of the slot's shadow
    /// tree in tree order, then the others. As in Gecko, the slot is among them whenever a node
    /// changed its manual slot assignment, assigned or not, and nothing changes when `nodes` begins
    /// with the slot's assigned nodes in their order and has no other node.
    pub fn assign_slot(&mut self, slot: NodeId, nodes: &[NodeId]) -> Vec<NodeId> {
        let assigned = self.assigned_nodes(slot);
        if !assigned.is_empty() && nodes.len() >= assigned.len() {
            // Gecko's test: as many distinct nodes as assigned ones, and assigned node i first at index i
            let mut distinct: Vec<NodeId> = nodes.to_vec();
            distinct.sort_unstable();
            distinct.dedup();
            if distinct.len() == assigned.len() && assigned.iter().enumerate().all(|(i, a)| nodes.iter().position(|n| n == a) == Some(i)) {
                return Vec::new();
            }
        }
        // step 1: the old nodes lose their manual slot assignment
        for n in self.manual_slot_nodes.remove(&slot).unwrap_or_default() {
            self.manual_slot_of.remove(&n);
        }
        let root = self.containing_shadow(slot);
        let mut changed: Vec<NodeId> = Vec::new();
        if root != NONE && self.node(root).flags & SR_MANUAL_SLOTS != 0 && !assigned.is_empty() {
            changed.push(slot);
        }
        let mut list = Vec::new();
        for &n in nodes {
            if self.manual_slot_of.get(&n) == Some(&slot) {
                continue;
            }
            // step 3.1: out of the slot that had it; that slot changes if the node was slotted there
            if let Some(prev) = self.manual_slot_of.remove(&n) {
                let was_assigned = self.assigned_nodes(prev).contains(&n);
                if was_assigned && self.containing_shadow(prev) != NONE && !changed.contains(&prev) {
                    changed.push(prev);
                }
                if let Some(v) = self.manual_slot_nodes.get_mut(&prev) {
                    v.retain(|&m| m != n);
                    if v.is_empty() {
                        self.manual_slot_nodes.remove(&prev);
                    }
                }
            }
            // steps 3.2 and 3.3
            self.manual_slot_of.insert(n, slot);
            list.push(n);
            if !changed.contains(&slot) {
                changed.push(slot);
            }
        }
        if !list.is_empty() {
            self.manual_slot_nodes.insert(slot, list);
        }
        if root == NONE {
            return changed;
        }
        let mut ordered: Vec<NodeId> = self.slots(root).into_iter().filter(|s| changed.contains(s)).collect();
        let rest: Vec<NodeId> = changed.into_iter().filter(|s| !ordered.contains(s)).collect();
        ordered.extend(rest);
        ordered
    }

    /// The children in the flattened tree (Gecko's `FlattenedChildIterator`): a host's are its shadow
    /// root's children; a slot's are its assigned nodes, or its own children when it has none; any
    /// other node's are its children.
    pub fn flattened_children(&self, node: NodeId) -> Vec<NodeId> {
        if let Some(&root) = self.shadow_roots.get(&node) {
            return self.children(root).collect();
        }
        if self.is_slot(node) && self.containing_shadow(node) != NONE {
            let assigned = self.assigned_nodes(node);
            if !assigned.is_empty() {
                return assigned;
            }
        }
        self.children(node).collect()
    }

    /// The parent in the flattened tree (`nsINode::GetFlattenedTreeParentNode`): a slotted node's
    /// slot; `NONE` for a host's child that no slot takes (it is not in the flattened tree); a shadow
    /// root's children's parent is the host.
    pub fn flattened_parent(&self, node: NodeId) -> NodeId {
        let parent = self.node(node).parent;
        if parent == NONE {
            return NONE;
        }
        if self.shadow_roots.contains_key(&parent) {
            return self.assigned_slot(node);
        }
        match self.node(parent).kind {
            Kind::ShadowRoot => self.node(parent).data,
            _ if self.is_slot(parent) && self.containing_shadow(parent) != NONE && !self.assigned_nodes(parent).is_empty() => NONE,
            _ => parent,
        }
    }

    /// Whether `node` is in a document's flattened tree (Gecko: nsComputedDOMStyle.cpp `IsInFlatTree`):
    /// not a host's child that no slot takes, a slot's fallback content while the slot has nodes, a
    /// node in one of these, or a detached node.
    pub fn in_flat_tree(&self, node: NodeId) -> bool {
        let mut n = node;
        while self.node(n).kind != Kind::Document {
            let parent = self.flattened_parent(n);
            if parent == NONE || self.has_ua_shadow_tree(parent) {
                return false;
            }
            n = parent;
        }
        true
    }

    /// Whether Gecko gives the element a shadow tree of its own without a slot, which leaves its
    /// children out of the flattened tree: a video, an audio, a textarea and an input that shows a text
    /// or date field. The runtime builds no such tree. (Gecko makes a text field's with its first
    /// frame, so an input never shown keeps its children in the tree there.)
    fn has_ua_shadow_tree(&self, node: NodeId) -> bool {
        let n = self.node(node);
        if n.kind != Kind::Element || n.ns != NS_HTML {
            return false;
        }
        match self.tag(node) {
            "video" | "audio" | "textarea" => true,
            "input" => {
                let kind = self.attr_in(node, 0, "type").unwrap_or("").to_ascii_lowercase();
                !matches!(kind.as_str(), "button" | "checkbox" | "color" | "file" | "hidden" | "image" | "radio" | "range" | "reset" | "submit")
            }
            _ => false,
        }
    }

    /// `element.getAttributeNames()`, in the element's order.
    pub fn attribute_names(&self, id: NodeId) -> Vec<Cow<'_, str>> {
        if self.node(id).kind != Kind::Element {
            return Vec::new();
        }
        self.attrs_of(id).iter().map(|a| self.attr_qualified_name(a)).collect()
    }

    /// An attribute's qualified name: its prefix, a colon and its local name, or the local name alone
    /// (DOM #concept-attribute-qualified-name).
    pub fn attr_qualified_name(&self, a: &Attr) -> Cow<'_, str> {
        let local = self.names.get(a.name);
        match self.attr_prefix(a) {
            Some(prefix) => Cow::Owned(format!("{prefix}:{local}")),
            None => Cow::Borrowed(local),
        }
    }

    /// The index in `attrs` of the element's attribute in namespace `ns` with local name `local`
    /// (DOM #concept-element-attributes-get-by-namespace).
    fn find_attr_ns(&self, id: NodeId, ns: u8, local: &str) -> Option<usize> {
        let n = self.node(id);
        (n.data as usize..(n.data + n.len) as usize).find(|&i| self.attrs[i].ns == ns && self.names.get(self.attrs[i].name) == local)
    }

    /// `getAttributeNS(namespace, localName)`'s value ("" namespace for none).
    pub fn get_attribute_ns(&self, id: NodeId, namespace: &str, local: &str) -> Option<&str> {
        let ns = self.find_namespace(namespace)?;
        self.find_attr_ns(id, ns, local).map(|i| self.attr_value(&self.attrs[i]))
    }

    /// `setAttributeNS` after its names are validated (DOM #concept-element-attributes-set-value):
    /// an existing attribute of that namespace and local name takes the value and keeps its prefix;
    /// otherwise a new one is appended. False when the namespace cannot be numbered
    /// (`namespace_number`), and nothing changes.
    pub fn set_attribute_ns(&mut self, id: NodeId, namespace: &str, prefix: Option<&str>, local: &str, value: &str) -> bool {
        let Some(ns) = self.namespace_number(namespace) else { return false };
        self.radio_groups_follow_attribute(id, local);
        if ns == 0 {
            self.parser_forms_follow_attribute(id, local);
        }
        let color = if ns == 0 { self.color_attribute(id, local) } else { None };
        let off = self.text.len() as u32;
        self.text.extend_from_slice(value.as_bytes());
        if let Some(i) = self.find_attr_ns(id, ns, local) {
            self.attrs[i].value_off = off;
            self.attrs[i].value_len = value.len() as u32;
            self.color_attribute_changed(id, local, color);
            return true;
        }
        let prefix = self.prefix_number(prefix);
        let attr = Attr { name: self.names.intern(local), value_off: off, value_len: value.len() as u32, ns, prefix };
        self.add_attributes(id, &[attr]);
        self.color_attribute_changed(id, local, color);
        true
    }

    /// `removeAttributeNS(namespace, localName)`: the removed attribute's qualified name, if there was one.
    pub fn remove_attribute_ns(&mut self, id: NodeId, namespace: &str, local: &str) -> Option<String> {
        let ns = self.find_namespace(namespace)?;
        let i = self.find_attr_ns(id, ns, local)?;
        let name = self.attr_qualified_name(&self.attrs[i]).into_owned();
        let end = (self.node(id).data + self.node(id).len) as usize;
        self.radio_groups_follow_attribute(id, local);
        let color = if ns == 0 { self.color_attribute(id, local) } else { None };
        self.attrs.copy_within(i + 1..end, i);
        self.nodes[id as usize].len -= 1;
        self.color_attribute_changed(id, local, color);
        Some(name)
    }

    /// The element's attribute at `index` in its list, as (namespace URI, prefix, local name, value).
    pub fn attribute_at(&self, id: NodeId, index: usize) -> Option<(&str, Option<&str>, &str, &str)> {
        if self.node(id).kind != Kind::Element {
            return None;
        }
        let a = self.attrs_of(id).get(index)?;
        Some((self.namespace_uri(a.ns), self.attr_prefix(a), self.names.get(a.name), self.attr_value(a)))
    }

    /// The index in `attrs` of the element's first attribute whose qualified name is `name`, in any
    /// namespace (AttrArray::GetAttr(const nsAString&), GetExistingAttrNameFromQName).
    fn find_attr_by_qualified_name(&self, id: NodeId, name: &str) -> Option<usize> {
        let n = self.node(id);
        (n.data as usize..(n.data + n.len) as usize).find(|&i| self.attr_qualified_name(&self.attrs[i]) == name)
    }

    /// `node.cloneNode(deep)`: a copy with no parent; a deep copy of a `<template>` copies its contents.
    pub fn clone_node(&mut self, id: NodeId, deep: bool) -> NodeId {
        self.clone_node_with_values(id, deep).0
    }

    /// `clone_node`, and each control in it with a dirty value, as (original, copy): the arena knows
    /// only that there is a value, so whoever keeps the values (bridge.js) copies them.
    pub fn clone_node_with_values(&mut self, id: NodeId, deep: bool) -> (NodeId, Vec<(NodeId, NodeId)>) {
        let owned = self.snapshot(id, deep);
        let mut values = Vec::new();
        let copy = self.build(&owned, &mut values);
        // the copy belongs to the original's document (nsNodeUtils::CloneNodeImpl)
        let doc = self.node_document(id);
        self.place_in(copy, doc);
        if self.node(copy).kind == Kind::Document {
            self.keep_color_schemes_of_new(copy);
        }
        self.copy_background_urls(id, copy, deep);
        // (Document::CloneDocHelper; a <meta> that was copied has set the copy's already)
        if let Some(language) = self.content_languages.get(&id).cloned() {
            self.content_languages.entry(copy).or_insert(language);
        }
        (copy, values)
    }

    /// Give a clone the background URLs and the `style` base URLs of its original, whatever the base URL is now: a cloned
    /// attribute keeps its parsed value (nsAttrValue).
    fn copy_background_urls(&mut self, original: NodeId, copy: NodeId, deep: bool) {
        if self.background_urls.is_empty() && self.bases.attributes.is_empty() {
            return;
        }
        let mut pairs = vec![(original, copy)];
        while let Some((from, to)) = pairs.pop() {
            if let Some(url) = self.background_urls.get(&from).cloned() {
                self.background_urls.insert(to, url);
            }
            if let Some(base) = self.bases.attributes.get(&from).cloned() {
                self.bases.attributes.insert(to, base);
            }
            if deep {
                pairs.extend(self.children(from).zip(self.children(to)));
            }
        }
    }

    /// `innerHTML`, `outerHTML` and `insertAdjacentHTML`: `html` parsed in the context of `context`
    /// (an element of this DOM, or NONE for a `<body>`), as nsContentUtils::ParseFragmentHTML does:
    /// the context's local name and namespace set the tokenizer's state and the insertion mode (raw
    /// text in a `<style>`, rows in a `<tbody>`), the document's quirks mode is kept. The result is a
    /// new fragment of this DOM. Scripts in it do not run. Scripting is on, so a `<noscript>` holds
    /// text, as nsHtml5StringParser::ParseFragment parses every fragment.
    pub fn parse_fragment(&mut self, html: &str, context: NodeId) -> NodeId {
        // the nodes are the context's document's, its templates' contents its contents owner's
        let doc = self.node_document(if context != NONE { context } else { DOCUMENT });
        self.parse_fragment_in(html, context, doc)
    }

    /// `parse_fragment`, its nodes made in document `doc`: for a `<template>`'s innerHTML its contents'.
    pub fn parse_fragment_in(&mut self, html: &str, context: NodeId, doc: NodeId) -> NodeId {
        let (name, ns) = if context != NONE && self.node(context).kind == Kind::Element {
            (self.tag(context).to_string(), self.node(context).ns as i32)
        } else {
            ("body".to_string(), NS_HTML as i32)
        };
        // eCompatibility_NavQuirks: quirks mode, not almost-standards
        let quirks = self.document_mode(self.node_document(if context != NONE { context } else { DOCUMENT })) == 2;
        let mut tmp = sink::parse_fragment(html, &name, ns, quirks);
        tmp.shrink_to_fit();
        let frag = self.create_fragment();
        let root = tmp.children(DOCUMENT).find(|&c| tmp.node(c).kind == Kind::Element);
        if let Some(root) = root {
            for c in tmp.children(root).collect::<Vec<_>>() {
                let owned = tmp.snapshot(c, true);
                let id = self.build(&owned, &mut Vec::new());
                self.insert_child(frag, id, NONE);
            }
        }
        self.place_in(frag, doc);
        frag
    }

    /// A node and (with `deep`) its subtree, out of the arenas, so it can be built again here or in
    /// another `Dom`: a clone's copy (DOM #concept-node-clone), with the shadow roots that are
    /// clonable.
    fn snapshot(&self, id: NodeId, deep: bool) -> Owned {
        self.snapshot_with(id, deep, false)
    }

    /// `snapshot`, with every shadow root when `all_shadow_roots`: a parsed document moved into this
    /// arena keeps its declarative shadow roots, clonable or not (`adopt_parsed_document`).
    fn snapshot_with(&self, id: NodeId, deep: bool, all_shadow_roots: bool) -> Owned {
        let n = self.node(id);
        let children = if deep { self.children(id).map(|c| self.snapshot_with(c, true, all_shadow_roots)).collect() } else { Vec::new() };
        match n.kind {
            Kind::Element => Owned::Element {
                namespace: self.namespace_uri(n.ns).to_string(),
                prefix: self.element_prefix(id).map(str::to_string),
                tag: self.tag(id).to_string(),
                attrs: self
                    .attrs_of(id)
                    .iter()
                    .map(|a| OwnedAttr {
                        local: self.names.get(a.name).to_string(),
                        value: self.attr_value(a).to_string(),
                        namespace: self.namespace_uri(a.ns).to_string(),
                        prefix: self.attr_prefix(a).map(str::to_string),
                    })
                    .collect(),
                children,
                contents: match self.template_contents.get(&id) {
                    Some(&frag) if deep => self.children(frag).map(|c| self.snapshot_with(c, true, all_shadow_roots)).collect(),
                    _ => Vec::new(),
                },
                shadow: match self.shadow_roots.get(&id) {
                    Some(&root) if all_shadow_roots || self.node(root).flags & SR_CLONABLE != 0 => {
                        Some((self.node(root).flags, self.children(root).map(|c| self.snapshot_with(c, true, all_shadow_roots)).collect()))
                    }
                    _ => None,
                },
                started: n.flags & EL_SCRIPT_STARTED != 0,
                controls: Some((id, self.form_state(id) & if all_shadow_roots { forms::FORM_CLONED | forms::FORM_COLOR_DARK } else { forms::FORM_CLONED })).filter(|&(_, bits)| bits != 0),
            },
            Kind::Text if n.flags & TEXT_CDATA != 0 => Owned::CData(self.text_of(id).to_string()),
            Kind::Text => Owned::Text(self.text_of(id).to_string()),
            Kind::Comment if n.flags & COMMENT_PI != 0 => {
                Owned::ProcessingInstruction { target: self.names.get(n.name).to_string(), data: self.text_of(id).to_string() }
            }
            Kind::Comment => Owned::Comment(self.text_of(id).to_string()),
            Kind::Doctype => {
                let (public_id, system_id) = self.doctype_ids(id);
                Owned::Doctype { name: self.names.get(n.name).to_string(), public_id: public_id.to_string(), system_id: system_id.to_string() }
            }
            Kind::Document => Owned::Document { flags: n.flags, mode: self.document_mode(id), children },
            _ => Owned::Fragment(children),
        }
    }

    /// The nodes of `o` made in this arena. `values` gets the controls whose value is still to be
    /// copied (`clone_node_with_values`).
    fn build(&mut self, o: &Owned, values: &mut Vec<(NodeId, NodeId)>) -> NodeId {
        match o {
            Owned::Element { namespace, prefix, tag, attrs, children, contents, shadow, started, controls } => {
                let id = self.create_element(tag);
                let ns = self.namespace_number(namespace).unwrap_or(0);
                self.nodes[id as usize].ns = ns;
                self.set_element_prefix(id, prefix.as_deref());
                if *started {
                    self.set_script_started(id);
                }
                if ns != NS_HTML {
                    // only an HTML <template> has contents (create_element assumed HTML)
                    self.template_contents.remove(&id);
                }
                if let Some(&frag) = self.template_contents.get(&id) {
                    for c in contents {
                        let cid = self.build(c, values);
                        self.insert_child(frag, cid, NONE);
                    }
                }
                // (an attribute whose namespace this arena cannot number is dropped: see namespace_number)
                let list: Vec<Attr> = attrs
                    .iter()
                    .filter_map(|a| {
                        let ns = self.namespace_number(&a.namespace)?;
                        let prefix = self.prefix_number(a.prefix.as_deref());
                        let off = self.text.len() as u32;
                        self.text.extend_from_slice(a.value.as_bytes());
                        Some(Attr { name: self.names.intern(&a.local), value_off: off, value_len: a.value.len() as u32, ns, prefix })
                    })
                    .collect();
                if !list.is_empty() {
                    self.add_attributes(id, &list);
                }
                // (after the attributes: an `is` attribute is the copy's is value)
                self.init_ce_state(id);
                if let Some((original, bits)) = *controls {
                    self.set_form_state(id, bits, bits);
                    if bits & forms::FORM_VALUE_DIRTY != 0 {
                        if let Some(value) = self.dirty_values.get(&original).cloned() {
                            self.dirty_values.insert(id, value);
                        }
                        values.push((original, id));
                    }
                }
                if let Some((flags, shadow_children)) = shadow {
                    let root = self.new_shadow_root(id, *flags);
                    for c in shadow_children {
                        let cid = self.build(c, values);
                        self.insert_child(root, cid, NONE);
                    }
                }
                for c in children {
                    let cid = self.build(c, values);
                    self.insert_child(id, cid, NONE);
                }
                id
            }
            Owned::Text(t) => self.create_text(t),
            Owned::Comment(t) => self.create_comment(t),
            Owned::CData(t) => self.create_cdata_section(t),
            Owned::ProcessingInstruction { target, data } => self.create_processing_instruction(target, data),
            Owned::Doctype { name, public_id, system_id } => self.create_doctype(name, public_id, system_id),
            Owned::Document { flags, mode, children } => {
                // (the flags as they are: a clone keeps "allow declarative shadow roots")
                let doc = self.create_document(*flags);
                self.nodes[doc as usize].flags = *flags;
                if *mode != 0 {
                    self.document_modes.insert(doc, *mode);
                }
                for c in children {
                    let cid = self.build(c, values);
                    self.insert_child(doc, cid, NONE);
                }
                doc
            }
            Owned::Fragment(children) => {
                let id = self.create_fragment();
                for c in children {
                    let cid = self.build(c, values);
                    self.insert_child(id, cid, NONE);
                }
                id
            }
        }
    }

    /// Whether `node` is `ancestor` or below it.
    pub fn is_inclusive_descendant(&self, mut node: NodeId, ancestor: NodeId) -> bool {
        while node != NONE {
            if node == ancestor {
                return true;
            }
            node = self.node(node).parent;
        }
        false
    }

    /// Whether `node` is `ancestor` or below it, going from a shadow root to its host
    /// (`nsContentUtils::ContentIsHostIncludingDescendantOf`; template contents are not crossed here).
    pub fn is_host_including_inclusive_descendant(&self, mut node: NodeId, ancestor: NodeId) -> bool {
        while node != NONE {
            if node == ancestor {
                return true;
            }
            node = self.shadow_including_parent(node);
        }
        false
    }

    /// The checks of the DOM's "ensure pre-insertion validity", reduced to what can go wrong here:
    /// `Err` with the `DOMException` name to throw.
    pub fn check_insert(&self, parent: NodeId, child: NodeId, before: NodeId) -> Result<(), &'static str> {
        self.check_insert_or_replace(parent, child, before, false)
    }

    /// The checks of `parent.replaceChild(node, child)` (DOM #concept-node-replace, steps 1 to 6):
    /// pre-insertion validity with `child` going away, so a document's element or doctype may be
    /// the one replaced.
    pub fn check_replace(&self, parent: NodeId, node: NodeId, child: NodeId) -> Result<(), &'static str> {
        self.check_insert_or_replace(parent, node, child, true)
    }

    /// The checks of the DOM's "move" (#concept-node-move, steps 1 to 6) for
    /// `parent.moveBefore(node, before)`: `Err` with the `DOMException` name to throw. The two
    /// nodes must share their shadow-including root (so both are connected, or both in one
    /// disconnected tree), and only an element or character data moves; a document takes the
    /// element rules of pre-insertion and no text.
    pub fn check_move(&self, parent: NodeId, node: NodeId, before: NodeId) -> Result<(), &'static str> {
        if self.shadow_including_root(parent) != self.shadow_including_root(node) {
            return Err("HierarchyRequestError");
        }
        if self.is_host_including_inclusive_descendant(parent, node) {
            return Err("HierarchyRequestError");
        }
        if before != NONE && self.node(before).parent != parent {
            return Err("NotFoundError");
        }
        let kind = self.node(node).kind;
        if !matches!(kind, Kind::Element | Kind::Text | Kind::Comment) {
            return Err("HierarchyRequestError");
        }
        // (a node whose parent is NONE shares its root only with itself or its descendants, which
        // the ancestor step refuses; a node under a document always has a parent)
        if self.node(parent).kind == Kind::Document {
            if kind == Kind::Text {
                return Err("HierarchyRequestError");
            }
            if kind == Kind::Element {
                let has_element = self.children(parent).any(|c| self.node(c).kind == Kind::Element);
                let mut doctype_following = false;
                let mut c = before;
                while c != NONE {
                    if self.node(c).kind == Kind::Doctype {
                        doctype_following = true;
                        break;
                    }
                    c = self.node(c).next_sibling;
                }
                if has_element || doctype_following {
                    return Err("HierarchyRequestError");
                }
            }
        }
        Ok(())
    }

    fn check_insert_or_replace(&self, parent: NodeId, child: NodeId, before: NodeId, replacing: bool) -> Result<(), &'static str> {
        if !matches!(self.node(parent).kind, Kind::Document | Kind::Element | Kind::Fragment | Kind::ShadowRoot) {
            return Err("HierarchyRequestError");
        }
        if self.is_host_including_inclusive_descendant(parent, child) {
            return Err("HierarchyRequestError");
        }
        if before != NONE && self.node(before).parent != parent {
            return Err("NotFoundError");
        }
        // steps 4 to 6: what the node may be (a document is not a child), and a document's one
        // doctype and one element (DOM #concept-node-ensure-pre-insertion-validity; Gecko's
        // EnsureAllowedAsChild). Step 4 comes after the NotFoundError of step 3.
        let kind = self.node(child).kind;
        if kind == Kind::Document {
            return Err("HierarchyRequestError");
        }
        let is_text = kind == Kind::Text;
        let parent_is_document = self.node(parent).kind == Kind::Document;
        if (is_text && parent_is_document) || (kind == Kind::Doctype && !parent_is_document) {
            return Err("HierarchyRequestError");
        }
        if !parent_is_document {
            return Ok(());
        }
        // (when replacing, `before` is the child replaced: it does not count, and what follows it
        // starts after it)
        let has_child = |id: NodeId, k: Kind| self.children(id).any(|c| self.node(c).kind == k && !(replacing && id == parent && c == before));
        let doctype_following = |from: NodeId| {
            let mut c = from;
            while c != NONE {
                if self.node(c).kind == Kind::Doctype {
                    return true;
                }
                c = self.node(c).next_sibling;
            }
            false
        };
        let before_is_doctype = !replacing && before != NONE && self.node(before).kind == Kind::Doctype;
        let doctype_following = |from: NodeId| doctype_following(if replacing { self.node(from).next_sibling } else { from });
        match kind {
            Kind::Fragment | Kind::ShadowRoot => {
                let elements = self.children(child).filter(|&c| self.node(c).kind == Kind::Element).count();
                if elements > 1 || has_child(child, Kind::Text) {
                    return Err("HierarchyRequestError");
                }
                if elements == 1 && (has_child(parent, Kind::Element) || before_is_doctype || (before != NONE && doctype_following(before))) {
                    return Err("HierarchyRequestError");
                }
            }
            Kind::Element => {
                if has_child(parent, Kind::Element) || before_is_doctype || (before != NONE && doctype_following(before)) {
                    return Err("HierarchyRequestError");
                }
            }
            Kind::Doctype => {
                let element_preceding = before != NONE && {
                    let mut c = self.node(before).prev_sibling;
                    let mut found = false;
                    while c != NONE {
                        if self.node(c).kind == Kind::Element {
                            found = true;
                            break;
                        }
                        c = self.node(c).prev_sibling;
                    }
                    found
                };
                if has_child(parent, Kind::Doctype) || element_preceding || (before == NONE && has_child(parent, Kind::Element)) {
                    return Err("HierarchyRequestError");
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// `parent.insertBefore(child, before)`, or `appendChild` when `before` is `NONE`. Check with
    /// `check_insert` first.
    pub fn insert_child(&mut self, parent: NodeId, child: NodeId, before: NodeId) {
        // a node inserted under another document's node is adopted into it first (nsINode::InsertChildBefore)
        let doc = self.node_document(parent);
        if self.node_document(child) != doc {
            self.adopt(child, doc);
        }
        if before == NONE {
            self.append(child, parent);
        } else if before != child {
            self.insert_before(child, before);
        }
    }

    /// `parent.removeChild(child)`; false when `child` is not a child of `parent`.
    pub fn remove_child(&mut self, parent: NodeId, child: NodeId) -> bool {
        if self.node(child).parent != parent || parent == NONE {
            return false;
        }
        self.detach(child);
        true
    }

    /// The value of the attribute whose qualified name is `name`, if the element has one
    /// (Element::GetAttribute; the caller lowercases `name` for an HTML element).
    pub fn get_attribute(&self, id: NodeId, name: &str) -> Option<&str> {
        self.find_attr_by_qualified_name(id, name).map(|i| self.attr_value(&self.attrs[i]))
    }

    /// Whether `id` is an `<?xml-stylesheet?>` ProcessingInstruction, Gecko's
    /// XMLStylesheetProcessingInstruction (a LinkStyle whose sheet bridge.js loads).
    pub fn is_xml_stylesheet_pi(&self, id: NodeId) -> bool {
        let n = self.node(id);
        n.kind == Kind::Comment && n.flags & COMMENT_PI != 0 && self.names.get(n.name) == "xml-stylesheet"
    }

    /// Whether `id` owns a linked sheet, one loaded from a URL into the runtime's linked-sheet cache:
    /// an HTML `<link>` or an `<?xml-stylesheet?>` PI.
    pub fn is_linked_sheet_owner(&self, id: NodeId) -> bool {
        let n = self.node(id);
        (n.kind == Kind::Element && n.ns == NS_HTML && self.tag(id) == "link") || self.is_xml_stylesheet_pi(id)
    }

    /// Whether `id` is a `<style>` whose `type` lets it have a sheet: none, "" or "text/css" in any case,
    /// without parameters (LinkStyle::IsCSSMimeTypeAttributeForStyleElement).
    pub fn is_css_style_element(&self, id: NodeId) -> bool {
        self.is_html_element(id, "style") && self.attr_in(id, 0, "type").is_none_or(|t| t.is_empty() || t.eq_ignore_ascii_case("text/css"))
    }

    /// A sheet owner's media text: a `<style>`'s or `<link>`'s `media` attribute, an
    /// `<?xml-stylesheet?>` PI's `media` pseudo-attribute (LinkStyle::GetStyleSheetInfo).
    pub fn sheet_media(&self, id: NodeId) -> Option<String> {
        if self.is_xml_stylesheet_pi(id) {
            return pi_pseudo_attribute(self.text_of(id), "media");
        }
        self.attr_in(id, 0, "media").map(str::to_string)
    }

    /// `element.setAttribute(name, value)`: replaces the value in place, or adds the attribute at the
    /// end of the element's list (moving the list to the end of `attrs` when another element's
    /// attributes follow it).
    pub fn set_attribute(&mut self, id: NodeId, name: &str, value: &str) {
        self.radio_groups_follow_attribute(id, name);
        self.parser_forms_follow_attribute(id, name);
        let color = self.color_attribute(id, name);
        let off = self.text.len() as u32;
        self.text.extend_from_slice(value.as_bytes());
        // an existing attribute of that qualified name keeps its namespace (Element::SetAttribute)
        if let Some(i) = self.find_attr_by_qualified_name(id, name) {
            self.attrs[i].value_off = off;
            self.attrs[i].value_len = value.len() as u32;
        } else {
            let attr = Attr { name: self.names.intern(name), value_off: off, value_len: value.len() as u32, ns: 0, prefix: 0 };
            self.add_attributes(id, &[attr]);
        }
        self.color_attribute_changed(id, name, color);
    }

    /// `element.removeAttribute(name)`; the list stays contiguous by shifting its tail down.
    pub fn remove_attribute(&mut self, id: NodeId, name: &str) {
        let n = *self.node(id);
        let end = (n.data + n.len) as usize;
        if let Some(i) = self.find_attr_by_qualified_name(id, name) {
            self.radio_groups_follow_attribute(id, name);
            let color = self.color_attribute(id, name);
            self.attrs.copy_within(i + 1..end, i);
            self.nodes[id as usize].len -= 1;
            self.color_attribute_changed(id, name, color);
        }
    }

    /// `textContent`: the text of a text or comment node, or the text of every text node below an
    /// element or document, in tree order.
    pub fn text_content(&self, id: NodeId) -> String {
        match self.node(id).kind {
            Kind::Text | Kind::Comment => self.text_of(id).to_string(),
            Kind::Doctype => String::new(),
            _ => {
                let mut out = String::new();
                let mut stack: Vec<NodeId> = self.children(id).collect();
                stack.reverse();
                while let Some(c) = stack.pop() {
                    if self.node(c).kind == Kind::Text {
                        out += self.text_of(c);
                    }
                    let first = stack.len();
                    stack.extend(self.children(c));
                    stack[first..].reverse();
                }
                out
            }
        }
    }

    /// Set `textContent`: a text or comment node gets the new text; an element loses its children and
    /// gets one text node (none for the empty string), as the DOM specifies.
    pub fn set_text_content(&mut self, id: NodeId, text: &str) {
        match self.node(id).kind {
            Kind::Text | Kind::Comment => {
                let off = self.text.len() as u32;
                self.text.extend_from_slice(text.as_bytes());
                let n = &mut self.nodes[id as usize];
                n.data = off;
                n.len = text.len() as u32;
            }
            Kind::Element | Kind::Fragment => {
                while self.node(id).first_child != NONE {
                    let c = self.node(id).first_child;
                    self.detach(c);
                }
                if !text.is_empty() {
                    let t = self.create_text(text);
                    self.append(t, id);
                }
            }
            _ => {}
        }
    }

    // ---- save and restore (stage 4) ----

    /// The DOM as bytes: every array field by field, little-endian, after a magic word and the
    /// counts. Node ids are indices, so they survive the round trip and JS reflectors stay valid.
    pub fn to_bytes(&self) -> Vec<u8> {
        let names: usize = self.names.list.iter().map(|s| 4 + s.len()).sum();
        let mut out = Vec::with_capacity(28 + self.nodes.len() * 35 + self.attrs.len() * 15 + self.text.len() + names + (self.template_contents.len() + self.shadow_roots.len()) * 8);
        let u32s = |out: &mut Vec<u8>, v: u32| out.extend_from_slice(&v.to_le_bytes());
        out.extend_from_slice(SAVE_MAGIC);
        for n in [self.nodes.len(), self.attrs.len(), self.text.len(), self.names.len(), self.template_contents.len(), self.shadow_roots.len()] {
            u32s(&mut out, n as u32);
        }
        u32s(&mut out, self.mode as u32);
        for n in &self.nodes {
            out.extend_from_slice(&[n.kind as u8, n.flags, n.ns]);
            for v in [n.name, n.parent, n.first_child, n.last_child, n.next_sibling, n.prev_sibling, n.data, n.len] {
                u32s(&mut out, v);
            }
        }
        for a in &self.attrs {
            for v in [a.name, a.value_off, a.value_len] {
                u32s(&mut out, v);
            }
            out.push(a.ns);
            out.extend_from_slice(&a.prefix.to_le_bytes());
        }
        out.extend_from_slice(&self.text);
        for s in &self.names.list {
            u32s(&mut out, s.len() as u32);
            out.extend_from_slice(s.as_bytes());
        }
        let mut templates: Vec<_> = self.template_contents.iter().collect();
        templates.sort();
        for (&t, &f) in templates {
            u32s(&mut out, t);
            u32s(&mut out, f);
        }
        let mut hosts: Vec<_> = self.shadow_roots.iter().collect();
        hosts.sort();
        for (&h, &r) in hosts {
            u32s(&mut out, h);
            u32s(&mut out, r);
        }
        // constructed sheets (their media and disabled flag since format 05), then each adopter's list
        // (format 03)
        let string = |out: &mut Vec<u8>, s: &str| {
            u32s(out, s.len() as u32);
            out.extend_from_slice(s.as_bytes());
        };
        u32s(&mut out, self.constructed_sheets.len() as u32);
        let ops = |out: &mut Vec<u8>, ops: &[RuleOp]| {
            u32s(out, ops.len() as u32);
            for op in ops {
                match op {
                    RuleOp::Insert(i, text) => {
                        out.push(0);
                        u32s(out, *i);
                        string(out, text);
                    }
                    RuleOp::Delete(i) => {
                        out.push(1);
                        u32s(out, *i);
                    }
                    RuleOp::Declaration(edit) => {
                        out.push(2);
                        u32s(out, edit.path.len() as u32);
                        for i in &edit.path { u32s(out, *i); }
                        out.push(edit.kind);
                        string(out, &edit.name);
                        string(out, &edit.value);
                        out.push(u8::from(edit.important));
                    }
                }
            }
        };
        for s in &self.constructed_sheets {
            string(&mut out, &s.text);
            ops(&mut out, &s.ops);
            string(&mut out, &s.media);
            out.push(s.disabled as u8);
        }
        let mut adopters: Vec<_> = self.adopted_sheets.iter().collect();
        adopters.sort();
        u32s(&mut out, adopters.len() as u32);
        for (&node, ids) in adopters {
            u32s(&mut out, node);
            u32s(&mut out, ids.len() as u32);
            for &i in ids {
                u32s(&mut out, i);
            }
        }
        // the node documents of the nodes outside the page's document (format 04)
        let mut owned: Vec<_> = self.node_documents.iter().collect();
        owned.sort();
        u32s(&mut out, owned.len() as u32);
        for (&node, &doc) in owned {
            u32s(&mut out, node);
            u32s(&mut out, doc);
        }
        let mut modes: Vec<_> = self.document_modes.iter().collect();
        modes.sort();
        u32s(&mut out, modes.len() as u32);
        for (&doc, &mode) in modes {
            u32s(&mut out, doc);
            u32s(&mut out, mode as u32);
        }
        // the sheets of <style> and <link> elements that script changed (format 05)
        let mut owners: Vec<_> = self.owner_sheets.iter().collect();
        owners.sort_by_key(|&(&n, _)| n);
        u32s(&mut out, owners.len() as u32);
        for (&node, sheet) in owners {
            u32s(&mut out, node);
            out.push(sheet.disabled as u8);
            match &sheet.base {
                None => u32s(&mut out, u32::MAX),
                Some(base) => string(&mut out, base),
            }
            ops(&mut out, &sheet.ops);
        }
        // the attribute namespace and prefix tables and the target elements (format 07)
        let mut targets: Vec<u32> = Vec::new();
        let mut sorted: Vec<_> = self.target_elements.iter().collect();
        sorted.sort();
        for (&doc, &el) in sorted {
            targets.extend([doc, el]);
        }
        // the element prefixes (format 08), as node and prefix number pairs
        let mut element_prefixes: Vec<u32> = Vec::new();
        let mut sorted: Vec<_> = self.element_prefixes.iter().collect();
        sorted.sort();
        for (&el, &p) in sorted {
            element_prefixes.extend([el, p as u32]);
        }
        for table in [&self.namespaces, &self.prefixes, &targets, &element_prefixes] {
            u32s(&mut out, table.len() as u32);
            for &n in table {
                u32s(&mut out, n);
            }
        }
        // the doctypes' public and system ids (format 09)
        let mut ids: Vec<_> = self.doctype_ids.iter().collect();
        ids.sort_by_key(|&(&n, _)| n);
        u32s(&mut out, ids.len() as u32);
        for (&node, (public_id, system_id)) in ids {
            u32s(&mut out, node);
            string(&mut out, public_id);
            string(&mut out, system_id);
        }
        // the slots' manually assigned nodes (format 10): slot, count, nodes
        let mut manual: Vec<_> = self.manual_slot_nodes.iter().collect();
        manual.sort_by_key(|&(&s, _)| s);
        u32s(&mut out, manual.len() as u32);
        for (&slot, nodes) in manual {
            u32s(&mut out, slot);
            u32s(&mut out, nodes.len() as u32);
            for &n in nodes {
                u32s(&mut out, n);
            }
        }
        // form controls' state bits (format 11): count, then element and bits; the shown elements
        // first, in the order of the top layer, which from_bytes takes from here
        let mut forms: Vec<_> = self.form_state.iter().collect();
        forms.sort_by_key(|&(&e, _)| (self.shown_elements.iter().position(|&s| s == e).unwrap_or(usize::MAX), e));
        u32s(&mut out, forms.len() as u32);
        for (&e, &bits) in forms {
            u32s(&mut out, e);
            u32s(&mut out, bits);
        }
        // controls' dirty values (format 19): count, then element and value
        let mut values: Vec<_> = self.dirty_values.iter().collect();
        values.sort_by_key(|&(&e, _)| e);
        u32s(&mut out, values.len() as u32);
        for (&e, value) in values {
            u32s(&mut out, e);
            string(&mut out, value);
        }
        // the viewports of color inputs' default values (format 20): count, then element, whether it is
        // known, width and height
        let mut viewports: Vec<_> = self.color_viewports.iter().collect();
        viewports.sort_by_key(|&(&e, _)| e);
        u32s(&mut out, viewports.len() as u32);
        for (&e, &viewport) in viewports {
            let (width, height) = viewport.unwrap_or((0, 0));
            for v in [e, viewport.is_some() as u32, width as u32, height as u32] {
                u32s(&mut out, v);
            }
        }
        // documents' encodings and content types (format 12): count, then document and name
        let mut encodings: Vec<_> = self.document_encodings.iter().collect();
        encodings.sort_by_key(|&(&d, _)| d);
        u32s(&mut out, encodings.len() as u32);
        for (&doc, e) in encodings {
            u32s(&mut out, doc);
            string(&mut out, e.name());
        }
        let mut types: Vec<_> = self.document_content_types.iter().collect();
        types.sort_by_key(|&(&d, _)| d);
        u32s(&mut out, types.len() as u32);
        for (&doc, t) in types {
            u32s(&mut out, doc);
            string(&mut out, t);
        }
        // documents' template contents owners (format 13): count, then document and owner
        let mut owners: Vec<_> = self.template_owners.iter().collect();
        owners.sort();
        u32s(&mut out, owners.len() as u32);
        for (&doc, &owner) in owners {
            u32s(&mut out, doc);
            u32s(&mut out, owner);
        }
        // images' states (format 14): count, then element, status, width and height
        let mut images: Vec<_> = self.image_states.iter().collect();
        images.sort_by_key(|&(&e, _)| e);
        u32s(&mut out, images.len() as u32);
        for (&e, &state) in images {
            let (status, width, height) = state.parts();
            for v in [e, status, width, height] {
                u32s(&mut out, v);
            }
        }
        // the parser's form owners (format 15): count, then control and form (0 for a control that
        // lost its own)
        let mut tied: Vec<_> = self.parser_forms.owners.iter().map(|(&c, &f)| (c, f)).collect();
        tied.extend(self.parser_forms.ownerless.iter().map(|&c| (c, NONE)));
        tied.sort_unstable();
        u32s(&mut out, tied.len() as u32);
        for (control, form) in tied {
            u32s(&mut out, control);
            u32s(&mut out, form);
        }
        // custom states (format 16): count, then element, count and names
        let mut states: Vec<_> = self.custom_states.iter().collect();
        states.sort_by_key(|&(&e, _)| e);
        u32s(&mut out, states.len() as u32);
        for (&e, names) in states {
            u32s(&mut out, e);
            u32s(&mut out, names.len() as u32);
            for name in names {
                string(&mut out, name);
            }
        }
        // documents' content languages (format 17): count, then document and language
        let mut languages: Vec<_> = self.content_languages.iter().collect();
        languages.sort_by_key(|&(&d, _)| d);
        u32s(&mut out, languages.len() as u32);
        for (&doc, language) in languages {
            u32s(&mut out, doc);
            string(&mut out, language);
        }
        // the base URLs of sheets and style attributes (format 18)
        self.save_bases(&mut out);
        out
    }

    /// Read back what `to_bytes` wrote; `None` for bytes that are not a saved DOM (wrong magic, short,
    /// a bad kind, a link, offset or name out of range, text that is not UTF-8).
    pub fn from_bytes(b: &[u8]) -> Option<Dom> {
        let mut r = Reader { b, at: 0 };
        if r.take(SAVE_MAGIC.len())? != SAVE_MAGIC {
            return None;
        }
        let (nn, na, nt, nnames, ntemplates, nshadows, mode) =
            (r.u32()? as usize, r.u32()? as usize, r.u32()? as usize, r.u32()? as usize, r.u32()? as usize, r.u32()? as usize, r.u32()?);
        let mut nodes = Vec::with_capacity(nn);
        for _ in 0..nn {
            let h = r.take(3)?;
            let kind = match h[0] {
                0 => Kind::Document,
                1 => Kind::Element,
                2 => Kind::Text,
                3 => Kind::Comment,
                4 => Kind::Doctype,
                5 => Kind::Fragment,
                6 => Kind::ShadowRoot,
                _ => return None,
            };
            let mut v = [0u32; 8];
            for x in &mut v {
                *x = r.u32()?;
            }
            nodes.push(Node { kind, flags: h[1], ns: h[2], name: v[0], parent: v[1], first_child: v[2], last_child: v[3], next_sibling: v[4], prev_sibling: v[5], data: v[6], len: v[7] });
        }
        let mut attrs = Vec::with_capacity(na);
        for _ in 0..na {
            let (name, value_off, value_len) = (r.u32()?, r.u32()?, r.u32()?);
            let ns = r.take(1)?[0];
            let p = r.take(2)?;
            attrs.push(Attr { name, value_off, value_len, ns, prefix: u16::from_le_bytes([p[0], p[1]]) });
        }
        let text = r.take(nt)?.to_vec();
        let mut names = Names::default();
        for _ in 0..nnames {
            let len = r.u32()? as usize;
            let s = std::str::from_utf8(r.take(len)?).ok()?;
            names.intern(s);
        }
        let mut template_contents = HashMap::with_capacity(ntemplates);
        for _ in 0..ntemplates {
            template_contents.insert(r.u32()?, r.u32()?);
        }
        let mut shadow_roots = HashMap::with_capacity(nshadows);
        for _ in 0..nshadows {
            shadow_roots.insert(r.u32()?, r.u32()?);
        }
        let nsheets = r.u32()? as usize;
        let mut constructed_sheets = Vec::with_capacity(nsheets.min(1 << 16));
        for _ in 0..nsheets {
            let (text, ops, media) = (r.string()?, r.rule_ops()?, r.string()?);
            constructed_sheets.push(ConstructedSheet { text, ops, media, disabled: r.take(1)?[0] != 0 });
        }
        let nadopters = r.u32()? as usize;
        let mut adopted_sheets = HashMap::with_capacity(nadopters.min(1 << 16));
        for _ in 0..nadopters {
            let node = r.u32()?;
            let count = r.u32()? as usize;
            let mut ids = Vec::with_capacity(count.min(1 << 16));
            for _ in 0..count {
                ids.push(r.u32()?);
            }
            adopted_sheets.insert(node, ids);
        }
        let nowned = r.u32()? as usize;
        let mut node_documents = HashMap::with_capacity(nowned.min(1 << 16));
        for _ in 0..nowned {
            let node = r.u32()?;
            node_documents.insert(node, r.u32()?);
        }
        let nmodes = r.u32()? as usize;
        let mut document_modes = HashMap::with_capacity(nmodes.min(1 << 16));
        for _ in 0..nmodes {
            let doc = r.u32()?;
            document_modes.insert(doc, r.u32()? as i32);
        }
        let nowners = r.u32()? as usize;
        let mut owner_sheets = HashMap::with_capacity(nowners.min(1 << 16));
        for _ in 0..nowners {
            let node = r.u32()?;
            let disabled = r.take(1)?[0] != 0;
            let base = match r.u32()? {
                u32::MAX => None,
                len => Some(std::str::from_utf8(r.take(len as usize)?).ok()?.to_string()),
            };
            owner_sheets.insert(node, OwnerSheet { ops: r.rule_ops()?, base, disabled });
        }
        let mut tables = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
        for table in &mut tables {
            let n = r.u32()? as usize;
            for _ in 0..n {
                table.push(r.u32()?);
            }
        }
        let [namespaces, prefixes, targets, element_prefix_pairs] = tables;
        let nids = r.u32()? as usize;
        let mut doctype_ids = HashMap::with_capacity(nids.min(1 << 16));
        for _ in 0..nids {
            let node = r.u32()?;
            if node as usize >= nn || nodes[node as usize].kind != Kind::Doctype {
                return None;
            }
            doctype_ids.insert(node, (r.string()?.into_boxed_str(), r.string()?.into_boxed_str()));
        }
        let nmanual = r.u32()? as usize;
        let mut manual_slot_nodes = HashMap::with_capacity(nmanual.min(1 << 16));
        let mut manual_slot_of = HashMap::new();
        let slottable = |n: u32| (n as usize) < nn && matches!(nodes[n as usize].kind, Kind::Element | Kind::Text);
        for _ in 0..nmanual {
            let slot = r.u32()?;
            let count = r.u32()? as usize;
            if !slottable(slot) || nodes[slot as usize].kind != Kind::Element || count == 0 {
                return None;
            }
            let mut list = Vec::with_capacity(count.min(1 << 16));
            for _ in 0..count {
                let n = r.u32()?;
                if !slottable(n) || manual_slot_of.insert(n, slot).is_some() {
                    return None;
                }
                list.push(n);
            }
            manual_slot_nodes.insert(slot, list);
        }
        let nforms = r.u32()? as usize;
        let mut form_state = HashMap::with_capacity(nforms.min(1 << 16));
        let mut shown_elements = Vec::new();
        for _ in 0..nforms {
            let (e, bits) = (r.u32()?, r.u32()?);
            if e as usize >= nn || nodes[e as usize].kind != Kind::Element || bits == 0 || bits & !FORM_STATE_ALL != 0 || form_state.insert(e, bits).is_some() {
                return None;
            }
            if bits & forms::FORM_SHOWN != 0 {
                shown_elements.push(e);
            }
        }
        let nvalues = r.u32()? as usize;
        let mut dirty_values = HashMap::with_capacity(nvalues.min(1 << 16));
        for _ in 0..nvalues {
            let e = r.u32()?;
            let is_dirty = form_state.get(&e).is_some_and(|bits| bits & forms::FORM_VALUE_DIRTY != 0);
            if !is_dirty || dirty_values.insert(e, r.string()?.into_boxed_str()).is_some() {
                return None;
            }
        }
        let nviewports = r.u32()? as usize;
        let mut color_viewports = HashMap::with_capacity(nviewports.min(1 << 16));
        for _ in 0..nviewports {
            let (e, known, size) = (r.u32()?, r.u32()?, (r.u32()? as i32, r.u32()? as i32));
            if e as usize >= nn || nodes[e as usize].kind != Kind::Element || known > 1 || color_viewports.insert(e, (known == 1).then_some(size)).is_some() {
                return None;
            }
        }
        let is_doc = |d: u32| (d as usize) < nn && nodes[d as usize].kind == Kind::Document;
        let nencodings = r.u32()? as usize;
        let mut document_encodings = HashMap::with_capacity(nencodings.min(1 << 16));
        for _ in 0..nencodings {
            let doc = r.u32()?;
            let e = encoding::by_name(&r.string()?)?;
            if !is_doc(doc) || document_encodings.insert(doc, e).is_some() {
                return None;
            }
        }
        let ntypes = r.u32()? as usize;
        let mut document_content_types = HashMap::with_capacity(ntypes.min(1 << 16));
        for _ in 0..ntypes {
            let doc = r.u32()?;
            let t: Box<str> = r.string()?.into();
            if !is_doc(doc) || document_content_types.insert(doc, t).is_some() {
                return None;
            }
        }
        let nowners = r.u32()? as usize;
        let mut template_owners = HashMap::with_capacity(nowners.min(1 << 16));
        for _ in 0..nowners {
            let doc = r.u32()?;
            let owner = r.u32()?;
            if !is_doc(doc) || !is_doc(owner) || template_owners.insert(doc, owner).is_some() {
                return None;
            }
        }
        let nimages = r.u32()? as usize;
        let mut image_states = HashMap::with_capacity(nimages.min(1 << 16));
        for _ in 0..nimages {
            let (e, status, width, height) = (r.u32()?, r.u32()?, r.u32()?, r.u32()?);
            let state = ImageState::from_parts(status, width, height)?;
            if e as usize >= nn || nodes[e as usize].kind != Kind::Element || image_states.insert(e, state).is_some() {
                return None;
            }
        }
        let ntied = r.u32()? as usize;
        let mut parser_forms = ParserForms::default();
        for _ in 0..ntied {
            let (control, form) = (r.u32()?, r.u32()?);
            let is_element = |e: u32| (e as usize) < nn && nodes[e as usize].kind == Kind::Element;
            let new = match form {
                NONE => parser_forms.ownerless.insert(control),
                _ if is_element(form) => parser_forms.owners.insert(control, form).is_none(),
                _ => false,
            };
            if !new || !is_element(control) {
                return None;
            }
        }
        let nstates = r.u32()? as usize;
        let mut custom_states: HashMap<NodeId, Vec<Box<str>>> = HashMap::with_capacity(nstates.min(1 << 16));
        for _ in 0..nstates {
            let (e, count) = (r.u32()?, r.u32()?);
            if e as usize >= nn || nodes[e as usize].kind != Kind::Element || count == 0 || custom_states.contains_key(&e) {
                return None;
            }
            let mut names: Vec<Box<str>> = Vec::new();
            for _ in 0..count {
                let name = r.string()?.into_boxed_str();
                if names.contains(&name) {
                    return None;
                }
                names.push(name);
            }
            custom_states.insert(e, names);
        }
        let nlanguages = r.u32()? as usize;
        let mut content_languages = HashMap::with_capacity(nlanguages.min(1 << 16));
        for _ in 0..nlanguages {
            let doc = r.u32()?;
            let language = r.string()?.into_boxed_str();
            if !is_doc(doc) || language.is_empty() || content_languages.insert(doc, language).is_some() {
                return None;
            }
        }
        let bases = BaseUrls::read(&mut r, &nodes, nsheets)?;
        // an owner is its own owner
        if template_owners.values().any(|o| template_owners.get(o) != Some(o)) {
            return None;
        }
        if element_prefix_pairs.len() % 2 != 0
            || element_prefix_pairs.chunks(2).any(|p| p[0] as usize >= nn || nodes[p[0] as usize].kind != Kind::Element || p[1] == 0 || p[1] as usize > prefixes.len())
        {
            return None;
        }
        let element_prefixes: HashMap<NodeId, u16> = element_prefix_pairs.chunks(2).map(|p| (p[0], p[1] as u16)).collect();
        if targets.len() % 2 != 0 || targets.iter().any(|&n| n as usize >= nn) {
            return None;
        }
        let target_elements: HashMap<NodeId, NodeId> = targets.chunks(2).map(|p| (p[0], p[1])).collect();
        if namespaces.len() > (u8::MAX - NS_FIRST_DYNAMIC) as usize + 1 || prefixes.len() > u16::MAX as usize
            || namespaces.iter().chain(&prefixes).any(|&n| n as usize >= nnames)
        {
            return None;
        }
        if r.at != b.len() || names.len() != nnames {
            return None;
        }
        let open_dialogs = form_state.iter().filter(|&(_, &bits)| bits & forms::FORM_OPEN_DIALOG != 0).map(|(&e, _)| e).collect();
        // every link, name and text range must point inside the arrays
        let in_nodes = |id: u32| (id as usize) < nn;
        for n in &nodes {
            let links_ok = [n.parent, n.first_child, n.last_child, n.next_sibling, n.prev_sibling].iter().all(|&l| in_nodes(l));
            let ns_ok = |ns: u8| (ns as usize) < FIXED_NAMESPACES.len() || (ns >= NS_FIRST_DYNAMIC && ((ns - NS_FIRST_DYNAMIC) as usize) < namespaces.len());
            let data_ok = match n.kind {
                Kind::Element => (n.data as usize + n.len as usize) <= na && (n.name as usize) < nnames.max(1) && ns_ok(n.ns),
                Kind::Text | Kind::Comment => (n.data as usize + n.len as usize) <= nt && std::str::from_utf8(&text[n.data as usize..(n.data + n.len) as usize]).is_ok(),
                Kind::Doctype => (n.name as usize) < nnames.max(1),
                Kind::ShadowRoot => in_nodes(n.data),
                _ => true,
            };
            if !links_ok || !data_ok {
                return None;
            }
        }
        if !tree_shaped(&nodes) {
            return None;
        }
        for a in &attrs {
            let ns_ok = (a.ns as usize) < FIXED_NAMESPACES.len() || (a.ns >= NS_FIRST_DYNAMIC && ((a.ns - NS_FIRST_DYNAMIC) as usize) < namespaces.len());
            if !ns_ok || a.prefix as usize > prefixes.len() || (a.name as usize) >= nnames || a.value_off as usize + a.value_len as usize > nt || std::str::from_utf8(&text[a.value_off as usize..(a.value_off + a.value_len) as usize]).is_err() {
                return None;
            }
        }
        if template_contents.iter().any(|(&t, &f)| !in_nodes(t) || !in_nodes(f)) {
            return None;
        }
        // a host and its root must name each other
        if shadow_roots.iter().any(|(&h, &s)| !in_nodes(h) || !in_nodes(s) || nodes[s as usize].kind != Kind::ShadowRoot || nodes[s as usize].data != h) {
            return None;
        }
        // an adopter is a document or a shadow root; its sheets exist
        if adopted_sheets.iter().any(|(&n, ids)| {
            !in_nodes(n) || !matches!(nodes[n as usize].kind, Kind::Document | Kind::ShadowRoot) || ids.iter().any(|&i| i as usize >= nsheets)
        }) {
            return None;
        }
        // a changed sheet's owner is an element
        if owner_sheets.keys().any(|&n| !in_nodes(n) || nodes[n as usize].kind != Kind::Element) {
            return None;
        }
        // a node's document is a document node
        if node_documents.iter().chain(document_modes.keys().map(|d| (d, d))).any(|(&n, &d)| !in_nodes(n) || !in_nodes(d) || nodes[d as usize].kind != Kind::Document)
            || document_modes.values().any(|&m| !(0..=2).contains(&m))
        {
            return None;
        }
        Some(Dom { nodes, attrs, text, names, namespaces, prefixes, element_prefixes, target_elements, template_contents, shadow_roots, mode: mode as i32, constructed_sheets, owner_sheets, adopted_sheets, node_documents, document_modes, script_positions: HashMap::new(), doctype_ids, manual_slot_nodes, manual_slot_of, form_state, dirty_values, shown_elements, open_dialogs, dark_documents: HashSet::new(), document_viewports: HashMap::new(), color_viewports, parser_forms, custom_states, view_transitions: HashMap::new(), image_states, document_encodings, content_languages, background_urls: HashMap::new(), base_urls: HashMap::new(), bases, document_content_types, template_owners, radio_groups: RadioGroups::default() })
    }

    // ---- inspection ----

    /// Elements reachable from the document, not counting template contents (what
    /// `querySelectorAll('*')` sees).
    pub fn count(&self, kind: Kind) -> usize {
        let mut count = 0;
        let mut stack = vec![DOCUMENT];
        while let Some(id) = stack.pop() {
            count += (self.node(id).kind == kind) as usize;
            stack.extend(self.children(id));
        }
        count
    }

    /// Like `count`, but also inside template contents and shadow trees: a page written out with
    /// its shadow roots as declarative shadow DOM gets them back as shadow roots, except where a host
    /// cannot take one (the tree then stays in the template's contents).
    pub fn count_with_templates(&self, kind: Kind) -> usize {
        let mut count = 0;
        let mut stack = vec![DOCUMENT];
        while let Some(id) = stack.pop() {
            count += (self.node(id).kind == kind) as usize;
            stack.extend(self.children(id));
            if let Some(&f) = self.template_contents.get(&id) {
                stack.push(f);
            }
            if let Some(&r) = self.shadow_roots.get(&id) {
                stack.push(r);
            }
        }
        count
    }

    /// Nodes of `kind` inside the shadow trees of connected hosts, nested ones included (what
    /// Firefox's DOM dump counts as `shadowElements`), and the number of those shadow roots.
    pub fn count_in_shadow_trees(&self, kind: Kind) -> (usize, usize) {
        let (mut count, mut roots) = (0, 0);
        for id in self.shadow_including_descendants(DOCUMENT) {
            if self.node(id).kind == Kind::ShadowRoot {
                roots += 1;
            } else if self.node(id).kind == kind && self.containing_shadow(id) != NONE {
                count += 1;
            }
        }
        (count, roots)
    }

    /// Same text format as the C++ test sink (`parser/test_sink.cpp`), plus template contents.
    pub fn dump(&self) -> String {
        let mut out = String::new();
        self.dump_node(DOCUMENT, 0, &mut out);
        out
    }

    fn dump_node(&self, id: NodeId, depth: usize, out: &mut String) {
        use std::fmt::Write;
        let pad = "  ".repeat(depth);
        let n = self.node(id);
        match n.kind {
            Kind::Document => writeln!(out, "{pad}#document").unwrap(),
            Kind::Fragment => writeln!(out, "{pad}#template-contents").unwrap(),
            Kind::ShadowRoot => writeln!(out, "{pad}#shadow-root ({})", if n.flags & SR_CLOSED != 0 { "closed" } else { "open" }).unwrap(),
            Kind::Element => {
                write!(out, "{pad}<{}", self.tag(id)).unwrap();
                for a in self.attrs_of(id) {
                    write!(out, " {}=\"{}\"", self.names.get(a.name), self.attr_value(a)).unwrap();
                }
                writeln!(out, ">").unwrap();
            }
            Kind::Text => writeln!(out, "{pad}\"{}\"", self.text_of(id)).unwrap(),
            Kind::Comment => writeln!(out, "{pad}<!--{}-->", self.text_of(id)).unwrap(),
            Kind::Doctype => writeln!(out, "{pad}<!DOCTYPE {}>", self.names.get(n.name)).unwrap(),
        }
        if let Some(&frag) = self.template_contents.get(&id) {
            self.dump_node(frag, depth + 1, out);
        }
        if let Some(&root) = self.shadow_roots.get(&id) {
            self.dump_node(root, depth + 1, out);
        }
        for c in self.children(id) {
            self.dump_node(c, depth + 1, out);
        }
    }

    /// Bytes held by the arrays (capacity, not just length).
    pub fn heap_bytes(&self) -> HeapBytes {
        HeapBytes {
            nodes: self.nodes.capacity() * size_of::<Node>(),
            attrs: self.attrs.capacity() * size_of::<Attr>(),
            text: self.text.capacity(),
            names: self.names.list.iter().map(|s| s.len()).sum::<usize>() + self.names.len() * 40,
            sheets: self.constructed_sheets.iter().map(|s| s.text.capacity() + s.media.capacity() + 80 + ops_bytes(&s.ops)).sum::<usize>()
                + self.owner_sheets.values().map(|s| 64 + s.base.as_ref().map_or(0, |b| b.capacity()) + ops_bytes(&s.ops)).sum::<usize>()
                + self.adopted_sheets.values().map(|v| v.capacity() * 4 + 48).sum::<usize>()
                + self.node_documents.capacity() * 9
                + self.template_owners.capacity() * 9
                + self.doctype_ids.values().map(|(p, s)| p.len() + s.len() + 48).sum::<usize>()
                + self.manual_slot_nodes.values().map(|v| v.capacity() * 4 + 48).sum::<usize>()
                + self.manual_slot_of.capacity() * 9
                + self.form_state.capacity() * 9
                + self.color_viewports.capacity() * 17
                + self.dirty_values.values().map(|v| v.len() + 24).sum::<usize>()
                + self.parser_forms.owners.capacity() * 9
                + self.custom_states.values().map(|v| v.iter().map(|s| s.len() + 16).sum::<usize>() + 40).sum::<usize>()
                + self.image_states.capacity() * 17
                + self.background_urls.values().map(|(v, u)| v.len() + u.as_ref().map_or(0, |u| u.len()) + 64).sum::<usize>()
                + self.bases.heap_bytes(),
        }
    }
}

/// The heap bytes of a list of RuleOps.
fn ops_bytes(ops: &Vec<RuleOp>) -> usize {
    ops.capacity() * size_of::<RuleOp>() + ops.iter().map(|op| match op {
        RuleOp::Insert(_, t) => t.capacity(),
        RuleOp::Delete(_) => 0,
        RuleOp::Declaration(e) => size_of::<DeclarationOp>() + e.path.capacity() * size_of::<u32>() + e.name.capacity() + e.value.capacity(),
    }).sum::<usize>()
}

/// The first bytes of a saved DOM (`Dom::to_bytes`): a name and a format version.
const SAVE_MAGIC: &[u8; 8] = b"MRTDOM20";

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n)?;
        let s = self.b.get(self.at..end)?;
        self.at = end;
        Some(s)
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    /// A count, then that many RuleOps (a kind byte, the index, an insert's text).
    fn rule_ops(&mut self) -> Option<Vec<RuleOp>> {
        let n = self.u32()? as usize;
        let mut ops = Vec::with_capacity(n.min(1 << 16));
        for _ in 0..n {
            ops.push(match self.take(1)?[0] {
                0 => {
                    let i = self.u32()?;
                    RuleOp::Insert(i, self.string()?)
                }
                1 => RuleOp::Delete(self.u32()?),
                2 => {
                    let n = self.u32()? as usize;
                    if n > 1024 { return None; }
                    let path = (0..n).map(|_| self.u32()).collect::<Option<Vec<_>>>()?;
                    let kind = self.take(1)?[0];
                    if path.is_empty() || !DeclarationOp::changes(kind) { return None; }
                    RuleOp::Declaration(Box::new(DeclarationOp { path, kind,
                        name: self.string()?, value: self.string()?, important: self.take(1)?[0] != 0 }))
                }
                _ => return None,
            });
        }
        Some(ops)
    }
    /// A length, then that many bytes of UTF-8.
    fn string(&mut self) -> Option<String> {
        let len = self.u32()? as usize;
        Some(std::str::from_utf8(self.take(len)?).ok()?.to_string())
    }
}

impl Default for Dom {
    fn default() -> Self {
        Dom::new()
    }
}

#[derive(Debug)]
pub struct HeapBytes {
    pub nodes: usize,
    pub attrs: usize,
    pub text: usize,
    pub names: usize,
    /// constructed style sheets, the sheets of `<style>` and `<link>` elements that script changed, and
    /// the adopted lists
    pub sheets: usize,
}

const _: () = assert!(size_of::<Node>() == 36);
const _: () = assert!(size_of::<Attr>() == 16);

// ---- lone surrogates (GAPS B280) ----
//
// A DOMString is UTF-16 and may hold a surrogate without its pair; the arena holds UTF-8, which has
// no form for one, and Rust reads it as str. So the DOM data the arena stores (text, attribute
// values) keeps a lone surrogate in a private form that is valid UTF-8: ESC (the noncharacter
// U+10FFFF) followed by U+10F000 plus the surrogate's offset from U+D800. A real U+10FFFF is ESC
// twice where an escape could follow it (before ESC, a lone surrogate or U+10F000 to U+10F7FF) and
// itself elsewhere, so nothing collides and a selector naming U+10FFFF still matches it. Style and
// layout see the private form as two characters, so a selector (where CSS Syntax makes an escaped
// surrogate U+FFFD) never matches a lone surrogate. The JS binding (mrt_js.cpp ArgDOMString and
// NewString) uses the same form; mrt-api's JSON lines (B161) always double ESC.

/// The private form's escape character.
pub const PRIVATE_ESC: char = '\u{10FFFF}';
const PRIVATE_BASE: u32 = 0x10F000;

/// Append UTF-16 `units` to `out` as UTF-8 in the private form.
pub fn push_private_form(out: &mut Vec<u8>, units: &[u16]) {
    let mut buf = [0u8; 4];
    let mut push = |out: &mut Vec<u8>, c: char| out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
    let mut chars = char::decode_utf16(units.iter().copied()).peekable();
    while let Some(r) = chars.next() {
        match r {
            Ok(PRIVATE_ESC) => {
                push(out, PRIVATE_ESC);
                // doubled only where an escape could follow
                if matches!(chars.peek(), Some(Err(_)) | Some(Ok(PRIVATE_ESC)))
                    || matches!(chars.peek(), Some(Ok(c)) if (PRIVATE_BASE..PRIVATE_BASE + 0x800).contains(&(*c as u32)))
                {
                    push(out, PRIVATE_ESC);
                }
            }
            Ok(c) => push(out, c),
            Err(e) => {
                push(out, PRIVATE_ESC);
                push(out, char::from_u32(PRIVATE_BASE + (e.unpaired_surrogate() as u32 - 0xD800)).unwrap());
            }
        }
    }
}

/// The surrogate that these 8 bytes (an ESC and the next character) stand for, if they are one.
fn private_surrogate(bytes: &[u8]) -> Option<u16> {
    let s = std::str::from_utf8(bytes).ok()?;
    let mut chars = s.chars();
    match (chars.next(), chars.next()) {
        (Some(PRIVATE_ESC), Some(c)) if (PRIVATE_BASE..PRIVATE_BASE + 0x800).contains(&(c as u32)) => Some((0xD800 + (c as u32 - PRIVATE_BASE)) as u16),
        _ => None,
    }
}

/// `s` in the private form as the UTF-16 it stands for: each escape gives back its lone surrogate
/// (or U+10FFFF); an ESC followed by anything else stays as it is.
pub fn private_form_to_utf16(s: &str) -> Vec<u16> {
    if !s.contains(PRIVATE_ESC) {
        return s.encode_utf16().collect();
    }
    let mut out = Vec::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    let mut buf = [0u16; 2];
    while let Some(c) = chars.next() {
        if c == PRIVATE_ESC {
            match chars.peek().copied() {
                Some(PRIVATE_ESC) => {
                    chars.next();
                }
                Some(n) if (PRIVATE_BASE..PRIVATE_BASE + 0x800).contains(&(n as u32)) => {
                    chars.next();
                    out.push((0xD800 + (n as u32 - PRIVATE_BASE)) as u16);
                    continue;
                }
                _ => {}
            }
        }
        out.extend_from_slice(c.encode_utf16(&mut buf));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(d: &Dom) -> NodeId {
        let html = d.children(DOCUMENT).find(|&c| d.node(c).kind == Kind::Element).unwrap();
        d.children(html).find(|&c| d.tag(c) == "body").unwrap()
    }

    /// Counts what a resumed parse reports.
    #[derive(Default)]
    struct Count {
        inserted: usize,
        removed: usize,
    }
    impl ParserObserver for Count {
        fn inserted(&mut self, _: NodeId) {
            self.inserted += 1;
        }
        fn will_remove(&mut self, _: NodeId) {
            self.removed += 1;
        }
        fn text_changed(&mut self, _: NodeId) {}
        fn attributes_added(&mut self, _: NodeId, _: &[String]) {}
    }

    #[test]
    fn lone_surrogates_in_the_private_form() {
        // UTF-16 to the private form and back: lone surrogates, a pair, a real U+10FFFF, an ESC
        // followed by another character (left as it is when read)
        let units: Vec<u16> = vec![0x61, 0xD83D, 0x62, 0xDD11, 0xD83C, 0xDF20, 0xDBFF, 0xDFFF, 0xDFFF, 0xD800];
        let mut bytes = Vec::new();
        push_private_form(&mut bytes, &units);
        let s = std::str::from_utf8(&bytes).unwrap();
        assert_eq!(s, "a\u{10FFFF}\u{10F03D}b\u{10FFFF}\u{10F511}\u{1F320}\u{10FFFF}\u{10FFFF}\u{10FFFF}\u{10F7FF}\u{10FFFF}\u{10F000}");
        // a real U+10FFFF alone where no escape follows
        let mut bytes = Vec::new();
        push_private_form(&mut bytes, &[0xDBFF, 0xDFFF, 0x30, 0xDBFF, 0xDFFF, 0xDBFF, 0xDFFF]);
        assert_eq!(std::str::from_utf8(&bytes).unwrap(), "\u{10FFFF}0\u{10FFFF}\u{10FFFF}\u{10FFFF}");
        assert_eq!(private_form_to_utf16(std::str::from_utf8(&bytes).unwrap()), vec![0xDBFF, 0xDFFF, 0x30, 0xDBFF, 0xDFFF, 0xDBFF, 0xDFFF]);
        assert_eq!(private_form_to_utf16(s), units);
        assert_eq!(private_form_to_utf16("x\u{10FFFF}y"), "x\u{10FFFF}y".encode_utf16().collect::<Vec<_>>());
        assert_eq!(private_form_to_utf16("plain é"), "plain é".encode_utf16().collect::<Vec<_>>());
        // the parser keeps them in text and attribute values (input in the private form), and
        // keeps a page's own U+10FFFF
        let d = Dom::parse("<p title='\u{10FFFF}\u{10F511}'>\u{10FFFF}\u{10F03D}x\u{10FFFF}</p>");
        let p = d.children(body(&d)).next().unwrap();
        assert_eq!(d.attr_value(&d.attrs_of(p)[0]), "\u{10FFFF}\u{10F511}");
        let t = d.children(p).next().unwrap();
        assert_eq!(private_form_to_utf16(d.text_of(t)), vec![0xD83D, 0x78, 0xDBFF, 0xDFFF]);
        // a pair delivered in two parts is one character again
        let mut d = Dom::new();
        let t = d.new_text(&[0x61, 0xD83C]);
        d.extend_text(t, &[0xDF20, 0x62]);
        assert_eq!(d.text_of(t), "a\u{1F320}b");
    }

    #[test]
    fn parse_at_scripts_pace() {
        // a script in the head, one in a table (foster parenting around it), one in SVG, and an
        // unclosed one at the end of the file; the adoption agency moves nodes (<b><p>)
        let html = "<!doctype html><head><script>a</script></head><body><b><p>x</b>y</p><table><tr><td>1<script>b</script></td></tr>z</table><svg><script>c</script></svg><p>after<script>d";
        let mut dom = Dom::new();
        let mut parser = DocumentParser::new(html);
        let mut count = Count::default();
        let mut seen = Vec::new();
        while let Some(script) = parser.resume(&mut dom, Some(&mut count)) {
            // the script is in the tree, and nothing after it is
            let text: String = dom.children(script).map(|t| dom.text_content(t)).collect();
            seen.push((text, dom.dump().contains("after")));
        }
        assert_eq!(seen, vec![("a".into(), false), ("b".into(), false), ("c".into(), false), ("d".into(), true)]);
        assert!(parser.resume(&mut dom, None).is_none());
        // the same tree as the one-shot parse
        assert_eq!(dom.dump(), Dom::parse_with_scripting(html).dump());
        assert!(count.inserted > 20 && count.removed > 0);
    }

    #[test]
    fn insert_and_replace_validity() {
        // DOM #concept-node-ensure-pre-insertion-validity steps 4 to 6 and #concept-node-replace step 6
        let mut d = Dom::parse("<!doctype html><html><body></body></html>");
        let doc = 1;
        let doctype = d.children(doc).next().unwrap();
        let html = d.children(doc).nth(1).unwrap();
        let body = d.children(html).last().unwrap();
        let hre = Err("HierarchyRequestError");
        let text = d.create_text("t");
        let element = d.create_element("p");
        let comment = d.create_comment("c");
        let doctype2 = d.create_doctype("html", "", "");
        // a doctype only in a document, text never in one
        assert_eq!(d.check_insert(body, doctype2, NONE), hre);
        assert_eq!(d.check_insert(doc, text, NONE), hre);
        assert_eq!(d.check_insert(doc, comment, doctype), Ok(()));
        // one element and one doctype, the doctype before the element
        assert_eq!(d.check_insert(doc, element, NONE), hre);
        assert_eq!(d.check_insert(doc, doctype2, NONE), hre);
        assert_eq!(d.check_insert(body, element, NONE), Ok(()));
        // a fragment: at most one element and no text
        let frag = d.create_fragment();
        d.insert_child(frag, comment, NONE);
        assert_eq!(d.check_insert(doc, frag, NONE), Ok(()));
        let e2 = d.create_element("i");
        d.insert_child(frag, e2, NONE);
        assert_eq!(d.check_insert(doc, frag, NONE), hre);
        // replacing: the child replaced does not count, a doctype must stay before the element
        assert_eq!(d.check_replace(doc, element, html), Ok(()));
        assert_eq!(d.check_replace(doc, doctype2, doctype), Ok(()));
        assert_eq!(d.check_replace(doc, element, doctype), hre);
        assert_eq!(d.check_replace(doc, text, html), hre);
        assert_eq!(d.check_replace(body, element, html), Err("NotFoundError"));
        // and the inserting checks take the replaced node as present
        assert_eq!(d.check_insert(doc, element, html), hre);
    }

    #[test]
    fn move_validity_and_check_order() {
        // DOM #concept-node-move steps 1 to 6, and pre-insertion's NotFoundError (step 3) before
        // the node-type check (step 4)
        let mut d = Dom::parse("<!doctype html><html><body><p>x</p><div></div></body></html>");
        let doc = 1;
        let doctype = d.children(doc).next().unwrap();
        let html = d.children(doc).nth(1).unwrap();
        let body = d.children(html).last().unwrap();
        let p = d.children(body).next().unwrap();
        let div = d.children(body).nth(1).unwrap();
        let x = d.children(p).next().unwrap();
        let hre = Err("HierarchyRequestError");
        let detached = d.create_element("span");
        let stray = d.create_element("b");
        // (another document: the page's own is the body's ancestor, step 2)
        let doc2 = d.create_document(0);
        assert_eq!(d.check_insert(body, doc2, stray), Err("NotFoundError"));
        assert_eq!(d.check_insert(body, doc2, NONE), hre);
        // same tree: elements and character data move; ancestors, fragments and doctypes do not
        assert_eq!(d.check_move(div, p, NONE), Ok(()));
        assert_eq!(d.check_move(div, x, NONE), Ok(()));
        assert_eq!(d.check_move(p, body, NONE), hre);
        assert_eq!(d.check_move(body, doctype, NONE), hre);
        assert_eq!(d.check_move(body, p, stray), Err("NotFoundError"));
        // a different shadow-including root: connected into detached, detached into connected
        assert_eq!(d.check_move(detached, p, NONE), hre);
        assert_eq!(d.check_move(body, detached, NONE), hre);
        // two nodes of one detached tree move
        d.insert_child(detached, stray, NONE);
        let em = d.create_element("em");
        d.insert_child(detached, em, NONE);
        assert_eq!(d.check_move(stray, em, NONE), Ok(()));
        // a document: no text, no second element, nothing before its doctype
        assert_eq!(d.check_move(doc, x, NONE), hre);
        assert_eq!(d.check_move(doc, p, NONE), hre);
        assert_eq!(d.check_move(doc, html, doctype), hre);
        let comment = d.create_comment("c");
        d.insert_child(body, comment, NONE);
        assert_eq!(d.check_move(doc, comment, doctype), Ok(()));
    }

    #[test]
    fn build_tree_from_script() {
        let mut d = Dom::parse("<!doctype html><body><p id=a>x</p></body>");
        let b = body(&d);
        let div = d.create_element("div");
        let t = d.create_text("hello");
        d.insert_child(div, t, NONE);
        d.insert_child(b, div, NONE);
        assert_eq!(d.text_content(b), "xhello");
        let p = d.node(b).first_child;
        d.check_insert(b, div, p).unwrap();
        d.insert_child(b, div, p);
        assert_eq!(d.text_content(b), "hellox");
        assert!(d.remove_child(b, div));
        assert!(!d.remove_child(b, div));
        assert_eq!(d.text_content(b), "x");
        assert_eq!(d.check_insert(div, b, NONE), Ok(()));
        d.insert_child(div, b, NONE);
        assert_eq!(d.check_insert(b, div, NONE), Err("HierarchyRequestError"));
    }

    #[test]
    fn attributes_from_script() {
        let mut d = Dom::parse("<!doctype html><body><p id=a class=c>x</p><i title=t></i></body>");
        let b = body(&d);
        let p = d.node(b).first_child;
        let i = d.node(p).next_sibling;
        // p's attributes are followed by i's: adding one moves p's list to the end
        d.set_attribute(p, "lang", "en");
        assert_eq!(d.get_attribute(p, "id"), Some("a"));
        assert_eq!(d.get_attribute(p, "lang"), Some("en"));
        assert_eq!(d.get_attribute(i, "title"), Some("t"));
        d.set_attribute(p, "class", "other");
        assert_eq!(d.get_attribute(p, "class"), Some("other"));
        d.remove_attribute(p, "id");
        assert_eq!(d.get_attribute(p, "id"), None);
        assert_eq!(d.get_attribute(p, "lang"), Some("en"));
        let e = d.create_element("span");
        d.set_attribute(e, "class", "c");
        d.set_attribute(e, "id", "s");
        assert_eq!(d.attrs_of(e).len(), 2);
        assert_eq!(d.get_attribute(i, "title"), Some("t"));
    }

    #[test]
    fn save_and_restore() {
        let mut d = Dom::parse("<!doctype html><html lang=en><body><p id=a class=c>x &amp; é</p><template><b>t</b></template><!--c--></body></html>");
        let p = d.create_element("span");
        d.set_attribute(p, "title", "made");
        let b = body(&d);
        d.insert_child(b, p, NONE);
        let bytes = d.to_bytes();
        let back = Dom::from_bytes(&bytes).expect("restores");
        assert_eq!(back.dump(), d.dump());
        assert_eq!(back.nodes.len(), d.nodes.len());
        assert_eq!(back.mode, d.mode);
        // anything else is refused, not trusted
        assert!(Dom::from_bytes(&bytes[..bytes.len() - 1]).is_none());
        let mut bad = bytes.clone();
        bad[0] = b'X';
        assert!(Dom::from_bytes(&bad).is_none());
        let mut bad_link = bytes.clone();
        // the parent link of node 2 (after the 8-byte magic, 7 counts, and two 35-byte nodes; 3 header bytes, then the name)
        let at = 8 + 28 + 2 * 35 + 3 + 4;
        bad_link[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Dom::from_bytes(&bad_link).is_none());
        // (task 55c8e) links in range that form no tree: a walk of either would never end
        let link = |bytes: &mut Vec<u8>, node: NodeId, field: usize, to: NodeId| {
            let at = 8 + 28 + node as usize * 35 + 3 + 4 * field;
            bytes[at..at + 4].copy_from_slice(&to.to_le_bytes());
        };
        let (parent, first, last) = (1, 2, 3);
        let html = d.node(DOCUMENT).last_child;
        let mut looped = bytes.clone();
        link(&mut looped, b, first, html);
        assert!(Dom::from_bytes(&looped).is_none());
        let a = d.create_element("i");
        let c = d.create_element("u");
        d.insert_child(a, c, NONE);
        let bytes = d.to_bytes();
        assert!(Dom::from_bytes(&bytes).is_some());
        let mut cycle = bytes.clone();
        link(&mut cycle, a, parent, c);
        link(&mut cycle, c, first, a);
        link(&mut cycle, c, last, a);
        assert!(Dom::from_bytes(&cycle).is_none());
    }

    #[test]
    fn set_text_content() {
        let mut d = Dom::parse("<!doctype html><body><p>a<b>b</b></p></body>");
        let p = d.node(body(&d)).first_child;
        assert_eq!(d.text_content(p), "ab");
        d.set_text_content(p, "new");
        assert_eq!(d.children(p).count(), 1);
        assert_eq!(d.text_content(p), "new");
        let t = d.node(p).first_child;
        d.set_text_content(t, "again");
        assert_eq!(d.text_content(p), "again");
        d.set_text_content(p, "");
        assert_eq!(d.children(p).count(), 0);
    }

    fn by_id(d: &Dom, id: &str) -> NodeId {
        d.shadow_including_descendants(DOCUMENT).into_iter().find(|&n| d.node(n).kind == Kind::Element && d.get_attribute(n, "id") == Some(id)).unwrap()
    }

    #[test]
    fn declarative_shadow_root_and_slots() {
        let d = Dom::parse(
            "<!doctype html><body><div id=h><template shadowrootmode=open shadowrootclonable><slot id=sa name=a></slot><slot id=sd><i>fallback</i></slot><p>s</p></template><span id=x slot=a>A</span>t<b id=y>B</b></div></body>",
        );
        let h = by_id(&d, "h");
        let root = d.shadow_root(h);
        assert_ne!(root, NONE);
        assert_eq!(d.node(root).kind, Kind::ShadowRoot);
        assert_eq!(d.host(root), h);
        assert_eq!(d.node(root).flags, SR_CLONABLE | SR_DECLARATIVE | SR_FOR_INTERNALS);
        // the template is not inserted; its children are the shadow root's
        assert!(d.children(h).all(|c| d.node(c).kind != Kind::Element || d.tag(c) != "template"));
        assert_eq!(d.children(root).count(), 3);
        let (sa, sd, x, y) = (by_id(&d, "sa"), by_id(&d, "sd"), by_id(&d, "x"), by_id(&d, "y"));
        assert_eq!(d.containing_shadow(sa), root);
        assert!(d.is_connected(sa));
        assert_eq!(d.assigned_slot(x), sa);
        assert_eq!(d.assigned_slot(y), sd);
        let t = d.node(x).next_sibling;
        assert_eq!(d.assigned_slot(t), sd);
        assert_eq!(d.assigned_nodes(sd), vec![t, y]);
        assert_eq!(d.flattened_children(h), d.children(root).collect::<Vec<_>>());
        assert_eq!(d.flattened_children(sd), vec![t, y]);
        assert_eq!(d.flattened_parent(x), sa);
        assert_eq!(d.flattened_parent(sa), h);
        // the fallback content of a slot that has assigned nodes is not in the flattened tree
        let fallback = d.node(sd).first_child;
        assert_eq!(d.flattened_parent(fallback), NONE);
        assert!(d.in_flat_tree(t) && !d.in_flat_tree(fallback));
        assert_eq!(d.count_in_shadow_trees(Kind::Element), (4, 1));
        assert_eq!(d.count(Kind::Element), 6); // html head body div span b, and nothing inside the root
    }

    #[test]
    fn declarative_shadow_root_refused() {
        // not a valid host, a bad mode, a second root, and innerHTML: all stay plain templates
        let mut d = Dom::parse(
            "<!doctype html><body><a id=a><template shadowrootmode=open><b></b></template></a><div id=m><template shadowrootmode=other></template></div><div id=two><template shadowrootmode=closed></template><template shadowrootmode=open><i></i></template></div></body>",
        );
        assert_eq!(d.shadow_root(by_id(&d, "a")), NONE);
        assert_eq!(d.shadow_root(by_id(&d, "m")), NONE);
        let two = by_id(&d, "two");
        let root = d.shadow_root(two);
        assert_eq!(d.node(root).flags, SR_CLOSED | SR_DECLARATIVE | SR_FOR_INTERNALS);
        assert_eq!(d.children(two).filter(|&c| d.tag(c) == "template").count(), 1);
        let f = d.parse_fragment("<div><template shadowrootmode=open><b></b></template></div>", NONE);
        let div = d.node(f).first_child;
        assert_eq!(d.shadow_root(div), NONE);
        assert_eq!(d.tag(d.node(div).first_child), "template");
    }

    #[test]
    fn declarative_shadow_roots_allowed_and_kept() {
        // task 32e85: each document's "allow declarative shadow roots"; a parsed document moved into
        // the arena keeps its declarative roots, clonable or not
        let mut d = Dom::parse("<!doctype html><body></body>");
        assert!(d.allows_declarative_shadow_roots(DOCUMENT));
        let src = "<div><template shadowrootmode=closed><b></b></template></div>";
        let first_in_body = |d: &Dom, doc: NodeId| {
            let html = d.children(doc).find(|&c| d.node(c).kind == Kind::Element).unwrap();
            let body = d.children(html).find(|&c| d.tag(c) == "body").unwrap();
            d.node(body).first_child
        };
        let frame = d.parse_frame_document(src);
        let div = first_in_body(&d, frame);
        assert_eq!(d.node(d.shadow_root(div)).flags, SR_CLOSED | SR_DECLARATIVE | SR_FOR_INTERNALS);
        assert_eq!(d.tag(d.node(d.shadow_root(div)).first_child), "b");
        assert!(d.allows_declarative_shadow_roots(frame));
        let written = d.parse_scripted_document(src, false);
        let div = first_in_body(&d, written);
        assert_eq!((d.shadow_root(div), d.tag(d.node(div).first_child)), (NONE, "template"));
        assert!(!d.allows_declarative_shadow_roots(written));
        let created = d.create_html_document(None);
        let parsed = d.parse_document("<p>");
        assert!(!d.allows_declarative_shadow_roots(created) && !d.allows_declarative_shadow_roots(parsed));
        let page_clone = d.clone_node(DOCUMENT, false);
        let created_clone = d.clone_node(created, true);
        assert!(d.allows_declarative_shadow_roots(page_clone));
        assert!(!d.allows_declarative_shadow_roots(created_clone));
        // a clone still leaves out a root that is not clonable
        let frame_clone = d.clone_node(frame, true);
        assert_eq!(d.shadow_root(first_in_body(&d, frame_clone)), NONE);
    }

    #[test]
    fn declarative_shadow_root_refused_by_observer() {
        // the parser asks its observer (the JS layer: a custom element definition's
        // disabledFeatures: ["shadow"]) before attaching; a refused root leaves the template
        struct NoShadow(Vec<NodeId>);
        impl ParserObserver for NoShadow {
            fn inserted(&mut self, _: NodeId) {}
            fn will_remove(&mut self, _: NodeId) {}
            fn text_changed(&mut self, _: NodeId) {}
            fn attributes_added(&mut self, _: NodeId, _: &[String]) {}
            fn shadow_disabled(&mut self, host: NodeId) -> bool {
                self.0.push(host);
                true
            }
        }
        let mut d = Dom::new();
        let mut p = DocumentParser::new("<!doctype html><body><x-off id=x><template shadowrootmode=open><b></b></template></x-off></body>");
        let mut o = NoShadow(Vec::new());
        while p.resume(&mut d, Some(&mut o)).is_some() {}
        let x = by_id(&d, "x");
        assert_eq!(o.0, vec![x]);
        assert_eq!(d.shadow_root(x), NONE);
        assert_eq!(d.tag(d.node(x).first_child), "template");
    }

    #[test]
    fn attach_shadow() {
        let mut d = Dom::parse("<!doctype html><body><div id=h><template shadowrootmode=open><b></b></template></div><span id=s></span><a id=a></a></body>");
        let h = by_id(&d, "h");
        let root = d.shadow_root(h);
        assert_eq!(d.attach_shadow(h, SR_CLOSED), Err("NotSupportedError"));
        // a declarative root of the same mode is taken over, emptied
        assert_eq!(d.attach_shadow(h, 0), Ok(root));
        assert_eq!(d.children(root).count(), 0);
        assert_eq!(d.node(root).flags & SR_DECLARATIVE, 0);
        assert_eq!(d.attach_shadow(h, 0), Err("NotSupportedError"));
        assert!(!d.can_attach_shadow(by_id(&d, "a")));
        let s = by_id(&d, "s");
        let sr = d.attach_shadow(s, SR_CLONABLE).unwrap();
        let p = d.create_element("p");
        d.insert_child(sr, p, NONE);
        // a host can't go into its own shadow tree
        assert_eq!(d.check_insert(p, s, NONE), Err("HierarchyRequestError"));
        // a clonable root is copied with its host, deep or not; others are not
        let c = d.clone_node(s, false);
        assert_eq!(d.children(d.shadow_root(c)).count(), 1);
        let c = d.clone_node(h, true);
        assert_eq!(d.shadow_root(c), NONE);
        // a detached host's shadow tree is not connected
        assert!(d.is_connected(p));
        let b = d.node(s).parent;
        d.remove_child(b, s);
        assert!(!d.is_connected(p));
        assert_eq!(d.shadow_including_root(p), s);
    }

    #[test]
    fn save_and_restore_shadow_roots() {
        let d = Dom::parse("<!doctype html><body><div><template shadowrootmode=closed><slot></slot></template>x</div></body>");
        let back = Dom::from_bytes(&d.to_bytes()).expect("restores");
        assert_eq!(back.dump(), d.dump());
        assert!(back.dump().contains("#shadow-root (closed)"));
        assert_eq!(back.shadow_roots, d.shadow_roots);
    }

    // task b7c78 (B530): the nodes that lose their slot when a part of the shadow tree goes
    #[test]
    fn nodes_slotted_under_a_node() {
        let mut d = Dom::parse(
            "<!doctype html><body><div id=h><template shadowrootmode=open><p id=p><slot id=s1 name=a></slot><slot id=s2></slot></p><slot id=s3></slot><i id=i></i></template><b id=x slot=a></b>t<!--c--><b id=y></b><b id=z slot=none></b></div></body>",
        );
        let by_id = |d: &Dom, id: &str| (0..d.nodes.len() as NodeId).find(|&n| d.node(n).kind == Kind::Element && d.get_attribute(n, "id") == Some(id)).unwrap();
        let [h, p, s1, s2, s3, i, x, y] = ["h", "p", "s1", "s2", "s3", "i", "x", "y"].map(|id| by_id(&d, id));
        let t = d.node(x).next_sibling;
        assert_eq!(d.nodes_slotted_under(p), vec![x, t, y]);
        assert_eq!((d.nodes_slotted_under(s1), d.nodes_slotted_under(s2)), (vec![x], vec![t, y]));
        // a later slot of the name holds nothing until the first is gone; no slot, no shadow tree
        assert_eq!((d.nodes_slotted_under(s3), d.nodes_slotted_under(i), d.nodes_slotted_under(h)), (vec![], vec![], vec![]));
        assert!(d.remove_child(p, s2));
        assert_eq!((d.nodes_slotted_under(s3), d.nodes_slotted_under(s2)), (vec![t, y], vec![]));
        // manual assignment goes by the assigned nodes, not the names
        let m = d.create_element("div");
        let root = d.attach_shadow(m, SR_MANUAL_SLOTS).unwrap();
        let (slot, c1, c2) = (d.create_element("slot"), d.create_element("b"), d.create_element("b"));
        d.insert_child(root, slot, NONE);
        d.insert_child(m, c1, NONE);
        d.insert_child(m, c2, NONE);
        assert_eq!(d.nodes_slotted_under(slot), vec![]);
        d.assign_slot(slot, &[c2]);
        assert_eq!(d.nodes_slotted_under(slot), vec![c2]);
    }

    // task 49be5 (B582): the nodes that inserted slots take from a later slot of their name
    #[test]
    fn nodes_taken_from_a_later_slot() {
        let mut d = Dom::parse(
            "<!doctype html><body><div id=h><template shadowrootmode=open><slot id=s1></slot><slot id=s2 name=a></slot><slot id=s3 name=none></slot></template><b slot=a></b>t</div></body>",
        );
        let by_id = |d: &Dom, id: &str| (0..d.nodes.len() as NodeId).find(|&n| d.node(n).kind == Kind::Element && d.get_attribute(n, "id") == Some(id)).unwrap();
        let [h, s1] = ["h", "s1"].map(|id| by_id(&d, id));
        let (root, b) = (d.shadow_root(h), d.node(h).first_child);
        let t = d.node(b).next_sibling;
        let new_slot = |d: &mut Dom, name: &str| {
            let s = d.create_element("slot");
            d.set_attribute(s, "name", name);
            s
        };
        // after the slot that has them, of a name without nodes or without another slot, no slot
        let (last, none, other, div) = (new_slot(&mut d, ""), new_slot(&mut d, "none"), new_slot(&mut d, "x"), d.create_element("div"));
        d.insert_child(root, last, NONE);
        for n in [none, other, div] {
            d.insert_child(root, n, s1);
        }
        assert_eq!([last, none, other, div, h].map(|n| d.nodes_taken_by_slots(n)), [const { Vec::new() }; 5]);
        // before it, itself or in an element
        let first = new_slot(&mut d, "");
        d.insert_child(root, first, s1);
        assert_eq!(d.nodes_taken_by_slots(first), vec![t]);
        let (p, inner) = (d.create_element("p"), new_slot(&mut d, "a"));
        d.insert_child(p, inner, NONE);
        assert_eq!(d.nodes_taken_by_slots(p), vec![]);
        d.insert_child(root, p, s1);
        assert_eq!(d.nodes_taken_by_slots(p), vec![b]);
        // manual assignment does not go by the order
        let m = d.create_element("div");
        let root = d.attach_shadow(m, SR_MANUAL_SLOTS).unwrap();
        let (s, before, c) = (d.create_element("slot"), d.create_element("slot"), d.create_element("b"));
        d.insert_child(root, s, NONE);
        d.insert_child(m, c, NONE);
        d.assign_slot(s, &[c]);
        d.insert_child(root, before, s);
        assert_eq!(d.nodes_taken_by_slots(before), vec![]);
    }

    // task 14077 (B648): the nodes whose slot shows its fallback content without them
    #[test]
    fn nodes_that_replace_fallback_content() {
        let mut d = Dom::parse(
            "<!doctype html><body><div id=h><template shadowrootmode=open><slot><u></u></slot><slot name=a>x</slot><slot name=e></slot></template><b slot=a></b>t<!--c--><b slot=e></b><b slot=none></b></div></body>",
        );
        let h = (0..d.nodes.len() as NodeId).find(|&n| d.node(n).kind == Kind::Element && d.get_attribute(n, "id") == Some("h")).unwrap();
        let kids: Vec<_> = d.children(h).collect();
        // the comment, the node of a slot without content and the node without a slot do not count
        assert_eq!(kids.iter().map(|&n| d.replaces_fallback_content(n)).collect::<Vec<_>>(), [true, true, false, false, false]);
        assert!(!d.replaces_fallback_content(h) && d.children_replace_fallback_content(h));
        // a second node for the slot, wherever it is
        let i = d.create_element("i");
        d.insert_child(h, i, NONE);
        assert_eq!([kids[0], kids[1], i].map(|n| d.replaces_fallback_content(n)), [true, false, false]);
        assert!(d.remove_child(h, kids[1]));
        assert!(d.replaces_fallback_content(i));
        for n in [kids[0], i] {
            assert!(d.remove_child(h, n));
        }
        assert!(!d.children_replace_fallback_content(h));
        // manual assignment goes by the assigned nodes that are in the host
        let m = d.create_element("div");
        let root = d.attach_shadow(m, SR_MANUAL_SLOTS).unwrap();
        let (slot, text, c1, c2) = (d.create_element("slot"), d.create_text("x"), d.create_element("b"), d.create_element("b"));
        d.insert_child(root, slot, NONE);
        d.insert_child(slot, text, NONE);
        d.insert_child(m, c1, NONE);
        assert!(!d.replaces_fallback_content(c1));
        d.assign_slot(slot, &[c1, c2]);
        assert!(d.replaces_fallback_content(c1));
        d.insert_child(m, c2, NONE);
        assert!(!d.replaces_fallback_content(c1));
    }

    // task d5d70 (B25): manual slot assignment (`slot.assign()`): order, moves between slots, first
    // occurrence wins, nodes that are not the host's children, slots out of the tree, the slots to
    // signal in Gecko's order, and the save format
    #[test]
    fn manual_slot_assignment() {
        let mut d = Dom::parse("<!doctype html><body><div><b></b><i></i>t</div><p></p></body>");
        let b = body(&d);
        let host = d.node(b).first_child;
        let other = d.node(b).last_child;
        let kids: Vec<_> = d.children(host).collect();
        let (c1, c2, t) = (kids[0], kids[1], kids[2]);
        let root = d.attach_shadow(host, SR_MANUAL_SLOTS).unwrap();
        let (s1, s2) = (d.create_element("slot"), d.create_element("slot"));
        d.insert_child(root, s1, NONE);
        d.insert_child(root, s2, NONE);
        // nothing is assigned by name in a manual root
        assert_eq!((d.assigned_slot(c1), d.assigned_nodes(s1)), (NONE, vec![]));
        assert_eq!(d.assign_slot(s1, &[t, c2, c1, c2]), vec![s1]);
        assert_eq!(d.assigned_nodes(s1), vec![t, c2, c1]);
        assert_eq!((d.assigned_slot(t), d.flattened_parent(c1)), (s1, s1));
        // the same nodes in the same order: no change
        assert_eq!(d.assign_slot(s1, &[t, c2, c1, t]), vec![]);
        // c2 moves to s2: both slots change, in tree order
        assert_eq!(d.assign_slot(s2, &[c2]), vec![s1, s2]);
        assert_eq!((d.assigned_nodes(s1), d.assigned_nodes(s2)), (vec![t, c1], vec![c2]));
        // a node outside the host is kept and slotted once it is the host's child
        assert_eq!(d.assign_slot(s2, &[other, c2]), vec![s2]);
        assert_eq!(d.assigned_nodes(s2), vec![c2]);
        d.insert_child(host, other, NONE);
        assert_eq!(d.assigned_nodes(s2), vec![other, c2]);
        // a slot out of the shadow tree has no assigned nodes, and gets them back when it returns
        d.detach(s1);
        assert_eq!((d.assigned_nodes(s1), d.assigned_slot(c1)), (vec![], NONE));
        d.insert_child(root, s1, NONE);
        assert_eq!(d.assigned_nodes(s1), vec![t, c1]);
        let back = Dom::from_bytes(&d.to_bytes()).expect("restores");
        assert_eq!((back.assigned_nodes(s1), back.assigned_nodes(s2), back.assigned_slot(c2)), (vec![t, c1], vec![other, c2], s2));
        // an empty assign() clears the slot
        assert_eq!(d.assign_slot(s1, &[]), vec![s1]);
        assert_eq!((d.assigned_nodes(s1), d.assigned_slot(t)), (vec![], NONE));
        assert!(!d.manual_slot_nodes.contains_key(&s1) && !d.manual_slot_of.contains_key(&t));
    }

    // B279 (task 82071): form controls' selector states from the attributes, the tree and the
    // FORM_* bits; the elements a change can alter; the save format
    // One option's selectedness is worked out without its select's whole list (task 3f2d6): it must
    // be what the list says, for selects of every kind and options in every state.
    #[test]
    fn option_selectedness_agrees_with_the_list() {
        let mut seed = 12345u32;
        let mut rand = move |n: u32| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 16) % n
        };
        let (mut picked, mut none) = (0, 0);
        for _ in 0..4000 {
            let mut html = String::from("<!doctype html><body><select id=s");
            html.push_str(["", "", "", " multiple", " size=3", " size=1", " multiple size=1"][rand(7) as usize]);
            html.push('>');
            let mut in_group = false;
            for _ in 0..rand(7) {
                match rand(6) {
                    0 => {
                        html.push_str(if in_group { "</optgroup>" } else { "" });
                        html.push_str(["<optgroup>", "<optgroup disabled>"][rand(2) as usize]);
                        in_group = true;
                    }
                    _ => {
                        html.push_str("<option");
                        html.push_str(["", "", "", " selected"][rand(4) as usize]);
                        html.push_str(["", "", " disabled"][rand(3) as usize]);
                        html.push_str(">x</option>");
                    }
                }
            }
            html.push_str("</select><option id=out selected></option></body>");
            let mut d = Dom::parse(&html);
            let s = by_id(&d, "s");
            let options = d.select_options(s);
            if rand(4) == 0 {
                d.set_form_state(s, FORM_SELECT_NONE, FORM_SELECT_NONE);
            }
            for &o in &options {
                match rand(8) {
                    0 => d.set_form_state(o, FORM_SELECTED_SET | FORM_SELECTED, FORM_SELECTED_SET | FORM_SELECTED),
                    1 => d.set_form_state(o, FORM_SELECTED_SET | FORM_SELECTED, FORM_SELECTED_SET),
                    2 => d.set_form_state(o, FORM_DEFAULT_PICK, FORM_DEFAULT_PICK),
                    _ => {}
                }
            }
            let list = d.select_selectedness(s, &options);
            let each: Vec<bool> = options.iter().map(|&o| d.option_selectedness(o)).collect();
            assert_eq!(each, list, "{html}");
            assert!(options.iter().enumerate().all(|(i, &o)| d.option_index(o) == i), "{html}");
            if list.contains(&true) { picked += 1 } else { none += 1 }
            assert!(d.option_selectedness(by_id(&d, "out")));
        }
        assert!(picked > 1000 && none > 300, "{picked} {none}");
    }

    // A caller that has a select's options already is given the select and what is around it only.
    #[test]
    fn form_state_dependents_without_options() {
        let mut d = Dom::parse("<!doctype html><body><form id=f><select id=s><option id=a>a<option id=b>b</select></form></body>");
        let (f, s, a, b) = (by_id(&d, "f"), by_id(&d, "s"), by_id(&d, "a"), by_id(&d, "b"));
        let fresh = d.create_element("option");
        let sorted = |mut v: Vec<NodeId>| {
            v.sort();
            v
        };
        assert_eq!(sorted(d.form_state_dependents(fresh, s, None, |_| true, |_, _| true)), sorted(vec![fresh, s, a, b, f]));
        assert_eq!(sorted(d.form_state_dependents(fresh, s, None, |_| false, |_, _| true)), sorted(vec![fresh, s, f]));
        // the option that leaves is always given: it may be put into another select
        assert_eq!(sorted(d.form_state_dependents(a, s, None, |_| false, |_, _| true)), sorted(vec![a, s, f]));
    }

    /// After any run of changes, a radio's state from the groups kept is that from groups found anew.
    #[test]
    fn radio_groups_kept_agree() {
        let mut d = Dom::parse("<!doctype html><body><form id=f><p></p></form><form id=g></form><div></div></body>");
        let mut seed = 7u32;
        let mut rand = move |n: usize| {
            seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
            (seed >> 16) as usize % n
        };
        let mut places = vec![by_id(&d, "f"), by_id(&d, "g"), body(&d), d.create_element("div")];
        let p = d.node(places[0]).first_child;
        places.push(p);
        let radios: Vec<NodeId> = (0..12)
            .map(|_| {
                let e = d.create_element("input");
                d.set_attribute(e, "type", "radio");
                e
            })
            .collect();
        let values = [("type", "Radio"), ("type", "text"), ("name", "a"), ("name", "b"), ("name", ""), ("form", "f"), ("form", "g"), ("required", ""), ("checked", ""), ("disabled", ""), ("id", "g")];
        let (mut missing, mut checked) = (0, 0);
        for step in 0..6000 {
            let e = radios[rand(radios.len())];
            let (name, value) = values[rand(values.len())];
            match rand(9) {
                0 | 1 => d.append(e, places[rand(places.len())]),
                2 => d.detach(e),
                3 => d.remove_attribute(e, name),
                4 => drop(d.remove_attribute_ns(e, "", name)),
                5 => assert!(d.set_attribute_ns(e, "", None, name, value)),
                6 => d.set_form_state(e, FORM_CHECKED_SET | FORM_CHECKED, [0, FORM_CHECKED_SET, FORM_CHECKED_SET | FORM_CHECKED][rand(3)]),
                7 if rand(4) == 0 => d.set_attribute(places[rand(2)], "id", ["f", "g", "x"][rand(3)]),
                7 if rand(4) == 0 => d.append(p, places[rand(4)]),
                _ => d.set_attribute(e, name, value),
            }
            let fresh = d.clone();
            for &r in &radios {
                assert_eq!(d.form_selector_state(r), fresh.form_selector_state(r), "step {step}");
                assert_eq!(d.value_missing(r), fresh.value_missing(r), "step {step}");
                missing += d.value_missing(r) as u32;
                checked += (d.is_radio(r) && d.radio_group(r).checked) as u32;
            }
        }
        assert!(missing > 1000 && checked > 1000, "{missing} {checked}");
        // an attribute that no group follows keeps them
        d.form_selector_state(radios[0]);
        d.set_attribute(radios[0], "name", "a");
        d.set_attribute(radios[0], "type", "radio");
        d.form_selector_state(radios[0]);
        d.set_attribute(radios[0], "disabled", "");
        assert!(!d.radio_groups_are_dropped());
        d.set_attribute(radios[0], "required", "");
        assert!(d.radio_groups_are_dropped());
    }

    #[test]
    fn form_selector_states() {
        let mut d = Dom::parse(concat!(
            "<!doctype html><body><form id=f><fieldset id=fs><input id=t required></fieldset>",
            "<input type=checkbox id=c required><input type=radio name=r id=r1 required><input type=radio name=r id=r2></form>",
            "<input id=o form=f required value=x><select id=s required><option id=p value=''>pick</option><option id=q>q</option></select>",
            "<textarea id=ta required placeholder=say>hi</textarea><datalist><input id=dl required></datalist>",
            "<input id=ro required readonly><input id=h type=hidden required><progress id=pr></progress></body>"
        ));
        let id = |d: &Dom, s: &str| by_id(d, s);
        let (f, fs, t, c, r1, r2) = (id(&d, "f"), id(&d, "fs"), id(&d, "t"), id(&d, "c"), id(&d, "r1"), id(&d, "r2"));
        let st = |d: &Dom, e: NodeId| d.form_selector_state(e);
        assert_eq!(st(&d, t), FormSelectorState { valid: Some(false), required: Some(true), ..Default::default() });
        assert_eq!((st(&d, fs).valid, st(&d, f).valid), (Some(false), Some(false)));
        // barred: in a datalist, readonly, hidden; valueMissing is still worked out (as in Gecko)
        // for the datalist's, not for the readonly text field
        assert_eq!((st(&d, id(&d, "dl")).valid, d.value_missing(id(&d, "dl"))), (None, true));
        assert_eq!((st(&d, id(&d, "ro")).valid, d.value_missing(id(&d, "ro"))), (None, false));
        assert_eq!(st(&d, id(&d, "h")), FormSelectorState::default());
        assert!(st(&d, id(&d, "pr")).indeterminate);
        // the radio group: required by r1, none checked
        assert!(st(&d, r2).indeterminate && st(&d, r2).valid == Some(false) && st(&d, r2).required == Some(false));
        // the placeholder label option is selected by default: missing
        let (s_, p, q) = (id(&d, "s"), id(&d, "p"), id(&d, "q"));
        assert!(d.value_missing(s_) && st(&d, p).checked && !st(&d, q).checked);
        // a textarea's text is its value until it is dirty
        let ta = id(&d, "ta");
        assert_eq!((st(&d, ta).valid, st(&d, ta).placeholder_shown), (Some(true), false));
        // what script sets
        d.set_form_state(t, FORM_VALUE_DIRTY | FORM_VALUE_EMPTY, FORM_VALUE_DIRTY);
        assert_eq!((st(&d, t).valid, st(&d, fs).valid), (Some(true), Some(true)));
        d.set_form_state(c, FORM_CHECKED_SET | FORM_CHECKED, FORM_CHECKED_SET | FORM_CHECKED);
        d.set_form_state(r2, FORM_CHECKED_SET | FORM_CHECKED, FORM_CHECKED_SET | FORM_CHECKED);
        assert!(st(&d, c).checked && !st(&d, r1).indeterminate && st(&d, r1).valid == Some(true));
        assert_eq!(st(&d, f).valid, Some(true), "every control the form owns, the form attribute's too");
        d.set_form_state(id(&d, "o"), FORM_CUSTOM_ERROR, FORM_CUSTOM_ERROR);
        assert_eq!((st(&d, f).valid, st(&d, fs).valid), (Some(false), Some(true)));
        d.set_form_state(q, FORM_SELECTED_SET | FORM_SELECTED, FORM_SELECTED_SET | FORM_SELECTED);
        assert!(!d.value_missing(s_) && st(&d, q).checked && !st(&d, p).checked);
        d.set_form_state(ta, FORM_VALUE_DIRTY | FORM_VALUE_EMPTY, FORM_VALUE_DIRTY | FORM_VALUE_EMPTY);
        assert_eq!((st(&d, ta).valid, st(&d, ta).placeholder_shown), (Some(false), true));
        // a disabled fieldset bars what is in it
        d.set_form_state(t, FORM_VALUE_DIRTY | FORM_VALUE_EMPTY, FORM_VALUE_DIRTY | FORM_VALUE_EMPTY);
        d.set_attribute(fs, "disabled", "");
        assert_eq!((st(&d, t).valid, st(&d, fs).valid), (None, Some(true)));
        // the elements a change can alter: an attribute of a radio reaches its group and form; an
        // insertion under the fieldset its fieldset and form; a text change in the page nothing
        let deps = d.form_state_dependents(r1, f, Some(("checked", Some(""))), |_| true, |_, _| true);
        assert!([r1, r2, f].iter().all(|e| deps.contains(e)));
        // only a change that a radio group's state follows, of an input that is or becomes a radio, reaches
        // the others of its name (task bd194)
        for (e, attr, reaches) in [
            (r1, ("required", None), true), (r1, ("type", Some("text")), true), (r1, ("name", Some("n")), true), (r1, ("form", Some("x")), true),
            (r1, ("", None), true), (r1, ("disabled", Some("")), false), (r1, ("title", Some("a")), false),
            (t, ("type", Some("RADIO")), false), (t, ("name", Some("r")), false),
        ] {
            let deps = d.form_state_dependents(e, d.node(e).parent, Some(attr), |_| true, |_, _| true);
            assert_eq!(deps.contains(&r2), reaches, "{attr:?}");
        }
        d.set_attribute(t, "name", "r");
        assert!(d.form_state_dependents(t, fs, Some(("type", Some("RADIO"))), |_| true, |_, _| true).contains(&r2));
        assert!(!d.form_state_dependents(t, fs, Some(("required", None)), |_| true, |_, _| true).contains(&r2));
        assert!(d.form_state_dependents(f, body(&d), Some(("id", None)), |_| true, |_, _| true).contains(&id(&d, "o")));
        // the form that a new form attribute names gets the control
        let other = d.create_element("form");
        d.set_attribute(other, "id", "g");
        let end = body(&d);
        d.insert_child(end, other, NONE);
        assert!(d.form_state_dependents(t, fs, Some(("form", Some("g"))), |_| true, |_, _| true).contains(&other));
        let fresh = d.create_element("input");
        let deps = d.form_state_dependents(fresh, fs, None, |_| true, |_, _| true);
        assert!(deps.contains(&fs) && deps.contains(&f) && deps.contains(&fresh));
        let text = d.create_text("x");
        assert!(d.form_state_dependents(text, body(&d), None, |_| true, |_, _| true).is_empty());
        assert!(d.form_state_dependents(text, ta, None, |_| true, |_, _| true).contains(&ta));
        // saved with the page; a bit outside FORM_STATE_ALL is refused
        let back = Dom::from_bytes(&d.to_bytes()).expect("restores");
        assert_eq!(back.form_state, d.form_state);
        assert_eq!(back.form_selector_state(q), st(&d, q));
        let mut bytes = d.to_bytes();
        let n = bytes.len();
        bytes[n - 4..].copy_from_slice(&(1u32 << 12).to_le_bytes());
        assert!(Dom::from_bytes(&bytes).is_none());
    }

    // task af346 (B459): the images' states are saved with the page; an unknown status is refused
    #[test]
    fn image_states_are_saved() {
        let mut d = Dom::parse("<img><img><img><img>");
        let imgs: Vec<NodeId> = (0..d.nodes.len() as NodeId).filter(|&n| d.node(n).kind == Kind::Element && d.tag(n) == "img").collect();
        for (&e, s) in imgs.iter().zip([ImageState::Loading, ImageState::Broken, ImageState::Loading, ImageState::Loaded { width: 130, height: 108 }]) {
            assert!(d.set_image_state(e, Some(s)) && !d.set_image_state(e, Some(s)));
        }
        assert!(d.set_image_state(imgs[0], None) && !d.set_image_state(imgs[0], None));
        let mut bytes = d.to_bytes();
        let back = Dom::from_bytes(&bytes).expect("restores");
        assert_eq!((back.image_states.len(), &back.image_states), (3, &d.image_states));
        // (the last image's status, before its size and the counts of the parser's form owners, the custom states and the languages)
        let status = bytes.len() - 24;
        bytes[status..status + 4].copy_from_slice(&9u32.to_le_bytes());
        assert!(Dom::from_bytes(&bytes).is_none());
    }

    // task 299d9: an attribute's namespace and prefix (the parser's and a script's), the first by
    // qualified name, a copy into another arena, the save format and the target element
    #[test]
    fn attribute_namespaces_and_prefixes() {
        let mut d = Dom::parse("<!doctype html><body><svg><a xlink:href=u></a></svg><p></p></body>");
        let b = body(&d);
        let a = d.node(d.node(b).first_child).first_child;
        let p = d.node(b).last_child;
        assert_eq!(d.attribute_names(a), ["xlink:href"]);
        assert_eq!(d.attribute_at(a, 0), Some(("http://www.w3.org/1999/xlink", Some("xlink"), "href", "u")));
        assert!(d.set_attribute_ns(p, "http://example.org/", Some("e"), "x", "1"));
        d.set_attribute(p, "x", "2");
        // the same namespace and local name: the value changes, the first prefix stays
        assert!(d.set_attribute_ns(p, "http://example.org/", Some("f"), "x", "3"));
        assert_eq!(d.attribute_names(p), ["e:x", "x"]);
        assert_eq!(d.get_attribute_ns(p, "http://example.org/", "x"), Some("3"));
        assert_eq!(d.get_attribute_ns(p, "", "x"), Some("2"));
        assert_eq!(d.get_attribute(p, "e:x"), Some("3"));
        d.set_target_element(DOCUMENT, p);
        let mut other = Dom::new();
        let copy = other.build(&d.snapshot(p, false), &mut Vec::new());
        assert_eq!(other.attribute_at(copy, 0), Some(("http://example.org/", Some("e"), "x", "3")));
        let back = Dom::from_bytes(&d.to_bytes()).expect("restores");
        assert_eq!(back.attribute_names(p), ["e:x", "x"]);
        assert_eq!(back.attribute_at(a, 0), d.attribute_at(a, 0));
        assert_eq!(back.target_element(DOCUMENT), p);
        assert_eq!(d.remove_attribute_ns(p, "http://example.org/", "x").as_deref(), Some("e:x"));
        assert_eq!(d.attribute_names(p), ["x"]);
    }

    #[test]
    fn element_namespaces_and_prefixes() {
        let mut d = Dom::parse("<!doctype html><body><svg></svg></body>");
        let b = body(&d);
        let svg = d.node(b).first_child;
        assert_eq!((d.namespace_uri(d.node(svg).ns), d.element_prefix(svg)), ("http://www.w3.org/2000/svg", None));
        let x = d.create_element_qualified("http://example.org/", Some("e"), "Abc");
        let none = d.create_element_qualified("", None, "div");
        let h = d.create_element_qualified("http://www.w3.org/1999/xhtml", Some("h"), "p");
        assert_eq!(d.namespace_uri(d.node(x).ns), "http://example.org/");
        assert_eq!((d.element_prefix(x), d.tag(x), &*d.qualified_name(x)), (Some("e"), "Abc", "e:Abc"));
        assert_eq!((d.node(none).ns, d.element_prefix(none)), (0, None));
        assert_eq!((d.node(h).ns, &*d.qualified_name(h)), (NS_HTML, "h:p"));
        // the element and an attribute share the namespace number and the prefix table
        assert!(d.set_attribute_ns(x, "http://example.org/", Some("e"), "y", "1"));
        assert_eq!((d.namespaces.len(), d.prefixes.len()), (1, 2));
        d.insert_child(b, x, NONE);
        let copy = d.clone_node(x, true);
        assert_eq!((&*d.qualified_name(copy), d.node(copy).ns), ("e:Abc", d.node(x).ns));
        let mut other = Dom::new();
        let moved = other.build(&d.snapshot(x, true), &mut Vec::new());
        assert_eq!((other.namespace_uri(other.node(moved).ns), &*other.qualified_name(moved)), ("http://example.org/", "e:Abc"));
        let back = Dom::from_bytes(&d.to_bytes()).expect("restores");
        assert_eq!((back.namespace_uri(back.node(x).ns), &*back.qualified_name(x)), ("http://example.org/", "e:Abc"));
        assert_eq!((&*back.qualified_name(h), back.element_prefix(none)), ("h:p", None));
        // an element prefix past the table, and an element namespace past it, are refused (the
        // last element prefix pair's prefix, before the doctype id count)
        let mut bytes = d.to_bytes();
        let n = bytes.len();
        bytes[n - 8..n - 4].copy_from_slice(&9u32.to_le_bytes());
        assert!(Dom::from_bytes(&bytes).is_none());
    }

    #[test]
    fn character_data_kinds_doctypes_and_documents() {
        let mut d = Dom::parse("<!DOCTYPE html PUBLIC \"-//W3C//DTD HTML 4.01//EN\" \"http://www.w3.org/TR/html4/strict.dtd\"><p>x</p>");
        let parsed = d.node(DOCUMENT).first_child;
        assert_eq!(d.doctype_ids(parsed), ("-//W3C//DTD HTML 4.01//EN", "http://www.w3.org/TR/html4/strict.dtd"));
        // a ProcessingInstruction is a comment node with its target, a CDATASection a text node
        let pi = d.create_processing_instruction("xml-stylesheet", "href=a");
        let cdata = d.create_cdata_section("a<b");
        assert_eq!((d.node(pi).kind, d.node(pi).flags, d.tag(pi), d.text_of(pi)), (Kind::Comment, COMMENT_PI, "xml-stylesheet", "href=a"));
        assert_eq!((d.node(cdata).kind, d.node(cdata).flags, d.text_content(cdata).as_str()), (Kind::Text, TEXT_CDATA, "a<b"));
        // an XML document with a doctype, an element and both nodes; its copy keeps every kind
        let doc = d.create_document(DOC_XML | CT_SVG | DOC_XML_INTERFACE | DOC_ABOUT_BLANK);
        assert!(!d.is_html_document(doc) && d.is_html_document(DOCUMENT));
        assert_eq!((d.content_type(doc), d.content_type(DOCUMENT)), ("image/svg+xml", "text/html"));
        let doctype = d.create_doctype("svg", "", "sys");
        let root = d.create_element_qualified("http://www.w3.org/2000/svg", None, "svg");
        for (parent, child) in [(doc, doctype), (doc, root), (root, pi), (root, cdata)] {
            d.insert_child(parent, child, NONE);
        }
        let copy = d.clone_node(doc, true);
        assert_eq!((d.node(copy).kind, d.node(copy).flags), (Kind::Document, d.node(doc).flags));
        let kids: Vec<_> = d.children(copy).collect();
        assert_eq!((d.node(kids[0]).kind, d.tag(kids[0]), d.doctype_ids(kids[0])), (Kind::Doctype, "svg", ("", "sys")));
        let inner: Vec<_> = d.children(kids[1]).collect();
        assert_eq!((d.node(inner[0]).flags, d.tag(inner[0]), d.node(inner[1]).flags), (COMMENT_PI, "xml-stylesheet", TEXT_CDATA));
        assert!(d.children(copy).chain(inner.iter().copied()).all(|n| d.node_document(n) == copy));
        // a doctype alone clones as a doctype, not a fragment
        let dt = d.clone_node(doctype, false);
        assert_eq!((d.node(dt).kind, d.doctype_ids(dt)), (Kind::Doctype, ("", "sys")));
        // MRTDOM09 keeps the ids, the marks and the document's flags
        let back = Dom::from_bytes(&d.to_bytes()).expect("restores");
        assert_eq!((back.doctype_ids(parsed).1, back.doctype_ids(doctype).1), ("http://www.w3.org/TR/html4/strict.dtd", "sys"));
        assert_eq!((back.node(pi).flags, back.tag(pi), back.node(cdata).flags, back.content_type(doc)), (COMMENT_PI, "xml-stylesheet", TEXT_CDATA, "image/svg+xml"));
        // ids saved for a node that is not a doctype are refused
        let mut bytes = d.to_bytes();
        let at = bytes.windows(4).rposition(|w| w == doctype.to_le_bytes()).unwrap();
        bytes[at..at + 4].copy_from_slice(&root.to_le_bytes());
        assert!(Dom::from_bytes(&bytes).is_none());
    }

    #[test]
    fn custom_states_are_saved_and_not_cloned() {
        let mut d = Dom::parse("<x-a></x-a><p>x</p>");
        let e = (0..d.nodes.len() as NodeId).find(|&n| d.node(n).kind == Kind::Element && d.tag(n) == "x-a").unwrap();
        for name in ["on", "Größe", "on"] {
            d.set_custom_state(e, name, true);
        }
        assert_eq!(d.custom_states(e), ["on".into(), "Größe".into()] as [Box<str>; 2]);
        let copy = d.clone_node(e, true);
        assert!(d.custom_states(copy).is_empty());
        let back = Dom::from_bytes(&d.to_bytes()).expect("restores");
        assert_eq!(back.custom_states, d.custom_states);
        d.set_custom_state(e, "off", false);
        d.set_custom_state(e, "on", false);
        assert_eq!(d.custom_states(e).len(), 1);
        d.set_custom_state(e, "Größe", false);
        assert!(d.custom_states.is_empty());
    }

    #[test]
    fn shown_elements_are_saved_and_not_cloned() {
        let mut d = Dom::parse("<div><p popover>x</p></div><dialog></dialog>");
        let find = |d: &Dom, tag: &str| (0..d.nodes.len() as NodeId).find(|&n| d.node(n).kind == Kind::Element && d.tag(n) == tag).unwrap();
        let (div, p, dialog) = (find(&d, "div"), find(&d, "p"), find(&d, "dialog"));
        let root = d.attach_shadow(div, 0).unwrap();
        d.set_form_state(p, FORM_STATE_ALL, FORM_SHOWN | FORM_POPOVER_OPEN);
        assert!(d.shown_within(p) && d.shown_within(div) && !d.shown_within(dialog) && !d.shown_within(root));
        d.insert_child(root, p, NONE);
        assert!(d.shown_within(root) && d.shown_within(div));
        // (one that no longer matches :popover-open is listed until it is hidden)
        d.set_form_state(p, FORM_POPOVER_OPEN, 0);
        assert!(d.shown_within(p));
        let copy = d.clone_node(p, true);
        assert!(!d.shown_within(copy));
        assert_eq!(Dom::from_bytes(&d.to_bytes()).expect("restores").shown_elements, [p]);
        // in the order they were shown, one shown again last
        for (shown, order) in [(dialog, vec![p, dialog]), (div, vec![p, dialog, div]), (p, vec![dialog, div, p])] {
            d.set_form_state(shown, FORM_SHOWN, 0);
            d.set_form_state(shown, FORM_SHOWN, FORM_SHOWN);
            assert_eq!(d.shown_elements, order);
            assert_eq!(Dom::from_bytes(&d.to_bytes()).expect("restores").shown_elements, order);
        }
        d.set_form_state(div, FORM_SHOWN, 0);
        d.set_form_state(dialog, FORM_SHOWN, 0);
        d.set_form_state(p, FORM_SHOWN, 0);
        assert!(d.shown_elements.is_empty() && d.form_state.is_empty());
    }

    #[test]
    fn open_dialogs_and_the_topmost_modal() {
        let mut d = Dom::parse("<dialog open></dialog><dialog></dialog><p open></p><template><dialog open></dialog></template>");
        let dialogs: Vec<_> = (0..d.nodes.len() as NodeId).filter(|&id| d.node(id).kind == Kind::Element && d.tag(id) == "dialog").collect();
        let (open, closed) = (dialogs[0], dialogs[1]);
        assert_eq!(d.unlisted_open_dialogs(DOCUMENT), [open]);
        d.set_form_state(open, FORM_OPEN_DIALOG, FORM_OPEN_DIALOG);
        assert!(d.unlisted_open_dialogs(DOCUMENT).is_empty() && d.shown_within(open) && !d.shown_within(closed));
        assert_eq!(Dom::from_bytes(&d.to_bytes()).expect("restores").open_dialogs, [open]);
        assert_eq!(d.topmost_modal(DOCUMENT), NONE);
        for e in [open, closed] {
            d.set_form_state(e, FORM_SHOWN | FORM_MODAL, FORM_SHOWN | FORM_MODAL);
            assert_eq!(d.topmost_modal(DOCUMENT), e);
        }
        d.set_form_state(closed, FORM_SHOWN | FORM_MODAL, 0);
        assert_eq!(d.topmost_modal(DOCUMENT), open);
        d.set_form_state(open, FORM_STATE_ALL, 0);
        assert!(d.open_dialogs.is_empty() && !d.shown_within(open));
    }

    #[test]
    fn a_control_s_state_is_cloned() {
        let mut d = Dom::parse("<template><input></template><p><input><input type=checkbox><option></option></p>");
        let find = |d: &Dom, tag: &str| (0..d.nodes.len() as NodeId).filter(|&n| d.node(n).kind == Kind::Element && d.tag(n) == tag).collect::<Vec<_>>();
        let (inputs, p, template, option) = (find(&d, "input"), find(&d, "p")[0], find(&d, "template")[0], find(&d, "option")[0]);
        d.set_form_state(inputs[0], FORM_VALUE_DIRTY, FORM_VALUE_DIRTY);
        d.set_form_state(inputs[1], FORM_STATE_ALL, FORM_VALUE_DIRTY | FORM_VALUE_EMPTY | FORM_CUSTOM_ERROR | FORM_TEXT_EDITOR);
        d.set_form_state(inputs[2], FORM_STATE_ALL, FORM_CHECKED_SET | FORM_CHECKED | FORM_INDETERMINATE);
        d.set_form_state(option, FORM_STATE_ALL, FORM_SELECTED_SET | FORM_SELECTED);
        assert_eq!(Dom::from_bytes(&d.to_bytes()).expect("restores").form_state, d.form_state);
        let (copy, values) = d.clone_node_with_values(p, true);
        let copies: Vec<_> = d.children(copy).collect();
        assert_eq!(values, [(inputs[1], copies[0])]);
        assert_eq!(copies.iter().map(|&c| d.form_state(c)).collect::<Vec<_>>(),
            [FORM_VALUE_DIRTY | FORM_VALUE_EMPTY, FORM_CHECKED_SET | FORM_CHECKED | FORM_INDETERMINATE, 0]);
        // a template's contents with it, only in a deep copy
        let (copy, values) = d.clone_node_with_values(template, true);
        let inside = d.children(d.template_contents[&copy]).next().unwrap();
        assert_eq!(values, [(inputs[0], inside)]);
        assert!(d.clone_node_with_values(template, false).1.is_empty());
    }

    #[test]
    fn script_started_flag_is_cloned_and_saved() {
        let mut d = Dom::parse("<div><script>1</script><script>2</script></div>");
        let body = d.children(DOCUMENT).find(|&c| d.node(c).kind == Kind::Element).unwrap();
        let body = d.children(body).last().unwrap();
        let div = d.children(body).next().unwrap();
        let scripts: Vec<_> = d.children(div).collect();
        d.set_script_started(scripts[0]);
        d.set_ce_state(scripts[0], CE_UNCUSTOMIZED);
        assert_ne!(d.node(scripts[0]).flags & EL_SCRIPT_STARTED, 0, "the custom element state keeps it");
        // a deep copy keeps each script's flag, a shallow copy of a script keeps its own
        let copy = d.clone_node(div, true);
        let copied: Vec<_> = d.children(copy).collect();
        assert_eq!((d.node(copied[0]).flags & EL_SCRIPT_STARTED, d.node(copied[1]).flags & EL_SCRIPT_STARTED), (EL_SCRIPT_STARTED, 0));
        let alone = d.clone_node(scripts[0], false);
        assert_ne!(d.node(alone).flags & EL_SCRIPT_STARTED, 0);
        // saved with the node
        let back = Dom::from_bytes(&d.to_bytes()).expect("restores");
        assert_ne!(back.node(copied[0]).flags & EL_SCRIPT_STARTED, 0);
        assert_eq!(back.node(copied[1]).flags & EL_SCRIPT_STARTED, 0);
    }

    #[test]
    fn node_documents_adopt_and_save() {
        let mut d = Dom::parse("<p>x</p>");
        let other = d.create_html_document(None);
        let html = d.children(other).find(|&c| d.node(c).kind == Kind::Element).unwrap();
        assert_eq!(d.node_document(html), other);
        // made by the other document, then moved into the page's
        let el = d.create_element("div");
        d.set_node_document(el, other);
        let t = d.create_text("t");
        d.insert_child(el, t, NONE);
        assert_eq!(d.node_document(t), other);
        let body = d.children(DOCUMENT).find(|&c| d.node(c).kind == Kind::Element).unwrap();
        d.insert_child(body, el, NONE);
        assert_eq!((d.node_document(el), d.node_document(t)), (DOCUMENT, DOCUMENT));
        let copy = d.clone_node(html, true);
        assert_eq!(d.node_document(copy), other);
        let back = Dom::from_bytes(&d.to_bytes()).unwrap();
        assert_eq!(back.node_document(html), other);
        assert_eq!(back.node_document(copy), other);
        assert_eq!(back.node_document(el), DOCUMENT);
    }

    #[test]
    fn template_contents_owner_documents() {
        // parsed: the contents, nested ones too, are in one inert document of the page's
        let mut d = Dom::parse("<body><template><p>a<template><i>b</i></template></p></template></body>");
        let owner = *d.template_owners.get(&DOCUMENT).unwrap();
        assert_ne!(owner, DOCUMENT);
        assert_eq!(d.template_owners.get(&owner), Some(&owner));
        assert_eq!(d.template_owner_host(owner), Some(DOCUMENT));
        let t = (0..d.nodes.len() as NodeId).find(|&n| d.node(n).kind == Kind::Element && d.tag(n) == "template").unwrap();
        assert_eq!(d.node_document(t), DOCUMENT);
        let contents = d.template_contents[&t];
        assert_eq!(d.node_document(contents), owner);
        let p = d.node(contents).first_child;
        let inner = d.node(p).last_child;
        assert_eq!((d.node_document(p), d.node_document(d.node(p).first_child), d.node_document(inner)), (owner, owner, owner));
        let i = d.node(d.template_contents[&inner]).first_child;
        assert_eq!((d.node_document(d.template_contents[&inner]), d.node_document(i)), (owner, owner));
        // made by a script of another document: in that document's own owner, an HTML one
        let other = d.create_html_document(None);
        let made = d.create_element("template");
        assert_eq!(d.node_document(d.template_contents[&made]), owner);
        d.set_new_node_document(made, other);
        let other_owner = d.template_contents_owner(other);
        assert_ne!(other_owner, owner);
        assert!(d.is_html_document(other_owner));
        assert_eq!(d.node_document(d.template_contents[&made]), other_owner);
        // a copy in the other document: its contents copied into that document's owner
        let copy = d.clone_node(t, true);
        let body = d.node(t).parent;
        d.adopt(copy, other);
        assert_eq!(d.node_document(d.template_contents[&copy]), owner, "adopting leaves the contents (Gecko)");
        let imported = d.clone_node(t, true);
        d.place_in(imported, other);
        let ic = d.template_contents[&imported];
        assert_eq!((d.node_document(imported), d.node_document(ic), d.node_document(d.node(ic).first_child)), (other, other_owner, other_owner));
        // inserting a template's contents moves their children, the fragment keeps its document
        let frag = d.template_contents[&t];
        let first = d.node(frag).first_child;
        d.insert_child(body, first, NONE);
        assert_eq!((d.node_document(first), d.node_document(frag)), (DOCUMENT, owner));
        // an XML document's owner is an XML document
        let xml = d.create_document(DOC_XML | CT_XML);
        let xml_owner = d.template_contents_owner(xml);
        assert!(!d.is_html_document(xml_owner));
        // innerHTML in the page: templates' contents in the page's owner
        let f = d.parse_fragment("<template><b></b></template>", body);
        let ft = d.node(f).first_child;
        assert_eq!(d.node_document(d.node(d.template_contents[&ft]).first_child), owner);
        // kept through a save
        let back = Dom::from_bytes(&d.to_bytes()).unwrap();
        assert_eq!(back.template_owners, d.template_owners);
        assert_eq!(back.node_document(i), owner);
        // a saved owner that is not its own owner is refused
        let mut bad = d.clone();
        bad.template_owners.insert(owner, DOCUMENT);
        assert!(Dom::from_bytes(&bad.to_bytes()).is_none());
    }

    #[test]
    fn save_and_restore_adopted_sheets() {
        let mut d = Dom::parse("<!doctype html><body><div><template shadowrootmode=open></template></div></body>");
        let root = *d.shadow_roots.values().next().unwrap();
        let a = d.new_constructed_sheet("p { color: red }");
        let b = d.new_constructed_sheet_with("", "print", true);
        d.set_constructed_sheet(b, ":host { display: block }");
        d.set_adopted_sheets(DOCUMENT, &[a]);
        d.set_adopted_sheets(root, &[a, b, 99]);
        assert_eq!(d.adopted_sheets(root), &[a, b]);
        let back = Dom::from_bytes(&d.to_bytes()).expect("restores");
        assert_eq!(back.constructed_sheets, vec![
            ConstructedSheet { text: "p { color: red }".into(), ops: vec![], media: "".into(), disabled: false },
            ConstructedSheet { text: ":host { display: block }".into(), ops: vec![], media: "print".into(), disabled: true },
        ]);
        assert_eq!(back.adopted_sheets, d.adopted_sheets);
        // an adopter that is not a document or a shadow root is refused
        let mut bad = d.clone();
        bad.adopted_sheets.insert(2, vec![a]);
        assert!(Dom::from_bytes(&bad.to_bytes()).is_none());
        d.set_adopted_sheets(root, &[]);
        assert!(d.adopted_sheets(root).is_empty());
    }

    #[test]
    fn save_and_restore_rule_declarations() {
        let mut dom = Dom::parse("<!doctype html><style id=s>p { color: red }</style>");
        let style = by_id(&dom, "s");
        let op = RuleOp::Declaration(Box::new(DeclarationOp {
            path: vec![1, 0], kind: 2, name: "color".into(), value: "blue".into(), important: true,
        }));
        dom.push_owner_sheet_op(style, None, op.clone());
        let constructed = dom.new_constructed_sheet("@media all { p {} }");
        dom.push_constructed_sheet_op(constructed, op.clone());
        let restored = Dom::from_bytes(&dom.to_bytes()).expect("restores declaration operations");
        assert_eq!(restored.owner_sheet(style).unwrap().ops, vec![op.clone()]);
        assert_eq!(restored.constructed_sheets[constructed as usize].ops, vec![op]);
    }

    #[test]
    fn save_and_restore_owner_sheets() {
        let mut d = Dom::parse("<!doctype html><head><style id=s>p { color: red }</style><style id=t></style><link id=l></head><body></body>");
        let (st, tt, lt) = (by_id(&d, "s"), by_id(&d, "t"), by_id(&d, "l"));
        d.push_owner_sheet_op(st, None, RuleOp::Insert(0, "b { color: blue }".into()));
        d.push_owner_sheet_op(st, None, RuleOp::Delete(1));
        d.set_owner_sheet_disabled(tt, true);
        // a link's text is kept with its first change only
        d.push_owner_sheet_op(lt, Some("i {}"), RuleOp::Insert(1, "u {}".into()));
        d.push_owner_sheet_op(lt, Some("other"), RuleOp::Delete(0));
        let c = d.new_constructed_sheet("a {}");
        d.push_constructed_sheet_op(c, RuleOp::Insert(1, "q {}".into()));
        let back = Dom::from_bytes(&d.to_bytes()).expect("restores");
        assert_eq!(back.owner_sheet(st).unwrap().ops, vec![RuleOp::Insert(0, "b { color: blue }".into()), RuleOp::Delete(1)]);
        assert_eq!(back.owner_sheet(st).unwrap().base, None);
        assert_eq!(back.owner_sheet(lt).unwrap().base.as_deref(), Some("i {}"));
        assert!(back.owner_sheet_disabled(tt) && !back.owner_sheet_disabled(st));
        assert_eq!(back.constructed_sheets[c as usize].ops, vec![RuleOp::Insert(1, "q {}".into())]);
        // replaceSync forgets the changes; enabling again leaves nothing to keep
        d.set_constructed_sheet(c, "z {}");
        assert!(d.constructed_sheets[c as usize].ops.is_empty());
        d.set_owner_sheet_disabled(tt, false);
        assert!(!d.owner_sheets.contains_key(&tt));
        assert!(d.drop_owner_sheet(st));
        assert!(d.owner_sheet(st).is_none());
        // an owner that is not an element is refused
        let mut bad = d.clone();
        bad.owner_sheets.insert(DOCUMENT, OwnerSheet::default());
        assert!(Dom::from_bytes(&bad.to_bytes()).is_none());
    }

    #[test]
    fn pi_pseudo_attributes() {
        let data = r#"href="data:text/css,&#x41;&amp;&apos;" type = 'text/css' media="&lt;x"#;
        assert_eq!(pi_pseudo_attribute(data, "href").as_deref(), Some("data:text/css,A&'"));
        assert_eq!(pi_pseudo_attribute(data, "type").as_deref(), Some("text/css"));
        assert_eq!(pi_pseudo_attribute(data, "media"), None);
        assert_eq!(pi_pseudo_attribute(r#"media="&#65;&lt;""#, "media").as_deref(), Some("A<"));
        assert_eq!(pi_pseudo_attribute(r#"a="<" media="x""#, "media").as_deref(), Some("x"));
        // not well-formed: a `<`, an unknown entity, a reference to a character XML has not
        for bad in [r#"media="<""#, r#"media="&nbsp;""#, r#"media="&#0;""#, r#"media="&#xD800;""#, r#"media="&amp""#] {
            assert_eq!(pi_pseudo_attribute(bad, "media"), None, "{bad}");
        }
        // the data stops being pairs before it
        assert_eq!(pi_pseudo_attribute(r#"junk media="x""#, "media"), None);
        let mut d = Dom::new();
        let pi = d.create_processing_instruction("xml-stylesheet", r#"href="a.css" media="print""#);
        let other = d.create_processing_instruction("other", r#"media="print""#);
        assert!(d.is_xml_stylesheet_pi(pi) && d.is_linked_sheet_owner(pi) && !d.is_linked_sheet_owner(other));
        assert_eq!(d.sheet_media(pi).as_deref(), Some("print"));
    }
}
