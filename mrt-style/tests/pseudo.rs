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

#[test]
fn an_active_view_transition_has_pseudo_classes_and_pseudo_elements() {
    // B603: the root matches while a transition is active, and restyles when it starts and ends; its
    // pseudo-elements inherit from each other and have the browser's animations below the page's rules.
    use mrt_style::mrt_dom::{ActiveViewTransition, CapturedElement, PseudoAnimation, ScriptKeyframe};
    use mrt_style::style::properties::LonghandId;
    let mut sd = styled("<p>x</p>",
        ":active-view-transition { --a: 1 } :active-view-transition-type(go, back) p { color: rgb(1, 1, 1) } \
         p { view-transition-name: card; view-transition-class: c } div { view-transition-name: none } \
         ::view-transition-group(*.c) { animation-duration: 3s } ::view-transition-new(gone):only-child { color: rgb(2, 2, 2) } \
         ::view-transition-new(added):only-child { animation-name: mine } ::view-transition-old(*):only-child { color: rgb(3, 3, 3) } ::view-transition-old(gone) { animation: none }");
    let root = find(&sd, "html");
    let captured_box = mrt_style::CapturedBox { fragments: 1, size: (30.5, 20.0), transform: [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 8.0, 4.0, 0.0, 1.0] };
    let group_style = sd.view_transition_names(|_| Some(captured_box)).remove(1).group_style;
    let names: Vec<_> = sd.view_transition_names(|_| Some(captured_box)).into_iter().map(|n| (n.name, n.classes)).collect();
    assert_eq!(names, [("root".to_string(), vec![]), ("card".to_string(), vec!["c".to_string()])]);
    assert_eq!(sd.view_transition_names(|_| None).len(), 0);
    let value = |sd: &StyleDom, name: &str, property: fn(&mrt_style::style::properties::ComputedValues) -> String| {
        let pseudo = PseudoElement::parse_for_computed_style(name).unwrap();
        property(&sd.pseudo_style_for_query(root, pseudo).unwrap())
    };
    let animation = |s: &mrt_style::style::properties::ComputedValues| {
        let ui = s.get_ui();
        format!("{} {}", (0..ui.animation_name_count()).map(|i| ui.animation_name_at(i).to_css_string()).collect::<Vec<_>>().join(","), ui.animation_duration_at(0).to_css_string())
    };
    assert_eq!(value(&sd, "::view-transition-new(card)", animation), "none 0s");
    let captured = |name: &str, classes: &[&str], old, new| CapturedElement { name: name.into(), classes: classes.iter().map(|&c| c.into()).collect(), old, new,
        old_style: "width: 10px; height: 10px; transform: matrix3d(1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1); backdrop-filter: none".into(), new_style: group_style.as_str().into() };
    sd.tree.dom.view_transitions.insert(root, ActiveViewTransition {
        types: vec!["back".into()],
        captured: vec![captured("root", &[], true, true), captured("card", &["c"], true, true), captured("gone", &[], true, false), captured("added", &[], false, true)],
        animations: Vec::new(),
    });
    for (pseudo, want) in [
        ("::view-transition-group(root)", "-ua-view-transition-group-anim-root 0.25s"),
        ("::view-transition-group(card)", "-ua-view-transition-group-anim-card 3s"),
        ("::view-transition-image-pair(card)", "none 3s"),
        ("::view-transition-old(card)", "-ua-view-transition-fade-out,-ua-mix-blend-mode-plus-lighter 3s"),
        ("::view-transition-new(card)", "-ua-view-transition-fade-in,-ua-mix-blend-mode-plus-lighter 3s"),
        ("::view-transition-group(gone)", "none 0.25s"),
        ("::view-transition-old(gone)", "none 0s"),
        ("::view-transition-new(added)", "mine 0.25s"),
        ("::view-transition-old(added)", "none 0s"),
        ("::view-transition-group(other)", "none 0.25s"),
    ] {
        assert_eq!(value(&sd, pseudo, animation), want, "{pseudo}");
    }
    let color = |s: &mrt_style::style::properties::ComputedValues| s.get_inherited_text().color.to_css_string();
    assert_eq!(value(&sd, "::view-transition-old(gone)", color), "rgb(3, 3, 3)");
    assert_eq!(value(&sd, "::view-transition-old(card)", color), "rgb(0, 0, 0)");
    assert_eq!(value(&sd, "::view-transition-new(gone)", color), "rgb(0, 0, 0)");
    // B612: the group is where the new element is, and its animation goes there from the old one's place
    let place = |s: &mrt_style::style::properties::ComputedValues| {
        [LonghandId::Width, LonghandId::Height, LonghandId::Transform, LonghandId::Opacity].map(|l| mrt_style::computed::longhand_value(s, l)).join(" ")
    };
    let matrix = |x, y| format!("matrix3d(1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, {x}, {y}, 0, 1)");
    assert_eq!(value(&sd, "::view-transition-group(card)", place), format!("30.5px 20px {} 1", matrix(8, 4)));
    assert_eq!(value(&sd, "::view-transition-group(gone)", place), format!("10px 10px {} 1", matrix(0, 0)));
    let group = "-ua-view-transition-group-anim-card";
    let keyframes = sd.css_animation_keyframes(root, PseudoElement::parse_for_computed_style("::view-transition-group(card)"), group).unwrap();
    assert_eq!(keyframes.iter().map(|k| (k.offset, &*k.easing, k.composite, &*k.values[1].0, &*k.values[1].1)).collect::<Vec<_>>(), [(0.0, "ease", "auto", "width", "10px"), (1.0, "ease", "auto", "width", "30.5px")]);
    sd.tree.dom.view_transitions.get_mut(&root).unwrap().animations = vec![PseudoAnimation { pseudo: "::view-transition-group(card)".into(), name: Some(group.into()), progress: 0.5, composite: "replace".into(), keyframes: Vec::new() }];
    assert_eq!(value(&sd, "::view-transition-group(card)", |s| format!("{} {}", mrt_style::computed::longhand_value(s, LonghandId::Width), mrt_style::computed::longhand_value(s, LonghandId::Height))), "26.4493px 18.024px");
    let script = |offset, css: &str| ScriptKeyframe { offset, easing: "linear".into(), composite: "auto".into(), css: css.into() };
    sd.tree.dom.view_transitions.get_mut(&root).unwrap().animations = vec![
        PseudoAnimation { pseudo: "::view-transition-group(card)".into(), name: Some(group.into()), progress: 1.0, composite: "replace".into(), keyframes: Vec::new() },
        PseudoAnimation { pseudo: "::view-transition-group(card)".into(), name: None, progress: 0.25, composite: "replace".into(), keyframes: vec![script(0.0, "height: 100px"), script(1.0, "height: 200px; opacity: 0")] },
    ];
    assert_eq!(value(&sd, "::view-transition-group(card)", place), format!("30.5px 125px {} 0.75", matrix(8, 4)));
}

