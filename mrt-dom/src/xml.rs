//! XML documents (XML 1.0 and Namespaces in XML 1.0), as Gecko builds them with expat
//! (`parser/htmlparser/nsExpatDriver.cpp`) and its content sink (`dom/xml/nsXMLContentSink.cpp`):
//! straight into the arena, at the page's scripts' pace for a loaded document.
//!
//! What it builds: elements with their namespace and prefix from the `xmlns` declarations in
//! scope, attributes with theirs, text, CDATA sections, comments, processing instructions and the
//! doctype with its public and system ids. Internal general entities declared in the internal
//! subset are replaced, markup included; nothing external is loaded (Gecko loads only a few known
//! DTDs of its own, none of which declares entities a test reads). A document that is not
//! well-formed is Gecko's error document (`nsXMLContentSink::ReportError`): its children replaced
//! by a `<parsererror>` whose text is expat's message, the location, line and column, with the
//! line itself and a caret under the column in a `<sourcetext>` child.

use crate::{Attr, Dom, NodeId, ParserObserver, DOCUMENT, NONE, NS_HTML, NS_SVG};
use std::collections::HashMap;

const XMLNS_URI: &str = "http://www.w3.org/2000/xmlns/";
const XML_URI: &str = "http://www.w3.org/XML/1998/namespace";
const PARSERERROR_NS: &str = "http://www.mozilla.org/newlayout/xml/parsererror.xml";
/// The most entity text one document may expand to (expat's amplification limit, roughly).
const MAX_EXPANSION: usize = 8 << 20;

/// An element still open: its node, where its children go (a template's contents for an XHTML
/// `<template>`), its qualified name and how many namespace bindings were in scope outside it.
struct Open {
    node: NodeId,
    into: NodeId,
    qname: String,
    outer_bindings: usize,
}

/// expat's message (Gecko's `xmlparser.properties`) and the byte offset in the source it is at.
struct XmlError {
    msg: String,
    at: usize,
}

type Res<T> = Result<T, XmlError>;

fn err<T>(msg: &str, at: usize) -> Res<T> {
    Err(XmlError { msg: msg.into(), at })
}

/// XML 1.0's `NameStartChar`.
fn is_name_start(c: char) -> bool {
    matches!(c, ':' | 'A'..='Z' | '_' | 'a'..='z' | '\u{C0}'..='\u{D6}' | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{2FF}'
        | '\u{370}'..='\u{37D}' | '\u{37F}'..='\u{1FFF}' | '\u{200C}'..='\u{200D}' | '\u{2070}'..='\u{218F}'
        | '\u{2C00}'..='\u{2FEF}' | '\u{3001}'..='\u{D7FF}' | '\u{F900}'..='\u{FDCF}' | '\u{FDF0}'..='\u{FFFD}'
        | '\u{10000}'..='\u{EFFFF}')
}

/// XML 1.0's `NameChar`.
fn is_name_char(c: char) -> bool {
    is_name_start(c) || matches!(c, '-' | '.' | '0'..='9' | '\u{B7}' | '\u{300}'..='\u{36F}' | '\u{203F}'..='\u{2040}')
}

/// XML 1.0's `Char` (a Rust string holds no surrogates).
fn is_xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..)
}

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n')
}

/// Whether `qname` is a namespace-well-formed qualified name: `local` or `prefix:local`, each an
/// NCName.
fn is_qname(qname: &str) -> bool {
    let mut parts = qname.split(':');
    let ok = |p: Option<&str>| p.is_some_and(|p| !p.is_empty() && p.chars().next().is_some_and(is_name_start));
    let (a, b) = (parts.next(), parts.next());
    parts.next().is_none() && ok(a) && (b.is_none() || ok(b))
}

/// A document's XML parse, resumable: `resume` parses until a script element is closed (when
/// scripting) or the end, as `DocumentParser` does for HTML.
pub struct XmlParser {
    /// The source with its line breaks normalized; internal entities are spliced into it.
    src: String,
    pos: usize,
    /// The first character that is not an XML `Char`: the source ends there for the tokenizer, and
    /// reaching it is "not well-formed".
    limit: usize,
    doc: NodeId,
    /// `DOC_*` flags given to the document on the first `resume`.
    doc_flags: u8,
    scripting: bool,
    url: String,
    open: Vec<Open>,
    /// Namespace bindings in scope, innermost last: (prefix, "" for the default; URI, "" for none).
    bindings: Vec<(String, String)>,
    /// The internal subset's general entities: name to replacement text, or None for an external one.
    entities: HashMap<String, Option<String>>,
    /// The entities being expanded, innermost last: (name, the offset their replacement ends at).
    expanding: Vec<(String, usize)>,
    expanded: usize,
    root: NodeId,
    has_doctype: bool,
    started: bool,
    done: bool,
    /// The document was not well-formed: it is the error document.
    failed: bool,
}

impl XmlParser {
    /// A parse of `src` into document `doc` (an empty one), which gets `doc_flags` (its `DOC_XML`
    /// and content type). `scripting`: stop after each XHTML or SVG `<script>` is closed, for a
    /// document whose scripts run. `url` is the document's, for the error document's text.
    pub fn new(src: &str, doc: NodeId, doc_flags: u8, scripting: bool, url: &str) -> XmlParser {
        let src = if src.contains('\r') { src.replace("\r\n", "\n").replace('\r', "\n") } else { src.to_string() };
        let limit = src.char_indices().find(|&(_, c)| !is_xml_char(c)).map_or(src.len(), |(i, _)| i);
        XmlParser {
            src,
            pos: 0,
            limit,
            doc,
            doc_flags,
            scripting,
            url: url.into(),
            open: Vec::new(),
            bindings: Vec::new(),
            entities: HashMap::new(),
            expanding: Vec::new(),
            expanded: 0,
            root: NONE,
            has_doctype: false,
            started: false,
            done: false,
            failed: false,
        }
    }

