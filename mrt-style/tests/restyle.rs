// Incremental restyle (mrt_style::restyle and StyleDom::attach_dom): after a change made through the
// recorder, as the runtime's DOM funnels make it, the restyled page has the colors a page styled from
// scratch has. Written from the behaviour of the selectors involved (CSS Selectors 4); each case also
// checks that the restyle did not restyle everything.
use mrt_style::mrt_dom::{Dom, Kind, NodeId, DOCUMENT, NONE};
use mrt_style::restyle::RestyleRecorder;
use mrt_style::{SheetCache, StyleDom};
use style_traits::values::ToCss;

const CSS: &str = "p { color: black } .on { color: red } p:first-child { color: blue } div:empty { color: green } #x { color: purple } [data-k] { color: orange } p + p { color: gray }";

fn page(body: &str) -> String {
    format!("<!DOCTYPE html><html><head><style>{CSS}</style></head><body>{body}</body></html>")
}

fn elements(dom: &Dom, tag: &str) -> Vec<NodeId> {
    (0..dom.nodes.len() as NodeId).filter(|&i| dom.node(i).kind == Kind::Element && dom.tag(i) == tag && dom.is_connected(i)).collect()
}

fn color(sd: &StyleDom, id: NodeId) -> String {
    sd.computed(id).map(|s| s.get_inherited_text().clone_color().to_css_string()).unwrap_or_default()
}

/// Styles `body`, lets `change` change the DOM through the recorder, restyles incrementally, and
/// checks every connected element against a style build from scratch. Returns the number of
/// elements whose style was computed again.
fn check(body: &str, change: impl FnOnce(&mut Dom, &mut RestyleRecorder)) -> usize {
    check_dom(Dom::parse(&page(body)), change)
}

fn check_dom(dom: Dom, change: impl FnOnce(&mut Dom, &mut RestyleRecorder)) -> usize {
    let mut sd = StyleDom::with_sheet_cache(dom, (800.0, 600.0), Default::default(), SheetCache::default());
    sd.resolve();
    let (flags, styled) = sd.restyle_state();
    let before: Vec<(NodeId, Option<*const ()>)> = (0..sd.tree.dom.nodes.len() as NodeId).map(|i| (i, sd.computed(i).map(|s| &*s as *const _ as *const ()))).collect();
    let mut recorder = RestyleRecorder::default();
    recorder.reset(flags, styled);
    let mut dom = sd.detach_dom();
    change(&mut dom, &mut recorder);
    let ops = recorder.take_ops();
    sd.attach_dom(dom.clone(), Default::default(), &ops);
    sd.resolve();

    let mut fresh = StyleDom::new(dom, (800.0, 600.0));
    fresh.resolve();
    for i in 0..fresh.tree.dom.nodes.len() as NodeId {
        if fresh.tree.dom.node(i).kind == Kind::Element && fresh.tree.dom.is_connected(i) {
            assert_eq!(color(&sd, i), color(&fresh, i), "<{}> #{i}", fresh.tree.dom.tag(i));
        }
    }
    before.iter().filter(|(i, s)| s.is_some() && sd.computed(*i).map(|n| &*n as *const _ as *const ()) != *s).count()
}

#[test]
fn a_class_change_restyles_through_the_snapshot() {
    let restyled = check("<p>a</p><p id=t>b</p><div>c</div>", |dom, r| {
        let p = elements(dom, "p")[1];
        r.attribute_will_change(dom, p, "class");
        dom.set_attribute(p, "class", "on");
        r.attribute_changed(dom, p, "class");
    });
    assert!(restyled < 3, "restyled {restyled}");
}

#[test]
fn an_attribute_change_restyles_the_element() {
    check("<p>a</p><p>b</p>", |dom, r| {
        let p = elements(dom, "p")[1];
        r.attribute_will_change(dom, p, "data-k");
        dom.set_attribute(p, "data-k", "1");
        r.attribute_changed(dom, p, "data-k");
    });
    check("<p>a</p><p id=y>b</p>", |dom, r| {
        let p = elements(dom, "p")[1];
        r.attribute_will_change(dom, p, "id");
        dom.set_attribute(p, "id", "x");
        r.attribute_changed(dom, p, "id");
    });
}