#[test]
fn keyframes_of_a_css_animation() {
    // B612: the element's own values fill in what the first and the last keyframe lack, without those of
    // the animation itself; variables have their values
    let sd = styled("<p>x</p>", "@keyframes a { 50% { left: var(--l); animation-composition: add } to { left: 9px; top: 1px !important; animation-timing-function: linear } } \
        p { --l: 5px; left: 3px; animation: a 10s -5s paused }");
    let keyframes = sd.css_animation_keyframes(find(&sd, "p"), None, "a").unwrap();
    let rows: Vec<_> = keyframes.iter().map(|k| format!("{} {} {} {:?}", k.offset, k.easing, k.composite, k.values)).collect();
    assert_eq!(rows, [r#"0 ease replace [("left", "3px")]"#, r#"0.5 ease add [("left", "5px")]"#, r#"1 linear auto [("left", "9px")]"#]);
    assert!(sd.css_animation_keyframes(find(&sd, "p"), None, "b").is_none());
}

#[test]
fn the_last_view_transition_rule_in_effect_decides_for_the_document() {
    // B611: whether a navigation from or to the document makes a view transition, and its types.
    for (css, want) in [
        ("p { color: red }", None),
        ("@view-transition { navigation: auto }", Some(vec![])),
        ("@view-transition { types: a b; navigation: auto }", Some(vec!["a", "b"])),
        ("@view-transition { types: a -ua-b; navigation: auto }", Some(vec![])),
        ("@view-transition { types: a }", None),
        ("@view-transition { navigation: auto } @view-transition { navigation: none }", None),
        ("@view-transition { navigation: none } @view-transition { navigation: auto; types: c }", Some(vec!["c"])),
        ("@view-transition { navigation: auto } @media print { @view-transition { navigation: none } }", Some(vec![])),
        ("@view-transition { navigation: auto } @layer q { @view-transition { navigation: none } }", Some(vec![])),
    ] {
        let types = styled("<p>x</p>", css).view_transition_rule();
        assert_eq!(types, want.map(|types: Vec<&str>| types.into_iter().map(String::from).collect::<Vec<_>>()), "{css}");
    }
}

#[test]
fn an_open_popover_and_a_modal_dialog_match_and_are_shown() {
    // B569: html.css shows a popover only while it matches :popover-open; the sibling's rule follows too.
    use mrt_style::mrt_dom::{FORM_MODAL, FORM_POPOVER_OPEN, FORM_SHOWN};
    let html = "<!DOCTYPE html><style>:popover-open + p { color: rgb(1, 1, 1) } :modal { color: rgb(2, 2, 2) } \
        dialog:not(:modal) { color: rgb(3, 3, 3) }</style><div popover>x</div><p>y</p><dialog open>z</dialog>";
    let seen = |shown: bool| {
        let mut sd = StyleDom::new(Dom::parse(html), (800.0, 600.0));
        let (popover, p, dialog) = (find(&sd, "div"), find(&sd, "p"), find(&sd, "dialog"));
        if shown {
            sd.tree.dom.set_form_state(popover, FORM_SHOWN | FORM_POPOVER_OPEN, FORM_SHOWN | FORM_POPOVER_OPEN);
            sd.tree.dom.set_form_state(dialog, FORM_SHOWN | FORM_MODAL, FORM_SHOWN | FORM_MODAL);
        }
        sd.resolve();
        let color = |id| sd.computed(id).unwrap().get_inherited_text().clone_color().to_css_string();
        (sd.computed(popover).unwrap().get_box().clone_display().to_css_string(), color(p), color(dialog))
    };
    assert_eq!(seen(false), ("none".into(), "rgb(0, 0, 0)".into(), "rgb(3, 3, 3)".into()));
    assert_eq!(seen(true), ("block".into(), "rgb(1, 1, 1)".into(), "rgb(2, 2, 2)".into()));
}