    pub fn is_done(&self) -> bool {
        self.done
    }

    /// Whether the document was not well-formed (and is now Gecko's error document).
    pub fn failed(&self) -> bool {
        self.failed
    }

    /// Parse on into `dom`, telling `observer` of each node inserted: the script element just
    /// closed (scripting only), or None once the document is parsed (or replaced by the error
    /// document).
    pub fn resume(&mut self, dom: &mut Dom, mut observer: Option<&mut dyn ParserObserver>) -> Option<NodeId> {
        if self.done {
            return None;
        }
        if !self.started {
            self.started = true;
            dom.nodes[self.doc as usize].flags |= self.doc_flags;
        }
        match self.run(dom, &mut observer) {
            Ok(Some(script)) => Some(script),
            Ok(None) => {
                self.done = true;
                None
            }
            Err(e) => {
                self.done = true;
                self.failed = true;
                self.error_document(dom, &mut observer, &e);
                None
            }
        }
    }

    fn insert(&self, dom: &mut Dom, observer: &mut Option<&mut dyn ParserObserver>, parent: NodeId, node: NodeId) {
        // made in its parent's document: the parsed document's, or its template contents owner's
        // inside a <template> (a template's own contents into that document's owner)
        let doc = dom.node_document(parent);
        dom.set_new_node_document(node, doc);
        dom.keep_color_scheme(node);
        dom.insert_child(parent, node, NONE);
        if let Some(o) = observer.as_deref_mut() {
            o.inserted(node);
        }
    }

    /// Insert text node `node` where content goes; the text of a `<style>` is also told as a text
    /// change, which reloads its sheet (the HTML parser appends to the style's text node the same
    /// way; Gecko's XML sink updates the sheet when the element is closed).
    fn insert_text(&self, dom: &mut Dom, observer: &mut Option<&mut dyn ParserObserver>, node: NodeId) {
        let parent = self.parent();
        self.insert(dom, observer, parent, node);
        if dom.node(parent).kind == crate::Kind::Element && dom.tag(parent) == "style" {
            if let Some(o) = observer.as_deref_mut() {
                o.text_changed(node);
            }
        }
    }

    /// Where content goes now: the innermost open element's children, or the document.
    fn parent(&self) -> NodeId {
        self.open.last().map_or(self.doc, |o| o.into)
    }

    /// The offset of `pat` at or after `from`, before the end the tokenizer sees; past it, the
    /// token is unclosed (`unclosed`), or not well-formed when an invalid character ends it.
    fn find(&self, pat: &str, from: usize, unclosed: &str, at: usize) -> Res<usize> {
        match self.src[from.min(self.limit)..self.limit].find(pat) {
            Some(i) => Ok(from + i),
            None if self.limit < self.src.len() => err("not well-formed", self.limit),
            None => err(unclosed, at),
        }
    }

    fn peek(&self) -> Option<u8> {
        (self.pos < self.limit).then(|| self.src.as_bytes()[self.pos])
    }

    fn starts_with(&self, s: &str) -> bool {
        self.src[self.pos..self.limit].starts_with(s)
    }

    fn skip_space(&mut self) -> bool {
        let start = self.pos;
        while self.peek().is_some_and(is_space) {
            self.pos += 1;
        }
        self.pos > start
    }

    /// An XML `Name` at the current position.
    fn name(&mut self) -> Res<String> {
        let rest = &self.src[self.pos..self.limit];
        let mut end = 0;
        for (i, c) in rest.char_indices() {
            if if i == 0 { is_name_start(c) } else { is_name_char(c) } {
                end = i + c.len_utf8();
            } else {
                break;
            }
        }
        if end == 0 {
            return self.not_well_formed();
        }
        let name = rest[..end].to_string();
        self.pos += end;
        Ok(name)
    }

    fn not_well_formed<T>(&self) -> Res<T> {
        if self.pos >= self.limit && self.limit == self.src.len() {
            return err("unclosed token", self.pos);
        }
        err("not well-formed", self.pos)
    }

    /// Replace the reference at `start..end` by `text`, which the tokenizer reads next.
    fn splice(&mut self, start: usize, end: usize, name: &str, text: &str) -> Res<()> {
        if self.expanding.iter().any(|(n, _)| n == name) {
            return err("recursive entity reference", start);
        }
        self.expanded += text.len();
        if self.expanded > MAX_EXPANSION {
            return err("out of memory", start);
        }
        let delta = text.len() as isize - (end - start) as isize;
        self.src.replace_range(start..end, text);
        let shift = |v: usize| (v as isize + delta) as usize;
        self.limit = shift(self.limit);
        for e in &mut self.expanding {
            e.1 = shift(e.1);
        }
        self.expanding.push((name.into(), start + text.len()));
        self.pos = start;
        Ok(())
    }

    /// Leave the entities whose replacement text the tokenizer has passed.
    fn pop_expanded(&mut self) {
        while self.expanding.last().is_some_and(|e| self.pos >= e.1) {
            self.expanding.pop();
        }
    }

