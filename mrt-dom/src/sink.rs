//! The `MrtSink` callbacks: Firefox's tree builder calls these and they fill a `Dom`.
//! The C declaration is in `parser/shim/mrt_parser.h`.

use crate::{Attr, Dom, Kind, Node, NodeId, DOCUMENT, NONE};
use std::ffi::c_void;

#[repr(C)]
struct MrtAttr {
    ns: i32,
    name: *const u16,
    name_len: u32,
    value: *const u16,
    value_len: u32,
}

#[repr(C)]
struct MrtSink {
    ctx: *mut c_void,
    create_element: extern "C" fn(*mut c_void, i32, *const u16, u32, *const MrtAttr, u32, u32) -> u32,
    create_root: extern "C" fn(*mut c_void, *const u16, u32, *const MrtAttr, u32) -> u32,
    append_child: extern "C" fn(*mut c_void, u32, u32),
    append_children_to_new_parent: extern "C" fn(*mut c_void, u32, u32),
    detach_from_parent: extern "C" fn(*mut c_void, u32),
    insert_foster_parented: extern "C" fn(*mut c_void, u32, u32, u32),
    append_text: extern "C" fn(*mut c_void, u32, *const u16, u32),
    insert_foster_text: extern "C" fn(*mut c_void, *const u16, u32, u32, u32),
    append_comment: extern "C" fn(*mut c_void, u32, *const u16, u32),
    add_attributes: extern "C" fn(*mut c_void, u32, *const MrtAttr, u32),
    append_doctype: extern "C" fn(*mut c_void, *const u16, u32, *const u16, u32, *const u16, u32),
    set_document_mode: extern "C" fn(*mut c_void, i32),
    has_children: extern "C" fn(*mut c_void, u32) -> i32,
    template_contents: extern "C" fn(*mut c_void, u32) -> u32,
    attach_shadow_root: extern "C" fn(*mut c_void, u32, u32, u32) -> u32,
    set_script_position: extern "C" fn(*mut c_void, u32, i32, i32),
}

#[repr(C)]
struct MrtParser {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn mrt_parser_init();
    fn mrt_parse_document(sink: *const MrtSink, text: *const u16, len: u32, declarative_shadow_roots: i32, scripting_enabled: i32) -> *mut MrtParser;
    fn mrt_parse_fragment(
        sink: *const MrtSink,
        text: *const u16,
        len: u32,
        scripting_enabled: i32,
        context_name: *const u16,
        context_len: u32,
        context_ns: i32,
        quirks: i32,
    ) -> *mut MrtParser;
    fn mrt_parser_begin_document(sink: *const MrtSink, text: *const u16, len: u32) -> *mut MrtParser;
    fn mrt_parser_begin_script_created(sink: *const MrtSink, declarative_shadow_roots: i32) -> *mut MrtParser;
    fn mrt_parser_insert(p: *mut MrtParser, text: *const u16, len: u32, after: u32);
    fn mrt_parser_end(p: *mut MrtParser);
    fn mrt_parser_chunks(p: *mut MrtParser) -> u32;
    fn mrt_parser_pending(p: *mut MrtParser, limit: u32, out: *mut u16) -> u32;
    fn mrt_parser_done(p: *mut MrtParser) -> i32;
    fn mrt_parser_resume(p: *mut MrtParser, ctx: *mut c_void, limit: u32) -> u32;
    fn mrt_parser_free(p: *mut MrtParser);
}

/// What a resumed document parse tells the page about each change it makes to the tree, as Gecko's
/// tree operations notify (nsHtml5TreeOperation::Append and the others): the node is already in the
/// DOM when `inserted` and `text_changed` are called, and still in it when `will_remove` is. The
/// methods must not touch the parser's DOM borrow: they get the node only.
pub trait ParserObserver {
    /// `node` was put into a parent (a new node, or one moved by the adoption agency).
    fn inserted(&mut self, node: NodeId);
    /// `node` is about to leave its parent.
    fn will_remove(&mut self, node: NodeId);
    /// The parser added text at the end of text node `node`.
    fn text_changed(&mut self, node: NodeId);
    /// The parser gave element `node` attributes it did not have (a second `<html>` or `<body>` tag).
    fn attributes_added(&mut self, node: NodeId, names: &[String]);
    /// Whether the custom element definition of element `host`'s name has `disabledFeatures:
    /// ["shadow"]`, so the parser's declarative shadow root is refused (DOM #concept-attach-a-shadow-root
    /// step 3, which Gecko's `nsContentUtils::AttachDeclarativeShadowRoot` reaches through
    /// `Element::AttachShadow`). The definitions are the JS layer's.
    fn shadow_disabled(&mut self, _host: NodeId) -> bool {
        false
    }
}