// The body's `text` and `link` attributes (GAPS B637): a changed `link` restyles the links of the document.
#[test]
fn the_colors_of_the_body_are_restyled() {
    let html = "<!DOCTYPE html><body text=#010101 link=#020202><b>x</b><a href=x>y</a><a>z</a><map><area href=x></map></body>";
    let mut sd = StyleDom::new(Dom::parse(html), (800.0, 600.0));
    sd.resolve();
    let colors = |sd: &StyleDom| ["b", "a", "area"].map(|tag| elements(&sd.tree.dom, tag).iter().map(|&e| color(sd, e)).collect::<Vec<_>>().join(" ")).join(" ");
    assert_eq!(colors(&sd), "rgb(1, 1, 1) rgb(2, 2, 2) rgb(1, 1, 1) rgb(2, 2, 2)");
    for (name, value) in [("text", Some("red")), ("link", Some("red")), ("link", Some("")), ("text", None), ("link", None), ("vlink", Some("red")), ("alink", Some("red"))] {
        check_dom(Dom::parse(html), |dom, r| {
            let body = elements(dom, "body")[0];
            r.attribute_will_change(dom, body, name);
            match value {
                Some(value) => dom.set_attribute(body, name, value),
                None => dom.remove_attribute(body, name),
            }
            r.attribute_changed(dom, body, name);
        });
    }
}

// ::part() rules (GAPS B476) follow the part's names, and the exportparts of the hosts around it, also
// when a class that the rule starts with changes at the same time.
#[test]
fn a_part_is_restyled() {
    // div (exported to the document) > a shadow tree with <section> > its shadow tree with two <b>
    let check = |export: &str, change: &dyn Fn(&mut Dom, &mut RestyleRecorder)| {
        let html = format!(
            "<!DOCTYPE html><style>div::part(a) {{ color: teal }} div::part(b) {{ color: navy }} div.on::part(c) {{ color: lime }}</style><div><section exportparts='{export}'><b part=a>x</b><b>y</b></section></div>"
        );
        let mut dom = Dom::parse(&html);
        let (div, section, parts) = (elements(&dom, "div")[0], elements(&dom, "section")[0], elements(&dom, "b"));
        for (host, children) in [(div, vec![section]), (section, parts)] {
            let root = dom.attach_shadow(host, 0).unwrap();
            for child in children {
                dom.remove_child(host, child);
                dom.insert_child(root, child, NONE);
            }
        }
        check_dom(dom, change)
    };
    let set = |dom: &mut Dom, r: &mut RestyleRecorder, id: NodeId, name: &str, value: &str| {
        r.attribute_will_change(dom, id, name);
        dom.set_attribute(id, name, value);
        r.attribute_changed(dom, id, name);
    };
    // (none computed again would mean the rule was not applied)
    assert_eq!(check("a", &|dom, r| set(dom, r, elements(dom, "b")[1], "part", "x a")), 1);
    assert!(check("a", &|dom, r| set(dom, r, elements(dom, "section")[0], "exportparts", "a: b")) > 0);
    assert!(
        check("a: c", &|dom, r| {
            set(dom, r, elements(dom, "div")[0], "class", "on");
            set(dom, r, elements(dom, "section")[0], "title", "t");
        }) > 0
    );
}