    /// The character a reference `&#...;` names (the reference starts at `at`, `body` is between
    /// `&#` and `;`).
    fn char_ref(body: &str, at: usize) -> Res<char> {
        let cp = if let Some(hex) = body.strip_prefix('x') {
            (!hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit())).then(|| u32::from_str_radix(hex, 16).ok()).flatten()
        } else {
            (!body.is_empty() && body.bytes().all(|b| b.is_ascii_digit())).then(|| body.parse::<u32>().ok()).flatten()
        };
        match cp.and_then(char::from_u32) {
            Some(c) if is_xml_char(c) => Ok(c),
            _ => err("reference to invalid character number", at),
        }
    }

    /// The reference at the current position (`&`): a character, or the name of a general entity.
    fn reference(&mut self) -> Res<Result<char, String>> {
        let at = self.pos;
        self.pos += 1;
        if self.peek() == Some(b'#') {
            let end = self.find(";", self.pos, "unclosed token", at)?;
            let body = self.src[self.pos + 1..end].to_string();
            if body.is_empty() || !body.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return err("not well-formed", self.pos + 1 + body.bytes().position(|b| !b.is_ascii_alphanumeric()).unwrap_or(0));
            }
            self.pos = end + 1;
            return Self::char_ref(&body, at).map(Ok);
        }
        let name = self.name()?;
        if self.peek() != Some(b';') {
            return self.not_well_formed();
        }
        self.pos += 1;
        Ok(Err(name))
    }

    /// The replacement text of entity `name` referenced at `at`, None for a predefined one, whose
    /// character is the second value.
    fn entity(&self, name: &str, at: usize) -> Res<Result<String, char>> {
        let predefined = match name {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => None,
        };
        if let Some(c) = predefined {
            return Ok(Err(c));
        }
        match self.entities.get(name) {
            Some(Some(text)) => Ok(Ok(text.clone())),
            Some(None) => err("undefined entity", at),
            None => err("undefined entity", at),
        }
    }

    /// The document's parse, from where it stopped.
    fn run(&mut self, dom: &mut Dom, observer: &mut Option<&mut dyn ParserObserver>) -> Res<Option<NodeId>> {
        let mut text = String::new();
        loop {
            self.pop_expanded();
            let Some(b) = self.peek() else { break };
            if b != b'<' {
                if self.open.is_empty() {
                    self.document_text()?;
                    continue;
                }
                if b == b'&' {
                    let at = self.pos;
                    match self.reference()? {
                        Ok(c) => text.push(c),
                        Err(name) => match self.entity(&name, at)? {
                            Err(c) => text.push(c),
                            Ok(replacement) => {
                                let end = self.pos;
                                self.splice(at, end, &name, &replacement)?;
                            }
                        },
                    }
                    continue;
                }
                let run_end = self.src[self.pos..self.limit].find(['<', '&']).map_or(self.limit, |i| self.pos + i);
                let run = &self.src[self.pos..run_end];
                if let Some(i) = run.find("]]>") {
                    // (at its ">", as expat reports it)
                    return err("not well-formed", self.pos + i + 2);
                }
                text.push_str(run);
                self.pos = run_end;
                continue;
            }
            // markup: the text before it is one node
            if !text.is_empty() {
                let node = dom.create_text(&text);
                text.clear();
                self.insert_text(dom, observer, node);
            }
            if let Some(script) = self.markup(dom, observer)? {
                return Ok(Some(script));
            }
        }
        if !text.is_empty() {
            let node = dom.create_text(&text);
            self.insert_text(dom, observer, node);
        }
        if self.limit < self.src.len() {
            return err("not well-formed", self.limit);
        }
        if !self.open.is_empty() || self.root == NONE {
            return err("no root element found", self.src.len());
        }
        Ok(None)
    }

    /// Text outside the root element: white space only, else an error where expat reports it.
    fn document_text(&mut self) -> Res<()> {
        let at = self.pos;
        let end = self.src[at..self.limit].find('<').map_or(self.limit, |i| at + i);
        let run = &self.src[at..end];
        if let Some(i) = run.bytes().position(|b| !is_space(b)) {
            return if self.root != NONE { err("junk after document element", at + i) } else { err("not well-formed", end) };
        }
        self.pos = end;
        Ok(())
    }

    /// The markup at the current `<`: the script element it closed, if the parse stops for it.
    fn markup(&mut self, dom: &mut Dom, observer: &mut Option<&mut dyn ParserObserver>) -> Res<Option<NodeId>> {
        let at = self.pos;
        if self.starts_with("<!--") {
            let data = self.comment()?;
            let node = dom.create_comment(&data);
            self.insert(dom, observer, self.parent(), node);
        } else if self.starts_with("<![CDATA[") {
            if self.open.is_empty() {
                return err("syntax error", at);
            }
            let end = self.find("]]>", at + 9, "unclosed CDATA section", at)?;
            let node = dom.create_cdata_section(&self.src[at + 9..end].to_string());
            self.pos = end + 3;
            self.insert(dom, observer, self.parent(), node);
        } else if self.starts_with("<?") {
            if let Some((target, data)) = self.processing_instruction()? {
                let node = dom.create_processing_instruction(&target, &data);
                self.insert(dom, observer, self.parent(), node);
            }
        } else if self.starts_with("<!DOCTYPE") {
            if self.root != NONE || self.has_doctype {
                return err("syntax error", at);
            }
            let (name, public_id, system_id) = self.doctype()?;
            self.has_doctype = true;
            let node = dom.create_doctype(&name, &public_id, &system_id);
            self.insert(dom, observer, self.doc, node);
        } else if self.starts_with("</") {
            self.pos += 2;
            let qname = self.name()?;
            self.skip_space();
            if self.peek() != Some(b'>') {
                return self.not_well_formed();
            }
            self.pos += 1;
            let Some(top) = self.open.pop() else { return err("syntax error", at) };
            if top.qname != qname {
                return err(&format!("mismatched tag. Expected: </{}>.", top.qname), at + 2);
            }
            self.bindings.truncate(top.outer_bindings);
            if self.is_script(dom, top.node) {
                return Ok(Some(top.node));
            }
        } else if self.starts_with("<!") {
            return err("not well-formed", at + 1);
        } else {
            return self.start_tag(dom, observer);
        }
        Ok(None)
    }

    fn is_script(&self, dom: &Dom, node: NodeId) -> bool {
        self.scripting && matches!(dom.node(node).ns, NS_HTML | NS_SVG) && dom.tag(node) == "script"
    }

    /// A comment at `<!--`: its data.
    fn comment(&mut self) -> Res<String> {
        let at = self.pos;
        let end = self.find("--", at + 4, "unclosed token", at)?;
        if !self.src[end..self.limit].starts_with("-->") {
            // (where expat reports it: after the "--")
            return err("not well-formed", end + 2);
        }
        let data = self.src[at + 4..end].to_string();
        self.pos = end + 3;
        Ok(data)
    }

    /// A processing instruction at `<?`: its target and data, or None for the XML declaration.
    fn processing_instruction(&mut self) -> Res<Option<(String, String)>> {
        let at = self.pos;
        self.pos += 2;
        let target = self.name()?;
        let space = self.skip_space();
        if target == "xml" {
            if at != 0 {
                return err("XML or text declaration not at start of entity", at);
            }
            let end = self.find("?>", self.pos, "unclosed token", at)?;
            self.pos = end + 2;
            return Ok(None);
        }
        if target.eq_ignore_ascii_case("xml") {
            return err("not well-formed", at + 2);
        }
        if target.contains(':') {
            return err("not well-formed", at + 2);
        }
        if !space && !self.starts_with("?>") {
            return self.not_well_formed();
        }
        let end = self.find("?>", self.pos, "unclosed token", at)?;
        let data = self.src[self.pos..end].to_string();
        self.pos = end + 2;
        Ok(Some((target, data)))
    }

    /// A quoted literal at the current position (`"..."` or `'...'`): its text.
    fn literal(&mut self, open_at: usize) -> Res<String> {
        let q = match self.peek() {
            Some(q @ (b'"' | b'\'')) => q as char,
            _ => return self.not_well_formed(),
        };
        let end = self.find(&q.to_string(), self.pos + 1, "unclosed token", open_at)?;
        let s = self.src[self.pos + 1..end].to_string();
        self.pos = end + 1;
        Ok(s)
    }

    /// `SYSTEM "sys"` or `PUBLIC "pub" "sys"` (the system literal optional, as for a notation):
    /// (public, system), or None when there is neither.
    fn external_id(&mut self, at: usize) -> Res<Option<(String, String)>> {
        if self.starts_with("SYSTEM") {
            self.pos += 6;
            if !self.skip_space() {
                return err("syntax error", self.pos);
            }
            let system = self.literal(at)?;
            return Ok(Some((String::new(), system)));
        }
        if self.starts_with("PUBLIC") {
            self.pos += 6;
            if !self.skip_space() {
                return err("syntax error", self.pos);
            }
            let id_at = self.pos;
            let public = self.literal(at)?;
            if let Some(i) = public.find(|c: char| {
                !(c.is_ascii_alphanumeric() || " \n-'()+,./:=?;!*#@$_%".contains(c))
            }) {
                return err("illegal character(s) in public id", id_at + 1 + i);
            }
            let space = self.skip_space();
            let system = if matches!(self.peek(), Some(b'"' | b'\'')) {
                if !space {
                    return err("syntax error", self.pos);
                }
                self.literal(at)?
            } else {
                String::new()
            };
            return Ok(Some((public.split_whitespace().collect::<Vec<_>>().join(" "), system)));
        }
        Ok(None)
    }

    /// The doctype at `<!DOCTYPE`, its internal subset read: (name, public id, system id).
    fn doctype(&mut self) -> Res<(String, String, String)> {
        let at = self.pos;
        self.pos += 9;
        if !self.skip_space() {
            return err("syntax error", self.pos);
        }
        let name = self.name()?;
        let space = self.skip_space();
        let ids = if space { self.external_id(at)? } else { None };
        self.skip_space();
        if self.peek() == Some(b'[') {
            self.pos += 1;
            self.internal_subset(at)?;
            self.skip_space();
        }
        match self.peek() {
            Some(b'>') => self.pos += 1,
            None if self.limit == self.src.len() => return err("unclosed token", at),
            _ => return err("syntax error", self.pos),
        }
        let (public_id, system_id) = ids.unwrap_or_default();
        Ok((name, public_id, system_id))
    }

    /// The internal subset after `[`, to its `]`: entity declarations kept, the rest skipped
    /// (comments and processing instructions in it are not nodes, nsExpatDriver keeps them in
    /// the subset's text).
    fn internal_subset(&mut self, at: usize) -> Res<()> {
        loop {
            self.skip_space();
            match self.peek() {
                None => return if self.limit < self.src.len() { err("not well-formed", self.limit) } else { err("unclosed token", at) },
                Some(b']') => {
                    self.pos += 1;
                    return Ok(());
                }
                Some(b'%') => {
                    // a parameter entity reference: not expanded (expat with no external subset reads
                    // no further declarations after one unless standalone; nothing a test reads)
                    self.pos += 1;
                    self.name()?;
                    if self.peek() != Some(b';') {
                        return self.not_well_formed();
                    }
                    self.pos += 1;
                }
                Some(b'<') if self.starts_with("<!--") => {
                    self.comment()?;
                }
                Some(b'<') if self.starts_with("<?") => {
                    self.processing_instruction()?;
                }
                Some(b'<') if self.starts_with("<!ENTITY") => {
                    self.entity_declaration()?;
                }
                Some(b'<') if self.starts_with("<!ELEMENT") || self.starts_with("<!ATTLIST") || self.starts_with("<!NOTATION") => {
                    // to the declaration's `>`, past quoted literals
                    let decl_at = self.pos;
                    self.pos += 2;
                    loop {
                        match self.peek() {
                            None => return err("unclosed token", decl_at),
                            Some(b'>') => {
                                self.pos += 1;
                                break;
                            }
                            Some(b'"' | b'\'') => {
                                self.literal(decl_at)?;
                            }
                            Some(_) => self.pos += 1,
                        }
                    }
                }
                Some(_) => return err("syntax error", self.pos),
            }
        }
    }

    /// `<!ENTITY name "value">` (a general internal entity, kept if it is the first of its name),
    /// `<!ENTITY name SYSTEM ...>` (external: a reference to it is an error here) or a parameter
    /// entity (skipped).
    fn entity_declaration(&mut self) -> Res<()> {
        let at = self.pos;
        self.pos += 8;
        if !self.skip_space() {
            return err("syntax error", self.pos);
        }
        let parameter = self.peek() == Some(b'%');
        if parameter {
            self.pos += 1;
            if !self.skip_space() {
                return err("syntax error", self.pos);
            }
        }
        let name = self.name()?;
        if !self.skip_space() {
            return err("syntax error", self.pos);
        }
        let value = if matches!(self.peek(), Some(b'"' | b'\'')) {
            let value_at = self.pos + 1;
            let raw = self.literal(at)?;
            Some(Self::entity_value(&raw, value_at)?)
        } else {
            if self.external_id(at)?.is_none() {
                return err("syntax error", self.pos);
            }
            self.skip_space();
            if self.starts_with("NDATA") {
                self.pos += 5;
                self.skip_space();
                self.name()?;
            }
            None
        };
        self.skip_space();
        if self.peek() != Some(b'>') {
            return err("syntax error", self.pos);
        }
        self.pos += 1;
        if !parameter {
            self.entities.entry(name).or_insert(value);
        }
        Ok(())
    }

    /// An entity's literal value as its replacement text: character references replaced now,
    /// general entity references kept for when it is used (XML 1.0 4.5).
    fn entity_value(raw: &str, at: usize) -> Res<String> {
        let mut out = String::with_capacity(raw.len());
        let mut rest = raw;
        let mut off = 0;
        while let Some(i) = rest.find("&#") {
            out.push_str(&rest[..i]);
            let Some(end) = rest[i..].find(';') else { return err("not well-formed", at + off + i) };
            out.push(Self::char_ref(&rest[i + 2..i + end], at + off + i)?);
            off += i + end + 1;
            rest = &rest[i + end + 1..];
        }
        out.push_str(rest);
        Ok(out)
    }

    /// An attribute value's text (`raw`, at offset `at`), normalized as XML 1.0 3.3.3 says: each
    /// white space character a space, references replaced (an entity's text normalized the same).
    fn attribute_value(&self, raw: &str, at: usize, depth: usize) -> Res<String> {
        let mut out = String::with_capacity(raw.len());
        let mut i = 0;
        let bytes = raw.as_bytes();
        while i < raw.len() {
            match bytes[i] {
                b'<' => return err("not well-formed", at + i),
                b'\t' | b'\n' | b'\r' => {
                    out.push(' ');
                    i += 1;
                }
                b'&' => {
                    let Some(end) = raw[i..].find(';').map(|e| i + e) else { return err("not well-formed", at + i) };
                    let body = &raw[i + 1..end];
                    if let Some(num) = body.strip_prefix('#') {
                        out.push(Self::char_ref(num, at + i)?);
                    } else {
                        if !is_qname(body) && !body.chars().next().is_some_and(is_name_start) {
                            return err("not well-formed", at + i + 1);
                        }
                        match self.entity(body, at + i) {
                            Ok(Err(c)) => out.push(c),
                            Ok(Ok(text)) => {
                                if depth > 32 {
                                    return err("recursive entity reference", at + i);
                                }
                                out.push_str(&self.attribute_value(&text, at + i, depth + 1)?);
                            }
                            Err(e) => {
                                if matches!(self.entities.get(body), Some(None)) {
                                    return err("reference to external entity in attribute", at + i);
                                }
                                return Err(e);
                            }
                        }
                    }
                    i = end + 1;
                }
                _ => {
                    let c = raw[i..].chars().next().unwrap();
                    out.push(c);
                    i += c.len_utf8();
                }
            }
        }
        Ok(out)
    }

    /// The namespace URI `prefix` is bound to ("" for the default namespace): None if unbound;
    /// Some("") when the default namespace is none.
    fn lookup(&self, prefix: &str) -> Option<&str> {
        match prefix {
            "xml" => return Some(XML_URI),
            "xmlns" => return Some(XMLNS_URI),
            _ => {}
        }
        match self.bindings.iter().rev().find(|(p, _)| p == prefix) {
            Some((_, uri)) => Some(uri),
            None if prefix.is_empty() => Some(""),
            None => None,
        }
    }

    /// A start tag at `<`: the element made, its attributes, and the element itself returned when
    /// it is an empty script element the parse stops for.
    fn start_tag(&mut self, dom: &mut Dom, observer: &mut Option<&mut dyn ParserObserver>) -> Res<Option<NodeId>> {
        let at = self.pos;
        if self.open.is_empty() && self.root != NONE {
            return err("junk after document element", at);
        }
        self.pos += 1;
        let qname = self.name()?;
        let mut attrs: Vec<(String, String, usize)> = Vec::new();
        loop {
            let before = self.pos;
            self.skip_space();
            if self.peek() == Some(b'>') || self.starts_with("/>") {
                break;
            }
            if self.pos >= self.limit {
                return if self.limit < self.src.len() { err("not well-formed", self.limit) } else { err("unclosed token", at) };
            }
            if self.pos == before {
                return self.not_well_formed();
            }
            let name_at = self.pos;
            let name = self.name()?;
            self.skip_space();
            if self.peek() != Some(b'=') {
                return self.not_well_formed();
            }
            self.pos += 1;
            self.skip_space();
            let q = match self.peek() {
                Some(q @ (b'"' | b'\'')) => q as char,
                _ => return self.not_well_formed(),
            };
            let end = self.find(&q.to_string(), self.pos + 1, "unclosed token", at)?;
            let raw = self.src[self.pos + 1..end].to_string();
            let value = self.attribute_value(&raw, self.pos + 1, 0)?;
            if attrs.iter().any(|a| a.0 == name) {
                return err("duplicate attribute", name_at);
            }
            attrs.push((name, value, name_at));
            self.pos = end + 1;
        }
        // the namespace declarations first: they are in scope for the element's own names
        let outer_bindings = self.bindings.len();
        // (expat reports these at the start tag)
        for (name, value, _) in &attrs {
            let prefix = if name == "xmlns" {
                ""
            } else if let Some(p) = name.strip_prefix("xmlns:") {
                p
            } else {
                continue;
            };
            if prefix == "xmlns" {
                return err("reserved prefix (xmlns) must not be declared or undeclared", at);
            }
            if prefix == "xml" && value != XML_URI {
                return err("reserved prefix (xml) must not be undeclared or bound to another namespace name", at);
            }
            if prefix != "xml" && (value == XML_URI || value == XMLNS_URI) {
                return err("prefix must not be bound to one of the reserved namespace names", at);
            }
            if !prefix.is_empty() && value.is_empty() {
                return err("must not undeclare prefix", at);
            }
            self.bindings.push((prefix.to_string(), value.clone()));
        }
        let split = |q: &str| match q.split_once(':') {
            Some((p, l)) => (Some(p.to_string()), l.to_string()),
            None => (None, q.to_string()),
        };
        if !is_qname(&qname) {
            return err("not well-formed", at + 1);
        }
        let (prefix, local) = split(&qname);
        let Some(ns) = self.lookup(prefix.as_deref().unwrap_or("")).map(str::to_string) else {
            return err("prefix not bound to a namespace", at);
        };
        let node = dom.create_element_qualified(&ns, prefix.as_deref(), &local);
        let mut list = Vec::with_capacity(attrs.len());
        let mut seen: Vec<(String, String)> = Vec::new();
        for (name, value, name_at) in &attrs {
            if !is_qname(name) {
                return err("not well-formed", *name_at);
            }
            let (prefix, local) = split(name);
            let uri = match &prefix {
                None if name == "xmlns" => XMLNS_URI.to_string(),
                None => String::new(),
                Some(p) => match self.lookup(p) {
                    Some(uri) => uri.to_string(),
                    None => return err("prefix not bound to a namespace", at),
                },
            };
            if !uri.is_empty() && seen.iter().any(|(u, l)| *u == uri && *l == local) {
                return err("duplicate attribute", *name_at);
            }
            seen.push((uri.clone(), local.clone()));
            let ns = dom.namespace_number(&uri).unwrap_or(0);
            let prefix = dom.prefix_number(prefix.as_deref());
            let off = dom.text.len() as u32;
            dom.text.extend_from_slice(value.as_bytes());
            list.push(Attr { name: dom.names.intern(&local), value_off: off, value_len: value.len() as u32, ns, prefix });
        }
        if !list.is_empty() {
            dom.add_attributes(node, &list);
        }
        let parent = self.parent();
        self.insert(dom, observer, parent, node);
        if self.open.is_empty() {
            self.root = node;
        }
        if self.starts_with("/>") {
            self.pos += 2;
            self.bindings.truncate(outer_bindings);
            if self.is_script(dom, node) {
                return Ok(Some(node));
            }
        } else {
            self.pos += 1;
            let into = if dom.node(node).ns == NS_HTML && local == "template" {
                dom.template_contents.get(&node).copied().unwrap_or(node)
            } else {
                node
            };
            self.open.push(Open { node, into, qname, outer_bindings });
        }
        Ok(None)
    }

    /// Gecko's document for XML that is not well-formed: the document's children replaced by a
    /// `<parsererror>` with expat's message, the location, the line and column (1-based, in UTF-16
    /// units), and a `<sourcetext>` child with the line and a caret under the column.
    fn error_document(&mut self, dom: &mut Dom, observer: &mut Option<&mut dyn ParserObserver>, e: &XmlError) {
        for c in dom.children(self.doc).collect::<Vec<_>>() {
            if let Some(o) = observer.as_deref_mut() {
                o.will_remove(c);
            }
            dom.remove_child(self.doc, c);
        }
        let src = &self.src;
        let at = e.at.min(src.len());
        let line_start = src[..at].rfind('\n').map_or(0, |i| i + 1);
        let line_end = src[at..].find('\n').map_or(src.len(), |i| at + i);
        let line = src[..line_start].matches('\n').count() + 1;
        let column = src[line_start..at].encode_utf16().count() + 1;
        let message = format!("XML Parsing Error: {}\nLocation: {}\nLine Number {line}, Column {column}:", e.msg, self.url);
        let source = format!("{}\n{}^", &src[line_start..line_end], "-".repeat(column - 1));
        let root = dom.create_element_qualified(PARSERERROR_NS, None, "parsererror");
        let t = dom.create_text(&message);
        dom.insert_child(root, t, NONE);
        let st = dom.create_element_qualified(PARSERERROR_NS, None, "sourcetext");
        let t = dom.create_text(&source);
        dom.insert_child(st, t, NONE);
        dom.insert_child(root, st, NONE);
        if self.doc != DOCUMENT {
            dom.adopt(root, self.doc);
        }
        self.insert(dom, observer, self.doc, root);
    }
}

