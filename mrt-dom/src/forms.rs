//! Form controls' state for selectors: what `:valid`, `:invalid`, `:checked`, `:indeterminate`,
//! `:required`, `:optional` and `:placeholder-shown` match (Gecko keeps these as `ElementState` bits
//! that each control updates: dom/html/ConstraintValidation.cpp, HTMLInputElement,
//! HTMLTextAreaElement, HTMLSelectElement, HTMLOptionElement, HTMLFieldSetElement, HTMLFormElement).
//!
//! The values themselves stay in the JS layer (bridge.js: a dirty value, a custom error's message); the arena keeps, per element, only what selectors need of them
//! (`Dom::form_state`, `FORM_*`, and `Dom::dirty_value`), written by bridge.js whenever it changes them and saved with the
//! page. Everything else is worked out here from the attributes and the tree when asked, so
//! `validity.valueMissing` and `willValidate` (which bridge.js reads from here) and `:invalid` agree.
//!
//! The checks of a value itself (its type, pattern, length, range and step) are validity.rs's.
use crate::validity::{email_value, trim};
use crate::{Dom, Kind, NodeId, NONE, NS_HTML};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

/// Whether a document with these `<meta>` elements, in tree order, gives dark colors to what has
/// `color-scheme: normal`; the last argument: whether it is in `Dom::dark_documents` (mrt-style's
/// `metas_are_dark`, which parses the elements' CSS). The program that has
/// the style system sets it; without it every document is light.
pub static METAS_ARE_DARK: OnceLock<fn(&Dom, &[NodeId], bool) -> bool> = OnceLock::new();

/// `Dom::form_state` bits, written by bridge.js (`FORM_COLOR_DARK` here).
/// An input in the value mode or a textarea has a dirty value (set by script or typed): its value is
/// not the default one.
pub const FORM_VALUE_DIRTY: u32 = 1 << 0;
/// The dirty value is the empty string.
pub const FORM_VALUE_EMPTY: u32 = 1 << 1;
/// A checkbox's or radio's checkedness was set (Gecko's mCheckedChanged): `FORM_CHECKED` is it, not
/// the `checked` attribute.
pub const FORM_CHECKED_SET: u32 = 1 << 2;
pub const FORM_CHECKED: u32 = 1 << 3;
/// `setCustomValidity` with a message that is not empty.
pub const FORM_CUSTOM_ERROR: u32 = 1 << 4;
/// An option's selectedness was set by script (mSelectedChanged): `FORM_SELECTED` is it, not the
/// `selected` attribute.
pub const FORM_SELECTED_SET: u32 = 1 << 5;
pub const FORM_SELECTED: u32 = 1 << 6;
/// A select for which script chose no option (selectedIndex -1).
pub const FORM_SELECT_NONE: u32 = 1 << 7;
/// The option a single select picked by default when none is selected (bridge.js `defaultPicks`).
pub const FORM_DEFAULT_PICK: u32 = 1 << 8;
/// A checkbox's `indeterminate` IDL attribute.
pub const FORM_INDETERMINATE: u32 = 1 << 9;
/// A form-associated custom element (`static formAssociated = true`) that is custom: it is a form
/// control, with a form owner, a disabled state and a validity of its own (task fddfa). Set by the
/// C++ layer when its constructor has run.
pub const FORM_CUSTOM_CONTROL: u32 = 1 << 10;
/// Any HTML element that is an open popover (`:popover-open`), and a dialog opened by showModal()
/// (`:modal`); task 56a13. `FORM_SHOWN` is set for both, also while a popover that no longer matches
/// `:popover-open` is still being hidden: `Dom::shown_elements` lists the elements that have it.
pub const FORM_POPOVER_OPEN: u32 = 1 << 11;
pub const FORM_MODAL: u32 = 1 << 12;
pub const FORM_SHOWN: u32 = 1 << 13;
/// The default value of a color input was computed with a dark color scheme (`Dom::keep_color_scheme`).
pub const FORM_COLOR_DARK: u32 = 1 << 14;
/// The value was last changed by someone typing, not by script (Gecko's mLastValueChangeWasInteractive).
pub const FORM_VALUE_TYPED: u32 = 1 << 15;
/// The validity flags `ElementInternals.setValidity` gave such an element, but customError, which is
/// `FORM_CUSTOM_ERROR` as for the other controls. (Bits 16 and 17 are `mrt_dom_form_state`'s.)
pub const FORM_SET_VALUE_MISSING: u32 = 1 << 18;
/// typeMismatch, patternMismatch, tooLong, tooShort, rangeUnderflow, rangeOverflow, stepMismatch and
/// badInput, in this order.
pub const FORM_SET_OTHER_ERRORS: u32 = 0xff << 19;
/// A text control for which Firefox has made an editor (the host's `mrt_dom_event_reaches`): from then on
/// a value that moves its caret queues a `selectionchange` event, while the control is displayed.
pub const FORM_TEXT_EDITOR: u32 = 1 << 27;
/// A dialog that bridge.js has in its list of open dialogs (Gecko's `Document::mOpenDialogs`), modal or
/// not: `Dom::open_dialogs` lists them.
pub const FORM_OPEN_DIALOG: u32 = 1 << 28;
pub const FORM_STATE_ALL: u32 = ((1 << 16) - 1) | FORM_SET_VALUE_MISSING | FORM_SET_OTHER_ERRORS | FORM_TEXT_EDITOR | FORM_OPEN_DIALOG;

/// What a copy of an input or textarea keeps (HTML's cloning steps; Gecko's HTMLInputElement::Clone and
/// HTMLTextAreaElement::CopyInnerTo): not a custom error, nor an option's selectedness.
pub const FORM_CLONED: u32 = FORM_VALUE_DIRTY | FORM_VALUE_EMPTY | FORM_VALUE_TYPED | FORM_CHECKED_SET | FORM_CHECKED | FORM_INDETERMINATE;

/// The selector state of a form-related element (`Dom::form_selector_state`), as Gecko's
/// `ElementState` bits would have them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FormSelectorState {
    /// `Some(true)` for `:valid`, `Some(false)` for `:invalid`, `None` for neither.
    pub valid: Option<bool>,
    /// `Some(true)` for `:required`, `Some(false)` for `:optional`, `None` for neither.
    pub required: Option<bool>,
    pub checked: bool,
    pub indeterminate: bool,
    pub placeholder_shown: bool,
}

/// Input types whose value the text sanitization does not change (bridge.js `OTHER_SANITIZED`).
const OTHER_SANITIZED: [&str; 6] = ["number", "range", "color", "date", "time", "datetime-local"];
/// Input types in the default value mode (bridge.js `DEFAULT_MODE`).
const DEFAULT_MODE: [&str; 5] = ["hidden", "submit", "image", "reset", "button"];

/// Whether `v` is a valid value of an input of type `t`: number, date, time or datetime-local (Gecko's
/// StringToDecimal, IsValidDate, IsValidTime and IsValidDateTimeLocal). An invalid one is sanitized to "".
pub fn input_value_is_valid(t: &str, v: &str) -> bool {
    match t {
        "number" => is_valid_number(v),
        "date" => is_valid_date(v),
        "time" => is_valid_time(v),
        "datetime-local" => v.split_once('T').or_else(|| v.split_once(' ')).is_some_and(|(date, time)| is_valid_date(date) && is_valid_time(time)),
        _ => true,
    }
}

/// HTML's valid floating-point number (nsContentUtils::ParseHTMLFloatingPointNumber), finite as a double.
fn is_valid_number(v: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let (mantissa, exponent) = v.split_once(['e', 'E']).map_or((v, None), |(m, e)| (m, Some(e)));
    let unsigned = mantissa.strip_prefix('-').unwrap_or(mantissa);
    let valid = match unsigned.split_once('.') {
        Some((whole, fraction)) => (whole.is_empty() || digits(whole)) && digits(fraction),
        None => digits(unsigned),
    };
    valid && exponent.is_none_or(|e| digits(e.strip_prefix(['+', '-']).unwrap_or(e))) && v.parse::<f64>().is_ok_and(f64::is_finite)
}

/// yyyy-mm-dd, the year of four digits or more, from 1 (HTMLInputElement::ParseDate).
fn is_valid_date(v: &str) -> bool {
    let mut parts = v.split('-');
    let (Some(year), Some(month), Some(day), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    if year.len() < 4 || month.len() != 2 || day.len() != 2 || !v.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
        return false;
    }
    let (Ok(year), Ok(month), Ok(day)) = (year.parse::<i32>(), month.parse::<u32>(), day.parse::<u32>()) else {
        return false;
    };
    let days = match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return false,
    };
    year > 0 && (1..=days).contains(&day)
}

/// hh:mm, hh:mm:ss or hh:mm:ss with one to three digits of a fraction (HTMLInputElement::ParseTime).
fn is_valid_time(v: &str) -> bool {
    let b = v.as_bytes();
    let field = |at: usize, max: u8| b[at].is_ascii_digit() && b[at + 1].is_ascii_digit() && (b[at] - b'0') * 10 + b[at + 1] - b'0' <= max;
    matches!(b.len(), 5 | 8 | 10..=12)
        && field(0, 23)
        && b[2] == b':'
        && field(3, 59)
        && (b.len() == 5 || b[5] == b':' && field(6, 59))
        && (b.len() <= 8 || b[8] == b'.' && b[9..].iter().all(u8::is_ascii_digit))
}

