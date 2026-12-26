//! What the relative URLs of style sheets and `style` attributes are resolved against (GAPS B546).
//! mrt-style's base_url.rs keeps the documents' and reads them all.

use crate::{Dom, Kind, Node, NodeId, Reader, NONE};
use std::collections::HashMap;
use std::sync::Arc;

/// Gecko gives a sheet or a `style` attribute its base URL when it is parsed, and a document's base URL
/// that changes later does not move it. Here most are parsed at the next flush, so those of an earlier
/// base URL are listed when it changes; one that is not listed has its document's.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct BaseUrls {
    /// The base URL of each document with a window, as it is now. Not saved: a restored window gives it
    /// again.
    pub documents: HashMap<NodeId, Arc<str>>,
    /// The URL of each linked sheet that loaded, by its `<link>` or `<?xml-stylesheet?>`.
    pub links: HashMap<NodeId, Arc<str>>,
    /// The base URL each constructed sheet was made with, by its id.
    pub constructed: HashMap<u32, Arc<str>>,
    /// The `<style>` elements whose sheet has an earlier base URL of their document.
    pub styles: HashMap<NodeId, Arc<str>>,
    /// The elements whose `style` attribute has an earlier base URL, with the attribute's text: another
    /// text is not of that base URL.
    pub attributes: HashMap<NodeId, (Box<str>, Arc<str>)>,
}

impl BaseUrls {
    /// The tables back from what `Dom::save_bases` wrote; `None` when they do not fit the `nodes` and the
    /// number of constructed `sheets`.
    pub(crate) fn read(r: &mut Reader, nodes: &[Node], sheets: usize) -> Option<BaseUrls> {
        let is_node = |n: u32| n != NONE && (n as usize) < nodes.len();
        let is_element = |n: u32| is_node(n) && nodes[n as usize].kind == Kind::Element;
        let mut table = |valid: &dyn Fn(u32) -> bool| {
            let count = r.u32()? as usize;
            let mut out: HashMap<u32, (Box<str>, Arc<str>)> = HashMap::with_capacity(count.min(1 << 16));
            for _ in 0..count {
                let (key, text, base) = (r.u32()?, r.string()?, r.string()?);
                if !valid(key) || out.insert(key, (text.into(), base.into())).is_some() {
                    return None;
                }
            }
            Some(out)
        };
        let bases = |t: HashMap<u32, (Box<str>, Arc<str>)>| t.into_iter().map(|(key, (_, base))| (key, base)).collect();
        Some(BaseUrls {
            documents: HashMap::new(),
            links: bases(table(&is_node)?),
            constructed: bases(table(&|id| (id as usize) < sheets)?),
            styles: bases(table(&is_element)?),
            attributes: table(&is_element)?,
        })
    }

    pub(crate) fn heap_bytes(&self) -> usize {
        // (the URLs are shared by the entries of one base)
        (self.documents.capacity() + self.links.capacity() + self.constructed.capacity() + self.styles.capacity()) * 25
            + self.links.values().map(|u| u.len() + 16).sum::<usize>()
            + self.attributes.values().map(|(text, _)| text.len() + 41).sum::<usize>()
    }
}

impl Dom {
    /// Before a script moves `root` to document `doc`: the `style` attributes in its subtree, parsed in
    /// the document it leaves, keep that one's base URL. (Not in `adopt`: the parser's nodes go through
    /// it on their way to the document they are parsed for.)
    pub fn keep_style_bases(&mut self, root: NodeId, doc: NodeId) {
        let old = self.node_document(root);
        let Some(base) = self.bases.documents.get(&old).filter(|_| old != doc).cloned() else { return };
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            stack.extend(self.children(id));
            stack.extend(self.shadow_roots.get(&id));
            if self.node(id).kind != Kind::Element {
                continue;
            }
            let Some(text) = self.attr_in(id, 0, "style") else { continue };
            if self.bases.attributes.get(&id).is_none_or(|(of, _)| **of != *text) {
                let text = text.into();
                self.bases.attributes.insert(id, (text, base.clone()));
            }
        }
    }

    /// The tables of `bases`, each as a count and then (key, text, base URL): the links, the constructed
    /// sheets, the `<style>` elements and the `style` attributes.
    pub(crate) fn save_bases(&self, out: &mut Vec<u8>) {
        let mut table = |mut entries: Vec<(u32, &str, &str)>| {
            entries.sort();
            out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
            for (key, text, base) in entries {
                out.extend_from_slice(&key.to_le_bytes());
                for s in [text, base] {
                    out.extend_from_slice(&(s.len() as u32).to_le_bytes());
                    out.extend_from_slice(s.as_bytes());
                }
            }
        };
        for bases in [&self.bases.links, &self.bases.constructed, &self.bases.styles] {
            table(bases.iter().map(|(&key, base)| (key, "", &**base)).collect());
        }
        table(self.bases.attributes.iter().map(|(&key, (text, base))| (key, &**text, &**base)).collect());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DOCUMENT;

    #[test]
    fn save_and_restore_base_urls() {
        let mut d = Dom::parse("<!DOCTYPE html><link><style>p{}</style><p style='background: url(a)'>");
        let find = |d: &Dom, tag: &str| (1..d.nodes.len() as NodeId).find(|&i| d.node(i).kind == Kind::Element && d.tag(i) == tag).unwrap();
        let (link, style, p) = (find(&d, "link"), find(&d, "style"), find(&d, "p"));
        let sheet = d.new_constructed_sheet("");
        d.bases.links.insert(link, "http://h/l.css".into());
        d.bases.styles.insert(style, "http://h/1".into());
        d.bases.constructed.insert(sheet, "http://h/2".into());
        d.bases.attributes.insert(p, ("background: url(a)".into(), "http://h/1".into()));
        // (a clone's attribute was parsed with its original's)
        let copy = d.clone_node(p, true);
        assert_eq!(d.bases.attributes.get(&copy), d.bases.attributes.get(&p));
        let expected = d.bases.clone();
        d.bases.documents.insert(DOCUMENT, "http://h/3".into());
        assert_eq!(Dom::from_bytes(&d.to_bytes()).expect("restores").bases, expected);
        // an entry of something that is not there
        for wrong in [|d: &mut Dom| d.bases.constructed.insert(9, "x".into()), |d: &mut Dom| d.bases.styles.insert(DOCUMENT, "x".into()), |d: &mut Dom| d.bases.links.insert(9999, "x".into())] {
            let mut bad = d.clone();
            wrong(&mut bad);
            assert!(Dom::from_bytes(&bad.to_bytes()).is_none());
        }
    }
}
