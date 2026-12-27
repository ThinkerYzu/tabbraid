//! The base URLs of style sheets and `style` attributes (GAPS B546; `mrt_dom::BaseUrls`), which Stylo
//! resolves their relative URLs against.

use crate::background::{document_base, resolve_backgrounds};
use mrt_dom::{Dom, Kind, NodeId, NONE, NS_HTML};
use std::sync::Arc;
use style::servo_arc::Arc as ServoArc;
use style::stylesheets::UrlExtraData;

/// Bring the base URL of document `doc` up to its `<base>` elements and to `document_url` and `inherited`
/// (`document_base`'s). What was parsed before a change keeps the old one.
///
/// Call it before the document is styled, before and after its URL changes, and after a `<base>` does.
/// Returns whether the document had another base URL: then call `follow_parent_base` for its srcdoc frames.
// Gecko: Document::SetBaseURI and SetDocumentURI, which drop only the URL data of what is parsed next
pub fn update_base(dom: &mut Dom, doc: NodeId, document_url: &str, inherited: &str) -> bool {
    let Some(old) = change_base(dom, doc, document_url, inherited) else { return false };
    let of_attributes = dom.bases.attribute_documents.remove(&doc).unwrap_or(old);
    keep_attribute_bases(dom, doc, &of_attributes);
    true
}

/// `update_base` for the document of a srcdoc frame when only its parent's base URL changed, which
/// `document_url` is now (GAPS B626).
///
/// The document's `style` attributes, those set later too, keep the old base URL until its own `<base>`
/// or URL changes. A document that has no such attribute yet gives them the one it has at the first.
// Gecko: GetFallbackBaseURI asks the parent each time, but DefaultStyleAttrURLData keeps its first answer
pub fn follow_parent_base(dom: &mut Dom, doc: NodeId, document_url: &str, inherited: &str) -> bool {
    let Some(old) = change_base(dom, doc, document_url, inherited) else { return false };
    if !dom.bases.attribute_documents.contains_key(&doc) && has_style_attribute(dom, doc) {
        dom.bases.attribute_documents.insert(doc, old);
    }
    true
}

/// Give `doc` its base URL as it is now. If it had another, what was parsed with that keeps it, except
/// the `style` attributes, and the old one is returned.
fn change_base(dom: &mut Dom, doc: NodeId, document_url: &str, inherited: &str) -> Option<Arc<str>> {
    let base = document_base(dom, doc, document_url, inherited).map_or_else(|| document_url.to_string(), String::from);
    let old = dom.bases.documents.get(&doc).cloned();
    if let Some(old) = &old {
        if **old == *base {
            return None;
        }
        resolve_backgrounds(dom, doc);
        keep_sheet_bases(dom, doc, old);
    }
    dom.bases.documents.insert(doc, base.into());
    old
}

fn has_style_attribute(dom: &Dom, doc: NodeId) -> bool {
    (0..dom.nodes.len() as NodeId)
        .any(|id| id != NONE && dom.node(id).kind == Kind::Element && dom.attr_in(id, 0, "style").is_some() && dom.node_document(id) == doc)
}

/// List the `<style>` elements of `doc` that are not listed yet as having `base`, the base URL that the
/// document is about to lose.
fn keep_sheet_bases(dom: &mut Dom, doc: NodeId, base: &Arc<str>) {
    for id in 0..dom.nodes.len() as NodeId {
        if id == NONE || dom.node(id).kind != Kind::Element || dom.node_document(id) != doc {
            continue;
        }
        // (one outside the document has no sheet, and gets one when it is inserted)
        if dom.node(id).ns == NS_HTML && dom.tag(id) == "style" && !dom.bases.styles.contains_key(&id) && dom.is_connected_to(id, doc) {
            dom.bases.styles.insert(id, base.clone());
        }
    }
}

/// List the `style` attributes of `doc` that are not listed yet as having `base`, which those set from now
/// on do not get.
fn keep_attribute_bases(dom: &mut Dom, doc: NodeId, base: &Arc<str>) {
    for id in 0..dom.nodes.len() as NodeId {
        if id == NONE || dom.node(id).kind != Kind::Element || dom.node_document(id) != doc {
            continue;
        }
        let Some(text) = dom.attr_in(id, 0, "style") else { continue };
        if depends_on_base(text) && dom.bases.attributes.get(&id).is_none_or(|(of, _)| **of != *text) {
            let text = text.into();
            dom.bases.attributes.insert(id, (text, base.clone()));
        }
    }
}

/// The base URL of the sheet of `owner`, a `<style>`, a `<link>` or an `<?xml-stylesheet?>` in document
/// `doc`; "" when nothing gave the document one.
pub(crate) fn sheet_base(dom: &Dom, doc: NodeId, owner: NodeId) -> Arc<str> {
    let own = if dom.is_linked_sheet_owner(owner) { dom.bases.links.get(&owner) } else { dom.bases.styles.get(&owner) };
    own.cloned().unwrap_or_else(|| of_document(dom, doc))
}

/// The base URL of constructed sheet `id`, which `doc` or a shadow tree of it adopted.
pub(crate) fn constructed_base(dom: &Dom, doc: NodeId, id: u32) -> Arc<str> {
    dom.bases.constructed.get(&id).cloned().unwrap_or_else(|| of_document(dom, doc))
}