/// A number input's default value `v` read as a number of a language (ICUUtils::ParseNumber), as the value
/// it is: bridge.js's `localNumber` for one language. `sample` is 1.5 as that language writes it, which
/// gives its decimal separator; `digit` is the value of a decimal digit of any script.
pub fn local_number(v: &str, sample: &str, digit: &dyn Fn(char) -> Option<u32>) -> Option<String> {
    let point: String = sample.chars().filter(|&c| digit(c).is_none()).collect();
    if point.is_empty() || point != "." && v.contains('.') {
        return None;
    }
    let after_mark = v.strip_prefix(['\u{61c}', '\u{200e}', '\u{200f}']).unwrap_or(v);
    let (sign, unsigned) = after_mark.strip_prefix(['-', '\u{2212}']).map_or(("", v), |rest| ("-", rest));
    // (ICU takes a comma and the Arabic separator for each other)
    let unsigned = if matches!(&*point, "," | "\u{66b}") { unsigned.replace([',', '\u{66b}'], ".") } else { unsigned.replace(&point, ".") };
    let mut text = String::from(sign);
    for c in unsigned.chars() {
        text.push(if c == '.' { c } else { char::from_digit(digit(c)?, 10)? });
    }
    let digits = text.bytes().filter(u8::is_ascii_digit).count();
    if digits == 0 || text.matches('.').count() > 1 {
        return None;
    }
    text.parse::<f64>().ok().filter(|n| n.is_finite()).map(decimal_text)
}

/// A finite number as Gecko's Decimal::toString writes it (bridge.js's `decimalText` of `decimalOf`):
/// at most 18 digits, and 15 or so where there is a fraction.
fn decimal_text(n: f64) -> String {
    if n == 0.0 {
        return "0".to_string();
    }
    // the shortest digits that give `n`, as c * 10^e
    let shortest = format!("{:e}", n.abs());
    let (mantissa, exponent) = shortest.split_once('e').unwrap();
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let mut c: u128 = format!("{whole}{fraction}").parse().unwrap();
    let mut e = exponent.parse::<i32>().unwrap() - fraction.len() as i32;
    // (JavaScript writes an integer below 1e21 in full, so its digits count)
    if e > 0 && n.abs() < 1e21 {
        c *= 10u128.pow(e as u32);
        e = 0;
    }
    while c >= 1_000_000_000_000_000_000 {
        c /= 10;
        e += 1;
    }
    let mut last = 0;
    while e < 0 && c >= 1_000_000_000_000_000 {
        last = c % 10;
        c /= 10;
        e += 1;
    }
    c += (last >= 5) as u128;
    while e < 0 && c % 10 == 0 {
        c /= 10;
        e += 1;
    }
    let (sign, digits) = (if n < 0.0 { "-" } else { "" }, c.to_string());
    let top = e + digits.len() as i32 - 1;
    if e == 0 {
        return format!("{sign}{digits}");
    }
    if e < 0 && top >= 0 {
        let (whole, fraction) = digits.split_at(top as usize + 1);
        return format!("{sign}{whole}.{fraction}");
    }
    if e < 0 && top >= -6 {
        return format!("{sign}0.{}{digits}", "0".repeat((-top - 1) as usize));
    }
    let (first, rest) = digits.split_at(1);
    let rest = rest.trim_end_matches('0');
    let point = if rest.is_empty() { "" } else { "." };
    match top {
        0 => format!("{sign}{first}{point}{rest}"),
        1.. => format!("{sign}{first}{point}{rest}e+{top}"),
        _ => format!("{sign}{first}{point}{rest}e{top}"),
    }
}

/// Whether a number input reads its default value `v` as a number of one of its languages (Gecko's
/// ICUUtils::ParseNumber): any digits, and a comma for the fraction in a language other than English.
/// The arena has no locale data; bridge.js's `localNumber` has the value itself.
fn may_be_local_number<'a>(v: &str, mut languages: impl Iterator<Item = Cow<'a, str>>) -> bool {
    let english = languages.all(|l| l.get(..2).is_some_and(|l| l.eq_ignore_ascii_case("en")));
    let unsigned = v.strip_prefix(['-', '\u{2212}']).unwrap_or(v);
    let mut points = 0;
    unsigned.chars().any(char::is_numeric)
        && unsigned.chars().all(|c| {
            let point = c == '.' || !english && matches!(c, ',' | '\u{66b}');
            points += point as u32;
            point || c.is_numeric()
        })
        && points <= 1
}

/// What a radio button's state needs of its group.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RadioGroup {
    pub(crate) required: bool,
    pub(crate) checked: bool,
}

/// The radio groups of one tree, by form owner (`NONE` for none) and name.
#[derive(Default)]
struct TreeRadioGroups {
    groups: HashMap<NodeId, HashMap<Box<str>, RadioGroup>>,
    /// A radio has a `form` attribute, so any element's `id` can decide its form owner.
    follow_ids: bool,
}

/// The radio groups of each tree whose radios' states were asked for, by the tree's root, kept until
/// a change they follow (`Dom::radio_groups_follow_*`).
///
/// Finding a group takes a walk of its tree, and a restyle or a script's loop asks for the state of
/// each radio. Not page state: neither saved nor cloned. The lock is for the threads that style.
#[derive(Default)]
pub(crate) struct RadioGroups(Mutex<HashMap<NodeId, TreeRadioGroups>>);

impl Clone for RadioGroups {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl RadioGroups {
    fn trees(&mut self) -> &mut HashMap<NodeId, TreeRadioGroups> {
        self.0.get_mut().unwrap_or_else(|e| e.into_inner())
    }
}

/// The elements whose form owner the parser can set (Gecko's SetFormElement).
const PARSER_TIED: [&str; 8] = ["button", "fieldset", "img", "input", "object", "output", "select", "textarea"];

/// The form owners that the tree does not show. In `<table><form><tr><td><input>` the form ends up
/// empty beside the row, and the parser still makes it the input's owner. An image counts as a control
/// here, but for the `form` attribute, which it does not have. Page state, kept through hibernation; a
/// clone of a node has none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParserForms {
    /// Each such control's form, while neither has left the tree without the other and the control
    /// has had no `form` attribute.
    pub(crate) owners: HashMap<NodeId, NodeId>,
    /// The controls that lost such an owner while inside another form: they have none until they are
    /// inserted again.
    pub(crate) ownerless: HashSet<NodeId>,
}

/// What an element's `dir` attribute says: a direction (whether right to left), automatic, or nothing.
enum DirState {
    Fixed(bool),
    Auto,
    Inherit,
}

impl Dom {
    /// The parser made `control` with `form` as its form element pointer, and just inserted it
    /// (nsHtml5TreeOperation::SetFormElement): the form is its owner, unless it has a `form`
    /// attribute or the two are in different trees. Kept only where the tree gives another answer.
    pub(crate) fn set_parser_form(&mut self, control: NodeId, form: NodeId) {
        if self.html_tag(control).is_some_and(|t| PARSER_TIED.contains(&t))
            && self.form_attribute(control).is_none()
            && self.form_ancestor(control) != form
            && self.tree_root(control) == self.tree_root(form)
        {
            self.parser_forms.owners.insert(control, form);
        }
    }

    /// Whether a control's owner is not what its `form` attribute and ancestors say (`ParserForms`).
    pub fn has_hidden_form_owner(&self, control: NodeId) -> bool {
        self.parser_forms.owners.contains_key(&control) || self.parser_forms.ownerless.contains(&control)
    }

    /// Whether any element has such an owner.
    pub fn has_hidden_form_owners(&self) -> bool {
        !self.parser_forms.owners.is_empty() || !self.parser_forms.ownerless.is_empty()
    }

    /// The form the parser gave a control, where the tree does not show it (`ParserForms`).
    fn parser_form(&self, control: NodeId) -> Option<NodeId> {
        self.parser_forms.owners.get(&control).copied()
    }

    /// The controls whose owner is `form` by the parser only.
    fn parser_controls(&self, form: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        self.parser_forms.owners.iter().filter(move |&(_, &f)| f == form).map(|(&c, _)| c)
    }

    /// Call when the subtree of `root` has left its parent: ends the parser's ties that do not
    /// survive it.
    ///
    /// A control in the subtree keeps its form if that is in it too, or if it is below any form there
    /// (nsGenericHTMLFormElement::UnbindFromTree, FindAncestorForm); the subtree's root never does. A
    /// control left behind loses a form that went (HTMLFormElement's CollectOrphans).
    pub(crate) fn parser_forms_follow_removal(&mut self, root: NodeId) {
        if self.parser_forms.owners.is_empty() {
            return;
        }
        let mut lost: Vec<NodeId> = Vec::new();
        for n in std::iter::once(root).chain(self.descendants(root)) {
            if let Some(form) = self.parser_form(n) {
                if n == root || (self.form_ancestor(n) == NONE && !self.is_inclusive_descendant(form, root)) {
                    lost.push(n);
                }
            }
            if self.html_tag(n) == Some("form") {
                lost.extend(self.parser_controls(n).filter(|&c| !self.is_inclusive_descendant(c, root)));
            }
        }
        for control in lost {
            self.parser_forms.owners.remove(&control);
            if self.form_ancestor(control) != NONE {
                self.parser_forms.ownerless.insert(control);
            }
        }
    }

    /// Call when the subtree of `root` has been inserted: its controls look for their owner again.
    pub(crate) fn parser_forms_follow_insertion(&mut self, root: NodeId) {
        let found: Vec<NodeId> = self.parser_forms.ownerless.iter().copied().filter(|&c| self.is_inclusive_descendant(c, root)).collect();
        for control in found {
            self.parser_forms.ownerless.remove(&control);
        }
    }

    /// Call when attribute `name` (in no namespace) of `id` is set: a `form` attribute decides the
    /// owner from now on, and its removal does not bring the parser's back.
    pub(crate) fn parser_forms_follow_attribute(&mut self, id: NodeId, name: &str) {
        if name == "form" && self.html_tag(id) != Some("img") {
            self.parser_forms.owners.remove(&id);
            self.parser_forms.ownerless.remove(&id);
        }
    }

    /// An element's `FORM_*` bits (0 for none).
    pub fn form_state(&self, id: NodeId) -> u32 {
        self.form_state.get(&id).copied().unwrap_or(0)
    }

    /// Whether `id` is an HTML textarea or an input edited as a line of text (Gecko's
    /// `IsSingleLineTextControl`).
    pub fn is_text_control(&self, id: NodeId) -> bool {
        match self.html_tag(id) {
            Some("textarea") => true,
            Some("input") => {
                let t = self.input_type(id);
                t == "number" || crate::validity::is_single_line_text(&t)
            }
            _ => false,
        }
    }

