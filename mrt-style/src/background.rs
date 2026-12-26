//! The `background` attribute of `<body>` and of table elements (GAPS B511): its URL, which the
//! element's presentational hints give as `background-image` (traits.rs).

use mrt_dom::{encoding, Dom, Kind, NodeId, NONE, NS_HTML};
use url::Url;

/// Whether element `id` maps its `background` attribute to style (the elements whose Gecko classes have
/// `sBackgroundAttributeMap`: not `<caption>`, `<colgroup>` and `<col>`).
pub(crate) fn maps_background(dom: &Dom, id: NodeId) -> bool {
    let node = dom.node(id);
    node.kind == Kind::Element && node.ns == NS_HTML && matches!(dom.tag(id), "body" | "table" | "thead" | "tbody" | "tfoot" | "tr" | "td" | "th")
}

/// Resolve the `background` attributes of `doc`'s elements that were set since the last call, into
/// `Dom::background_urls`.
///
/// Call it before the document is styled, after `base_url::update_base`, which calls it before the base
/// URL changes: Gecko resolves the URL when the attribute is set
/// (nsGenericHTMLElement::ParseBackgroundAttribute), and a base URL that changes later does not move it.
/// A document with no such attribute costs one lookup of the name.
pub fn resolve_backgrounds(dom: &mut Dom, doc: NodeId) {
    let Some(name) = dom.names.find("background") else { return };
    let value_of = |dom: &Dom, id: NodeId| dom.attrs_of(id).iter().find(|a| a.ns == 0 && a.name == name).map(|a| dom.attr_value(a).to_string());
    let mut urls = std::mem::take(&mut dom.background_urls);
    urls.retain(|&id, _| value_of(dom, id).is_some());
    let base = Url::parse(&crate::base_url::of_document(dom, doc)).ok();
    for id in 0..dom.nodes.len() as NodeId {
        if id == NONE || !maps_background(dom, id) || dom.node_document(id) != doc {
            continue;
        }
        let Some(value) = value_of(dom, id) else { continue };
        if urls.get(&id).is_some_and(|(written, _)| *written == value) {
            continue;
        }
        // (Gecko maps an empty attribute to nothing)
        let url = if value.is_empty() { None } else { resolve(dom, doc, &value, base.as_ref()) };
        urls.insert(id, (value, url.map(String::from)));
    }
    dom.background_urls = urls;
}

// Gecko: Document::GetDocBaseURI
/// The document's base URL: its first `<base href>`, else `inherited`, else its own URL, `document_url`.
///
/// `inherited` is the base URL an about:blank frame was made with, "" for none. The document loses it with
/// its first `<base href>`, also when that one goes again (GAPS B543).
///
/// Call it too before the document's URL changes: a `<base href>` is resolved once, when it is set
/// (SetBaseURIUsingFirstBaseWithHref), as `documentBase` of bridge.js does (GAPS B512). One that does
/// not resolve, or is a data: or javascript: URL, gives the document's URL.
pub fn document_base(dom: &mut Dom, doc: NodeId, document_url: &str, inherited: &str) -> Option<Url> {
    let own = Url::parse(document_url).ok();
    let Some((element, href)) = first_base(dom, doc) else {
        if inherited.is_empty() {
            dom.base_urls.remove(&doc);
            return own;
        }
        // (an entry says that the document had a <base href>)
        return if dom.base_urls.contains_key(&doc) { own } else { Url::parse(inherited).ok().or(own) };
    };
    let kept = dom.base_urls.get(&doc).filter(|(e, h, _)| *e == element && *h == href).map(|(_, _, url)| url.clone());
    let set = kept.unwrap_or_else(|| {
        let url = resolve(dom, doc, &href, own.as_ref()).filter(|u| !matches!(u.scheme(), "data" | "javascript")).map(String::from);
        dom.base_urls.insert(doc, (element, href, url.clone()));
        url
    });
    set.and_then(|u| Url::parse(&u).ok()).or(own)
}

/// The document's first `<base>` with an href, in tree order, and that href.
fn first_base(dom: &Dom, doc: NodeId) -> Option<(NodeId, String)> {
    // (most documents have none, and this runs at each flush: the tree is walked only for one that does)
    let name = dom.names.find("base")?;
    if !dom.nodes.iter().any(|n| n.name == name && n.kind == Kind::Element && n.parent != NONE) {
        return None;
    }
    let mut stack: Vec<NodeId> = vec![doc];
    while let Some(id) = stack.pop() {
        if dom.node(id).kind == Kind::Element && dom.node(id).ns == NS_HTML && dom.tag(id) == "base" {
            if let Some(href) = dom.get_attribute(id, "href") {
                return Some((id, href.to_string()));
            }
        }
        let first = stack.len();
        stack.extend(dom.children(id));
        stack[first..].reverse();
    }
    None
}