/// The base URL of the `style` attribute of `element`, whose value is `text`; `current` is
/// what its document gives those set now (`for_attributes`).
pub(crate) fn attribute_base<'a>(dom: &'a Dom, element: NodeId, text: &str, current: &'a Arc<str>) -> &'a Arc<str> {
    // (this runs for each such attribute at each flush, and few documents have an entry)
    if dom.bases.attributes.is_empty() {
        return current;
    }
    match dom.bases.attributes.get(&element) {
        Some((of, base)) if **of == *text => base,
        _ => current,
    }
}

/// The base URL that a `style` attribute set now in `doc` gets.
pub(crate) fn for_attributes(dom: &Dom, doc: NodeId) -> Arc<str> {
    dom.bases.for_attributes(doc).cloned().unwrap_or_default()
}

pub(crate) fn of_document(dom: &Dom, doc: NodeId) -> Arc<str> {
    dom.bases.documents.get(&doc).cloned().unwrap_or_default()
}

/// Whether what the declarations `css` mean can depend on their base URL: they have a `url()`, or
/// something that can hold or bring one. Too many is only slower.
pub(crate) fn depends_on_base(css: &str) -> bool {
    let css = css.as_bytes();
    // (an escape can write any name)
    css.contains(&b'\\')
        || css.iter().enumerate().filter(|(_, c)| **c == b'(').any(|(at, _)| {
            let ends = |name: &str| at >= name.len() && css[at - name.len()..at].eq_ignore_ascii_case(name.as_bytes());
            ["url", "image-set", "var", "env", "attr", "src", "if"].iter().any(|name| ends(name))
        })
}

/// Stylo's form of a base URL. With "", or with one that does not parse, no relative URL resolves.
pub(crate) fn url_data(base: &str) -> UrlExtraData {
    let url = url::Url::parse(base).unwrap_or_else(|_| url::Url::parse("data:text/css;charset=utf-8;base64,").unwrap());
    UrlExtraData(ServoArc::new(url))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mrt_dom::DOCUMENT;

    #[test]
    fn declarations_that_depend_on_the_base_url() {
        for css in ["background:url(a)", "background:URL( 'a')", "background:-webkit-image-set('a' 1x)", "background:var(--x)", "background:u\\72l(a)"] {
            assert!(depends_on_base(css), "{css}");
        }
        for css in ["", "(", "color:rgb(1,2,3)", "width:calc(1px + 2px);content:'url'"] {
            assert!(!depends_on_base(css), "{css}");
        }
    }

    #[test]
    fn a_new_base_url_moves_only_what_is_parsed_after_it() {
        let mut dom = Dom::parse("<!DOCTYPE html><style>p{}</style><p style='background:url(a)'></p><p style='color:red'></p>");
        let find = |dom: &Dom, tag: &str| (1..dom.nodes.len() as NodeId).find(|&i| dom.node(i).kind == Kind::Element && dom.tag(i) == tag).unwrap();
        let (style, p) = (find(&dom, "style"), find(&dom, "p"));
        update_base(&mut dom, DOCUMENT, "http://h.example/x/page", "");
        assert!(dom.bases.styles.is_empty() && dom.bases.attributes.is_empty());
        update_base(&mut dom, DOCUMENT, "http://h.example/y/page", "");
        assert_eq!(dom.bases.attributes.len(), 1);
        assert_eq!(&*sheet_base(&dom, DOCUMENT, style), "http://h.example/x/page");
        let current = of_document(&dom, DOCUMENT);
        assert_eq!(&**attribute_base(&dom, p, "background:url(a)", &current), "http://h.example/x/page");
        assert_eq!(&**attribute_base(&dom, p, "background:url(b)", &current), "http://h.example/y/page");
        // a third one keeps the first where it was
        update_base(&mut dom, DOCUMENT, "http://h.example/z/page", "");
        assert_eq!(&*sheet_base(&dom, DOCUMENT, style), "http://h.example/x/page");
        // a <base>
        let base = dom.create_element("base");
        dom.set_attribute(base, "href", "in/");
        let head = find(&dom, "head");
        dom.insert_child(head, base, NONE);
        update_base(&mut dom, DOCUMENT, "http://h.example/z/page", "");
        assert_eq!(&*of_document(&dom, DOCUMENT), "http://h.example/z/in/");
    }

    #[test]
    fn style_attributes_keep_the_base_url_when_only_the_parents_changes() {
        let mut dom = Dom::parse("<!DOCTYPE html><p></p>");
        let p = (1..dom.nodes.len() as NodeId).find(|&i| dom.node(i).kind == Kind::Element && dom.tag(i) == "p").unwrap();
        assert!(!update_base(&mut dom, DOCUMENT, "http://h.example/a/", ""));
        // none was set yet, so nothing is kept
        assert!(follow_parent_base(&mut dom, DOCUMENT, "http://h.example/b/", ""));
        assert_eq!(&*for_attributes(&dom, DOCUMENT), "http://h.example/b/");
        dom.set_attribute(p, "style", "background:url(a)");
        for parent in ["http://h.example/c/", "http://h.example/d/"] {
            assert!(follow_parent_base(&mut dom, DOCUMENT, parent, ""));
            assert_eq!(&*of_document(&dom, DOCUMENT), parent);
            assert_eq!(&*for_attributes(&dom, DOCUMENT), "http://h.example/b/");
        }
        assert!(!follow_parent_base(&mut dom, DOCUMENT, "http://h.example/d/", ""));
        // the document's own change ends that, for the attributes set after it
        assert!(update_base(&mut dom, DOCUMENT, "http://h.example/e/", ""));
        let current = for_attributes(&dom, DOCUMENT);
        assert_eq!(&*current, "http://h.example/e/");
        assert_eq!(&**attribute_base(&dom, p, "background:url(a)", &current), "http://h.example/b/");
    }
}