    /// Replaces the bits of `mask` in an element's `FORM_*` bits with those of `bits`.
    pub fn set_form_state(&mut self, id: NodeId, mask: u32, bits: u32) {
        let old = self.form_state(id);
        let mut new = (old & !mask) | (bits & mask & FORM_STATE_ALL);
        if new & FORM_VALUE_DIRTY == 0 {
            new &= !FORM_VALUE_TYPED;
        }
        // (a new dirty value is given after its bits: set_dirty_value)
        if mask & FORM_VALUE_DIRTY != 0 {
            self.dirty_values.remove(&id);
        }
        if (old ^ new) & (FORM_CHECKED_SET | FORM_CHECKED) != 0 && self.is_radio(id) {
            self.radio_groups.trees().clear();
        }
        if (old ^ new) & FORM_SHOWN != 0 {
            self.shown_elements.retain(|&e| e != id);
            if new & FORM_SHOWN != 0 {
                self.shown_elements.push(id);
            }
        }
        if (old ^ new) & FORM_OPEN_DIALOG != 0 {
            self.open_dialogs.retain(|&e| e != id);
            if new & FORM_OPEN_DIALOG != 0 {
                self.open_dialogs.push(id);
            }
        }
        if new == 0 {
            self.form_state.remove(&id);
        } else {
            self.form_state.insert(id, new);
        }
    }

    /// The modal dialog of document `doc` that was opened last, or `NONE`. The rest of the document is
    /// inert while there is one.
    pub fn topmost_modal(&self, doc: NodeId) -> NodeId {
        let modal = |&e: &NodeId| self.form_state(e) & FORM_MODAL != 0 && self.node_document(e) == doc;
        self.shown_elements.iter().rev().copied().find(modal).unwrap_or(NONE)
    }

    /// The dialogs in document `doc`, in its shadow trees too, that have the `open` attribute but are
    /// not in `open_dialogs`: the parser or script inserted them so. In the order they were made.
    pub fn unlisted_open_dialogs(&self, doc: NodeId) -> Vec<NodeId> {
        (0..self.nodes.len() as NodeId).filter(|&id| {
            self.node(id).kind == Kind::Element && self.node(id).ns == crate::NS_HTML && self.tag(id) == "dialog"
                && self.get_attribute(id, "open").is_some() && self.form_state(id) & FORM_OPEN_DIALOG == 0
                && self.is_connected_to(id, doc)
        }).collect()
    }

    /// Whether an open popover or a dialog that is modal or in `open_dialogs` is `root` or below it, in
    /// its shadow trees too.
    pub fn shown_within(&self, root: NodeId) -> bool {
        self.shown_elements.iter().chain(&self.open_dialogs).any(|&shown| {
            let mut n = shown;
            while n != NONE && n != root {
                let parent = self.node(n).parent;
                n = if parent != NONE { parent } else { self.host(n) };
            }
            n == root
        })
    }

    /// Computes the default value of `id` again if it is a color input: keeps the color scheme its node
    /// document has now, which the value's system colors and `light-dark()` go by until the next call, and
    /// the viewport its lengths go by (`color_viewports`).
    ///
    /// Gecko computes the value once and keeps the string (HTMLInputElement::SetDefaultValueAsValue): when
    /// the input is made, when its type, value, alpha or colorspace changes, and at a form reset. The arena
    /// keeps only what the string depends on, and whoever reads the value computes it from the attributes.
    pub fn keep_color_scheme(&mut self, id: NodeId) {
        self.keep_color_scheme_of(id, None);
    }

    /// `keep_color_scheme` for every color input of `doc`, a document just copied or parsed: each goes by
    /// the `<meta>` elements before it, since Gecko makes the nodes in tree order, a copied shadow tree's
    /// before its host's children (nsINode::CloneAndAdopt).
    pub fn keep_color_schemes_of_new(&mut self, doc: NodeId) {
        let (mut metas, mut stack) = (Vec::new(), vec![(doc, false)]);
        while let Some((n, in_shadow)) = stack.pop() {
            if !in_shadow && self.is_html_element(n, "meta") {
                metas.push(n);
            }
            self.keep_color_scheme_of(n, Some(&metas));
            let first = stack.len();
            stack.extend(self.children(n).map(|c| (c, in_shadow)));
            stack[first..].reverse();
            stack.extend(self.shadow_roots.get(&n).map(|&root| (root, true)));
        }
    }

    /// `keep_color_scheme`, by these `<meta>` elements, or None for all of the node document's.
    fn keep_color_scheme_of(&mut self, id: NodeId, metas: Option<&[NodeId]>) {
        if self.html_tag(id) != Some("input") || !self.attr_in(id, 0, "type").is_some_and(|t| t.eq_ignore_ascii_case("color")) {
            return;
        }
        self.keep_color_viewport(id);
        // (no scheme changes a #rrggbb or a missing value: the document is not searched for its <meta>)
        let fixed = self.attr_in(id, 0, "value").is_none_or(|v| v.is_empty() || v.starts_with('#'));
        let doc = self.node_document(id);
        let prefers_dark = self.dark_documents.contains(&doc);
        let dark = !fixed
            && METAS_ARE_DARK.get().is_some_and(|are_dark| match metas {
                Some(metas) => are_dark(self, metas, prefers_dark),
                None => are_dark(self, &self.descendants(doc).filter(|&n| self.is_html_element(n, "meta")).collect::<Vec<_>>(), prefers_dark),
            });
        self.set_form_state(id, FORM_COLOR_DARK, if dark { FORM_COLOR_DARK } else { 0 });
    }

    /// The viewport's part of `keep_color_scheme`, for a color input or another node. Only a value with a
    /// function can have a viewport unit, or a container unit, which is one here: `may_depend` lets
    /// through some that have neither.
    pub(crate) fn keep_color_viewport(&mut self, id: NodeId) {
        let is_color = self.html_tag(id) == Some("input") && self.attr_in(id, 0, "type").is_some_and(|t| t.eq_ignore_ascii_case("color"));
        let may_depend = |v: &str| v.contains('(') && (v.contains(['v', 'V']) || v.to_ascii_lowercase().contains("cq"));
        if is_color && self.attr_in(id, 0, "value").is_some_and(may_depend) {
            let viewport = self.document_viewport(self.node_document(id));
            self.color_viewports.insert(id, viewport);
        } else if !self.color_viewports.is_empty() {
            self.color_viewports.remove(&id);
        }
    }

    /// The viewport of `document_viewports` for `doc`.
    pub fn document_viewport(&self, doc: NodeId) -> Option<(i32, i32)> {
        self.document_viewports.get(&doc).copied()
    }

    /// Lengths in document `doc` go by `viewport` from now on: (0, 0) for a window without a layout, None
    /// for one that closed. The color inputs that waited for the document's first size get it.
    pub fn set_document_viewport(&mut self, doc: NodeId, viewport: Option<(i32, i32)>) {
        let Some(size) = viewport else {
            self.document_viewports.remove(&doc);
            return;
        };
        if self.document_viewports.insert(doc, size).is_none() && !self.color_viewports.is_empty() {
            let waiting: Vec<_> = self.color_viewports.iter().filter(|&(&n, v)| v.is_none() && self.node_document(n) == doc).map(|(&n, _)| n).collect();
            for n in waiting {
                self.color_viewports.insert(n, Some(size));
            }
        }
    }

    /// The viewport that the default value of color input `id` was computed with. None when the value does
    /// not depend on it; Some(None) when its document's is not known yet.
    pub fn color_viewport(&self, id: NodeId) -> Option<Option<(i32, i32)>> {
        self.color_viewports.get(&id).copied()
    }

    /// What `keep_color_scheme` needs of an attribute before it is set or removed: None when no change of
    /// attribute `name` of `id` computes a color input's value again, else its value now.
    pub(crate) fn color_attribute(&self, id: NodeId, name: &str) -> Option<Option<String>> {
        let counts = matches!(name, "type" | "value" | "alpha" | "colorspace") && self.html_tag(id) == Some("input");
        counts.then(|| self.attr_in(id, 0, name).map(str::to_string))
    }

    /// After that change; `old` is what `color_attribute` gave. An attribute set to the value it had
    /// computes nothing (Gecko's OnAttrSetButNotChanged), nor does a type in other letter case.
    pub(crate) fn color_attribute_changed(&mut self, id: NodeId, name: &str, old: Option<Option<String>>) {
        let Some(old) = old else { return };
        let new = self.attr_in(id, 0, name);
        let same = match (old.as_deref(), new) {
            (Some(a), Some(b)) if name == "type" => a.eq_ignore_ascii_case(b),
            (a, b) => a == b,
        };
        if !same {
            self.keep_color_scheme(id);
        }
    }

    /// Whether an element is a custom control (`FORM_CUSTOM_CONTROL`).
    pub fn is_custom_control(&self, id: NodeId) -> bool {
        self.form_state(id) & FORM_CUSTOM_CONTROL != 0
    }

    fn html_tag(&self, id: NodeId) -> Option<&str> {
        let n = self.node(id);
        (n.kind == Kind::Element && n.ns == NS_HTML).then(|| self.tag(id))
    }

    /// An input's type as bridge.js reads it: the `type` attribute, ASCII-lowercased ("" for none,
    /// which is text, as any unknown type is).
    pub(crate) fn input_type(&self, id: NodeId) -> String {
        self.attr_in(id, 0, "type").unwrap_or("").to_ascii_lowercase()
    }

    /// The node after `cur` in tree order inside `root`'s subtree (shadow trees not entered), `NONE`
    /// at its end.
    fn next_in_subtree(&self, cur: NodeId, root: NodeId) -> NodeId {
        let n = self.node(cur);
        if n.first_child != NONE {
            return n.first_child;
        }
        let mut c = cur;
        while c != root {
            let next = self.node(c).next_sibling;
            if next != NONE {
                return next;
            }
            c = self.node(c).parent;
        }
        NONE
    }