impl Dom {
    /// `src` parsed as XML into a new document of this arena with these `DOC_*` flags (DOMParser's
    /// XML types, XMLHttpRequest's document response, a frame's XML document, whose scripts run
    /// once it is parsed): no stops at scripts. Not connected. Also returns whether it was
    /// well-formed (else it is the error document).
    pub fn parse_xml_document(&mut self, src: &str, flags: u8, url: &str) -> (NodeId, bool) {
        // (the parser gives the document its flags; the XML parser makes no declarative shadow roots)
        let doc = self.create_document(0);
        self.nodes[doc as usize].flags = 0;
        let mut parser = XmlParser::new(src, doc, flags, false, url);
        while parser.resume(self, None).is_some() {}
        (doc, !parser.failed())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Kind, COMMENT_PI, CT_XHTML, CT_XML, DOC_XML, TEXT_CDATA};

    /// The tree under `id` as one line per node: `<ns|qname attr=value...>`, `"text"`,
    /// `<![CDATA[...]]>`, `<!--...-->`, `<?target data?>`, `<!DOCTYPE name "pub" "sys">`.
    fn dump(dom: &Dom, id: NodeId, depth: usize, out: &mut String) {
        for c in dom.children(id).collect::<Vec<_>>() {
            let n = dom.node(c);
            out.push_str(&"  ".repeat(depth));
            match n.kind {
                Kind::Element => {
                    out.push_str(&format!("<{}|{}", dom.namespace_uri(n.ns), dom.qualified_name(c)));
                    let mut i = 0;
                    while let Some((ns, prefix, local, value)) = dom.attribute_at(c, i) {
                        out.push_str(&format!(" {ns}|{}{local}={value:?}", prefix.map_or(String::new(), |p| format!("{p}:"))));
                        i += 1;
                    }
                    out.push_str(">\n");
                    let into = dom.template_contents.get(&c).copied().unwrap_or(c);
                    dump(dom, into, depth + 1, out);
                }
                Kind::Text if n.flags & TEXT_CDATA != 0 => out.push_str(&format!("<![CDATA[{}]]>\n", dom.text_of(c))),
                Kind::Text => out.push_str(&format!("{:?}\n", dom.text_of(c))),
                Kind::Comment if n.flags & COMMENT_PI != 0 => out.push_str(&format!("<?{} {}?>\n", dom.names.get(n.name), dom.text_of(c))),
                Kind::Comment => out.push_str(&format!("<!--{}-->\n", dom.text_of(c))),
                Kind::Doctype => {
                    let (p, s) = dom.doctype_ids(c);
                    out.push_str(&format!("<!DOCTYPE {} {p:?} {s:?}>\n", dom.names.get(n.name)));
                }
                _ => out.push_str("?\n"),
            }
        }
    }