// :lang() rules (GAPS B501) follow a change of the language around an element, and reach the siblings
// of the element that lost it.
#[test]
fn a_language_change_restyles_what_is_in_it() {
    const XML: &str = "http://www.w3.org/XML/1998/namespace";
    let check = |lang: &str, change: &dyn Fn(&mut Dom, NodeId)| {
        let html = format!(
            "<!DOCTYPE html><style>b:lang(fr) {{ color: teal }} div:lang(fr) + p {{ color: navy }}</style><div {lang}><i><b>x</b></i><i lang=de><b>y</b></i></div><p>z</p>"
        );
        check_dom(Dom::parse(&html), |dom, r| {
            let div = elements(dom, "div")[0];
            r.attribute_will_change(dom, div, "lang");
            change(dom, div);
            r.attribute_changed(dom, div, "lang");
        })
    };
    // (none computed again would mean the rules were not applied)
    assert!(check("", &|dom, div| dom.set_attribute(div, "lang", "fr-CA")) > 0);
    assert!(check("lang=fr", &|dom, div| dom.set_attribute(div, "lang", "en")) > 0);
    assert!(check("lang=fr", &|dom, div| dom.remove_attribute(div, "lang")) > 0);
    assert!(check("lang=en", &|dom, div| assert!(dom.set_attribute_ns(div, XML, Some("xml"), "lang", "fr"))) > 0);
}

#[test]
fn an_insertion_before_the_first_child_restyles_it() {
    // p:first-child and p + p: the old first <p> is no longer first, and now follows a <p>
    check("<section><p>a</p><p>b</p></section>", |dom, r| {
        let section = elements(dom, "section")[0];
        let first = dom.node(section).first_child;
        let p = dom.create_element("p");
        dom.insert_child(section, p, first);
        r.content_inserted(dom, p);
    });
}

#[test]
fn a_removal_restyles_the_new_first_child() {
    check("<section><p>a</p><p>b</p><p>c</p></section>", |dom, r| {
        let first = elements(dom, "p")[0];
        r.content_will_be_removed(dom, first);
        dom.remove_child(dom.node(first).parent, first);
    });
}

#[test]
fn text_in_an_empty_element_restyles_it() {
    check("<div></div><div>x</div>", |dom, r| {
        let div = elements(dom, "div")[0];
        let t = dom.create_text("now");
        dom.insert_child(div, t, NONE);
        r.content_inserted(dom, t);
    });
    check("<div>x</div>", |dom, r| {
        let div = elements(dom, "div")[0];
        let t = dom.node(div).first_child;
        r.content_will_be_removed(dom, t);
        dom.remove_child(div, t);
    });
}

#[test]
fn a_moved_element_is_styled_in_its_new_place() {
    check("<section><p>a</p></section><div><p>b</p><p class=on>c</p></div>", |dom, r| {
        let moved = elements(dom, "p")[2];
        let section = elements(dom, "section")[0];
        r.content_will_be_removed(dom, moved);
        dom.insert_child(section, moved, dom.node(section).first_child);
        r.content_inserted(dom, moved);
    });
}

#[test]
fn a_new_sheet_restyles_everything() {
    let mut sd = StyleDom::with_sheet_cache(Dom::parse(&page("<p>a</p>")), (800.0, 600.0), Default::default(), SheetCache::default());
    sd.resolve();
    let mut dom = sd.detach_dom();
    let head = elements(&dom, "head")[0];
    let style = dom.create_element("style");
    let text = dom.create_text("p { color: yellow !important }");
    dom.insert_child(style, text, NONE);
    dom.insert_child(head, style, NONE);
    sd.attach_dom(dom, Default::default(), &[]);
    sd.resolve();
    let p = elements(&sd.tree.dom, "p")[0];
    assert_eq!(color(&sd, p), "rgb(255, 255, 0)");
}

// An element whose only snapshot is of its state (no attribute changed) when a page sheet with class
// and id rules arrives: the sheet's invalidation reads the snapshot's old class and id, which it has
// not stored (they are the element's own). Wikipedia's portal crashed the runtime here (task dee0e).
#[test]
fn a_new_sheet_after_a_state_change_reads_no_attributes_from_the_snapshot() {
    check("<p class=a>a</p><p id=t>b</p>", |dom, r| {
        let p = elements(dom, "p")[0];
        r.state_will_change(p, mrt_style::element_state_bits(dom, p));
        let head = elements(dom, "head")[0];
        let style = dom.create_element("style");
        let text = dom.create_text(".a { color: lime } #t { color: navy }");
        dom.insert_child(style, text, NONE);
        dom.insert_child(head, style, NONE);
    });
}