    /// `root`'s descendants (not itself) in tree order.
    fn descendants(&self, root: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let mut cur = root;
        std::iter::from_fn(move || {
            cur = self.next_in_subtree(cur, root);
            (cur != NONE).then_some(cur)
        })
    }

    /// The value an input has from its value attribute, sanitized for its type (bridge.js's `sanitizeFor`,
    /// for a reader that must run no code a page can replace). None for a number input whose attribute is no
    /// HTML number: its language decides (`local_number`). A range's or color's attribute is given as it is: the callers
    /// have those values elsewhere (bridge.js's `controlRead.range`, `color_well_value`).
    pub fn default_input_value(&self, id: NodeId) -> Option<String> {
        let v = self.attr_in(id, 0, "value").unwrap_or("");
        let t = self.input_type(id);
        Some(match t.as_str() {
            "range" | "color" => v.to_string(),
            "number" if !v.is_empty() && !input_value_is_valid(&t, v) => return None,
            "number" => v.to_string(),
            "date" | "time" | "datetime-local" if !input_value_is_valid(&t, v) => String::new(),
            // (NormalizeDateTimeLocal: a "T", and no seconds or fraction of 0)
            "datetime-local" => {
                let v = v.replace(' ', "T");
                let v = match v.split_once('.') {
                    Some((whole, fraction)) if fraction.bytes().all(|b| b == b'0') => whole,
                    _ => &v,
                };
                // (hh:mm:00, not hh:00)
                let seconds = v.split_once('T').is_some_and(|(_, time)| time.len() == 8 && time.ends_with(":00"));
                if seconds { v[..v.len() - 3].to_string() } else { v.to_string() }
            }
            "date" | "time" => v.to_string(),
            "email" => email_value(v, self.attr_in(id, 0, "multiple").is_some()),
            "url" => trim(&v.replace(['\r', '\n'], "")).to_string(),
            _ => v.replace(['\r', '\n'], ""),
        })
    }

    /// Whether an input or textarea's value is the empty string (an input in the value mode only:
    /// for the others the value is never empty for these checks).
    fn value_is_empty(&self, id: NodeId) -> bool {
        let state = self.form_state(id);
        if state & FORM_VALUE_DIRTY != 0 {
            return state & FORM_VALUE_EMPTY != 0;
        }
        if self.html_tag(id) == Some("textarea") {
            // the default value: its text
            return self.children(id).all(|c| self.node(c).kind != Kind::Text || self.node(c).len == 0);
        }
        // the value attribute, sanitized as bridge.js does for the text types
        let t = self.input_type(id);
        if t == "range" || t == "color" {
            // (never empty: a default stands in for it)
            return false;
        }
        let v = self.attr_in(id, 0, "value").unwrap_or("");
        if OTHER_SANITIZED.contains(&t.as_str()) {
            return v.is_empty() || !input_value_is_valid(&t, v);
        }
        let trims = t == "url" || t == "email";
        v.chars().all(|c| c == '\r' || c == '\n' || (trims && matches!(c, '\t' | '\x0c' | ' ')))
    }

    /// Whether an element's directionality is right to left (Gecko's Element::GetDirectionality, worked
    /// out here at each call by the rules of DirectionalityUtils.cpp). `value` is the element's value
    /// when it is a control whose value gives its automatic direction (a textarea, a text-like input);
    /// `strong` says whether the first strong character of a text is right to left, None without one.
    pub fn is_rtl(&self, id: NodeId, value: Option<&str>, strong: &dyn Fn(&str) -> Option<bool>) -> bool {
        let mut cur = id;
        while cur != NONE {
            match self.node(cur).kind {
                // (a shadow tree has its host's direction)
                Kind::ShadowRoot => {
                    cur = self.host(cur);
                    continue;
                }
                Kind::Element => {}
                _ => return false,
            }
            match self.dir_state(cur) {
                DirState::Fixed(rtl) => return rtl,
                DirState::Auto => {
                    let rtl = match self.html_tag(cur) {
                        Some("input" | "textarea") => value.filter(|_| cur == id).and_then(strong),
                        Some("script" | "style") => None,
                        _ => self.auto_direction(cur, strong),
                    };
                    return rtl.unwrap_or(false);
                }
                DirState::Inherit => {}
            }
            if self.html_tag(cur) == Some("input") && self.input_type(cur) == "tel" {
                return false;
            }
            cur = self.node(cur).parent;
        }
        false
    }

    /// An HTML element's `dir` attribute; a bdi without a valid one is automatic.
    fn dir_state(&self, id: NodeId) -> DirState {
        let Some(tag) = self.html_tag(id) else { return DirState::Inherit };
        match self.attr_in(id, 0, "dir").map(str::to_ascii_lowercase).as_deref() {
            Some("ltr") => DirState::Fixed(false),
            Some("rtl") => DirState::Fixed(true),
            Some("auto") => DirState::Auto,
            _ if tag == "bdi" => DirState::Auto,
            _ => DirState::Inherit,
        }
    }

    /// Whether an element's text does not count for the direction of an ancestor with dir=auto
    /// (EstablishesOwnDirection).
    fn has_own_direction(&self, id: NodeId) -> bool {
        matches!(self.html_tag(id), Some("script" | "style" | "input" | "textarea")) || !matches!(self.dir_state(id), DirState::Inherit)
    }

    /// ComputeAutoDirectionality: a slot's direction from its assigned nodes, any other element's from
    /// its text.
    fn auto_direction(&self, id: NodeId, strong: &dyn Fn(&str) -> Option<bool>) -> Option<bool> {
        let assigned = if self.is_slot(id) { self.assigned_nodes(id) } else { Vec::new() };
        if assigned.is_empty() {
            return self.text_direction(id, strong);
        }
        assigned.into_iter().find_map(|n| match self.node(n).kind {
            Kind::Text => strong(self.text_of(n)),
            _ if self.has_own_direction(n) => None,
            _ => self.text_direction(n, strong),
        })
    }

    /// ContainedTextAutoDirectionality: the first strong character of `root`'s text, or the host's
    /// direction at a slot of a shadow tree.
    fn text_direction(&self, root: NodeId, strong: &dyn Fn(&str) -> Option<bool>) -> Option<bool> {
        let mut stack: Vec<NodeId> = self.children(root).collect();
        stack.reverse();
        while let Some(id) = stack.pop() {
            match self.node(id).kind {
                Kind::Text => {
                    if let Some(rtl) = strong(self.text_of(id)) {
                        return Some(rtl);
                    }
                }
                Kind::Element if !self.has_own_direction(id) => {
                    let shadow = if self.is_slot(id) { self.containing_shadow(id) } else { NONE };
                    if shadow != NONE {
                        return Some(self.is_rtl(self.host(shadow), None, strong));
                    }
                    let first = stack.len();
                    stack.extend(self.children(id));
                    stack[first..].reverse();
                }
                _ => {}
            }
        }
        None
    }

    /// A checkbox's or radio's checkedness.
    pub fn input_checkedness(&self, id: NodeId) -> bool {
        let state = self.form_state(id);
        if state & FORM_CHECKED_SET != 0 {
            return state & FORM_CHECKED != 0;
        }
        self.attr_in(id, 0, "checked").is_some()
    }

    /// A control's form owner (`control.form`; Gecko's nsGenericHTMLFormElement::UpdateFormOwner):
    /// its `form` attribute's element in its tree, if that is a form, else the form the parser gave it
    /// (`ParserForms`), else its nearest form ancestor; `NONE` for none. A control with a `form`
    /// attribute that is in no document has none. For an image, the form that has it by name
    /// (HTMLImageElement::UpdateFormOwner), whatever its `form` attribute says.
    pub fn form_owner(&self, id: NodeId) -> NodeId {
        if let Some(form_id) = self.form_attribute(id) {
            let root = self.tree_root(id);
            if form_id.is_empty() || self.node(self.shadow_including_root(id)).kind != Kind::Document {
                return NONE;
            }
            return self
                .descendants(root)
                .find(|&e| self.node(e).kind == Kind::Element && self.attr_in(e, 0, "id") == Some(form_id))
                .filter(|&e| self.html_tag(e) == Some("form"))
                .unwrap_or(NONE);
        }
        if let Some(form) = self.parser_form(id) {
            return form;
        }
        if self.parser_forms.ownerless.contains(&id) {
            return NONE;
        }
        self.form_ancestor(id)
    }

    /// The `form` attribute that names an element's owner: an image's names none.
    fn form_attribute(&self, id: NodeId) -> Option<&str> {
        self.attr_in(id, 0, "form").filter(|_| self.html_tag(id) != Some("img"))
    }

    /// An element's nearest form ancestor, `NONE` for none.
    fn form_ancestor(&self, id: NodeId) -> NodeId {
        let mut p = self.node(id).parent;
        while p != NONE {
            if self.html_tag(p) == Some("form") {
                return p;
            }
            p = self.node(p).parent;
        }
        NONE
    }

    pub(crate) fn is_radio(&self, id: NodeId) -> bool {
        self.html_tag(id) == Some("input") && self.attr_in(id, 0, "type").is_some_and(|t| t.eq_ignore_ascii_case("radio"))
    }

    /// What a radio's state needs of its group (HTML #radio-button-group, as bridge.js finds it):
    /// the radios of its tree with the same non-empty name and the same form owner, itself included.
    /// Only itself when it has no name.
    pub(crate) fn radio_group(&self, radio: NodeId) -> RadioGroup {
        let Some(name) = self.attr_in(radio, 0, "name").filter(|n| !n.is_empty()) else {
            return RadioGroup { required: self.attr_in(radio, 0, "required").is_some(), checked: self.input_checkedness(radio) };
        };
        let (form, root) = (self.form_owner(radio), self.tree_root(radio));
        let mut trees = self.radio_groups.0.lock().unwrap_or_else(|e| e.into_inner());
        let tree = trees.entry(root).or_insert_with(|| self.find_radio_groups(root));
        tree.groups.get(&form).and_then(|names| names.get(name)).copied().unwrap_or_default()
    }