/// The sink's context: the DOM the parser fills, the document in it the parser builds (`DOCUMENT`
/// but for a script-created parser's), and who is told of each change.
struct Ctx {
    dom: *mut Dom,
    document: NodeId,
    observer: Option<*mut dyn ParserObserver>,
    /// The element just made and the parser's form for it, until it is inserted.
    form_of_new: Option<(NodeId, NodeId)>,
}

/// A document parsed at its scripts' pace, as a document loaded in a tab whose scripts run (scripting
/// on, declarative shadow roots attached): `resume` parses until a `<script>` is popped, which the
/// caller runs before resuming (Gecko's nsHtml5TreeOpExecutor runs it, then the parser goes on).
pub struct DocumentParser {
    /// (null for an XML document, which `xml` parses)
    parser: *mut MrtParser,
    xml: Option<Box<crate::XmlParser>>,
    /// (the C++ tree builder keeps a copy of it; held for as long as the parser, as the context is)
    _sink: Box<MrtSink>,
    ctx: Box<Ctx>,
    done: bool,
}

impl DocumentParser {
    pub fn new(html: &str) -> DocumentParser {
        let units: Vec<u16> = crate::private_form_to_utf16(html);
        let mut ctx = Box::new(Ctx { dom: std::ptr::null_mut(), document: DOCUMENT, observer: None, form_of_new: None });
        let sink = Box::new(make_sink(&mut *ctx as *mut Ctx as *mut c_void));
        let parser = unsafe {
            mrt_parser_init();
            mrt_parser_begin_document(&*sink, units.as_ptr(), units.len() as u32)
        };
        DocumentParser { parser, xml: None, _sink: sink, ctx, done: false }
    }

    /// The script-created parser of document `doc` of an arena (document.open, HTML
    /// #opening-the-input-stream): it starts with no input and parses what `insert` gives it into
    /// `doc`, whose children the caller has removed; its input is complete after `end`. With
    /// `declarative_shadow_roots` (the document's flag), `<template shadowrootmode>` attaches a root.
    pub fn new_script_created(doc: NodeId, declarative_shadow_roots: bool) -> DocumentParser {
        let mut ctx = Box::new(Ctx { dom: std::ptr::null_mut(), document: doc, observer: None, form_of_new: None });
        let sink = Box::new(make_sink(&mut *ctx as *mut Ctx as *mut c_void));
        let parser = unsafe {
            mrt_parser_init();
            mrt_parser_begin_script_created(&*sink, declarative_shadow_roots as i32)
        };
        DocumentParser { parser, xml: None, _sink: sink, ctx, done: false }
    }

    /// document.write's text, at the insertion point: before the input not parsed yet, or, with
    /// `after`, before its last `after` pieces only (a parser that waits for a script keeps the text
    /// written meanwhile in order). Returns the `limit` to resume with so that only this text is
    /// parsed (and what its scripts write); None for an XML document's parser, which takes no writes.
    pub fn insert(&mut self, html: &str, after: Option<u32>) -> Option<u32> {
        if self.parser.is_null() || self.done {
            return None;
        }
        let units: Vec<u16> = crate::private_form_to_utf16(html);
        unsafe {
            let limit = mrt_parser_chunks(self.parser);
            mrt_parser_insert(self.parser, units.as_ptr(), units.len() as u32, after.unwrap_or(u32::MAX));
            Some(limit)
        }
    }

    /// How many pieces of input are not parsed yet (`insert`'s `after`).
    pub fn pieces(&self) -> u32 {
        if self.parser.is_null() { 0 } else { unsafe { mrt_parser_chunks(self.parser) } }
    }

    /// The input that is not parsed yet, but for its last `limit` pieces (what `insert` returned).
    pub fn pending(&self, limit: u32) -> String {
        if self.parser.is_null() { return String::new(); }
        unsafe {
            let mut units = vec![0u16; mrt_parser_pending(self.parser, limit, std::ptr::null_mut()) as usize];
            mrt_parser_pending(self.parser, limit, units.as_mut_ptr());
            String::from_utf16_lossy(&units)
        }
    }