    fn dump_is_error(dom: &Dom, doc: NodeId) -> bool {
        dom.children(doc).any(|c| dom.node(c).kind == Kind::Element && dom.tag(c) == "parsererror")
    }

    fn parse(src: &str) -> String {
        let mut dom = Dom::new();
        let (doc, ok) = dom.parse_xml_document(src, DOC_XML | CT_XML, "http://x/doc.xml");
        assert_eq!(ok, !dump_is_error(&dom, doc));
        assert_eq!(dom.node(doc).flags, DOC_XML | CT_XML);
        let mut out = String::new();
        dump(&dom, doc, 0, &mut out);
        out
    }

    /// The parser error document's text, its first line and the source line with the caret.
    fn error(src: &str) -> String {
        let out = parse(src);
        assert!(out.starts_with("<http://www.mozilla.org/newlayout/xml/parsererror.xml|parsererror>"), "{out}");
        out.lines().skip(1).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn xml_documents() {
        // the node kinds; the XML declaration is no node; text keeps its references replaced
        assert_eq!(
            parse("<?xml version='1.0'?>\r\n<!DOCTYPE r PUBLIC \"-//A//B\" \"r.dtd\">\n<!--c--><?pi  da ta?><r a='1&#x9;\t2'>x&lt;&#65;<![CDATA[<y>]]>z<e/></r>\n<?after?>"),
            "<!DOCTYPE r \"-//A//B\" \"r.dtd\">\n<!--c-->\n<?pi da ta?>\n<|r |a=\"1\\t 2\">\n  \"x<A\"\n  <![CDATA[<y>]]>\n  \"z\"\n  <|e>\n<?after ?>\n"
        );
        // namespaces: the default one, prefixes, attributes in no namespace, xmlns attributes
        assert_eq!(
            parse("<a xmlns='http://n/' xmlns:p='http://p/' p:x='1' y='2'><p:b xmlns=''><c/></p:b><xml:d xml:lang='en'/></a>"),
            "<http://n/|a http://www.w3.org/2000/xmlns/|xmlns=\"http://n/\" http://www.w3.org/2000/xmlns/|xmlns:p=\"http://p/\" http://p/|p:x=\"1\" |y=\"2\">\n  <http://p/|p:b http://www.w3.org/2000/xmlns/|xmlns=\"\">\n    <|c>\n  <http://www.w3.org/XML/1998/namespace|xml:d http://www.w3.org/XML/1998/namespace|xml:lang=\"en\">\n"
        );
        // internal entities, markup included; comments and PIs in the subset are no nodes
        assert_eq!(
            parse("<!DOCTYPE r [<!--x--><?p?><!ENTITY t \"<b id='&#49;'>&u;</b>\"><!ENTITY u 'U'><!ELEMENT r ANY><!ATTLIST r a CDATA '>'>]><r a='&u;'>[&t;]</r>"),
            "<!DOCTYPE r \"\" \"\">\n<|r |a=\"U\">\n  \"[\"\n  <|b |id=\"1\">\n    \"U\"\n  \"]\"\n"
        );
        // an XHTML template's children are its contents
        assert_eq!(
            parse("<html xmlns='http://www.w3.org/1999/xhtml'><template><p/></template></html>"),
            "<http://www.w3.org/1999/xhtml|html http://www.w3.org/2000/xmlns/|xmlns=\"http://www.w3.org/1999/xhtml\">\n  <http://www.w3.org/1999/xhtml|template>\n    <http://www.w3.org/1999/xhtml|p>\n"
        );
    }

    #[test]
    fn xml_errors() {
        let caret = |msg: &str, line: u32, col: u32, src: &str| {
            format!("  \"XML Parsing Error: {msg}\\nLocation: http://x/doc.xml\\nLine Number {line}, Column {col}:\"\n  <http://www.mozilla.org/newlayout/xml/parsererror.xml|sourcetext>\n    {src:?}")
        };
        assert_eq!(error("<a></b>"), caret("mismatched tag. Expected: </a>.", 1, 6, "<a></b>\n-----^"));
        assert_eq!(error(""), caret("no root element found", 1, 1, "\n^"));
        assert_eq!(error("<a>\n<b>"), caret("no root element found", 2, 4, "<b>\n---^"));
        assert_eq!(error("<a/><b/>"), caret("junk after document element", 1, 5, "<a/><b/>\n----^"));
        assert_eq!(error("<a>&x;</a>"), caret("undefined entity", 1, 4, "<a>&x;</a>\n---^"));
        assert_eq!(error("<a x='1' x='2'/>"), caret("duplicate attribute", 1, 10, "<a x='1' x='2'/>\n---------^"));
        assert_eq!(error("<p:a/>"), caret("prefix not bound to a namespace", 1, 1, "<p:a/>\n^"));
        assert_eq!(error("<a>\u{1}</a>"), caret("not well-formed", 1, 4, "<a>\u{1}</a>\n---^"));
        assert_eq!(error("<a><!-- a -- b --></a>"), caret("not well-formed", 1, 13, "<a><!-- a -- b --></a>\n------------^"));
        assert_eq!(error(" <?xml version='1.0'?><a/>"), caret("XML or text declaration not at start of entity", 1, 2, " <?xml version='1.0'?><a/>\n-^"));
        assert_eq!(error("<a>&#0;</a>"), caret("reference to invalid character number", 1, 4, "<a>&#0;</a>\n---^"));
        assert_eq!(error("<!DOCTYPE a [<!ENTITY e '&e;'>]><a>&e;</a>"), caret("recursive entity reference", 1, 36, "<!DOCTYPE a [<!ENTITY e '&e;'>]><a>&e;</a>\n-----------------------------------^"));
        assert_eq!(error("<a xmlns:p=''/>"), caret("must not undeclare prefix", 1, 1, "<a xmlns:p=''/>\n^"));
        assert_eq!(error("<a>]]></a>"), caret("not well-formed", 1, 6, "<a>]]></a>\n-----^"));
    }

    #[test]
    fn xml_stops_at_scripts() {
        let mut dom = Dom::new();
        let src = "<html xmlns='http://www.w3.org/1999/xhtml' xmlns:s='http://www.w3.org/2000/svg'><script>1</script><p/><s:script/><s:x/></html>";
        let mut parser = XmlParser::new(src, DOCUMENT, DOC_XML | CT_XHTML, true, "http://x/");
        let a = parser.resume(&mut dom, None).unwrap();
        assert_eq!((dom.tag(a), dom.node(a).ns, dom.text_of(dom.node(a).first_child)), ("script", NS_HTML, "1"));
        // what follows the script is not parsed yet
        assert_eq!(dom.node(a).next_sibling, NONE);
        let b = parser.resume(&mut dom, None).unwrap();
        assert_eq!((dom.tag(b), dom.node(b).ns), ("script", NS_SVG));
        assert_eq!(parser.resume(&mut dom, None), None);
        assert!(parser.is_done());
        assert_eq!(dom.node(DOCUMENT).flags, DOC_XML | CT_XHTML);
    }
}