    /// The radio groups of the tree of `root`, in one walk.
    fn find_radio_groups(&self, root: NodeId) -> TreeRadioGroups {
        let mut tree = TreeRadioGroups::default();
        // (the owners of the `form` attributes met: each takes a walk to find)
        let mut named_owners: HashMap<&str, NodeId> = HashMap::new();
        for e in std::iter::once(root).chain(self.descendants(root)).filter(|&e| self.is_radio(e)) {
            let Some(name) = self.attr_in(e, 0, "name").filter(|n| !n.is_empty()) else {
                continue;
            };
            let form = match self.attr_in(e, 0, "form") {
                Some(form_id) => {
                    tree.follow_ids = true;
                    *named_owners.entry(form_id).or_insert_with(|| self.form_owner(e))
                }
                None => self.form_owner(e),
            };
            let names = tree.groups.entry(form).or_default();
            if !names.contains_key(name) {
                names.insert(name.into(), RadioGroup::default());
            }
            let group = names.get_mut(name).unwrap();
            group.required |= self.attr_in(e, 0, "required").is_some();
            group.checked |= self.input_checkedness(e);
        }
        tree
    }

    /// Call before attribute `name` (its local name) of `id` changes: drops the radio groups found if
    /// they can follow it. Any other attribute keeps them, so that a script that disables each radio
    /// of a group does not have the tree walked for each (task 619a1).
    pub(crate) fn radio_groups_follow_attribute(&mut self, id: NodeId, name: &str) {
        if self.radio_groups.trees().is_empty() {
            return;
        }
        let follows = match name {
            "type" => self.html_tag(id) == Some("input"),
            "name" | "form" | "required" | "checked" => self.is_radio(id),
            "id" => self.radio_groups.trees().values().any(|t| t.follow_ids),
            _ => false,
        };
        if follows {
            self.radio_groups.trees().clear();
        }
    }

    #[cfg(test)]
    pub(crate) fn radio_groups_are_dropped(&mut self) -> bool {
        self.radio_groups.trees().is_empty()
    }

    /// Call when `id` enters or leaves its parent: drops the radio groups found, but for a text or
    /// comment, which no group follows.
    pub(crate) fn radio_groups_follow_move(&mut self, id: NodeId) {
        if !self.radio_groups.trees().is_empty() && !matches!(self.node(id).kind, Kind::Text | Kind::Comment) {
            self.radio_groups.trees().clear();
        }
    }

    /// An option's nearest select (bridge.js `nearestSelect`, Gecko's IsValidOption): its closest
    /// select ancestor with no hr, option or datalist between them and at most one optgroup;
    /// `NONE` for none.
    pub fn option_select(&self, option: NodeId) -> NodeId {
        let mut seen_optgroup = false;
        let mut p = self.node(option).parent;
        while p != NONE && self.node(p).kind == Kind::Element {
            match self.html_tag(p) {
                Some("select") => return p,
                Some("hr" | "option" | "datalist") => return NONE,
                Some("optgroup") if seen_optgroup => return NONE,
                Some("optgroup") => seen_optgroup = true,
                _ => {}
            }
            p = self.node(p).parent;
        }
        NONE
    }

    /// A select's options, in tree order.
    pub fn select_options(&self, select: NodeId) -> Vec<NodeId> {
        self.options_from(select, select).collect()
    }

    /// A select's options after `start` in tree order; all of them when `start` is the select.
    pub fn options_from(&self, select: NodeId, start: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let mut cur = start;
        std::iter::from_fn(move || {
            cur = self.next_in_subtree(cur, select);
            (cur != NONE).then_some(cur)
        })
        .filter(move |&o| self.html_tag(o) == Some("option") && self.option_select(o) == select)
    }

    /// An option's index among its select's options, 0 for an option in none.
    pub fn option_index(&self, option: NodeId) -> usize {
        let select = self.option_select(option);
        if select == NONE { 0 } else { self.options_from(select, select).position(|o| o == option).unwrap_or(0) }
    }

    /// An option's own selectedness, whatever its select makes of it: as script set it, else its
    /// `selected` attribute.
    fn option_own_selectedness(&self, option: NodeId) -> bool {
        let s = self.form_state(option);
        if s & FORM_SELECTED_SET != 0 { s & FORM_SELECTED != 0 } else { self.attr_in(option, 0, "selected").is_some() }
    }

    /// IsOptionDisabled: its own `disabled` attribute, or that of the optgroup it is in.
    fn option_disabled(&self, option: NodeId) -> bool {
        if self.attr_in(option, 0, "disabled").is_some() {
            return true;
        }
        let mut p = self.node(option).parent;
        while p != NONE && self.node(p).kind == Kind::Element {
            match self.html_tag(p) {
                Some("select" | "hr" | "option" | "datalist") => return false,
                Some("optgroup") => return self.attr_in(p, 0, "disabled").is_some(),
                _ => {}
            }
            p = self.node(p).parent;
        }
        false
    }

    /// A select's display size: its `size` attribute as a positive integer (JS parseInt), else 4
    /// for a multiple select and 1 for the others.
    fn select_display_size(&self, select: NodeId) -> u32 {
        let size = self.attr_in(select, 0, "size").and_then(|v| {
            let t = v.trim_start_matches(|c: char| c.is_whitespace());
            let (neg, t) = match t.as_bytes().first() {
                Some(b'-') => (true, &t[1..]),
                Some(b'+') => (false, &t[1..]),
                _ => (false, t),
            };
            let digits: String = t.chars().take_while(|c| c.is_ascii_digit()).collect();
            let n: u64 = digits.parse().ok()?;
            (!neg && n > 0).then(|| n.min(u32::MAX as u64) as u32)
        });
        size.unwrap_or(if self.attr_in(select, 0, "multiple").is_some() { 4 } else { 1 })
    }

    /// Each option's selectedness, in the order of `select_options` (bridge.js `selectedness`): an
    /// option's own (set by script, else its `selected` attribute); a single select keeps only the
    /// last selected one, and at display size 1 with none selected and none chosen by script it
    /// selects its default pick if still enabled, else its first enabled option.
    pub fn select_selectedness(&self, select: NodeId, options: &[NodeId]) -> Vec<bool> {
        let raw: Vec<bool> = options.iter().map(|&o| self.option_own_selectedness(o)).collect();
        if self.attr_in(select, 0, "multiple").is_some() {
            return raw;
        }
        let last = raw.iter().rposition(|&s| s);
        let mut out: Vec<bool> = (0..raw.len()).map(|i| Some(i) == last).collect();
        if last.is_none() && self.select_display_size(select) == 1 && self.form_state(select) & FORM_SELECT_NONE == 0 {
            let kept = options.iter().position(|&o| self.form_state(o) & FORM_DEFAULT_PICK != 0).filter(|&i| !self.option_disabled(options[i]));
            if let Some(pick) = kept.or_else(|| options.iter().position(|&o| !self.option_disabled(o))) {
                out[pick] = true;
            }
        }
        out
    }

    /// An option's selectedness: as its select has it, or its own outside a select.
    ///
    /// The same answer as `select_selectedness` gives for it. A restyle asks this for each option of
    /// a select, so it looks at the other options only as far as the answer needs: usually all of
    /// them for the one option that is selected, and one of them for every other.
    pub fn option_selectedness(&self, option: NodeId) -> bool {
        let select = self.option_select(option);
        let own = self.option_own_selectedness(option);
        if select == NONE || self.attr_in(select, 0, "multiple").is_some() {
            return own;
        }
        if own {
            // the last selected one stays selected
            return !self.options_from(select, option).any(|o| self.option_own_selectedness(o));
        }

        // not selected itself: only the default pick can be
        if self.select_display_size(select) != 1 || self.form_state(select) & FORM_SELECT_NONE != 0 || self.option_disabled(option) {
            return false;
        }
        let is_kept = |o: NodeId| self.form_state(o) & FORM_DEFAULT_PICK != 0;
        let is_first_enabled = || self.options_from(select, select).find(|&o| !self.option_disabled(o)) == Some(option);
        if !is_kept(option) && !is_first_enabled() {
            return false;
        }
        // (an option moved here from another select may be marked as that one's pick: the first counts)
        let kept = self.options_from(select, select).find(|&o| is_kept(o)).filter(|&o| !self.option_disabled(o));
        kept.map_or_else(is_first_enabled, |k| k == option)
            && !self.options_from(select, select).any(|o| self.option_own_selectedness(o))
    }

    /// An option's value: its `value` attribute, else its text (GetText: the text of its text
    /// descendants not in scripts, white space stripped and collapsed). Only its emptiness matters
    /// here.
    fn option_value_is_empty(&self, option: NodeId) -> bool {
        if let Some(v) = self.attr_in(option, 0, "value") {
            return v.is_empty();
        }
        let mut stack = vec![option];
        while let Some(n) = stack.pop() {
            for c in self.children(n) {
                match self.node(c).kind {
                    Kind::Text if self.text_of(c).chars().any(|ch| !matches!(ch, '\t' | '\n' | '\x0c' | '\r' | ' ')) => return false,
                    Kind::Element if self.html_tag(c) != Some("script") => stack.push(c),
                    _ => {}
                }
            }
        }
        true
    }

    /// Whether a control is a candidate for constraint validation (HTML #candidate-for-constraint-
    /// validation, `willValidate`; Gecko's IsBarredFromConstraintValidation): a submittable element
    /// (button, input, select, textarea) that is not disabled, not in a datalist, not a button of
    /// type reset or button, not an input of type hidden, button, reset or image, and not a readonly
    /// input or textarea.
    pub fn will_validate(&self, id: NodeId) -> bool {
        let Some(tag) = self.html_tag(id) else {
            return false;
        };
        match tag {
            "button" => {
                // (with a command or commandfor, a button that names no type is not a submit button)
                let kind = self.input_type(id);
                if matches!(kind.as_str(), "reset" | "button")
                    || (kind != "submit" && ["command", "commandfor"].iter().any(|name| self.attr_in(id, 0, name).is_some()))
                {
                    return false;
                }
            }
            "input" => {
                if matches!(self.input_type(id).as_str(), "hidden" | "button" | "reset" | "image") || self.attr_in(id, 0, "readonly").is_some() {
                    return false;
                }
            }
            "textarea" => {
                if self.attr_in(id, 0, "readonly").is_some() {
                    return false;
                }
            }
            "select" => {}
            _ if self.is_custom_control(id) => {
                if self.attr_in(id, 0, "readonly").is_some() {
                    return false;
                }
            }
            _ => return false,
        }
        if self.disabled_state(id) == Some(true) {
            return false;
        }
        let mut p = self.node(id).parent;
        while p != NONE && self.node(p).kind == Kind::Element {
            if self.html_tag(p) == Some("datalist") {
                return false;
            }
            p = self.node(p).parent;
        }
        true
    }

