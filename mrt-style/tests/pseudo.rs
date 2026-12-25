// Eager ::before / ::after styles and the lazy ::marker style, through StyleDom::pseudo_style.
use mrt_style::mrt_dom::{Dom, Kind, NodeId};
use mrt_style::style::selector_parser::PseudoElement;
use mrt_style::style::values::generics::counters::Content;
use mrt_style::StyleDom;
use style_traits::values::ToCss;

fn find(sd: &StyleDom, tag: &str) -> NodeId {
    (0..sd.tree.dom.nodes.len() as NodeId).find(|&i| sd.tree.dom.node(i).kind == Kind::Element && sd.tree.dom.tag(i) == tag).unwrap()
}

fn styled(body: &str, css: &str) -> StyleDom {
    let html = format!("<!DOCTYPE html><html><head><style>{css}</style></head><body>{body}</body></html>");
    let mut sd = StyleDom::new(Dom::parse(&html), (800.0, 600.0));
    sd.resolve();
    sd
}

#[test]
fn before_after_are_stored_and_found() {
    let sd = styled("<p>x</p><div>y</div>", "p::before{content:'a'} p::after{content:'b';display:block}");
    let p = find(&sd, "p");
    let before = sd.pseudo_style(p, PseudoElement::Before).expect("::before");
    assert!(matches!(before.get_counters().content, Content::Items(_)));
    let after = sd.pseudo_style(p, PseudoElement::After).expect("::after");
    assert_eq!(after.get_box().clone_display().to_css_string(), "block");
    assert!(sd.pseudo_style(find(&sd, "div"), PseudoElement::Before).is_none());
}

#[test]
fn content_none_and_display_none_do_not_exist() {
    let sd = styled("<p>x</p><div>y</div><span>z</span>", "p::before{content:none} div::before{content:'a';display:none} span::before{color:red}");
    assert!(sd.pseudo_style(find(&sd, "p"), PseudoElement::Before).is_none());
    assert!(sd.pseudo_style(find(&sd, "div"), PseudoElement::Before).is_none());
    assert!(sd.pseudo_style(find(&sd, "span"), PseudoElement::Before).is_none());
}

#[test]
fn marker_style_is_lazy_and_cached() {
    let sd = styled("<ol><li>q</li></ol>", "li::marker{color:red}");
    let li = find(&sd, "li");
    let a = sd.pseudo_style(li, PseudoElement::Marker).expect("::marker");
    let b = sd.pseudo_style(li, PseudoElement::Marker).unwrap();
    assert!(std::ptr::eq(&*a, &*b));
    assert_eq!(a.get_inherited_text().color.to_css_string(), "rgb(255, 0, 0)");
    // ua.css: ::marker { white-space: pre }
    assert_eq!(format!("{:?}", a.get_inherited_text().white_space_collapse), "Preserve");
}

#[test]
fn stats_count_elements_with_pseudos() {
    let sd = styled("<p>x</p><p>y</p><div>z</div>", "p::before{content:'a'} p::after{content:'b'}");
    assert_eq!(sd.eager_pseudo_stats(), (2, 2, 2));
}

#[test]
fn first_line_rules_parse_but_style_nothing_and_has_stays_off_in_sheets() {
    // B278: a list naming ::first-line (or legacy :first-line) is no longer dropped whole, as in
    // Firefox; layout never asks for the ::first-line style. :has() stays off in style rules (B76).
    let sd = styled("<p>x</p><div>y</div><span><i></i></span>",
        "p::first-line, p { color: rgb(1, 2, 3) } div:first-line, div { color: rgb(4, 5, 6) } span:has(i), span { color: rgb(7, 8, 9) }");
    let color = |tag| sd.computed(find(&sd, tag)).unwrap().get_inherited_text().clone_color().to_css_string();
    assert_eq!(color("p"), "rgb(1, 2, 3)");
    assert_eq!(color("div"), "rgb(4, 5, 6)");
    assert_eq!(color("span"), "rgb(0, 0, 0)");
}