    /// The input is complete (document.close's explicit EOF).
    pub fn end(&mut self) {
        if !self.parser.is_null() {
            unsafe { mrt_parser_end(self.parser) };
        }
    }

    /// An XML document (XML, XHTML or SVG) parsed at its scripts' pace into the page's document,
    /// which gets these `DOC_*` flags (`DOC_XML` and its content type); `url` is the document's.
    pub fn new_xml(src: &str, doc_flags: u8, url: &str) -> DocumentParser {
        let mut ctx = Box::new(Ctx { dom: std::ptr::null_mut(), document: DOCUMENT, observer: None, form_of_new: None });
        let sink = Box::new(make_sink(&mut *ctx as *mut Ctx as *mut c_void));
        let xml = Box::new(crate::XmlParser::new(src, DOCUMENT, doc_flags, true, url));
        DocumentParser { parser: std::ptr::null_mut(), xml: Some(xml), _sink: sink, ctx, done: false }
    }

    /// Parse on into `dom` (the page's, which must stay where it is until this returns), telling
    /// `observer` of every change: the `<script>` element popped, or None once the document is parsed.
    pub fn resume(&mut self, dom: &mut Dom, observer: Option<&mut dyn ParserObserver>) -> Option<NodeId> {
        self.resume_to(dom, observer, 0)
    }

    /// `resume`, stopping also when only `limit` pieces of input are left (what `insert` returned):
    /// None then, or when the input runs out before the document is complete (`is_done` tells).
    pub fn resume_to(&mut self, dom: &mut Dom, observer: Option<&mut dyn ParserObserver>, limit: u32) -> Option<NodeId> {
        if self.done {
            return None;
        }
        if let Some(xml) = &mut self.xml {
            let script = xml.resume(dom, observer);
            self.done = script.is_none();
            return script;
        }
        self.ctx.dom = dom as *mut Dom;
        // (the observer outlives the call; the lifetime is erased for the raw pointer)
        self.ctx.observer = observer.map(|o| unsafe {
            std::mem::transmute::<*mut (dyn ParserObserver + '_), *mut (dyn ParserObserver + 'static)>(o as *mut dyn ParserObserver)
        });
        let script = unsafe { mrt_parser_resume(self.parser, &mut *self.ctx as *mut Ctx as *mut c_void, limit) };
        self.ctx.dom = std::ptr::null_mut();
        self.ctx.observer = None;
        if script == NONE {
            self.done = unsafe { mrt_parser_done(self.parser) } != 0;
            None
        } else {
            Some(script)
        }
    }

    pub fn is_done(&self) -> bool {
        self.done
    }
}

impl Drop for DocumentParser {
    fn drop(&mut self) {
        if !self.parser.is_null() {
            unsafe { mrt_parser_free(self.parser) };
        }
    }
}

fn make_sink(ctx: *mut c_void) -> MrtSink {
    MrtSink {
        ctx,
        create_element,
        create_root,
        append_child,
        append_children_to_new_parent,
        detach_from_parent,
        insert_foster_parented,
        append_text,
        insert_foster_text,
        append_comment,
        add_attributes,
        append_doctype,
        set_document_mode,
        has_children,
        template_contents,
        attach_shadow_root,
        set_script_position,
    }
}

/// `declarative_shadow_roots`: whether `<template shadowrootmode>` attaches a shadow root, as for a
/// document loaded in a tab (`Document::AllowsDeclarativeShadowRoots`); `innerHTML` does not.
/// `scripting_enabled`: the tree builder's scripting flag (`nsHtml5TreeBuilder::setScriptingEnabled`):
/// on, `<noscript>` is parsed as raw text, as in a document whose scripts run and in every fragment.
pub fn parse(html: &str, declarative_shadow_roots: bool, scripting_enabled: bool) -> Dom {
    parse_with(html, declarative_shadow_roots, scripting_enabled, None)
}

/// A fragment parsed in the context of an element with this local name and namespace (the parser's
/// numbers: 3 HTML, 5 MathML, 6 SVG), in quirks mode or not, with scripting on (innerHTML's
/// nsContentUtils::ParseFragmentHTML). The fragment's nodes are the children of the returned DOM's
/// root element.
pub fn parse_fragment(html: &str, context: &str, context_ns: i32, quirks: bool) -> Dom {
    parse_with(html, false, true, Some((context, context_ns, quirks)))
}