    /// Whether `required` applies to a control and it has the attribute (for an input, Gecko's
    /// DoesRequiredApply: not the hidden, button, submit, image, reset, range or color types). None
    /// when `required` does not apply.
    fn required_state(&self, id: NodeId) -> Option<bool> {
        match self.html_tag(id)? {
            "input" => {
                let t = self.input_type(id);
                if matches!(t.as_str(), "hidden" | "button" | "submit" | "image" | "reset" | "range" | "color") {
                    return None;
                }
            }
            "select" | "textarea" => {}
            _ => return None,
        }
        Some(self.attr_in(id, 0, "required").is_some())
    }

    /// `validity.valueMissing` (HTML #suffering-from-being-missing, Gecko's IsValueMissing of each
    /// control and input type), whether or not the control is barred from constraint validation:
    /// `required` with no value. A text-like input or a textarea must be mutable (not disabled or
    /// readonly) and have an empty value; a checkbox not checked; a radio's group must have a
    /// required radio and none checked; a file input with no files; a select
    /// with no selected option but its placeholder label option.
    pub fn value_missing(&self, id: NodeId) -> bool {
        let mutable = |id: NodeId| self.disabled_state(id) != Some(true) && self.attr_in(id, 0, "readonly").is_none();
        match self.html_tag(id) {
            Some("input") => {
                let t = self.input_type(id);
                if t == "radio" {
                    let group = self.radio_group(id);
                    return group.required && !group.checked;
                }
                if self.required_state(id) != Some(true) {
                    return false;
                }
                match t.as_str() {
                    "checkbox" => !self.input_checkedness(id),
                    // (bridge.js keeps the files; a dirty value that is not empty says there are some)
                    "file" => self.form_state(id) & (FORM_VALUE_DIRTY | FORM_VALUE_EMPTY) != FORM_VALUE_DIRTY,
                    _ if DEFAULT_MODE.contains(&t.as_str()) => false,
                    // (a default value such as "1." or "1,5": Gecko's input counts as empty for the
                    // placeholder, but its value is the number)
                    "number" if self.form_state(id) & FORM_VALUE_DIRTY == 0 && may_be_local_number(self.attr_in(id, 0, "value").unwrap_or(""), self.number_languages(id)) => false,
                    _ => mutable(id) && self.value_is_empty(id),
                }
            }
            Some("textarea") => self.required_state(id) == Some(true) && mutable(id) && self.value_is_empty(id),
            Some("select") => {
                if self.required_state(id) != Some(true) {
                    return false;
                }
                let options = self.select_options(id);
                let selected = self.select_selectedness(id, &options);
                // the placeholder label option: the first option, a child of a single select of
                // display size 1, with an empty value
                let placeholder = |i: usize| {
                    i == 0
                        && self.attr_in(id, 0, "multiple").is_none()
                        && self.select_display_size(id) == 1
                        && self.node(options[0]).parent == id
                        && self.option_value_is_empty(options[0])
                };
                !options.iter().enumerate().any(|(i, _)| selected[i] && !placeholder(i))
            }
            _ => self.form_state(id) & FORM_SET_VALUE_MISSING != 0,
        }
    }

    /// Whether a candidate control does not satisfy its constraints (a custom error, a missing value or
    /// a wrong one, `value_errors`); false for an element that is not a candidate.
    pub fn is_invalid_control(&self, id: NodeId) -> bool {
        self.will_validate(id) && (self.form_state(id) & (FORM_CUSTOM_ERROR | FORM_SET_OTHER_ERRORS) != 0 || self.value_missing(id) || self.value_errors(id) != 0)
    }

    /// The selector state of a form-related element (see `FormSelectorState`); the default for any
    /// other node.
    pub fn form_selector_state(&self, id: NodeId) -> FormSelectorState {
        let mut s = FormSelectorState::default();
        let Some(tag) = self.html_tag(id) else {
            return s;
        };
        match tag {
            "input" | "textarea" | "select" | "button" => {
                if self.will_validate(id) {
                    s.valid = Some(!self.is_invalid_control(id));
                }
                s.required = self.required_state(id);
                if tag == "input" {
                    let t = self.input_type(id);
                    if t == "checkbox" || t == "radio" {
                        s.checked = self.input_checkedness(id);
                    }
                    s.indeterminate = match t.as_str() {
                        "checkbox" => self.form_state(id) & FORM_INDETERMINATE != 0,
                        // Gecko's UpdateIndeterminateState: no radio of its group checked
                        "radio" => !self.radio_group(id).checked,
                        _ => false,
                    };
                    // PlaceholderApplies: the single-line text controls (month and week are text here,
                    // as in Firefox) and number
                    let applies = matches!(t.as_str(), "text" | "search" | "url" | "tel" | "email" | "password" | "number" | "month" | "week") || !is_known_input_type(&t);
                    s.placeholder_shown = applies && self.attr_in(id, 0, "placeholder").is_some() && self.value_is_empty(id);
                } else if tag == "textarea" {
                    s.placeholder_shown = self.attr_in(id, 0, "placeholder").is_some() && self.value_is_empty(id);
                }
            }
            "option" => s.checked = self.option_selectedness(id),
            // HTMLProgressElement: no value attribute that parses as a number
            "progress" => s.indeterminate = self.attr_in(id, 0, "value").is_none_or(|v| parse_float(v).is_none()),
            // HTMLFieldSetElement::UpdateValidity: an invalid control below it
            "fieldset" => s.valid = Some(!self.descendants(id).any(|d| self.is_invalid_control(d))),
            // HTMLFormElement::UpdateValidity: an invalid control the form owns
            "form" => s.valid = Some(!self.form_has_invalid_control(id)),
            _ if self.will_validate(id) => s.valid = Some(!self.is_invalid_control(id)),
            _ => {}
        }
        s
    }

    /// Whether a control whose form owner is `form` is invalid: one below it (not claimed by another
    /// form through its `form` attribute), one the parser gave it, or, when the form has an id, one in
    /// its tree that names it with its `form` attribute.
    fn form_has_invalid_control(&self, form: NodeId) -> bool {
        if self.descendants(form).any(|d| self.is_invalid_control(d) && self.form_owner(d) == form) {
            return true;
        }
        if self.parser_controls(form).any(|c| self.is_invalid_control(c)) {
            return true;
        }
        if self.attr_in(form, 0, "id").is_none() {
            return false;
        }
        let root = self.tree_root(form);
        self.descendants(root).any(|d| {
            self.node(d).kind == Kind::Element
                && self.attr_in(d, 0, "form").is_some()
                && !self.is_inclusive_descendant(d, form)
                && self.is_invalid_control(d)
                && self.form_owner(d) == form
        })
    }

    /// Whether an element's tag takes part in form state: a control, an option or optgroup, a
    /// fieldset, a form, a datalist, a progress bar or a custom control.
    fn is_form_related(&self, id: NodeId) -> bool {
        matches!(
            self.html_tag(id),
            Some("input" | "select" | "textarea" | "button" | "option" | "optgroup" | "fieldset" | "form" | "datalist" | "progress")
        ) || self.is_custom_control(id)
    }