// Gecko: nsContentUtils::NewURIWithDocumentCharset
/// `spec` resolved against `base`, its query percent-encoded in the document's encoding.
fn resolve(dom: &Dom, doc: NodeId, spec: &str, base: Option<&Url>) -> Option<Url> {
    let parse = |spec: &str| Url::options().base_url(base).parse(spec).ok();
    let url = parse(spec)?;
    let end = spec.find('#').unwrap_or(spec.len());
    let encoding = dom.encoding(doc);
    // (NS_NewURI encodes for these schemes only)
    if spec.is_ascii() || encoding == encoding::UTF_8 || !matches!(url.scheme(), "http" | "https" | "ftp" | "file") {
        return Some(url);
    }
    let Some(start) = spec[..end].find('?') else { return Some(url) };
    // (the URL parser drops the spaces at a URL's end)
    let query = if end == spec.len() { spec[start..].trim_end_matches(|c| c <= ' ') } else { &spec[start..end] };
    parse(&format!("{}{}{}", &spec[..start], encoding::encode_query(query, encoding), &spec[end..]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base_url::update_base;
    use mrt_dom::DOCUMENT;

    #[test]
    fn a_background_keeps_the_url_it_was_set_with() {
        let mut dom = Dom::parse("<!DOCTYPE html><body background=a.png?\u{e9}><table background=''><tr><td background='http://['>");
        let find = |dom: &Dom, tag: &str| (0..dom.nodes.len() as NodeId).find(|&i| i != NONE && dom.node(i).kind == Kind::Element && dom.tag(i) == tag).unwrap();
        let url = |dom: &Dom, id: NodeId| dom.background_urls.get(&id).and_then(|(_, url)| url.clone());
        dom.set_encoding_label(DOCUMENT, "windows-1252");
        update_base(&mut dom, DOCUMENT, "http://h.example/x/page", "");
        resolve_backgrounds(&mut dom, DOCUMENT);
        let body = find(&dom, "body");
        assert_eq!(url(&dom, body).as_deref(), Some("http://h.example/x/a.png?%E9"));
        assert_eq!(url(&dom, find(&dom, "table")), None);
        assert_eq!(url(&dom, find(&dom, "td")), None);
        // another document URL moves only what is set after it
        dom.set_attribute(find(&dom, "table"), "background", "t.png");
        update_base(&mut dom, DOCUMENT, "http://h.example/y/page", "");
        dom.set_attribute(find(&dom, "td"), "background", "b.png");
        resolve_backgrounds(&mut dom, DOCUMENT);
        assert_eq!(url(&dom, body).as_deref(), Some("http://h.example/x/a.png?%E9"));
        assert_eq!(url(&dom, find(&dom, "table")).as_deref(), Some("http://h.example/x/t.png"));
        assert_eq!(url(&dom, find(&dom, "td")).as_deref(), Some("http://h.example/y/b.png"));
        // a clone has the original's
        let copy = dom.clone_node(body, true);
        assert_eq!(url(&dom, copy).as_deref(), Some("http://h.example/x/a.png?%E9"));
        // a relative <base href> is resolved once
        let base = dom.create_element("base");
        dom.set_attribute(base, "href", "in/");
        dom.insert_child(find(&dom, "head"), base, NONE);
        update_base(&mut dom, DOCUMENT, "http://h.example/y/page", "");
        dom.set_attribute(body, "background", "c.png");
        update_base(&mut dom, DOCUMENT, "http://h.example/z/page", "");
        resolve_backgrounds(&mut dom, DOCUMENT);
        assert_eq!(url(&dom, body).as_deref(), Some("http://h.example/y/in/c.png"));
        dom.remove_attribute(body, "background");
        update_base(&mut dom, DOCUMENT, "http://h.example/y/page", "");
        resolve_backgrounds(&mut dom, DOCUMENT);
        assert_eq!(url(&dom, body), None);
    }

    #[test]
    fn a_base_element_ends_the_inherited_base() {
        let mut dom = Dom::parse("<!DOCTYPE html><body>");
        let find = |dom: &Dom, tag: &str| (0..dom.nodes.len() as NodeId).find(|&i| i != NONE && dom.node(i).kind == Kind::Element && dom.tag(i) == tag).unwrap();
        let mut base_of = |dom: &mut Dom| document_base(dom, DOCUMENT, "about:blank", "http://h.example/x/page").map(String::from);
        assert_eq!(base_of(&mut dom).as_deref(), Some("http://h.example/x/page"));
        let base = dom.create_element("base");
        dom.set_attribute(base, "href", "/in/");
        let head = find(&dom, "head");
        dom.insert_child(head, base, NONE);
        assert_eq!(base_of(&mut dom).as_deref(), Some("about:blank"));
        dom.set_attribute(base, "href", "http://h.example/in/");
        assert_eq!(base_of(&mut dom).as_deref(), Some("http://h.example/in/"));
        dom.remove_attribute(base, "href");
        assert_eq!(base_of(&mut dom).as_deref(), Some("about:blank"));
    }
}