fn parse_with(html: &str, declarative_shadow_roots: bool, scripting_enabled: bool, context: Option<(&str, i32, bool)>) -> Dom {
    let units: Vec<u16> = crate::private_form_to_utf16(html);
    let mut dom = Dom::new();
    let mut ctx = Ctx { dom: &mut dom as *mut Dom, document: DOCUMENT, observer: None, form_of_new: None };
    let sink = make_sink(&mut ctx as *mut Ctx as *mut c_void);
    unsafe {
        mrt_parser_init();
        let p = match context {
            None => mrt_parse_document(&sink, units.as_ptr(), units.len() as u32, declarative_shadow_roots as i32, scripting_enabled as i32),
            Some((name, ns, quirks)) => {
                let name: Vec<u16> = name.encode_utf16().collect();
                mrt_parse_fragment(&sink, units.as_ptr(), units.len() as u32, scripting_enabled as i32, name.as_ptr(), name.len() as u32, ns, quirks as i32)
            }
        };
        mrt_parser_free(p);
    }
    dom
}

unsafe fn dom<'a>(ctx: *mut c_void) -> &'a mut Dom {
    unsafe { &mut *(*(ctx as *mut Ctx)).dom }
}

/// The document the parser builds.
fn document(ctx: *mut c_void) -> NodeId {
    unsafe { (*(ctx as *mut Ctx)).document }
}

/// The observer of a resumed document parse, if any; called after the DOM borrow of the callback
/// has ended.
fn notify(ctx: *mut c_void, f: impl FnOnce(&mut dyn ParserObserver)) {
    if let Some(o) = unsafe { (*(ctx as *mut Ctx)).observer } {
        f(unsafe { &mut *o });
    }
}

unsafe fn units<'a>(p: *const u16, len: u32) -> &'a [u16] {
    if len == 0 { &[] } else { unsafe { std::slice::from_raw_parts(p, len as usize) } }
}

/// The parser uses 0 for the document it builds.
fn parent_or_document(ctx: *mut c_void, id: u32) -> NodeId {
    if id == NONE { document(ctx) } else { id }
}

/// Converts the parser's attributes, storing values in the text arena.
unsafe fn convert_attrs(d: &mut Dom, attrs: *const MrtAttr, n: u32) -> Vec<Attr> {
    let mut out = Vec::with_capacity(n as usize);
    for i in 0..n as usize {
        let a = unsafe { &*attrs.add(i) };
        let name = String::from_utf16_lossy(unsafe { units(a.name, a.name_len) });
        let (value_off, value_len) = d.push_text(unsafe { units(a.value, a.value_len) });
        // the HTML parser's foreign attributes have the prefixes of nsHtml5AttributeName's tables:
        // xlink:href, xml:lang, xmlns and xmlns:xlink
        let ns = a.ns as u8;
        let prefix = match ns {
            crate::NS_XLINK => Some("xlink"),
            crate::NS_XML => Some("xml"),
            crate::NS_XMLNS if name != "xmlns" => Some("xmlns"),
            _ => None,
        };
        let prefix = d.prefix_number(prefix);
        out.push(Attr { name: d.names.intern(&name), value_off, value_len, ns, prefix });
    }
    out
}

unsafe fn make_element(d: &mut Dom, ns: i32, name: *const u16, name_len: u32, attrs: *const MrtAttr, n: u32) -> NodeId {
    let tag = String::from_utf16_lossy(unsafe { units(name, name_len) });
    let attrs = unsafe { convert_attrs(d, attrs, n) };
    let name = d.names.intern(&tag);
    let id = d.add_node(Node {
        kind: Kind::Element,
        ns: ns as u8,
        name,
        data: d.attrs.len() as u32,
        len: attrs.len() as u32,
        ..d.nodes[0]
    });
    d.attrs.extend(attrs);
    d.init_ce_state(id);
    id
}

extern "C" fn create_element(ctx: *mut c_void, ns: i32, name: *const u16, name_len: u32, attrs: *const MrtAttr, n: u32, form: u32) -> u32 {
    let d = unsafe { dom(ctx) };
    let id = unsafe { make_element(d, ns, name, name_len, attrs, n) };
    // A <template> gets its own contents node, as the DOM spec has it, in its document's template
    // contents owner.
    if ns == crate::NS_HTML as i32 && d.tag(id) == "template" {
        d.add_template_contents(id);
    }
    d.keep_color_scheme(id);
    unsafe { (*(ctx as *mut Ctx)).form_of_new = (form != NONE).then_some((id, form)) };
    id
}