    /// The elements whose form selector state (`form_selector_state`) a change can alter, for the
    /// restyle's snapshots, taken before the change (Gecko's controls notify their state changes
    /// themselves). `node` is what changes: a subtree inserted under `parent` (not yet in it), a
    /// subtree about to be removed from `parent`, a text whose data changes, or an element whose
    /// attribute `attr` changes (`parent` its parent; `new_value` the attribute's new value, if
    /// any). Empty when nothing form-related is involved. A superset: the restyle compares the
    /// states before and after. `wants_options` says of a select whether its options are to be
    /// given too: a caller that has them already leaves them out, so that adding options one by one
    /// does not list them all each time. `wants_radios` says the same of the radios of a name in the
    /// tree of a root: finding them walks the tree.
    pub fn form_state_dependents(
        &self,
        node: NodeId,
        parent: NodeId,
        attr: Option<(&str, Option<&str>)>,
        wants_options: impl Fn(NodeId) -> bool,
        wants_radios: impl Fn(NodeId, &str) -> bool,
    ) -> Vec<NodeId> {
        let mut out: Vec<NodeId> = Vec::new();
        let mut seen: HashSet<NodeId> = HashSet::new();
        let mut add = |out: &mut Vec<NodeId>, e: NodeId| {
            if e != NONE && seen.insert(e) {
                out.push(e);
            }
        };
        // the controls whose value or options the change is below: a textarea's text, an option's
        // text, a select's options
        let mut inside_control = false;
        let mut p = parent;
        while p != NONE && self.node(p).kind == Kind::Element {
            if matches!(self.html_tag(p), Some("textarea" | "select" | "option" | "optgroup" | "datalist")) {
                inside_control = true;
            }
            p = self.node(p).parent;
        }
        let subtree: Vec<NodeId> = match attr {
            Some((name, _)) => {
                // ("": the change of the form state may be what makes it a custom control)
                if !self.is_form_related(node) && !name.is_empty() {
                    return out;
                }
                add(&mut out, node);
                // a disabled fieldset or optgroup, or a datalist, bars or disables what is below
                // it; a form's id names it for the controls' `form` attribute
                match (self.html_tag(node), name) {
                    (Some("fieldset" | "optgroup"), "disabled") => self.descendants(node).filter(|&d| self.is_form_related(d)).collect(),
                    (Some("form"), "id") => {
                        let root = self.tree_root(node);
                        self.descendants(root).filter(|&d| self.is_form_related(d) && self.attr_in(d, 0, "form").is_some()).collect()
                    }
                    _ => vec![],
                }
            }
            None => {
                let mut v: Vec<NodeId> = Vec::new();
                if self.node(node).kind == Kind::Element {
                    v.push(node);
                }
                v.extend(self.descendants(node).filter(|&d| self.node(d).kind == Kind::Element));
                v.retain(|&e| self.is_form_related(e));
                // (a form that goes leaves the controls the parser gave it, which are elsewhere)
                if !self.parser_forms.owners.is_empty() {
                    let forms: Vec<NodeId> = v.iter().copied().filter(|&e| self.html_tag(e) == Some("form")).collect();
                    v.extend(forms.into_iter().flat_map(|f| self.parser_controls(f)));
                }
                if v.is_empty() && !inside_control {
                    return out;
                }
                v
            }
        };
        let root = self.tree_root(if parent != NONE { parent } else { node });
        // the forms a control's new form attribute, or a form's changed id, can give controls to
        let gaining_id = match attr {
            Some(("form", Some(v))) => Some(Some(v)),
            Some(("id", _)) if self.html_tag(node) == Some("form") => Some(None), // (any form)
            _ => None,
        };
        if let Some(id) = gaining_id {
            for e in self.descendants(root).filter(|&e| self.html_tag(e) == Some("form")) {
                if id.is_none() || self.attr_in(e, 0, "id") == id {
                    add(&mut out, e);
                }
            }
        }
        // The names whose radio groups the change can alter. Finding a group walks the whole tree, so
        // only a radio's name counts, and only for a change that its group's state follows: a script
        // that disables each of a form's inputs would walk the tree once for each (task bd194).
        //
        // ("" is a change of the form state, the checkedness included; a form's id moves the radios
        // that name it.)
        let groups_follow = match attr {
            Some((name, _)) => matches!(name, "" | "type" | "name" | "form" | "required" | "checked") || (name == "id" && self.html_tag(node) == Some("form")),
            None => true,
        };
        let becomes_radio = matches!(attr, Some(("type", Some(v))) if v.eq_ignore_ascii_case("radio"));
        let mut names: Vec<&str> = Vec::new();
        for &e in subtree.iter().chain(std::iter::once(&node)) {
            if !self.is_form_related(e) {
                continue;
            }
            add(&mut out, e);
            if groups_follow && self.html_tag(e) == Some("input") && (self.input_type(e) == "radio" || (e == node && becomes_radio)) {
                names.extend(self.attr_in(e, 0, "name"));
                if let Some(("name", Some(v))) = attr.filter(|_| e == node) {
                    names.push(v);
                }
            }
            if self.attr_in(e, 0, "form").is_some() {
                add(&mut out, self.form_owner(e));
            }
        }
        // the radios of the groups a radio leaves or joins (by name: a superset of the groups)
        names.sort_unstable();
        names.dedup();
        names.retain(|n| !n.is_empty() && wants_radios(root, n));
        if !names.is_empty() {
            for d in std::iter::once(root).chain(self.descendants(root)) {
                if self.html_tag(d) == Some("input") && self.attr_in(d, 0, "name").is_some_and(|n| names.contains(&n)) {
                    add(&mut out, d);
                }
            }
        }
        // the select (and its options) whose options change, and the fieldsets and forms that hold
        // any of these or own them
        let mut i = 0;
        while i < out.len() {
            let e = out[i];
            if self.html_tag(e) == Some("option") {
                add(&mut out, self.option_select(e));
            }
            if self.html_tag(e) == Some("select") && wants_options(e) {
                for o in self.select_options(e) {
                    add(&mut out, o);
                }
            }
            i += 1;
        }
        let mut p = parent;
        while p != NONE {
            if self.is_form_related(p) {
                add(&mut out, p);
            }
            p = self.node(p).parent;
        }
        for e in out.clone() {
            let mut p = self.node(e).parent;
            while p != NONE {
                if matches!(self.html_tag(p), Some("fieldset" | "form" | "select")) {
                    add(&mut out, p);
                }
                p = self.node(p).parent;
            }
            if matches!(self.html_tag(e), Some("input" | "select" | "textarea" | "button")) || self.is_custom_control(e) || (e == node && attr.is_some_and(|(name, _)| name.is_empty())) {
                add(&mut out, self.form_owner(e));
            }
        }
        // (a select added above by an ancestor walk brings its options)
        for e in out.clone() {
            if self.html_tag(e) == Some("select") && wants_options(e) {
                for o in self.select_options(e) {
                    add(&mut out, o);
                }
            }
        }
        out
    }
}

/// The input types HTML defines (an unknown type is text).
pub(crate) fn is_known_input_type(t: &str) -> bool {
    matches!(
        t,
        "hidden" | "text" | "search" | "tel" | "url" | "email" | "password" | "date" | "month" | "week" | "time" | "datetime-local" | "number"
            | "range" | "color" | "checkbox" | "radio" | "file" | "submit" | "image" | "reset" | "button"
    )
}