#[test]
fn styles_for_queries_of_pseudo_elements_layout_does_not_build() {
    // B502: getComputedStyle's argument, and the page's and forms.css's rules for them.
    let parse = PseudoElement::parse_for_computed_style;
    assert_eq!(parse("::placeholder"), Some(PseudoElement::Placeholder));
    assert_eq!(parse(":First-Letter"), Some(PseudoElement::FirstLetter));
    assert_eq!(parse("::-moz-range-thumb"), Some(PseudoElement::MozRangeThumb));
    for refused in ["", "placeholder", ":placeholder", "::placeholder ", " ::placeholder", ":: placeholder", "::placeholder:hover",
        "::slider-thumb", "::-servo-anonymous-box", "::nosuch", "::part(p)", ":", "::",
        "::highlight()", "::highlight(*)", ":highlight(x)", "::highlight(x) ", "::view-transition-old(*)", "::view-transition-old(x.c)", "::-webkit-scrollbar", "::-webkit-nosuch"] {
        assert_eq!(parse(refused), None, "{refused:?}");
    }
    let sd = styled("<p>x</p><input placeholder=h><button>b</button>",
        "p::first-letter{color:rgb(1, 2, 3)} ::-moz-range-thumb:hover, p{color:rgb(4, 5, 6)} input::file-selector-button{color:rgb(7, 8, 9)}");
    let color = |tag, pseudo| sd.pseudo_style_for_query(find(&sd, tag), pseudo).unwrap().get_inherited_text().clone_color().to_css_string();
    assert_eq!(color("p", PseudoElement::FirstLetter), "rgb(1, 2, 3)");
    assert_eq!(color("p", PseudoElement::Selection), "rgb(4, 5, 6)");
    assert_eq!(color("input", PseudoElement::FileSelectorButton), "rgb(7, 8, 9)");
    let display = |pseudo| sd.pseudo_style_for_query(find(&sd, "input"), pseudo).unwrap().get_box().clone_display().to_css_string();
    assert_eq!(display(PseudoElement::Placeholder), "inline-block");
    assert_eq!(display(PseudoElement::FileSelectorButton), "inline-block");
    assert_eq!(sd.computed(find(&sd, "button")).unwrap().get_box().clone_display().to_css_string(), "inline-block");
}

#[test]
fn pseudo_elements_with_an_argument_or_after_another_one() {
    // B534: a list naming one of these is kept, and a rule applies only to the argument it names.
    let names = "::highlight(*), ::highlight(a), ::view-transition, ::view-transition-old(*.c), ::-webkit-nosuch:hover, ::-webkit-scrollbar, ::slotted(b)::before, ::before::marker";
    let sd = styled("<p>x</p>", &format!("{names}, p {{ color: rgb(1, 2, 3) }} \
        p::highlight(a) {{ color: rgb(4, 5, 6) }} p::highlight(*) {{ color: rgb(7, 8, 9) }} \
        p::view-transition-new(\\*) {{ color: rgb(1, 1, 1) }} p::view-transition-new(n) {{ color: rgb(2, 2, 2) }} p::view-transition-new(*) {{ color: rgb(3, 3, 3) }}"));
    let p = find(&sd, "p");
    assert_eq!(sd.computed(p).unwrap().get_inherited_text().clone_color().to_css_string(), "rgb(1, 2, 3)");
    let color = |argument| {
        let pseudo = PseudoElement::parse_for_computed_style(argument).unwrap();
        sd.pseudo_style_for_query(p, pseudo).unwrap().get_inherited_text().clone_color().to_css_string()
    };
    assert_eq!(color("::highlight(a)"), "rgb(4, 5, 6)");
    assert_eq!(color("::highlight(b)"), "rgb(7, 8, 9)");
    assert_eq!(color("::view-transition-new(n)"), "rgb(2, 2, 2)");
    assert_eq!(color("::view-transition-new(m)"), "rgb(3, 3, 3)");
}