/// Gives a control the parser just inserted the form it was made with. The parser inserts each
/// element right after making it.
fn take_parser_form(ctx: *mut c_void, d: &mut Dom, node: NodeId) {
    if let Some((control, form)) = unsafe { (*(ctx as *mut Ctx)).form_of_new.take() } {
        if control == node {
            d.set_parser_form(control, form);
        }
    }
}

/// A node the parser just put under a parent of another document takes the parent's: a node in a
/// template's contents is in the inert template contents owner, as the tree builder makes it with
/// its intended parent's owner document (nsHtml5TreeBuilder::createElement). Only template
/// contents are in another document while the parser fills its own arena, so an arena without node
/// document entries has nothing to do; a script-created parser fills a document of the page's
/// arena, whose new nodes start as `DOCUMENT`'s and are placed in it (a template's contents in its
/// template contents owner).
fn take_parent_document(ctx: *mut c_void, d: &mut Dom, node: NodeId) {
    if d.node_documents.is_empty() && document(ctx) == DOCUMENT {
        return;
    }
    let parent = d.node(node).parent;
    let doc = d.node_document(parent);
    if d.node_document(node) != doc {
        if d.node(doc).kind == Kind::Document { d.place_in(node, doc) } else { d.adopt(node, doc) }
    }
}

extern "C" fn create_root(ctx: *mut c_void, name: *const u16, name_len: u32, attrs: *const MrtAttr, n: u32) -> u32 {
    let d = unsafe { dom(ctx) };
    let id = unsafe { make_element(d, crate::NS_HTML as i32, name, name_len, attrs, n) };
    d.append(id, document(ctx));
    take_parent_document(ctx, d, id);
    notify(ctx, |o| o.inserted(id));
    id
}

extern "C" fn append_child(ctx: *mut c_void, child: u32, parent: u32) {
    let d = unsafe { dom(ctx) };
    d.append(child, parent_or_document(ctx, parent));
    take_parser_form(ctx, d, child);
    take_parent_document(ctx, d, child);
    notify(ctx, |o| o.inserted(child));
}

extern "C" fn append_children_to_new_parent(ctx: *mut c_void, old: u32, new: u32) {
    let d = unsafe { dom(ctx) };
    let kids: Vec<NodeId> = d.children(old).collect();
    // (nsHtml5TreeOperation::AppendChildrenToNewParent: each child removed, then appended, notified)
    for k in kids {
        notify(ctx, |o| o.will_remove(k));
        let d = unsafe { dom(ctx) };
        d.append(k, new);
        take_parent_document(ctx, d, k);
        notify(ctx, |o| o.inserted(k));
    }
}

extern "C" fn detach_from_parent(ctx: *mut c_void, node: u32) {
    if unsafe { dom(ctx) }.node(node).parent != NONE {
        notify(ctx, |o| o.will_remove(node));
    }
    unsafe { dom(ctx) }.detach(node);
}

extern "C" fn insert_foster_parented(ctx: *mut c_void, child: u32, table: u32, stack_parent: u32) {
    let d = unsafe { dom(ctx) };
    if d.node(table).parent != NONE {
        d.insert_before(child, table);
    } else {
        d.append(child, stack_parent);
    }
    take_parser_form(ctx, d, child);
    take_parent_document(ctx, d, child);
    notify(ctx, |o| o.inserted(child));
}

extern "C" fn append_text(ctx: *mut c_void, parent: u32, text: *const u16, len: u32) {
    let d = unsafe { dom(ctx) };
    let parent = parent_or_document(ctx, parent);
    let last = d.node(parent).last_child;
    let merged = last != NONE && d.node(last).kind == Kind::Text;
    unsafe { d.append_text(parent, units(text, len)) };
    let node = d.node(parent).last_child;
    take_parent_document(ctx, d, node);
    text_notify(ctx, node, merged);
}

/// The observer's call for text the parser added: to an existing text node, or as a new one.
fn text_notify(ctx: *mut c_void, node: NodeId, merged: bool) {
    if merged {
        notify(ctx, |o| o.text_changed(node));
    } else {
        notify(ctx, |o| o.inserted(node));
    }
}