/// HTML's rules for parsing floating-point number values, enough to tell whether there is one.
fn parse_float(v: &str) -> Option<f64> {
    let t = v.trim_start_matches(['\t', '\n', '\x0c', '\r', ' ']);
    let end = t
        .char_indices()
        .take_while(|&(i, c)| c.is_ascii_digit() || c == '.' || (i == 0 && (c == '-' || c == '+')) || c == 'e' || c == 'E')
        .map(|(i, c)| i + c.len_utf8())
        .last()?;
    let mut s = &t[..end];
    while !s.is_empty() {
        if let Ok(n) = s.parse::<f64>() {
            return n.is_finite().then_some(n);
        }
        s = &s[..s.len() - 1];
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DOCUMENT;

    const TABLE: &str = "<!doctype html><body><div id=out><table id=t><form id=f><tr id=r><td id=c><input id=i required></td></tr></form></table></div><form id=g><p id=p></p></form>";

    fn id(d: &Dom, id: &str) -> NodeId {
        d.descendants(DOCUMENT).find(|&n| d.node(n).kind == Kind::Element && d.get_attribute(n, "id") == Some(id)).unwrap()
    }

    #[test]
    fn default_values_are_sanitized() {
        let value = |attrs: &str| {
            let d = Dom::parse(&format!("<!doctype html><body><input id=i {attrs}>"));
            d.default_input_value(id(&d, "i"))
        };
        for (attrs, expected) in [
            ("type=date value=bad", ""),
            ("type=date value=2024-02-29", "2024-02-29"),
            ("type=time value=24:00", ""),
            ("type=time value=12:00:00", "12:00:00"),
            ("type=datetime-local value='2024-02-29 12:30'", "2024-02-29T12:30"),
            ("type=datetime-local value='2024-02-29T12:00'", "2024-02-29T12:00"),
            ("type=datetime-local value='2024-02-29T12:30:00.00'", "2024-02-29T12:30"),
            ("type=datetime-local value='2024-02-29T12:30:45.000'", "2024-02-29T12:30:45"),
            ("type=datetime-local value='2024-02-29T12:30:00.100'", "2024-02-29T12:30:00.100"),
            ("type=email value=' a@b , c@d '", "a@b , c@d"),
            ("type=email multiple value=' a@b , c@d '", "a@b,c@d"),
            ("type=URL value=' x\n y '", "x y"),
            ("value=' x\ny '", " xy "),
            ("type=number value=1.50", "1.50"),
            ("type=number", ""),
            ("type=range value=bad", "bad"),
        ] {
            assert_eq!(value(attrs).as_deref(), Some(expected), "{attrs}");
        }
        assert_eq!(value("type=number value=1,5"), None);
    }

    #[test]
    fn numbers_of_a_language() {
        let digit = |c: char| c.to_digit(10).or_else(|| ('\u{660}'..='\u{669}').contains(&c).then(|| c as u32 - 0x660));
        for (v, sample, expected) in [
            ("1,5", "1,5", Some("1.5")),
            ("1.5", "1,5", None),
            ("1,5", "1.5", None),
            ("1.", "1.5", Some("1")),
            (".", "1.5", None),
            ("1..5", "1.5", None),
            ("\u{2212}2,50", "1,5", Some("-2.5")),
            ("--1", "1.5", None),
            ("\u{200e}1", "1.5", None),
            ("-0,0", "1,5", Some("0")),
            ("\u{661}\u{66b}\u{665}", "\u{661}\u{66b}\u{665}", Some("1.5")),
            ("\u{661},\u{665}", "\u{661}\u{66b}\u{665}", Some("1.5")),
            ("1\u{66b}5", "1,5", Some("1.5")),
            ("1\u{66b}5", "1.5", None),
            ("0,0000001", "1,5", Some("1e-7")),
            ("0,000001", "1,5", Some("0.000001")),
            ("1000000000000000000000,", "1,5", Some("1e+21")),
            ("12345678901234567890,", "1,5", Some("1.2345678901234567e+19")),
            ("1000,", "1,5", Some("1000")),
            ("bad", "1.5", None),
        ] {
            assert_eq!(local_number(v, sample, &digit).as_deref(), expected, "{v} {sample}");
        }
    }

    #[test]
    fn parser_form_in_a_table() {
        let d = Dom::parse(TABLE);
        let (i, f) = (id(&d, "i"), id(&d, "f"));
        assert_eq!(d.node(f).first_child, NONE);
        assert_eq!(d.form_owner(i), f);
        assert_eq!(d.form_selector_state(f).valid, Some(false));
        let back = Dom::from_bytes(&d.to_bytes()).unwrap();
        assert_eq!(back.parser_forms, d.parser_forms);
        assert_eq!(back.form_owner(i), f);
        // an ordinary form needs nothing kept; a fragment and a template have no such form
        assert!(Dom::parse("<form><p><input></p></form>").parser_forms.owners.is_empty());
        assert!(Dom::parse("<template><table><form><tr><td><input></table></template>").parser_forms.owners.is_empty());
        let mut d = d;
        let g = id(&d, "g");
        let frag = d.parse_fragment("<table><form><tr><td><input></td></tr></form></table>", g);
        assert_eq!(d.parser_forms.owners.len(), 1);
        d.insert_child(g, frag, NONE);
        let doc = d.parse_document(TABLE);
        assert_eq!(d.parser_forms.owners.len(), 2);
        let copy = d.descendants(doc).find(|&n| d.node(n).kind == Kind::Element && d.tag(n) == "input").unwrap();
        assert_eq!(d.tree_root(d.form_owner(copy)), doc);
    }

    #[test]
    fn parser_form_after_moves() {
        let owner_after = |change: &dyn Fn(&mut Dom)| {
            let mut d = Dom::parse(TABLE);
            change(&mut d);
            let owner = d.form_owner(id_anywhere(&d, "i"));
            if owner == NONE { None } else { d.get_attribute(owner, "id").map(str::to_string) }
        };
        fn id_anywhere(d: &Dom, name: &str) -> NodeId {
            (1..d.nodes.len() as NodeId).find(|&n| d.node(n).kind == Kind::Element && d.get_attribute(n, "id") == Some(name)).unwrap()
        }
        let moved = |d: &mut Dom, what: &str, to: &str| {
            let (what, to) = (id_anywhere(d, what), id_anywhere(d, to));
            d.insert_child(to, what, NONE);
        };
        let removed = |d: &mut Dom, what: &str| {
            let n = id_anywhere(d, what);
            d.remove_child(d.node(n).parent, n);
        };
        assert_eq!(owner_after(&|_| {}).as_deref(), Some("f"));
        // the two together
        assert_eq!(owner_after(&|d| removed(d, "t")).as_deref(), Some("f"));
        assert_eq!(owner_after(&|d| moved(d, "t", "p")).as_deref(), Some("f"));
        // the form, the control or an element around it alone
        for what in ["f", "i", "r", "c"] {
            assert_eq!(owner_after(&|d| removed(d, what)), None, "{what} removed");
            assert_eq!(owner_after(&|d| moved(d, what, "out")), None, "{what} moved");
        }
        assert_eq!(owner_after(&|d| moved(d, "r", "p")).as_deref(), Some("g"));
        // in another form, the parser's form goes: no owner until the control is inserted again
        let left = |d: &mut Dom| {
            moved(d, "t", "p");
            removed(d, "f");
        };
        assert_eq!(owner_after(&left), None);
        assert_eq!(owner_after(&|d| {
            left(d);
            *d = Dom::from_bytes(&d.to_bytes()).unwrap();
        }), None);
        assert_eq!(owner_after(&|d| {
            left(d);
            moved(d, "r", "p");
        }).as_deref(), Some("g"));
        // a form attribute, and its removal
        assert_eq!(owner_after(&|d| d.set_attribute(id(d, "i"), "form", "g")).as_deref(), Some("g"));
        assert_eq!(owner_after(&|d| {
            let i = id(d, "i");
            d.set_attribute(i, "form", "g");
            d.remove_attribute(i, "form");
        }), None);
        assert_eq!(owner_after(&|d| {
            let i = id(d, "i");
            d.set_attribute_ns(i, "urn:x", Some("x"), "form", "g");
        }).as_deref(), Some("f"));
    }

    #[test]
    fn parser_form_of_an_image() {
        let mut d = Dom::parse(&TABLE.replace("<input id=i required>", "<img id=i form=g>"));
        let (i, f, g) = (id(&d, "i"), id(&d, "f"), id(&d, "g"));
        assert_eq!(d.form_owner(i), f);
        assert_eq!(Dom::from_bytes(&d.to_bytes()).unwrap().form_owner(i), f);
        // its form attribute says nothing
        d.set_attribute(i, "form", "");
        d.remove_attribute(i, "form");
        assert_eq!(d.form_owner(i), f);
        // in another form, then without the parser's, then inserted again
        let (t, p, c) = (id(&d, "t"), id(&d, "p"), id(&d, "c"));
        d.insert_child(p, t, NONE);
        assert_eq!(d.form_owner(i), f);
        d.remove_child(d.node(f).parent, f);
        assert_eq!(d.form_owner(i), NONE);
        assert!(d.has_hidden_form_owners());
        d.insert_child(c, i, NONE);
        assert_eq!(d.form_owner(i), g);
        assert!(!d.has_hidden_form_owners());
    }

    #[test]
    fn parser_form_dependents() {
        let d = Dom::parse("<!doctype html><body><table><form id=f><tr><td><input id=a type=radio name=n><input id=b type=radio name=n checked></td></tr></form></table>");
        let (f, a, b) = (id(&d, "f"), id(&d, "a"), id(&d, "b"));
        let out = d.form_state_dependents(f, d.node(f).parent, None, |_| true, |_, _| true);
        assert!(out.contains(&a) && out.contains(&b));
        let out = d.form_state_dependents(a, d.node(a).parent, None, |_| true, |_, _| true);
        assert!(out.contains(&f));
    }

    /// The scheme a color input's default value goes by is that of when it was last computed (task 52bdd0a0).
    #[test]
    fn kept_color_scheme() {
        METAS_ARE_DARK.get_or_init(|| |d, metas, prefers_dark| prefers_dark || metas.iter().any(|&m| d.get_attribute(m, "content") == Some("dark")));
        let input = "<input type=color value=canvas>";
        let mut d = Dom::parse(&format!("{input}<div><meta content=dark></div>{input}<input type=color value=#ffffff><input value=canvas>"));
        let inputs = |d: &Dom, root| d.descendants(root).filter(|&n| d.is_html_element(n, "input")).collect::<Vec<_>>();
        let dark = |d: &Dom, ids: &[NodeId]| ids.iter().map(|&i| d.form_state(i) & FORM_COLOR_DARK != 0).collect::<Vec<_>>();
        let ids = inputs(&d, DOCUMENT);
        assert_eq!(dark(&d, &ids), [false, true, false, false]);
        // kept in the saved page, and computed again in a copy
        assert_eq!(dark(&Dom::from_bytes(&d.to_bytes()).unwrap(), &ids), [false, true, false, false]);
        let copy = d.clone_node(ids[0], false);
        assert_eq!(dark(&d, &[copy]), [true]);
        let copy = d.clone_node(DOCUMENT, true);
        assert_eq!(dark(&d, &inputs(&d, copy)), [false, true, false, false]);
        // the same value computes nothing, another one does
        d.set_attribute(ids[0], "value", "canvas");
        assert_eq!(dark(&d, &ids[..1]), [false]);
        d.set_attribute(ids[0], "alpha", "");
        d.set_attribute(ids[3], "type", "color");
        assert_eq!(dark(&d, &ids), [true, true, false, true]);
        let meta = d.descendants(DOCUMENT).find(|&n| d.is_html_element(n, "meta")).unwrap();
        d.set_attribute(meta, "content", "light");
        assert_eq!(dark(&d, &ids), [true, true, false, true]);
        d.remove_attribute(ids[0], "alpha");
        d.keep_color_scheme(ids[1]);
        assert_eq!(dark(&d, &ids), [false, false, false, true]);
        // a frame's document whose frame prefers dark
        let doc = d.parse_frame_document(input);
        let ids = inputs(&d, doc);
        assert_eq!(dark(&d, &ids), [false]);
        d.dark_documents.insert(doc);
        d.keep_color_schemes_of_new(doc);
        assert_eq!(dark(&d, &ids), [true]);
        d.dark_documents.remove(&doc);
        assert_eq!(dark(&d, &ids), [true]);
    }

    /// The viewport a color input's default value goes by is that of when it was last computed (task 7ea10706).
    #[test]
    fn kept_color_viewport() {
        let wide = "rgb(calc(255 * sign(100VW - 300px)) 0 0)";
        let html = format!("<input type=color value='{wide}'><input type=color value=violet><input value='{wide}'><input type=color value='color(srgb calc(1cqw / 1px) 0 0)'>");
        let mut d = Dom::parse(&html);
        let inputs = |d: &Dom, root| d.descendants(root).filter(|&n| d.is_html_element(n, "input")).collect::<Vec<_>>();
        let kept = |d: &Dom, ids: &[NodeId]| ids.iter().map(|&i| d.color_viewport(i)).collect::<Vec<_>>();
        let (small, large) = (Some(Some((200, 100))), Some(Some((400, 100))));
        let ids = inputs(&d, DOCUMENT);
        // the first size is for the inputs that waited for it, another one for none
        assert_eq!(kept(&d, &ids), [Some(None), None, None, Some(None)]);
        d.set_document_viewport(DOCUMENT, Some((200, 100)));
        d.set_document_viewport(DOCUMENT, Some((400, 100)));
        assert_eq!(kept(&d, &ids), [small, None, None, small]);
        // kept in the saved page, and computed again in a copy
        assert_eq!(kept(&Dom::from_bytes(&d.to_bytes()).unwrap(), &ids), [small, None, None, small]);
        let copy = d.clone_node(ids[0], false);
        assert_eq!(kept(&d, &[copy]), [large]);
        // the same value computes nothing, another one does
        d.set_attribute(ids[0], "value", wide);
        assert_eq!(kept(&d, &ids[..1]), [small]);
        d.set_attribute(ids[0], "alpha", "");
        d.set_attribute(ids[2], "type", "color");
        d.set_attribute(ids[3], "value", "red");
        assert_eq!(kept(&d, &ids), [large, None, large, None]);
        // a frame's document waits for the frame's size; one without a window has none, also once moved
        let doc = d.parse_frame_document(&html);
        let ids = inputs(&d, doc);
        assert_eq!(kept(&d, &ids[..1]), [Some(None)]);
        let bytes = d.to_bytes();
        assert_eq!(kept(&Dom::from_bytes(&bytes).unwrap(), &ids[..1]), [Some(None)]);
        d.set_node_document(ids[3], DOCUMENT);
        d.set_document_viewport(doc, Some((200, 100)));
        assert_eq!(kept(&d, &ids), [small, None, None, Some(Some((0, 0)))]);
    }
}