// `<meta name=color-scheme>` sets the colors of what has `color-scheme: normal`, and a change of it
// restyles the page, although the element itself has no style (task 1b26fccc, B524).
#[test]
fn a_color_scheme_meta_restyles_everything() {
    const DARK_TEXT: &str = "rgb(251, 251, 254)";
    let page = "<!DOCTYPE html><html><head><meta name=color-scheme></head><body><b>a</b></body></html>";
    let set = |value: &'static str| {
        move |dom: &mut Dom, r: &mut RestyleRecorder| {
            let meta = elements(dom, "meta")[0];
            r.attribute_will_change(dom, meta, "content");
            dom.set_attribute(meta, "content", value);
            r.attribute_changed(dom, meta, "content");
            assert!(!r.is_empty());
        }
    };
    for (value, text) in [("dark", DARK_TEXT), ("only dark", DARK_TEXT), ("DARK", DARK_TEXT), ("light dark", "rgb(0, 0, 0)"), ("normal", "rgb(0, 0, 0)"), ("dark, light", "rgb(0, 0, 0)")] {
        check_dom(Dom::parse(page), set(value));
        let dom = Dom::parse(&page.replace("name=color-scheme", &format!("name=color-scheme content='{value}'")));
        let mut sd = StyleDom::new(dom, (800.0, 600.0));
        sd.resolve();
        assert_eq!(color(&sd, elements(&sd.tree.dom, "b")[0]), text, "{value}");
    }
}

// What a frame element gives its document to prefer: the scheme its `color-scheme` names, or else the
// page's `<meta>`, or else what the page prefers itself (task 40d2c514, B572). That document's media
// queries and `light dark` follow it.
#[test]
fn a_frame_element_gives_its_document_a_scheme() {
    use style::queries::values::PrefersColorScheme::{self, Dark, Light};
    let given = |meta: &str, own: &str, preferred: PrefersColorScheme| {
        let dom = Dom::parse(&format!("<!DOCTYPE html><html><head><meta name=color-scheme content='{meta}'></head><body><iframe style='color-scheme: {own}'></iframe></body></html>"));
        let mut sd = StyleDom::for_document(DOCUMENT, dom, (800.0, 600.0), preferred, Default::default(), SheetCache::default());
        sd.resolve();
        sd.embedded_color_scheme(elements(&sd.tree.dom, "iframe")[0])
    };
    for (meta, own, in_light, in_dark) in [
        ("", "normal", Light, Dark), ("", "dark", Dark, Dark), ("", "light", Light, Light), ("", "light dark", Light, Dark),
        ("dark", "normal", Dark, Dark), ("light", "normal", Light, Light), ("light dark", "normal", Light, Dark), ("dark", "light", Light, Light),
    ] {
        assert_eq!((given(meta, own, Light), given(meta, own, Dark)), (in_light, in_dark), "meta {meta}, own {own}");
    }

    let page = "<!DOCTYPE html><html><head><style>b { color: red } i { color-scheme: light dark; color: light-dark(red, blue) }
        @media (prefers-color-scheme: dark) { b { color: blue } }</style></head><body><b>a</b><i>b</i></body></html>";
    let mut sd = StyleDom::new(Dom::parse(page), (800.0, 600.0));
    sd.resolve();
    for (scheme, expected) in [(Light, "rgb(255, 0, 0)"), (Dark, "rgb(0, 0, 255)"), (Light, "rgb(255, 0, 0)")] {
        sd.set_preferred_color_scheme(scheme);
        sd.apply_restyle_ops(&[]);
        sd.resolve();
        for tag in ["b", "i"] {
            assert_eq!(color(&sd, elements(&sd.tree.dom, tag)[0]), expected, "{tag}");
        }
    }
}