extern "C" fn insert_foster_text(ctx: *mut c_void, text: *const u16, len: u32, table: u32, stack_parent: u32) {
    let d = unsafe { dom(ctx) };
    if d.node(table).parent != NONE {
        let prev = d.node(table).prev_sibling;
        let merged = prev != NONE && d.node(prev).kind == Kind::Text;
        unsafe { d.insert_text_before(table, units(text, len)) };
        let node = d.node(table).prev_sibling;
        take_parent_document(ctx, d, node);
        text_notify(ctx, node, merged);
    } else {
        let last = d.node(stack_parent).last_child;
        let merged = last != NONE && d.node(last).kind == Kind::Text;
        unsafe { d.append_text(stack_parent, units(text, len)) };
        let node = d.node(stack_parent).last_child;
        take_parent_document(ctx, d, node);
        text_notify(ctx, node, merged);
    }
}

extern "C" fn append_comment(ctx: *mut c_void, parent: u32, text: *const u16, len: u32) {
    let d = unsafe { dom(ctx) };
    let (off, n) = d.push_text(unsafe { units(text, len) });
    let id = d.add_node(Node { kind: Kind::Comment, data: off, len: n, ..d.nodes[0] });
    d.append(id, parent_or_document(ctx, parent));
    take_parent_document(ctx, d, id);
    notify(ctx, |o| o.inserted(id));
}

extern "C" fn add_attributes(ctx: *mut c_void, node: u32, attrs: *const MrtAttr, n: u32) {
    let d = unsafe { dom(ctx) };
    let attrs = unsafe { convert_attrs(d, attrs, n) };
    let names: Vec<String> = attrs
        .iter()
        .filter(|a| !d.attrs_of(node).iter().any(|e| e.name == a.name && e.ns == a.ns))
        .map(|a| d.names.get(a.name).to_string())
        .collect();
    d.add_attributes(node, &attrs);
    if !names.is_empty() {
        notify(ctx, |o| o.attributes_added(node, &names));
    }
}

// The doctype with its public and system ids (DocumentType.publicId, systemId; the parser already
// picked the document mode from them).
extern "C" fn append_doctype(ctx: *mut c_void, name: *const u16, name_len: u32, p: *const u16, pl: u32, s: *const u16, sl: u32) {
    let d = unsafe { dom(ctx) };
    let name = String::from_utf16_lossy(unsafe { units(name, name_len) });
    let id_of = |ptr: *const u16, len: u32| if ptr.is_null() || len == 0 { String::new() } else { String::from_utf16_lossy(unsafe { units(ptr, len) }) };
    let (public_id, system_id) = (id_of(p, pl), id_of(s, sl));
    let id = d.create_doctype(&name, &public_id, &system_id);
    d.append(id, document(ctx));
    take_parent_document(ctx, d, id);
    notify(ctx, |o| o.inserted(id));
}

extern "C" fn set_document_mode(ctx: *mut c_void, mode: i32) {
    let doc = document(ctx);
    let d = unsafe { dom(ctx) };
    if doc == DOCUMENT { d.mode = mode } else { d.document_modes.insert(doc, mode); }
}

extern "C" fn has_children(ctx: *mut c_void, node: u32) -> i32 {
    (unsafe { dom(ctx) }.node(node).first_child != NONE) as i32
}

extern "C" fn template_contents(ctx: *mut c_void, template: u32) -> u32 {
    *unsafe { dom(ctx) }.template_contents.get(&template).unwrap_or(&template)
}

/// The tree builder's `getShadowRootFromHost` and `setDocumentFragmentForTemplate` in one: the
/// template's children go into the shadow root, and the template itself is never inserted.
extern "C" fn attach_shadow_root(ctx: *mut c_void, host: u32, template: u32, flags: u32) -> u32 {
    let mut disabled = false;
    notify(ctx, |o| disabled = o.shadow_disabled(host));
    if disabled {
        return NONE;
    }
    let d = unsafe { dom(ctx) };
    let root = d.attach_declarative_shadow(host, flags as u8);
    if root != NONE {
        // (in a script-created parser's document: the host's)
        let doc = d.node_document(host);
        if d.node_document(root) != doc {
            d.set_node_document(root, doc);
        }
        d.template_contents.insert(template, root);
    }
    root
}

/// A `<script>`'s line and column in the document (`Dom::script_positions`).
extern "C" fn set_script_position(ctx: *mut c_void, script: u32, line: i32, column: i32) {
    unsafe { dom(ctx) }.script_positions.insert(script, (line.max(1) as u32, column.max(1) as u32));
}
