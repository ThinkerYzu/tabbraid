//! Stylo's element traits implemented over the arena DOM (`mrt-dom`).
//!
//! A handle (`H`) is a shared reference to the `StyleDom` plus a node id; Stylo gets handles, and
//! the arena stays free of Stylo types. Per-element style data lives in a side table that only
//! has an entry for elements.

mod traits;
pub mod cssom;
pub mod computed;
pub mod restyle;
pub mod animations;
pub mod keyframes;
pub mod base_url;
pub mod background;
mod color_attribute;

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};
use std::marker::PhantomData;

use web_atoms::{LocalName, Namespace};
use mrt_dom::{Dom, Kind, NodeId, DOCUMENT, NONE};
use selectors::matching::QuirksMode;
use selectors::Element;
use style::Atom;
use cssparser::SourceLocation;
use style::error_reporting::{ContextualParseError, ParseErrorReporter};
use style::context::{RegisteredSpeculativePainter, RegisteredSpeculativePainters, SharedStyleContext};
use style::data::ElementDataWrapper;
use style::dom::{TElement, TNode};
use style::font_metrics::FontMetrics;
use style::global_style_data::GLOBAL_STYLE_DATA;
use style::device::Device;
use style::media_queries::{MediaList, MediaType};
use style::properties::style_structs::Font;
use style::properties::{parse_style_attribute, ComputedValues, PropertyDeclarationBlock};
use style::shared_lock::Locked;
use style::stylesheets::CssRuleType;
use style::selector_parser::SnapshotMap;
use style::queries::values::PrefersColorScheme;
use style::values::specified::color::ColorSchemeFlags;
use style::device::servo::FontMetricsProvider;
use style::servo_arc::Arc as ServoArc;
use style::shared_lock::{SharedRwLock, StylesheetGuards};
use style::stylesheets::{AllowImportRules, DocumentStyleSheet, Origin, Stylesheet, UrlExtraData};
use style::stylist::Stylist;
use style::thread_state::{self, ThreadState};
use style::traversal::DomTraversal;
use style::traversal_flags::TraversalFlags;
use style::values::computed::font::{GenericFontFamily, QueryFontMetricsFlags};
use style::values::computed::{CSSPixelLength, Length};

pub use mrt_dom;
pub use style;
pub use style_traits;

/// Firefox's own user-agent sheets (`assets/firefox-ua/`, copied by `vendor-ua.sh`), in the order
/// `Document::FillStyleSetUserAndUASheets` adds them.
///
/// `quirk.css` is last and applies in quirks mode only.
const FIREFOX_UA: [(&str, &str); 8] = [
    ("ua.css", include_str!("../assets/firefox-ua/ua.css")),
    ("mathml.css", include_str!("../assets/firefox-ua/mathml.css")),
    ("svg.css", include_str!("../assets/firefox-ua/svg.css")),
    ("html.css", include_str!("../assets/firefox-ua/html.css")),
    ("counterstyles.css", include_str!("../assets/firefox-ua/counterstyles.css")),
    ("forms.css", include_str!("../assets/firefox-ua/forms.css")),
    ("scrollbars.css", include_str!("../assets/firefox-ua/scrollbars.css")),
    ("quirk.css", include_str!("../assets/firefox-ua/quirk.css")),
];

/// Counts the errors Stylo reports while parsing a sheet (rules and declarations it drops).
#[derive(Default)]
struct ErrorCount(AtomicUsize);

impl ParseErrorReporter for ErrorCount {
    fn report_error(&self, _url: &UrlExtraData, location: SourceLocation, error: ContextualParseError) {
        if std::env::var_os("MRT_PARSE_ERRORS").is_some() {
            eprintln!("  {}:{}: {}", location.line, location.column, error);
        }
        self.0.fetch_add(1, Relaxed);
    }
}

/// Per-element style data. One per element, found through `Tree::slot`.
///
/// Only what every element has lives here. The `id` atom and the parsed `style=""` block, which
/// most elements lack, are in the sorted side tables `Tree::id_atoms` and `Tree::style_attrs`.
pub struct Slot {
    /// Meaningful only when `has_data` says so (an `Option` here would cost 8 more bytes).
    pub data: ElementDataWrapper,
    /// `ElementSelectorFlags` bits (bits 0 to 30; Stylo sets them through `&self`), and
    /// `HAS_DATA` in bit 31.
    pub flags: AtomicU32,
}

/// Set in `Slot::flags` once `data` has been created for the element.
pub const HAS_DATA: u32 = 1 << 31;
/// Set in `Slot::flags` when a descendant in the flattened tree needs styling (Gecko:
/// ELEMENT_HAS_DIRTY_DESCENDANTS_FOR_SERVO).
pub const HAS_DIRTY_DESCENDANTS: u32 = 1 << 30;
/// Set in `Slot::flags` when the element has a snapshot in `Tree::snapshots` (Gecko:
/// ELEMENT_HAS_SNAPSHOT), and when the traversal has handled it (ELEMENT_HANDLED_SNAPSHOT).
pub const HAS_SNAPSHOT: u32 = 1 << 29;
pub const HANDLED_SNAPSHOT: u32 = 1 << 28;
/// The bits of `Slot::flags` that are not selector flags.
pub const NOT_SELECTOR_FLAGS: u32 = HAS_DATA | HAS_DIRTY_DESCENDANTS | HAS_SNAPSHOT | HANDLED_SNAPSHOT;

/// The `ElementState` bits of form controls' states (`element_state_bits`): validity, required,
/// checked, indeterminate and placeholder-shown.
pub const FORM_ELEMENT_STATE_BITS: u64 = style_dom::ElementState::VALID.bits()
    | style_dom::ElementState::INVALID.bits()
    | style_dom::ElementState::REQUIRED.bits()
    | style_dom::ElementState::OPTIONAL_.bits()
    | style_dom::ElementState::CHECKED.bits()
    | style_dom::ElementState::INDETERMINATE.bits()
    | style_dom::ElementState::PLACEHOLDER_SHOWN.bits();

/// The `ElementState` bits that selectors read here, from the DOM alone (Gecko: Element::State): a
/// link is unvisited (there is no history); `:defined` is every element but a custom element not
/// (yet) upgraded; form controls' validity, required, checked, indeterminate and placeholder-shown
/// states from the arena's form state (`Dom::form_selector_state`); an open popover and a modal dialog. Shared by the style traits and the restyle recorder, which snapshots it.
pub fn element_state_bits(dom: &Dom, id: NodeId) -> u64 {
    use style_dom::ElementState;
    let n = dom.node(id);
    let mut state = ElementState::empty();
    if n.kind == Kind::Element && matches!(dom.tag(id), "a" | "area") && dom.get_attribute(id, "href").is_some() {
        state |= ElementState::UNVISITED;
    }
    if dom.is_defined(id) {
        state |= ElementState::DEFINED;
    }
    match dom.disabled_state(id) {
        Some(true) => state |= ElementState::DISABLED,
        Some(false) => state |= ElementState::ENABLED,
        None => {}
    }
    if n.kind == Kind::Element && dom.target_element(dom.node_document(id)) == id {
        state |= ElementState::URLTARGET;
    }
    if dom.view_transitions.contains_key(&id) {
        state |= ElementState::ACTIVE_VIEW_TRANSITION;
    }
    // an open popover, a modal dialog (nsGenericHTMLElement::PopoverPseudoStateUpdate, Document::AddModalDialog)
    if !dom.shown_elements.is_empty() {
        let shown = dom.form_state(id);
        state.set(ElementState::POPOVER_OPEN, shown & mrt_dom::FORM_POPOVER_OPEN != 0);
        state.set(ElementState::MODAL, shown & mrt_dom::FORM_MODAL != 0);
        // (Document::TopLayerPush: with a modal dialog the root is inert, and with it all but the last
        // one. The inert attribute is the selector of ua.css: patch_ua_sheet)
        let doc = dom.node_document(id);
        if shown & mrt_dom::FORM_MODAL != 0 {
            state.set(ElementState::TOPMOST_MODAL, dom.topmost_modal(doc) == id);
        } else if n.kind == Kind::Element && n.parent == doc {
            state.set(ElementState::INERT, dom.topmost_modal(doc) != mrt_dom::NONE);
        }
    }
    // form controls, fieldsets, forms, options and progress bars (mrt_dom's forms.rs)
    if n.kind == Kind::Element && n.ns == mrt_dom::NS_HTML {
        let form = dom.form_selector_state(id);
        match form.valid {
            Some(true) => state |= ElementState::VALID,
            Some(false) => state |= ElementState::INVALID,
            None => {}
        }
        match form.required {
            Some(true) => state |= ElementState::REQUIRED,
            Some(false) => state |= ElementState::OPTIONAL_,
            None => {}
        }
        state.set(ElementState::CHECKED, form.checked);
        state.set(ElementState::INDETERMINATE, form.indeterminate);
        state.set(ElementState::PLACEHOLDER_SHOWN, form.placeholder_shown);
    }
    state.bits()
}

impl Slot {
    pub fn has_data(&self) -> bool {
        self.flags.load(Relaxed) & HAS_DATA != 0
    }
}

/// Everything a handle can reach. The stylist is kept outside so it can be flushed while handles exist.
pub struct Tree {
    pub dom: Dom,
    /// The document styled: the page's (`DOCUMENT`), or a frame's (DESIGN, "The frames' layout (S5)").
    /// Only its elements get style data.
    pub doc: NodeId,
    /// Node id to index in `slots`; `u32::MAX` for nodes that are not elements.
    slot_of: Vec<u32>,
    pub slots: Vec<Slot>,
    /// (slot index, `id` attribute as an atom), sorted by slot index. Stylo's `TElement::id`
    /// returns a reference, so the atoms must be stored.
    id_atoms: Vec<(u32, Atom)>,
    /// (slot index, parsed `style=""`), sorted by slot index. Elements with the same attribute
    /// text share one block.
    style_attrs: Vec<(u32, ServoArc<Locked<PropertyDeclarationBlock>>)>,
    /// Presentational-hint blocks by their CSS text, so that elements with the same mapped
    /// attributes share one block (Gecko: `AttributeStyles` uniques its mapped attributes the same
    /// way). Stylo compares hint blocks by pointer, both for rule nodes and for style sharing.
    pub(crate) pres_hint_blocks: Mutex<HashMap<String, ServoArc<Locked<PropertyDeclarationBlock>>>>,
    /// Atom for each interned name of the DOM (tag names and attribute names), same index.
    name_atoms: Vec<LocalName>,
    /// DOM selector calls read attributes directly and never allocate style side tables.
    selector_only: bool,
    /// Atom for each namespace number, by number: the fixed ones the parser uses (0 none, 1 xmlns,
    /// 2 xml, 3 html, 4 xlink, 5 mathml, 6 svg), empty ones up to `NS_FIRST_DYNAMIC`, then the
    /// DOM's `namespaces` (an element `createElementNS` put in another namespace).
    ns_atoms: Vec<Namespace>,
    pub guard: SharedRwLock,
    pub snapshots: SnapshotMap,
    /// The document's base URL (`sync_base`), for the CSS that the tree parses itself.
    pub url_data: UrlExtraData,
    /// The text `url_data` was made from.
    base: std::sync::Arc<str>,
    /// The parsed `style=""` blocks by their text, kept between style builds (a text no element has
    /// any more is dropped by `sync_tables`).
    style_blocks: HashMap<String, StyleBlocks>,
    /// A slot was made for an element older than others with slots (adopted from another document):
    /// the side tables sorted by slot need sorting.
    slots_out_of_order: bool,
    /// Each connected shadow root's author styles: the `<style>` elements of its tree, in tree
    /// order, and the cascade data built from them (Gecko: the ShadowRoot's ServoStyleSet data,
    /// `ShadowRoot::mServoStyles`). `TShadowRoot::style_data` reads it.
    pub shadow_styles: HashMap<NodeId, style::author_styles::AuthorStyles<DocumentStyleSheet>>,
}

/// The parsed blocks of one `style=""` text: one for each base URL it was parsed with (base_url.rs), or
/// a single one, with None, for a text that means the same with any.
type StyleBlocks = Vec<(Option<std::sync::Arc<str>>, ServoArc<Locked<PropertyDeclarationBlock>>)>;

pub struct StyleDom {
    pub tree: Tree,
    pub stylist: Stylist,
    pub author_sheets: Vec<DocumentStyleSheet>,
    /// The sheet of each stylesheet `<link>` that loaded, by element: its text, from the runtime's
    /// cache of linked sheets (SPEC decision 13: not page state, so not in the arena).
    pub link_sheets: HashMap<NodeId, std::sync::Arc<str>>,
    /// (sheet name, parse errors) for each sheet added, user-agent sheets first.
    pub parse_errors: Vec<(String, usize)>,
    /// The user-agent sheets' entries of `parse_errors`, from the stylist's making (a change of the
    /// page's sheets alone keeps the stylist, and its user-agent sheets).
    ua_parse_errors: Vec<(String, usize)>,
    /// For each sheet owner (a `<style>` or `<link>` by node, a constructed sheet by its id and how
    /// many times the adopted list had it before) whose parsed sheet an earlier one in the page's list
    /// has too (the cache shares one per text): the sheet made for it, sharing the parsed contents,
    /// and the cached sheet it was made from. The stylist holds a sheet once (Stylist::remove_stylesheet
    /// panics on one it no longer has, task 9caa0), and so does the page's list with these; Gecko gives
    /// each owner a StyleSheet of its own, sharing contents through its sheet cache too.
    twins: HashMap<(NodeId, u32), (DocumentStyleSheet, DocumentStyleSheet)>,
    /// What the page's sheet changes since the last `flush_stylist` invalidate (Stylist::flush), for
    /// it to mark on the elements: a stylist kept through a change of the page's sheets.
    sheet_invalidations: bool,
    /// Set by a change of the page's sheets when there are `@keyframes` rules, for the next `resolve`
    /// to update the running animations.
    keyframes_changed: bool,
    /// The parsed sheets of earlier style builds of the same page, given back by `take_sheet_cache`.
    sheet_cache: SheetCache,
    /// The viewport the device was made for (a new stylist needs a new device).
    viewport: (f32, f32),
    /// The scheme the document prefers (`set_preferred_color_scheme`).
    preferred_color_scheme: PrefersColorScheme,
    /// See `meta_color_scheme`.
    meta_color_scheme: ColorSchemeFlags,
    /// Which sheets the stylist and the shadow trees' author styles were built from, by tree (the
    /// document is `DOCUMENT`): a style build whose sheets are the same keeps them.
    sheets_signature: Vec<(NodeId, usize)>,
    /// Lazily computed `::marker` styles, keyed by node id: only list items ever get an entry.
    /// (`::before` and `::after` are not here: Stylo computes those eagerly into
    /// `ElementData::styles.pseudos`, which costs 8 bytes per element and a small array only for
    /// elements that have one.)
    markers: Mutex<Markers>,
    /// The animation and transition events not taken yet (animations.rs).
    animation_events: Vec<animations::AnimationEvent>,
    /// Each CSS animation's current iteration at the last tick, by element and name.
    animation_iterations: HashMap<(style::animation::AnimationSetKey, String), f64>,
}

/// The `::marker` styles made so far. Two list items whose marker matched the same rules and
/// whose element has the same style get the same `Arc` (`by_rules`), so a long list costs one
/// style plus 16 bytes per item, not one style per item.
#[derive(Default)]
struct Markers {
    by_node: HashMap<NodeId, ServoArc<ComputedValues>>,
    by_rules: HashMap<(style::rule_tree::StrongRuleNode, usize), ServoArc<ComputedValues>>,
}

/// No fonts yet: every metric the stylist asks for gets the default. Layout (stage 2b) replaces it.
#[derive(Debug)]
struct NoFontMetrics;

impl FontMetricsProvider for NoFontMetrics {
    fn query_font_metrics(&self, _vertical: bool, _font: &Font, _size: CSSPixelLength, _flags: QueryFontMetricsFlags) -> FontMetrics {
        FontMetrics::default()
    }
    fn base_size_for_generic(&self, generic: GenericFontFamily) -> Length {
        // The default font sizes of Firefox on Linux: modules/libpref/init/all.js sets
        // `font.size.monospace.x-western` (and x-unicode) to 12 in the XP_UNIX block (13 on other
        // platforms), and `font.size.variable.*` to 16. Firefox measures 12 by 10 `0`s (72.17 px).
        let px = if generic == GenericFontFamily::Monospace { 12.0 } else { 16.0 };
        Length::from(app_units::Au::from_f32_px(px))
    }
}

struct NoPainters;
impl RegisteredSpeculativePainters for NoPainters {
    fn get(&self, _name: &Atom) -> Option<&dyn RegisteredSpeculativePainter> {
        None
    }
}

/// Makes a user-agent sheet readable by this Stylo, which is built without Gecko's media features.
///
/// html.css gives `h1` to `h6` their display, size and margins inside
/// `@media not (-moz-pref("dom.headingoffset.enabled"))`. The preference is false in the Firefox we
/// compare with (modules/libpref/init/StaticPrefList.yaml), so the condition is true, but `-moz-pref`
/// is a Gecko-only media feature: the media rule fails to parse, the sheet drops it, and headings
/// came out as plain inline text. The condition is replaced by `all`, and so is
/// ua.css's for the keyframes of view transitions, true there too. The other `-moz-pref` and
/// `-moz-platform` rules in the sheets are conditions that are false here (or do not matter to
/// layout), which is what a dropped rule amounts to.
///
/// html.css also writes `table:-moz-table-border-nonzero` (a table with a `border` attribute other than
/// 0, which gives the table and its cells their borders). Stylo's servo configuration names that
/// pseudo-class `:-servo-nonzero-border`, so the sheet is rewritten to it (the match is in traits.rs).
///
/// forms.css needs three more rewrites, because Stylo's servo configuration drops the whole rule or
/// declaration that has these (and the button, input and select boxes lost their font, borders and
/// padding):
///   - `font: -moz-field`, `-moz-button` and `-moz-list` (system fonts) become `13.3333px system-ui`,
///     which is what Gecko's GTK look-and-feel gives them when no GTK font is set: 10pt in the
///     system UI font. The rest of the `font` shorthand resets (line-height, weight, style) as for
///     a system font. (`-moz-fixed` is understood and stays.)
///   - the pseudo-class `:-moz-select-list-box` becomes the attribute test of a list box: `select:is([multiple], [size]:where(:not([size="0"], [size="1"], [size=""])))`
///     (the `:where()` keeps the specificity of one pseudo-class, so `select:disabled` still wins;
///     HTMLSelectElement::Size is the `size` attribute as an unsigned integer, 0 when missing or malformed).
///     The rules for it had `padding-inline: 0` and the forced `line-height: normal` of the options.
///   - the selectors of a text control's and a select's inner boxes (`::-moz-text-control-editing-root`,
///     `::-moz-text-control-preview`, `::-moz-select-content`; unknown here) are removed from the
///     lists that have `::placeholder`, whose style `getComputedStyle` gives (B502). So is
///     `:not(:-moz-autofill-preview)`: no control here previews an autofill.
///
/// quirk.css gets the color of a table, which is the body's and not the parent's. Firefox 162 has it in the
/// sheet (bug 2085757); before that it was a presentational hint of Gecko's Stylo.
fn patch_ua_sheet(css: &str) -> std::borrow::Cow<'_, str> {
    const HEADINGS: &str = r#"@media not (-moz-pref("dom.headingoffset.enabled")) {"#;
    const VIEW_TRANSITIONS: &str = r#"@media -moz-pref("dom.viewTransitions.enabled") {"#;
    const BORDER: &str = ":-moz-table-border-nonzero";
    const SYSTEM_FONTS: [&str; 3] = ["font: -moz-field;", "font: -moz-button;", "font: -moz-list;"];
    const PLACEHOLDER_LISTS: [(&str, &str); 6] = [
        ("\n::placeholder,\n::-moz-text-control-editing-root,\n::-moz-text-control-preview {", "\n::placeholder {"),
        ("\n::placeholder,\n::-moz-text-control-preview {", "\n::placeholder {"),
        ("\ninput::placeholder,\ninput::-moz-text-control-preview {", "\ninput::placeholder {"),
        ("\n:placeholder-shown:not(:-moz-autofill-preview)::placeholder,\n:-moz-autofill-preview::-moz-text-control-preview {", "\n:placeholder-shown::placeholder {"),
        ("\ninput::placeholder,\ninput::-moz-text-control-editing-root,\ninput::-moz-text-control-preview {", "\ninput::placeholder {"),
        ("\n::placeholder,\n::-moz-text-control-editing-root,\n::-moz-select-content,\noptgroup::before {", "\n::placeholder,\noptgroup::before {"),
    ];
    // The state INERT is also that of the inert attribute (nsGenericHTMLElement::AfterSetAttr). Here
    // element_state_bits gives it only for a modal dialog, and the rule names the attribute.
    const INERT: &str = "\n:-moz-inert {";
    const INERT_WITH_ATTRIBUTE: &str = "\n:-moz-inert, html|*[inert] {";
    const QUIRKS_TABLE: &str = "\ntable {\n  text-align: start;";
    const QUIRKS_TABLE_WITH_COLOR: &str = "\ntable {\n  color: -moz-inherit-from-body;\n  text-align: start;";
    // A select with `multiple` or a size above 1 is a list box (the pseudo-class :-moz-select-list-box).
    const SELECT_LIST_BOX: &str = ":-moz-select-list-box";
    const SELECT_LIST_BOX_SELECTOR: &str = ":is([multiple], [size]:where(:not([size=\"0\"], [size=\"1\"], [size=\"\"])))";
    // The states of a dir attribute (Gecko: nsGenericHTMLElement::AfterSetAttr, HTMLElement::HTMLElement):
    // HAS_DIR_ATTR for any dir attribute (valid or not), HAS_DIR_ATTR_LTR and _RTL for dir=ltr and
    // dir=rtl (any case), HAS_DIR_ATTR_LIKE_AUTO for dir=auto and for a bdi without a valid dir. Stylo
    // without the Gecko configuration has no pseudo-classes for them, so html.css's rules for them
    // (`unicode-bidi: isolate`, `direction`) are written with the attribute selectors that mean the
    // same. The rules that also use `:dir()` (the directionality found from the content of a dir=auto
    // element) stay unparsable and dropped: NOT PORTED.
    const DIR_STATES: [(&str, &str); 4] = [
        (":-moz-has-dir-attr", ":is([dir])"),
        (":-moz-dir-attr-ltr", ":is([dir=\"ltr\" i])"),
        (":-moz-dir-attr-rtl", ":is([dir=\"rtl\" i])"),
        (":-moz-dir-attr-like-auto", ":is([dir=\"auto\" i], bdi:not([dir=\"ltr\" i], [dir=\"rtl\" i]))"),
    ];
    let needs_patch = DIR_STATES.iter().any(|(s, _)| css.contains(s))
        || css.contains(SELECT_LIST_BOX)
        || css.contains(HEADINGS)
        || css.contains(VIEW_TRANSITIONS)
        || css.contains(BORDER)
        || css.contains(INERT)
        || css.contains(QUIRKS_TABLE)
        || SYSTEM_FONTS.iter().any(|f| css.contains(f))
        || PLACEHOLDER_LISTS.iter().any(|(l, _)| css.contains(l));
    if !needs_patch {
        return std::borrow::Cow::Borrowed(css);
    }
    let mut out = css.replace(HEADINGS, "@media all {").replace(VIEW_TRANSITIONS, "@media all {").replace(QUIRKS_TABLE, QUIRKS_TABLE_WITH_COLOR).replace(INERT, INERT_WITH_ATTRIBUTE);
    for (from, to) in DIR_STATES {
        out = out.replace(from, to);
    }
    let mut out = out.replace(BORDER, ":-servo-nonzero-border");
    for f in SYSTEM_FONTS {
        out = out.replace(f, "font: 13.3333px system-ui;");
    }
    for (from, to) in PLACEHOLDER_LISTS {
        out = out.replace(from, to);
    }
    out = out.replace(SELECT_LIST_BOX, SELECT_LIST_BOX_SELECTOR);
    std::borrow::Cow::Owned(out)
}

/// Turn on the Stylo prefs this runtime styles with, once per process (they are global): grid,
/// multi-column, and the properties Servo marks unimplemented, which Firefox parses
/// (`content-visibility`, `container-type`, `backdrop-filter`, ...). Every entry point that parses
/// CSS calls it. Until session 75 only a style build did, so `element.style` and `CSS.supports`
/// refused those properties until the page's first layout flush.
pub fn ensure_prefs() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // Stylo 0.22 has no `layout.flexbox.enabled` or `layout.legacy_layout` (flex and the Gecko
        // values are always on).
        static_prefs::set_pref!("layout.grid.enabled", true);
        static_prefs::set_pref!("layout.unimplemented", true);
        static_prefs::set_pref!("layout.columns.enabled", true);
        // `font-format()` and `font-tech()` in @supports and CSS.supports: always parsed in Gecko
        // (pref!(..., gecko = true)); answered as Gecko's gfxPlatform does (vendor/stylo)
        static_prefs::set_pref!("layout.css.font-tech.enabled", true);
        // `@view-transition`, which Firefox 162 has on
        static_prefs::set_pref!("dom.viewTransitions.cross-document.enabled", true);
    });
}

pub(crate) fn quirks_of(mode: i32) -> QuirksMode {
    match mode {
        2 => QuirksMode::Quirks,
        1 => QuirksMode::LimitedQuirks,
        _ => QuirksMode::NoQuirks,
    }
}

impl Tree {
    /// The element side tables for `dom`: a slot per element, the atoms of its names, and the
    /// `id` and `style=""` attributes parsed. No style is computed.
    pub fn new(dom: Dom) -> Tree {
        Self::with_guard(dom, SharedRwLock::new())
    }

    /// As `new`, with the lock that guards the sheets and declaration blocks (a `SheetCache`'s, so
    /// that sheets parsed for an earlier style build can be used again).
    pub fn with_guard(dom: Dom, guard: SharedRwLock) -> Tree {
        Self::for_document(DOCUMENT, dom, guard)
    }

    /// As `with_guard`, for document `doc` of the DOM (a frame's): only its elements get slots.
    pub fn for_document(doc: NodeId, dom: Dom, guard: SharedRwLock) -> Tree {
        let mut tree = Self::bare(doc, dom, guard, false);
        tree.sync_tables();
        // A finished style tree needs no spare capacity in its element tables.
        tree.slots.shrink_to_fit();
        tree.id_atoms.shrink_to_fit();
        tree.style_attrs.shrink_to_fit();
        tree
    }

    /// Selector matching needs names, attributes and tree links, not computed-style storage or
    /// parsed inline declarations. In particular, matches/closest must not walk unrelated nodes.
    fn for_selectors(doc: NodeId, dom: Dom) -> Tree {
        let mut tree = Self::bare(doc, dom, SharedRwLock::new(), true);
        // the names' atoms of the last query on this thread, made again only where the DOM's names
        // differ: interning every name for each querySelectorAll cost Google Images several ms per
        // click (task 9caa0)
        thread_local!(static NAME_ATOMS: std::cell::RefCell<Vec<LocalName>> = Default::default());
        tree.name_atoms = NAME_ATOMS.with(|cache| {
            let mut cache = cache.borrow_mut();
            let names = &tree.dom.names;
            cache.truncate(names.len());
            for (i, atom) in cache.iter_mut().enumerate() {
                if &**atom != names.get(i as u32) {
                    *atom = LocalName::from(names.get(i as u32));
                }
            }
            for i in cache.len()..names.len() {
                cache.push(LocalName::from(names.get(i as u32)));
            }
            cache.clone()
        });
        tree
    }

    fn bare(doc: NodeId, dom: Dom, guard: SharedRwLock, selector_only: bool) -> Tree {
        let mut ns_atoms: Vec<Namespace> = mrt_dom::FIXED_NAMESPACES.iter().map(|&u| Namespace::from(u)).collect();
        ns_atoms.resize(mrt_dom::NS_FIRST_DYNAMIC as usize, Namespace::default());
        ns_atoms.extend(dom.namespaces.iter().map(|&n| Namespace::from(dom.names.get(n))));
        Tree {
            dom,
            doc,
            slot_of: Vec::new(),
            slots: Vec::new(),
            id_atoms: Vec::new(),
            style_attrs: Vec::new(),
            pres_hint_blocks: Mutex::default(),
            name_atoms: Vec::new(),
            selector_only,
            ns_atoms,
            guard,
            snapshots: SnapshotMap::new(),
            url_data: base_url::url_data(""),
            base: Default::default(),
            style_blocks: HashMap::new(),
            slots_out_of_order: false,
            shadow_styles: HashMap::new(),
        }
    }

    /// The atoms of the names the DOM interned since the last call (its name table only grows).
    fn sync_names(&mut self) {
        for i in self.name_atoms.len() as u32..self.dom.names.len() as u32 {
            self.name_atoms.push(LocalName::from(self.dom.names.get(i)));
        }
        // and of the namespaces (that table only grows too)
        for i in self.ns_atoms.len() - mrt_dom::NS_FIRST_DYNAMIC as usize..self.dom.namespaces.len() {
            self.ns_atoms.push(Namespace::from(self.dom.names.get(self.dom.namespaces[i])));
        }
    }

    /// Bring the side tables up to the DOM: a slot for each element made since the last call (a slot
    /// is never taken back, as a node id is not, GAPS B10; slots are in node id order), the atoms of
    /// new names, and the `id` and `style=""` tables of every element, the parsed blocks kept by text.
    pub fn sync_tables(&mut self) {
        self.sync_names();
        self.sync_base();
        let dom = &self.dom;
        let quirks = quirks_of(dom.document_mode(self.doc));
        let first_new = self.slot_of.len();
        self.slot_of.resize(dom.nodes.len(), u32::MAX);
        // the elements of this document only; one adopted from another document since the last call
        // gets its slot now (so slots are not always in node id order: the side tables are sorted below)
        let doc = self.doc;
        let mine = |id: NodeId| dom.node_documents.is_empty() || dom.node_document(id) == doc;
        let mut out_of_order = false;
        let rescan = if dom.node_documents.is_empty() { first_new } else { 0 };
        for id in rescan..dom.nodes.len() {
            if self.slot_of[id] == u32::MAX && dom.node(id as NodeId).kind == Kind::Element && id as NodeId != NONE && mine(id as NodeId) {
                out_of_order |= id < first_new;
                self.slot_of[id] = self.slots.len() as u32;
                self.slots.push(Slot { data: ElementDataWrapper::default(), flags: AtomicU32::new(0) });
            }
        }
        self.slots_out_of_order |= out_of_order;
        self.id_atoms.clear();
        self.style_attrs.clear();
        let mut blocks = std::mem::take(&mut self.style_blocks);
        // whether every attribute has the document's base URL
        let one_base = dom.bases.attributes.is_empty();
        let mut used: HashMap<String, StyleBlocks> = HashMap::new();
        for id in 0..dom.nodes.len() as NodeId {
            let slot = self.slot_of[id as usize];
            if slot == u32::MAX {
                continue;
            }
            for a in dom.attrs_of(id).iter().filter(|a| a.ns == 0) {
                match dom.names.get(a.name) {
                    "id" => self.id_atoms.push((slot, Atom::from(dom.attr_value(a)))),
                    "style" => {
                        let text = dom.attr_value(a);
                        let block = match used.get(text) {
                            // (with one base URL, a text has one block)
                            Some(blocks) if one_base => blocks[0].1.clone(),
                            in_use => {
                                // (the entry moves from one map to the other: a page can have thousands of texts)
                                let moved = if one_base { blocks.remove_entry(text) } else { None };
                                let known = in_use.or_else(|| moved.as_ref().map(|(_, b)| b)).or_else(|| blocks.get(text));
                                let base = known
                                    .map_or_else(|| base_url::depends_on_base(text), |blocks| blocks[0].0.is_some())
                                    .then(|| base_url::attribute_base(dom, id, text, &self.base));
                                let find = |blocks: &StyleBlocks| blocks.iter().find(|(of, _)| of.as_ref() == base).map(|(_, b)| b.clone());
                                let found = in_use.and_then(find);
                                let is_in_use = found.is_some();
                                let block = found
                                    .or_else(|| moved.as_ref().and_then(|(_, b)| find(b)))
                                    .or_else(|| blocks.get(text).and_then(find))
                                    .unwrap_or_else(|| self.parse_style_block(text, base.map(|b| &**b), quirks));
                                if let Some((text, mut blocks)) = moved {
                                    blocks.clear();
                                    blocks.push((base.cloned(), block.clone()));
                                    used.insert(text, blocks);
                                } else if !is_in_use {
                                    used.entry(text.to_string()).or_default().push((base.cloned(), block.clone()));
                                }
                                block
                            }
                        };
                        self.style_attrs.push((slot, block));
                    }
                    _ => {}
                }
            }
        }
        self.style_blocks = used;
        if self.slots_out_of_order {
            self.id_atoms.sort_by_key(|e| e.0);
            self.style_attrs.sort_by_key(|e| e.0);
        }
    }

    /// Bring the `id` and `style=""` tables up to the DOM for these elements only, between two calls of
    /// `sync_tables`. For elements whose attributes changed without a style build (GAPS B601).
    pub fn sync_attributes_of(&mut self, nodes: &[NodeId]) {
        let quirks = quirks_of(self.mode());
        for &node in nodes {
            let Some(slot) = self.slot_index(node) else { continue };
            let id = self.dom.get_attribute(node, "id").map(Atom::from);
            set_in_table(&mut self.id_atoms, slot, id);
            let block = self.dom.get_attribute(node, "style").map(|text| {
                let base = base_url::depends_on_base(text).then(|| base_url::attribute_base(&self.dom, node, text, &self.base));
                match self.style_blocks.get(text).and_then(|b| b.iter().find(|(of, _)| of.as_ref() == base)) {
                    Some((_, b)) => b.clone(),
                    // (not kept in `style_blocks`: a script that writes many values would fill it)
                    None => self.parse_style_block(text, base.map(|b| &**b), quirks),
                }
            });
            set_in_table(&mut self.style_attrs, slot, block);
        }
    }

    /// Take the base URL of the document's `style` attributes as it is now (base_url.rs) for those parsed
    /// from here on.
    fn sync_base(&mut self) {
        let base = base_url::for_attributes(&self.dom, self.doc);
        if base != self.base {
            self.url_data = base_url::url_data(&base);
            self.base = base;
        }
    }

    /// Stylo's form of `base`.
    fn url_data_of(&self, base: &str) -> UrlExtraData {
        if *base == *self.base { self.url_data.clone() } else { base_url::url_data(base) }
    }

    /// The declarations of a `style=""` value; `base` is None for one that means the same with any.
    fn parse_style_block(&self, text: &str, base: Option<&str>, quirks: QuirksMode) -> ServoArc<Locked<PropertyDeclarationBlock>> {
        let url_data = base.map_or_else(|| self.url_data.clone(), |base| self.url_data_of(base));
        ServoArc::new(self.guard.wrap(parse_style_attribute(text, &url_data, None, quirks, CssRuleType::Style)))
    }

    /// The compatibility mode of the document styled.
    pub fn mode(&self) -> i32 {
        self.dom.document_mode(self.doc)
    }

    /// Whether `node` is in the document styled (Dom::is_connected_to).
    pub fn is_connected(&self, node: NodeId) -> bool {
        self.dom.is_connected_to(node, self.doc)
    }

    /// Give back the DOM.
    pub fn into_dom(self) -> Dom {
        self.dom
    }
}

/// Set, replace or remove (None) the entry of `slot` in a side table sorted by slot index.
fn set_in_table<T>(table: &mut Vec<(u32, T)>, slot: u32, value: Option<T>) {
    match (table.binary_search_by_key(&slot, |e| e.0), value) {
        (Ok(i), Some(value)) => table[i].1 = value,
        (Ok(i), None) => {
            table.remove(i);
        }
        (Err(i), Some(value)) => table.insert(i, (slot, value)),
        (Err(_), None) => {}
    }
}

/// `querySelector` (`max` 1) and `querySelectorAll` (`max` 0) below `root`, by Stylo's
/// `dom_apis::query_selector`, which Firefox's `Servo_SelectorList_QueryFirst` and `QueryAll` call.
/// Without the invalidation machinery, as nsINode::QuerySelector: that one follows `::part()` into
/// shadow trees, and gave the page an element of a closed one.
/// Only name atoms are prepared; attributes and tree links come directly from the arena.
/// `None` when the selector does not parse.
pub fn query_selector(dom: Dom, root: NodeId, selector: &str, max: usize) -> (Dom, Option<Vec<NodeId>>) {
    ensure_prefs();
    use style::dom_apis::{self, MayUseInvalidation, QueryAll, QueryFirst};
    use style::selector_parser::SelectorParser;
    let tree = Tree::for_selectors(dom.node_document(root), dom);
    let result = match SelectorParser::parse_author_origin_no_namespace(selector, &tree.url_data) {
        Err(_) => None,
        Ok(list) => {
            let _scope = TreeScope::enter(&tree);
            let root = tree.handle(root).as_node();
            if max == 1 {
                let mut first: Option<H> = None;
                dom_apis::query_selector::<H, QueryFirst>(root, &list, &mut first, MayUseInvalidation::No);
                Some(first.map(|e| e.id).into_iter().collect())
            } else {
                let mut all = Default::default();
                dom_apis::query_selector::<H, QueryAll>(root, &list, &mut all, MayUseInvalidation::No);
                Some(all.iter().map(|e: &H| e.id).collect())
            }
        }
    };
    (tree.into_dom(), result)
}

/// `element.matches(selector)` and `element.closest(selector)` (Gecko's Servo_SelectorList_Matches
/// and Servo_SelectorList_Closest): with `closest` false, `element` if it matches and `NONE` if not;
/// with `closest` true, the nearest inclusive ancestor element that matches, or `NONE`. `None` for a
/// selector that does not parse. Like `query_selector`, it needs no style side tables.
pub fn match_selector(dom: Dom, element: NodeId, selector: &str, closest: bool) -> (Dom, Option<NodeId>) {
    ensure_prefs();
    use style::dom_apis;
    use style::selector_parser::SelectorParser;
    let tree = Tree::for_selectors(dom.node_document(element), dom);
    let quirks = quirks_of(tree.dom.document_mode(tree.dom.node_document(element)));
    let result = match SelectorParser::parse_author_origin_no_namespace(selector, &tree.url_data) {
        Err(_) => None,
        Ok(list) => {
            let _scope = TreeScope::enter(&tree);
            let e = tree.handle(element);
            Some(if closest {
                dom_apis::element_closest(e, &list, quirks).map_or(NONE, |m| m.id)
            } else if dom_apis::element_matches(&e, &list, quirks) {
                element
            } else {
                NONE
            })
        }
    };
    (tree.into_dom(), result)
}

impl StyleDom {
    /// Drop the style data (slots, computed styles, the page's sheets and stylist) and give back the
    /// DOM (stage 4: hibernation). Stylo's global cache of the user-agent cascade data stays, as it is
    /// shared between pages in Gecko too.
    pub fn into_dom(self) -> Dom {
        self.tree.into_dom()
    }

    /// Wrap a parsed DOM: set up the stylist with the user-agent sheet and the page's `<style>`
    /// elements. Call `resolve` afterwards to compute styles.
    pub fn new(dom: Dom, viewport: (f32, f32)) -> StyleDom {
        Self::with_link_sheets(dom, viewport, HashMap::new())
    }

    /// As `new`, with the sheets of the page's stylesheet links (`link_sheets`).
    pub fn with_link_sheets(dom: Dom, viewport: (f32, f32), link_sheets: HashMap<NodeId, std::sync::Arc<str>>) -> StyleDom {
        Self::with_sheet_cache(dom, viewport, link_sheets, SheetCache::default())
    }

    /// As `with_link_sheets`, parsing only the sheets that `cache` does not have from an earlier
    /// style build of the page (Gecko parses a sheet once and keeps it; a style build here starts
    /// from a new stylist, GAPS B9). Take the cache back with `take_sheet_cache` for the next build.
    pub fn with_sheet_cache(dom: Dom, viewport: (f32, f32), link_sheets: HashMap<NodeId, std::sync::Arc<str>>, sheet_cache: SheetCache) -> StyleDom {
        Self::for_document(DOCUMENT, dom, viewport, PrefersColorScheme::Light, link_sheets, sheet_cache)
    }

    /// As `with_sheet_cache`, for document `doc` of the DOM: a frame's document, styled at its
    /// viewport (DESIGN, "The frames' layout (S5)"; Gecko gives each document its own style set) and
    /// with the scheme it prefers (`set_preferred_color_scheme`).
    pub fn for_document(doc: NodeId, dom: Dom, viewport: (f32, f32), preferred_color_scheme: PrefersColorScheme, link_sheets: HashMap<NodeId, std::sync::Arc<str>>, mut sheet_cache: SheetCache) -> StyleDom {
        ensure_prefs();
        let quirks = quirks_of(dom.document_mode(doc));
        sheet_cache.used.clear();
        let tree = Tree::for_document(doc, dom, sheet_cache.guard.clone());
        let device = make_device(quirks, viewport, preferred_color_scheme, PrefersColorScheme::Light);
        let mut sd = StyleDom {
            tree,
            stylist: Stylist::new(device, quirks),
            author_sheets: Vec::new(),
            link_sheets,
            parse_errors: Vec::new(),
            ua_parse_errors: Vec::new(),
            twins: HashMap::new(),
            sheet_invalidations: false,
            keyframes_changed: false,
            sheet_cache,
            viewport,
            preferred_color_scheme,
            meta_color_scheme: ColorSchemeFlags::empty(),
            sheets_signature: Vec::new(),
            markers: Mutex::default(),
            animation_events: Vec::new(),
            animation_iterations: HashMap::new(),
        };
        sd.update_style_set();
        sd
    }

    /// Collect the page's sheets (from the cache when they were parsed before) and, if they are not
    /// the ones the stylist has, build a new stylist and the shadow trees' author styles from them.
    /// Returns whether it did (every element's style must then be computed again).
    fn update_style_set(&mut self) -> bool {
        self.parse_errors.clear();
        let mut adopted = HashMap::new();
        let page = self.page_sheets(&mut adopted);
        let shadow = self.shadow_sheets(&mut adopted);
        let id = |s: &DocumentStyleSheet| (&*s.0 as *const Stylesheet) as usize;
        let mut signature: Vec<(NodeId, usize)> = page.iter().map(|s| (DOCUMENT, id(s))).collect();
        for (root, sheets) in &shadow {
            signature.extend(sheets.iter().map(|s| (*root, id(s))));
            // an empty shadow tree's styles still exist (it has a cascade data)
            signature.push((*root, 0));
        }
        if signature == self.sheets_signature && !self.sheets_signature.is_empty() {
            self.parse_errors.extend(self.ua_parse_errors.iter().cloned());
            return false;
        }
        // only the page's own sheets changed (a <style> added, removed, moved or given new text): the
        // stylist keeps its other sheets and gets the changes one by one, and the next flush_stylist
        // restyles the elements they can affect (Gecko: ServoStyleSet::AppendStyleSheet and the others,
        // then Servo_StyleSet_FlushStyleSheets's StylesheetInvalidationSet::process_style); a new
        // stylist, the elements' styles all thrown away and every frame built again, cost Google
        // Images ~30 ms each time it moves its <style> elements as a preview opens (task 9caa0)
        let page_part = |sig: &[(NodeId, usize)]| sig.iter().filter(|(t, _)| *t != DOCUMENT).copied().collect::<Vec<_>>();
        if !self.sheets_signature.is_empty() && page_part(&signature) == page_part(&self.sheets_signature) {
            self.change_page_sheets(&page);
            self.sheets_signature = signature;
            self.author_sheets = page;
            self.parse_errors.extend(self.ua_parse_errors.iter().cloned());
            return false;
        }
        self.sheets_signature = signature;
        self.sheet_invalidations = false;

        let quirks = quirks_of(self.tree.mode());
        let default_scheme = default_color_scheme(self.meta_color_scheme, self.preferred_color_scheme);
        self.stylist = Stylist::new(make_device(quirks, self.viewport, self.preferred_color_scheme, default_scheme), quirks);
        let ua_sheets = FIREFOX_UA.iter().filter(|(name, _)| *name != "quirk.css" || quirks == QuirksMode::Quirks);
        self.ua_parse_errors.clear();
        for (name, sheet, errors) in ua_sheets_for(&self.tree, ua_sheets) {
            self.stylist.append_stylesheet(sheet, &UA_LOCK.read());
            self.ua_parse_errors.push((name.to_string(), errors));
        }
        self.parse_errors.extend(self.ua_parse_errors.iter().cloned());
        for sheet in &page {
            self.stylist.append_stylesheet(sheet.clone(), &self.tree.guard.read());
        }
        self.author_sheets = page;
        self.tree.shadow_styles.clear();
        for (root, sheets) in shadow {
            let mut styles = style::author_styles::AuthorStyles::<DocumentStyleSheet>::new();
            let guard = self.tree.guard.read();
            for sheet in sheets {
                styles.stylesheets.append_stylesheet(None, &style::stylesheets::CustomMediaMap::default(), sheet, &guard);
            }
            drop(guard);
            self.tree.shadow_styles.insert(root, styles);
        }
        true
    }

    /// The stylist's author sheets changed from `author_sheets` to `page` in place: the sheets gone
    /// removed, the new ones inserted where they go, and the sheets that moved (a `<style>` put
    /// elsewhere in the tree: Google moves them as a preview opens) removed and inserted again, as
    /// Gecko's StyleSheetRemoved and StyleSheetAdded do. The sheets that stay are the longest run of
    /// kept sheets still in their old order, so that as few as possible move.
    fn change_page_sheets(&mut self, page: &[DocumentStyleSheet]) {
        let id = |s: &DocumentStyleSheet| (&*s.0 as *const Stylesheet) as usize;
        let old_index: HashMap<usize, usize> = self.author_sheets.iter().enumerate().map(|(i, s)| (id(s), i)).collect();
        let kept: Vec<usize> = page.iter().map(id).filter(|i| old_index.contains_key(i)).collect();
        let stay = longest_in_order(&kept, &old_index);
        let new: std::collections::HashSet<usize> = page.iter().map(id).collect();
        let guard = self.tree.guard.read();
        for sheet in self.author_sheets.iter().filter(|s| !new.contains(&id(s)) || !stay.contains(&id(s))) {
            self.stylist.remove_stylesheet(sheet.clone(), &guard);
        }
        // each sheet not staying before the next staying one (in the stylist already), or at the end
        for (i, sheet) in page.iter().enumerate() {
            if stay.contains(&id(sheet)) {
                continue;
            }
            match page[i + 1..].iter().find(|s| stay.contains(&id(s))) {
                Some(before) => self.stylist.insert_stylesheet_before(sheet.clone(), before.clone(), &guard),
                None => self.stylist.append_stylesheet(sheet.clone(), &guard),
            }
        }
        drop(guard);
        self.sheet_invalidations = true;
    }

    /// Put the DOM back (`detach_dom` took it) after it changed as `ops` say, and make the next
    /// `resolve` style what the changes invalidated (Gecko: the RestyleManager's posted restyles and
    /// snapshots, processed by ServoStyleSet::StyleDocument). A change of the page's sheets restyles
    /// everything.
    pub fn attach_dom(&mut self, dom: Dom, link_sheets: HashMap<NodeId, std::sync::Arc<str>>, ops: &[restyle::RestyleOp]) -> bool {
        self.attach_dom_only(dom, link_sheets);
        self.apply_restyle_ops(ops)
    }

    /// The first half of `attach_dom`: the DOM back in place with its side tables brought up to date,
    /// the style data as the last build left it. Layout reads the DOM and the old styles in between
    /// (the frames of removed nodes are destroyed then, as Gecko destroys them at the removal).
    pub fn attach_dom_only(&mut self, dom: Dom, link_sheets: HashMap<NodeId, std::sync::Arc<str>>) {
        self.tree.dom = dom;
        self.link_sheets = link_sheets;
        self.tree.sync_tables();
        *self.markers.lock().unwrap() = Markers::default();
    }

    /// The second half of `attach_dom`: what the changes invalidate, for the next `resolve`. True when
    /// everything is to be restyled (the sheets changed, or an `Everything` op).
    pub fn apply_restyle_ops(&mut self, ops: &[restyle::RestyleOp]) -> bool {
        self.sheet_cache.used.clear();
        let rebuilt = self.update_style_set();
        // the sheets no tree has any more
        let used = std::mem::take(&mut self.sheet_cache.used);
        self.sheet_cache.sheets.retain(|k, _| used.contains(k));
        // (kept: `take_sheet_cache` keeps the sheets this build used)
        self.sheet_cache.used = used;
        if rebuilt || ops.iter().any(|op| matches!(op, restyle::RestyleOp::Everything)) {
            self.clear_all_style_data();
            return true;
        }
        for op in ops {
            self.apply_restyle_op(op);
        }
        false
    }

    /// The elements whose style changed in the last `resolve`, with Stylo's restyle damage (the bits of
    /// `ServoRestyleDamage`: 0b1111 is `RELAYOUT`), and the damage cleared: what Gecko's
    /// RestyleManager::ProcessPostTraversal reads as each element's change hint. An element styled for
    /// the first time has all bits.
    pub fn take_damage(&self) -> Vec<(NodeId, u16)> {
        let mut out = Vec::new();
        for (node, &slot) in self.tree.slot_of.iter().enumerate() {
            if slot == u32::MAX {
                continue;
            }
            let slot = &self.tree.slots[slot as usize];
            if !slot.has_data() {
                continue;
            }
            let mut data = slot.data.borrow_mut();
            if !data.damage.is_empty() {
                out.push((node as NodeId, data.damage.bits()));
                data.damage = Default::default();
            }
        }
        out
    }

    /// A new viewport (a frame resized, DESIGN "The frames' layout (S5)"): the next restyle makes the
    /// stylist again for it, which restyles everything (Gecko re-evaluates the media queries, and
    /// restyles what they change).
    pub fn set_viewport(&mut self, viewport: (f32, f32)) {
        if self.viewport != viewport {
            self.viewport = viewport;
            self.sheets_signature.clear();
        }
    }

    /// The scheme the document prefers, for `prefers-color-scheme` and `color-scheme: light dark`:
    /// light, but for a frame's document the one its frame element gives it (`embedded_color_scheme`).
    /// A new one restyles everything at the next restyle, as a new viewport does.
    pub fn set_preferred_color_scheme(&mut self, scheme: PrefersColorScheme) {
        if self.preferred_color_scheme != scheme {
            self.preferred_color_scheme = scheme;
            self.sheets_signature.clear();
        }
    }

    /// The scheme that frame element `id`, styled, makes its document prefer: the one that its
    /// `color-scheme` names, or else the document's `<meta>`, or else the one this document prefers.
    // Gecko: nsSubDocumentFrame::MaybeUpdateEmbedderColorScheme's mPreferred
    // (LookAndFeel::ColorSchemeForStyle with ColorSchemeMode::Preferred)
    pub fn embedded_color_scheme(&self, id: NodeId) -> PrefersColorScheme {
        let own = self.computed(id).map_or(ColorSchemeFlags::empty(), |style| style.clone_color_scheme().bits);
        let named = own & (ColorSchemeFlags::LIGHT | ColorSchemeFlags::DARK);
        let named = if named.is_empty() { self.meta_color_scheme & (ColorSchemeFlags::LIGHT | ColorSchemeFlags::DARK) } else { named };
        if named == ColorSchemeFlags::DARK {
            PrefersColorScheme::Dark
        } else if named == ColorSchemeFlags::LIGHT {
            PrefersColorScheme::Light
        } else {
            self.preferred_color_scheme
        }
    }

    /// Put back the DOM `detach_dom` took, for a style or layout read between two flushes: the side
    /// tables and the caches are as they were, but for the atoms of names the DOM interned since
    /// (`Tree::sync_attributes_of` brings chosen elements' entries up to date).
    /// A flush skipped for attribute changes (task dcb24) can leave an attribute with a new name, and
    /// a read that styles an element or matches a selector looks its attributes up by name (B223,
    /// task fa72f).
    pub fn attach_dom_unchanged(&mut self, dom: Dom) {
        self.tree.dom = dom;
        self.tree.sync_names();
        self.tree.sync_base();
    }

    /// Take the DOM out (the runtime changes it between style builds); the style data stays.
    pub fn detach_dom(&mut self) -> Dom {
        std::mem::take(&mut self.tree.dom)
    }

    /// Every element unstyled: the next `resolve` styles the whole page.
    pub fn clear_all_style_data(&mut self) {
        for slot in &self.tree.slots {
            *slot.data.borrow_mut() = Default::default();
            slot.flags.fetch_and(!NOT_SELECTOR_FLAGS, Relaxed);
        }
        self.tree.snapshots.clear();
    }

    fn apply_restyle_op(&mut self, op: &restyle::RestyleOp) {
        use restyle::RestyleOp;
        let dom = &self.tree.dom;
        match op {
            RestyleOp::Everything => unreachable!(),
            // (`page_sheets` read the document's color scheme already)
            RestyleOp::MetaChanged => {}
            // Gecko: RestyleManager::ClearServoDataFromSubtree (over the flattened tree)
            RestyleOp::ClearSubtree(root) => {
                let mut stack = vec![*root];
                while let Some(n) = stack.pop() {
                    let Some(slot) = self.tree.slot(n) else { continue };
                    if !slot.has_data() {
                        continue;
                    }
                    *slot.data.borrow_mut() = Default::default();
                    slot.flags.fetch_and(!NOT_SELECTOR_FLAGS, Relaxed);
                    stack.extend(flattened_children(dom, n));
                }
            }
            // Gecko: Servo_NoteExplicitHints
            RestyleOp::Hint(element, hint) => {
                if dom.is_connected_to(*element, self.tree.doc) && self.tree.slot(*element).is_some_and(|s| s.has_data()) {
                    self.tree.slot(*element).unwrap().data.borrow_mut().hint.insert(*hint);
                    self.note_dirty_ancestors(*element);
                }
            }
            // the new elements have no style data: the traversal must reach them
            RestyleOp::Inserted(node) => {
                if dom.is_connected_to(*node, self.tree.doc) {
                    self.note_dirty_ancestors(*node);
                }
            }
            // Gecko: ServoElementSnapshot, kept by the RestyleManager until the traversal
            RestyleOp::Snapshot(element, data) => {
                if !dom.is_connected_to(*element, self.tree.doc) || !self.tree.slot(*element).is_some_and(|s| s.has_data()) {
                    return;
                }
                let snapshot = self.servo_snapshot(data);
                self.tree.snapshots.insert(style::dom::OpaqueNode(*element as usize), snapshot);
                let slot = self.tree.slot(*element).unwrap();
                slot.flags.fetch_and(!HANDLED_SNAPSHOT, Relaxed);
                slot.flags.fetch_or(HAS_SNAPSHOT, Relaxed);
                self.note_dirty_ancestors(*element);
            }
        }
    }

    /// Set the dirty-descendants bit up the flattened tree from `node`'s parent, to the first element
    /// that has it or has no style data (Gecko: Element::NoteDirtyForServo's propagation).
    fn note_dirty_ancestors(&self, node: NodeId) {
        let dom = &self.tree.dom;
        let mut parent = dom.flattened_parent(node);
        while parent != NONE {
            let Some(slot) = self.tree.slot(parent) else { break };
            if !slot.has_data() || slot.flags.load(Relaxed) & HAS_DIRTY_DESCENDANTS != 0 {
                break;
            }
            slot.flags.fetch_or(HAS_DIRTY_DESCENDANTS, Relaxed);
            parent = dom.flattened_parent(parent);
        }
    }

    /// Stylo's snapshot from the recorder's (the attribute values as Servo's AttrValue: `id` an atom,
    /// `class` and `part` token lists).
    fn servo_snapshot(&self, data: &restyle::ElementSnapshotData) -> style::selector_parser::ServoElementSnapshot {
        use style::attr::{AttrIdentifier, AttrValue};
        use style::values::GenericAtomIdent;
        let mut snapshot = style::selector_parser::ServoElementSnapshot::new();
        snapshot.state = data.state.map(style_dom::ElementState::from_bits_retain);
        snapshot.custom_states = data.custom_states.as_ref().map(|names| names.iter().map(|n| style::values::AtomIdent::from(&**n)).collect());
        snapshot.attrs = data.attrs.as_ref().map(|attrs| {
            attrs
                .iter()
                .map(|(name, value, ns)| {
                    let local_name = LocalName::from(name.as_str());
                    let ident = AttrIdentifier { local_name: GenericAtomIdent(local_name.clone()), name: GenericAtomIdent(local_name), namespace: GenericAtomIdent(Namespace::from(ns.as_str())), prefix: None };
                    let value = match name.as_str() {
                        "id" => AttrValue::from_atomic(value.clone()),
                        "class" | "part" => AttrValue::from_serialized_tokenlist(value.clone()),
                        _ => AttrValue::String(value.clone()),
                    };
                    (ident, value)
                })
                .collect()
        });
        snapshot.changed_attrs = data.changed_attrs.iter().map(|n| GenericAtomIdent(LocalName::from(n.as_str()))).collect();
        snapshot.id_changed = data.id_changed;
        snapshot.class_changed = data.class_changed;
        snapshot.other_attributes_changed = data.other_attributes_changed;
        snapshot
    }

    /// What the restyle recorder reads from this style build: the selector flags of the elements that
    /// have any (the ones RestyleManager reads), and the elements that have style data.
    pub fn restyle_state(&self) -> (HashMap<NodeId, u32>, std::collections::HashSet<NodeId>) {
        let mut flags = HashMap::new();
        let mut styled = std::collections::HashSet::new();
        for (node, &slot) in self.tree.slot_of.iter().enumerate() {
            if slot == u32::MAX {
                continue;
            }
            let f = self.tree.slots[slot as usize].flags.load(Relaxed);
            if f & HAS_DATA != 0 {
                styled.insert(node as NodeId);
            }
            if f & !NOT_SELECTOR_FLAGS != 0 {
                flags.insert(node as NodeId, f & !NOT_SELECTOR_FLAGS);
            }
        }
        (flags, styled)
    }

    /// A constructed sheet, parsed once per style build however many trees adopted it, so that its
    /// adopters share one sheet (and Stylo's author data cache, one cascade data for the same sheet
    /// list, as Gecko's adopters share a StyleSheet).
    fn adopted_sheet(&mut self, id: u32, parsed: &mut HashMap<u32, DocumentStyleSheet>) -> DocumentStyleSheet {
        if let Some(sheet) = parsed.get(&id) {
            return sheet.clone();
        }
        let sheet = &self.tree.dom.constructed_sheets[id as usize];
        let (css, ops, media) = (sheet.text.clone(), sheet.ops.clone(), (!sheet.media.is_empty()).then(|| sheet.media.clone()));
        let base = base_url::constructed_base(&self.tree.dom, self.tree.doc, id);
        let (sheet, errors) = self.cached_sheet(sheet_key_text(&css, &ops), Origin::Author, media.clone(), &base, |tree| tree.make_sheet_with_ops(&css, &ops, true, media.as_deref(), &base));
        self.parse_errors.push((format!("constructed sheet {id}"), errors));
        parsed.insert(id, sheet.clone());
        sheet
    }

    /// The `<style>` elements of a tree in tree order, not entering shadow trees below it (a shadow
    /// tree's styles are its own).
    fn style_elements(dom: &Dom, root: NodeId) -> Vec<NodeId> {
        Self::sheet_owners(dom, root, &HashMap::new(), &mut Vec::new())
    }

    /// Whether the document `doc` can have a style sheet of its own: a `<style>`, a `<link>` or PI for
    /// one, loaded or not, or an adopted sheet. Needs no style data, and stops at the first.
    pub fn may_have_sheets(dom: &Dom, doc: NodeId) -> bool {
        let mut stack = vec![doc];
        while let Some(id) = stack.pop() {
            if dom.is_html_element(id, "style") || dom.is_linked_sheet_owner(id) {
                return true;
            }
            stack.extend(dom.children(id));
        }
        !dom.adopted_sheets(doc).is_empty()
    }

    /// The `<style>` elements of a tree, and its `<link>` elements and `<?xml-stylesheet?>` PIs
    /// whose sheet loaded (`links`), in tree order, not entering shadow trees below it: the order of
    /// their sheets in the cascade, as Gecko inserts each sheet at its owner's tree position
    /// (DocumentOrShadowRoot), whenever it loaded. The `<meta>` elements met on the way go to `metas`.
    fn sheet_owners(dom: &Dom, root: NodeId, links: &HashMap<NodeId, std::sync::Arc<str>>, metas: &mut Vec<NodeId>) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            let n = dom.node(id);
            if n.kind == Kind::Element && n.ns == mrt_dom::NS_HTML && dom.tag(id) == "style" {
                out.push(id);
                continue;
            }
            // (a loaded <link> or <?xml-stylesheet?> PI)
            if links.contains_key(&id) && dom.is_linked_sheet_owner(id) {
                out.push(id);
                continue;
            }
            if dom.is_html_element(id, "meta") {
                metas.push(id);
            }
            let kids: Vec<NodeId> = dom.children(id).collect();
            stack.extend(kids.into_iter().rev());
        }
        out
    }

    /// The sheet of a `<style>` (its text) or of a loaded `<link>` or `<?xml-stylesheet?>` PI, with
    /// the owner's `media` attribute or pseudo-attribute as its media list
    /// (LinkStyle::GetStyleSheetInfo).
    fn owner_sheet(&mut self, id: NodeId) -> DocumentStyleSheet {
        let dom = &self.tree.dom;
        let (css, name): (std::sync::Arc<str>, String) = if let Some(base) = dom.owner_sheet(id).and_then(|s| s.base.as_deref()) {
            // (a link whose rules a script changed: the text they were changed from)
            (base.into(), format!("<link> #{id}"))
        } else if dom.is_linked_sheet_owner(id) {
            (self.link_sheets.get(&id).expect("a loaded link").clone(), format!("<link> #{id}"))
        } else {
            (dom.children(id).filter(|&c| dom.node(c).kind == Kind::Text).map(|c| dom.text_of(c)).collect::<String>().into(), format!("<style> #{id}"))
        };
        let media = dom.sheet_media(id);
        let base = base_url::sheet_base(dom, self.tree.doc, id);
        // the changes a script made to its rules, replayed over the text
        let ops = dom.owner_sheet(id).map(|s| s.ops.clone()).unwrap_or_default();
        let (sheet, errors) = if ops.is_empty() {
            self.cached_sheet(css.clone(), Origin::Author, media.clone(), &base, |tree| tree.make_sheet(&css, Origin::Author, media.as_deref(), &base))
        } else {
            self.cached_sheet(sheet_key_text(&css, &ops), Origin::Author, media.clone(), &base, |tree| tree.make_sheet_with_ops(&css, &ops, false, media.as_deref(), &base))
        };
        self.parse_errors.push((name, errors));
        sheet
    }

    /// The sheet for (text, origin, media, base URL) from the cache, or `parse`d now and kept. A parsed sheet is
    /// never changed here (a sheet the CSSOM changed comes as the text of its new rules), so a sheet
    /// of the same text, origin, media and base URL is the same sheet.
    fn cached_sheet(&mut self, text: std::sync::Arc<str>, origin: Origin, media: Option<String>, base: &std::sync::Arc<str>, parse: impl FnOnce(&Tree) -> (DocumentStyleSheet, usize)) -> (DocumentStyleSheet, usize) {
        let key = SheetKey { text, origin: origin as u8, media, quirks: self.tree.mode(), base: base.clone() };
        let cache = &mut self.sheet_cache;
        // (on a hit, `used` takes the cached key, whose text is the cached entry's: the caller's
        // text is a new copy of the sheet's, which `used` would otherwise keep beside it, 4 MB on
        // Gmail, GAPS B94)
        let (key, found) = match cache.sheets.get_key_value(&key) {
            Some((cached, found)) => (cached.clone(), found.clone()),
            None => {
                let parsed = parse(&self.tree);
                cache.sheets.insert(key.clone(), parsed.clone());
                (key, parsed)
            }
        };
        cache.used.insert(key);
        found
    }

    /// The sheet cache for the next style build of the page, without the sheets this build did not
    /// use (a removed `<style>` or link, an old text of a `<style>` that script changed).
    pub fn take_sheet_cache(&mut self) -> SheetCache {
        let mut cache = std::mem::take(&mut self.sheet_cache);
        let used = std::mem::take(&mut cache.used);
        cache.sheets.retain(|k, _| used.contains(k));
        cache
    }

    /// The sheets of each connected shadow tree: its `<style>` elements in tree order, then its
    /// adopted sheets (Gecko: ShadowRoot::AppendStyleSheet when a `<style>` binds into the tree, and
    /// the adopted ones after them, DocumentOrShadowRoot::StyleOrderIndexOfSheet), by shadow root.
    fn shadow_sheets(&mut self, adopted: &mut HashMap<u32, DocumentStyleSheet>) -> Vec<(NodeId, Vec<DocumentStyleSheet>)> {
        let dom = &self.tree.dom;
        let doc = self.tree.doc;
        let mut roots: Vec<NodeId> = dom.shadow_roots.values().copied().filter(|&r| dom.is_connected_to(r, doc)).collect();
        roots.sort();
        let mut out = Vec::new();
        for root in roots {
            let mut sheets = Vec::new();
            // links in shadow trees are not loaded (GAPS B305)
            for id in Self::style_elements(&self.tree.dom, root) {
                if !self.tree.dom.owner_sheet_disabled(id) {
                    sheets.push(self.owner_sheet(id));
                }
            }
            for id in self.tree.dom.adopted_sheets(root).to_vec() {
                if !self.tree.dom.constructed_sheets[id as usize].disabled {
                    sheets.push(self.adopted_sheet(id, adopted));
                }
            }
            out.push((root, sheets));
        }
        out
    }

    /// Every `<style>` element and loaded stylesheet `<link>` of the document's tree, in document
    /// order; then the document's adopted sheets, which come after them.
    ///
    /// The same walk finds the document's color scheme. A change of it makes the next
    /// `update_style_set` build a new stylist and restyle everything, as Gecko does.
    fn page_sheets(&mut self, adopted: &mut HashMap<u32, DocumentStyleSheet>) -> Vec<DocumentStyleSheet> {
        let mut out = Vec::new();
        // (a disabled sheet stays in the document's list, and out of the cascade: StyleSheet::SetDisabled)
        let mut metas = Vec::new();
        let owners = Self::sheet_owners(&self.tree.dom, self.tree.doc, &self.link_sheets, &mut metas);
        let scheme = meta_color_scheme(&self.tree.dom, &metas);
        if scheme != self.meta_color_scheme {
            self.meta_color_scheme = scheme;
            self.sheets_signature.clear();
        }
        for id in owners {
            if !self.tree.dom.owner_sheet_disabled(id) {
                out.push(((id, u32::MAX), self.owner_sheet(id)));
            }
        }
        let mut times: HashMap<u32, u32> = HashMap::new();
        for id in self.tree.dom.adopted_sheets(self.tree.doc).to_vec() {
            if !self.tree.dom.constructed_sheets[id as usize].disabled {
                let n = times.entry(id).or_default();
                out.push(((NONE, id << 8 | (*n).min(255)), self.adopted_sheet(id, adopted)));
                *n += 1;
            }
        }
        self.distinct_sheets(out)
    }

    /// `sheets`, by owner (see `twins`), with each sheet that an earlier owner in the list has too
    /// replaced by its owner's twin: a sheet of its own around the same parsed contents.
    fn distinct_sheets(&mut self, sheets: Vec<((NodeId, u32), DocumentStyleSheet)>) -> Vec<DocumentStyleSheet> {
        let id = |s: &DocumentStyleSheet| (&*s.0 as *const Stylesheet) as usize;
        let mut seen = std::collections::HashSet::new();
        let mut twins = HashMap::new();
        let mut out = Vec::with_capacity(sheets.len());
        for (owner, sheet) in sheets {
            if seen.insert(id(&sheet)) {
                out.push(sheet);
                continue;
            }
            let twin = match self.twins.remove(&owner) {
                Some((twin, of)) if id(&of) == id(&sheet) => twin,
                _ => {
                    let guard = self.tree.guard.read();
                    let contents = sheet.0.contents.read_with(&guard).clone();
                    drop(guard);
                    DocumentStyleSheet(ServoArc::new(Stylesheet {
                        contents: sheet.0.shared_lock.wrap(contents),
                        shared_lock: sheet.0.shared_lock.clone(),
                        media: sheet.0.media.clone(),
                        disabled: std::sync::atomic::AtomicBool::new(false),
                    }))
                }
            };
            twins.insert(owner, (twin.clone(), sheet));
            out.push(twin);
        }
        self.twins = twins;
        out
    }

    /// Build the stylist's rule tables from the sheets. `resolve` does this too; it is public so
    /// its memory can be measured on its own.
    pub fn flush_stylist(&mut self) {
        {
            let tree = &self.tree;
            let _scope = TreeScope::enter(tree);
            let guards = StylesheetGuards { author: &tree.guard.read(), ua_or_user: &UA_LOCK.read() };
            let changed = std::mem::take(&mut self.sheet_invalidations);
            let had_keyframes = changed && self.stylist.has_author_keyframes();
            let invalidations = self.stylist.flush(&guards);
            // (a new stylist: every element is restyled anyway)
            if changed {
                self.keyframes_changed |= had_keyframes || self.stylist.has_author_keyframes();
                if let Some(root) = tree.handle(tree.doc).first_element_child() {
                    invalidations.process_style(root, Some(&tree.snapshots));
                }
            }
        }
        // each shadow tree's cascade data, after the document's (Gecko: ServoStyleSet::UpdateStylist
        // flushes the shadow roots' author styles with the stylist's)
        let guard = self.tree.guard.read();
        for styles in self.tree.shadow_styles.values_mut() {
            styles.flush(&mut self.stylist, &guard);
        }
    }

    /// Compute the style of every element.
    pub fn resolve(&mut self) {
        self.flush_stylist();
        // Gecko: RestyleManager's mRestyleForCSSRuleChanges
        let mut traversal_flags = TraversalFlags::empty();
        if std::mem::take(&mut self.keyframes_changed) {
            traversal_flags |= TraversalFlags::ForCSSRuleChanges;
        }
        // (a block: the traversal borrows the tree, which the snapshots below are cleared from)
        {
            thread_state::enter(ThreadState::LAYOUT);
            let tree = &self.tree;
            let _scope = TreeScope::enter(tree);
            let guards = StylesheetGuards { author: &tree.guard.read(), ua_or_user: &UA_LOCK.read() };
            let root = tree.handle(tree.doc).first_element_child().expect("document has no root element");

            let context = SharedStyleContext {
                traversal_flags,
                stylist: &self.stylist,
                options: GLOBAL_STYLE_DATA.options.clone(),
                guards,
                visited_styles_enabled: false,
                animations: self.sheet_cache.animations.clone(),
                current_time_for_animations: self.sheet_cache.animation_time,
                snapshot_map: &tree.snapshots,
                registered_speculative_painters: &NoPainters,
            };
            let token = RecalcStyle::pre_traverse(root, &context);
            if token.should_traverse() {
                let traverser = RecalcStyle { context };
                // (the pool's threads find the tree through CURRENT_TREE too, for this traversal)
                let pool = STYLE_POOL.as_ref().map(|p| p.lock().unwrap_or_else(|e| e.into_inner()));
                let at = tree as *const Tree as usize;
                if let Some(p) = &pool {
                    p.broadcast(|_| CURRENT_TREE.with(|c| c.set(at as *const Tree)));
                }
                style::driver::traverse_dom(&traverser, token, pool.as_deref());
                if let Some(p) = &pool {
                    p.broadcast(|_| CURRENT_TREE.with(|c| c.set(std::ptr::null())));
                }
            }
            thread_state::exit(ThreadState::LAYOUT);
        }
        // Gecko: RestyleManager::ClearSnapshots
        let snapshotted: Vec<NodeId> = self.tree.snapshots.keys().map(|n| n.0 as NodeId).collect();
        for n in snapshotted {
            if let Some(slot) = self.tree.slot(n) {
                slot.flags.fetch_and(!(HAS_SNAPSHOT | HANDLED_SNAPSHOT), Relaxed);
            }
        }
        self.tree.snapshots.clear();
    }

    /// The style of an anonymous box (one with no element, such as the box around a text node, a list
    /// marker, the viewport or the canvas): the inherited properties of `parent` and the initial
    /// values for the rest, as Gecko's `ResolveInheritingAnonymousBoxStyle` gives. `display` replaces
    /// the initial `inline` when given. For the viewport and the canvas, which have no parent, pass
    /// `None` for `parent` to inherit from the initial values.
    pub fn anonymous_style(&self, parent: Option<&ComputedValues>, display: Option<style::values::specified::box_::Display>) -> ServoArc<ComputedValues> {
        let tree = &self.tree;
        let guards = StylesheetGuards { author: &tree.guard.read(), ua_or_user: &UA_LOCK.read() };
        let parent = parent.unwrap_or_else(|| self.stylist.device().default_computed_values());
        let mut style = self.stylist.style_for_anonymous::<H>(&guards, &style::selector_parser::PseudoElement::ServoAnonymousBox, parent);
        if let Some(display) = display {
            ServoArc::make_mut(&mut style).mutate_box().set_display(display);
        }
        style
    }

    /// The style of the `::before`, `::after` or `::marker` of an element, once `resolve` has run;
    /// `None` when the element has no such pseudo-element (no rules matched, `display: none`, or for
    /// `::before` and `::after` a `content` of `normal`, `none` or nothing).
    ///
    /// `::before` and `::after` are read from what Stylo's traversal stored in the element's data.
    /// `::marker` is a lazy pseudo-element in Stylo: it is computed here on the first request (it
    /// exists for every element, like Gecko's `ProbePseudoElementStyle` for it) and kept in a side
    /// table. Asking for `display: list-item` elements only is the caller's business.
    pub fn pseudo_style(&self, id: NodeId, pseudo: style::selector_parser::PseudoElement) -> Option<ServoArc<ComputedValues>> {
        use style::selector_parser::PseudoElement;
        let slot = self.tree.slot(id).filter(|s| s.has_data())?;
        match pseudo {
            PseudoElement::Before | PseudoElement::After => {
                let data = slot.data.borrow();
                let style = data.styles.pseudos.get(&pseudo)?.clone();
                pseudo.should_exist(&style).then_some(style)
            }
            PseudoElement::Marker => {
                if let Some(s) = self.markers.lock().unwrap().by_node.get(&id) {
                    return Some(s.clone());
                }
                let primary = slot.data.borrow().styles.get_primary().cloned()?;
                let tree = &self.tree;
                let _scope = TreeScope::enter(tree);
                let guards = StylesheetGuards { author: &tree.guard.read(), ua_or_user: &UA_LOCK.read() };
                let style = self.stylist.lazily_compute_pseudo_element_style(
                    &guards,
                    tree.handle(id),
                    &pseudo,
                    style::stylist::RuleInclusion::All,
                    &primary,
                    false,
                    None,
                )?;
                if !pseudo.should_exist(&style) {
                    return None;
                }
                let mut markers = self.markers.lock().unwrap();
                let style = match style.rules.clone() {
                    Some(rules) => markers.by_rules.entry((rules, &*primary as *const ComputedValues as usize)).or_insert(style).clone(),
                    None => style,
                };
                markers.by_node.insert(id, style.clone());
                Some(style)
            }
            _ => None,
        }
    }

    /// Whether `id` is inert (Gecko: `nsStyleUI::IsInert`): it takes no focus and no pointer events.
    pub fn is_inert(&self, id: NodeId) -> bool {
        self.style_for_query(id).is_some_and(|style| style.get_inherited_ui().clone__moz_inert() == style::values::computed::Inert::Inert)
    }

    /// The style of the `::backdrop` box of an element in the top layer, without the values of its
    /// animations; None if it has no box. It is computed at each call.
    pub fn backdrop_style(&self, id: NodeId) -> Option<ServoArc<ComputedValues>> {
        let pseudo = style::selector_parser::PseudoElement::Backdrop;
        self.lazy_pseudo_style(id, &pseudo, false).map(|(style, ..)| style).filter(|style| pseudo.should_exist(style))
    }

    /// The style `getComputedStyle(element, pseudo)` reads: the pseudo-element's style when it exists
    /// (`pseudo_style`), else the style it would have, computed and not kept, as Gecko's
    /// `ResolveStyleLazily` gives it for a pseudo-element that generates no box (an `::after` with no
    /// `content` reads `content: none`), and for those layout has no style of (`::placeholder`,
    /// `::first-letter`, `::selection`). One that no rule matches inherits from the element.
    pub fn pseudo_style_for_query(&self, id: NodeId, pseudo: style::selector_parser::PseudoElement) -> Option<ServoArc<ComputedValues>> {
        if let Some(style) = self.pseudo_style(id, pseudo.clone()) {
            return Some(style);
        }
        let (style, parent, pseudo) = self.lazy_pseudo_style(id, &pseudo, true)?;
        Some(self.animated_pseudo_style(id, &pseudo, &parent, style))
    }

    /// A pseudo-element's style without the values of its animations, for their keyframes.
    fn pseudo_style_without_animations(&self, id: NodeId, pseudo: &style::selector_parser::PseudoElement) -> Option<ServoArc<ComputedValues>> {
        if let Some(style) = self.pseudo_style(id, pseudo.clone()) {
            return self.without_animations(id, Some(pseudo), style);
        }
        self.lazy_pseudo_style(id, pseudo, false).map(|(style, ..)| style)
    }

    /// The style of a pseudo-element that none is kept for, without the values of its own animations; the
    /// style it inherits from; and the pseudo-element with its `view-transition-class`es. What it
    /// inherits has the values of the animations of the pseudo-elements around it if `animated`.
    fn lazy_pseudo_style(&self, id: NodeId, pseudo: &style::selector_parser::PseudoElement, animated: bool) -> Option<(ServoArc<ComputedValues>, ServoArc<ComputedValues>, style::selector_parser::PseudoElement)> {
        let tree = &self.tree;
        let (pseudo, primary, view_transition) = match view_transition_pseudo(&tree.dom, id, pseudo) {
            Some(found) => {
                let parent = if animated { self.pseudo_style_for_query(id, found.parent) } else { self.pseudo_style_without_animations(id, &found.parent) };
                (found.pseudo, parent?, Some(found.rules))
            }
            None => (pseudo.clone(), self.style_for_query(id)?, None),
        };
        let _rules = ViewTransitionRulesScope::enter(view_transition);
        let _scope = TreeScope::enter(tree);
        let guards = StylesheetGuards { author: &tree.guard.read(), ua_or_user: &UA_LOCK.read() };
        // (rules for the other arguments of `::highlight()` and the like are in the same map)
        let matches = |selector: &style::selector_parser::PseudoElement| pseudo.matches(selector);
        let style = self.stylist.lazily_compute_pseudo_element_style(&guards, tree.handle(id), &pseudo, style::stylist::RuleInclusion::All, &primary, false, Some(&matches))?;
        Some((style, primary, pseudo))
    }

    /// Whether the active view transition of the document whose root element is `id` made `pseudo`.
    pub fn is_view_transition_pseudo(&self, id: NodeId, pseudo: &style::selector_parser::PseudoElement) -> bool {
        view_transition_pseudo(&self.tree.dom, id, pseudo).is_some()
    }

    /// The size in CSS px of the viewport that the document is laid out for.
    pub fn viewport(&self) -> (f32, f32) {
        self.viewport
    }

    /// The elements of the document that a view transition captures now: rendered in one piece, with
    /// a `view-transition-name` that a sheet of the document gave. Each with its name (its own one for
    /// `match-element`, which no page can write), its classes and the style it gives its group.
    /// `captured_box` is the box that layout made for an element, None for none.
    // Gecko: ViewTransition::CaptureNewState, DocumentScopedTransitionNameFor, DocumentScopedClassListFor
    // (CaptureOldState keeps the order they are painted in, which nothing here shows)
    pub fn view_transition_names(&self, captured_box: impl Fn(NodeId) -> Option<CapturedBox>) -> Vec<NamedElement> {
        use style::computed_values::content_visibility::T as ContentVisibility;
        use style::rule_tree::CascadeLevel;
        let dom = &self.tree.dom;
        // Whether a value set at `level` is the document's own: the level says how many shadow trees
        // further out than the element's the sheet is, with a sign for the trees inside it (Gecko:
        // AnchorPositioningUtils::GetShadowRootForTreeScope gives no root).
        let document_scoped = |id: NodeId, level: CascadeLevel| {
            let mut depth = 0;
            let mut root = dom.tree_root(id);
            while dom.node(root).kind == Kind::ShadowRoot {
                depth += 1;
                root = dom.tree_root(dom.node(root).data);
            }
            let order = (level & CascadeLevel::CASCADE_ORDER_BITS).bits() >> CascadeLevel::CASCADE_ORDER_SHIFT;
            order >= depth && (order == 0 || !level.contains(CascadeLevel::CASCADE_ORDER_SIGN))
        };
        let mut found = Vec::new();
        for id in 0..dom.nodes.len() as NodeId {
            if dom.node(id).kind != Kind::Element || !self.tree.slot(id).is_some_and(|slot| slot.has_data()) || !dom.is_connected_to(id, self.tree.doc) {
                continue;
            }
            let Some(computed) = self.computed(id) else { continue };
            let style = computed.get_ui();
            let name = style.clone_view_transition_name();
            let ident = name.value.as_atom();
            if *ident == *"none" || !document_scoped(id, name.scope) {
                continue;
            }
            let Some(captured) = captured_box(id).filter(|captured| captured.fragments == 1) else { continue };
            let mut ancestor = dom.flattened_parent(id);
            let mut skipped = false;
            while ancestor != mrt_dom::NONE && !skipped {
                skipped = self.computed(ancestor).is_some_and(|style| style.get_box().clone_content_visibility() == ContentVisibility::Hidden);
                ancestor = dom.flattened_parent(ancestor);
            }
            if skipped {
                continue;
            }
            let name = if *ident == *"match-element" { format!("-ua-view-transition-name-{id}") } else { ident.to_string() };
            let classes = style.clone_view_transition_class();
            let classes = if document_scoped(id, classes.scope) { classes.value.iter().map(|c| c.0.to_string()).collect() } else { Vec::new() };
            found.push(NamedElement { id, name, classes, group_style: captured.group_style(&computed) });
        }
        found
    }

    /// The types of the document's last `@view-transition` rule in effect, if it says `navigation: auto`:
    /// whether a navigation from or to the document makes a view transition. The sheets are up to date.
    // Gecko: Document::ResolveViewTransitionRule
    pub fn view_transition_rule(&self) -> Option<Vec<String>> {
        use style::stylesheets::NavigationType;
        let descriptors = &self.stylist.last_view_transition_rule()?.descriptors;
        if descriptors.navigation != Some(NavigationType::Auto) {
            return None;
        }
        Some(descriptors.types.iter().flat_map(|types| types.0.value.iter()).map(|name| name.0.to_string()).collect())
    }

    /// The CSS animations that the pseudo-elements of the active view transition have, `root` being its
    /// document's root element: in the order `getAnimations()` gives them, those with keyframes.
    // Gecko: nsAnimationManager's BuildAnimations for each; CSSAnimation::HasLowerCompositeOrderThan
    pub fn view_transition_animations(&self, root: NodeId) -> Vec<ViewTransitionAnimation> {
        use style::selector_parser::{PseudoElement as Pseudo, PtNameAndClassSelector};
        use style::computed_values::{animation_direction::single_value::T as Direction, animation_fill_mode::single_value::T as FillMode, animation_play_state::single_value::T as PlayState};
        let Some(transition) = self.tree.dom.view_transitions.get(&root) else { return Vec::new() };
        let mut names: Vec<&str> = transition.captured.iter().map(|c| &*c.name).collect();
        names.sort_unstable();
        let mut pseudos = vec![Pseudo::ViewTransition];
        for kind in [Pseudo::ViewTransitionGroup as fn(_) -> _, Pseudo::ViewTransitionImagePair, Pseudo::ViewTransitionOld, Pseudo::ViewTransitionNew] {
            pseudos.extend(names.iter().map(|name| kind(PtNameAndClassSelector::new(name, std::iter::empty()))));
        }
        // (a time in seconds is an f32: 0.07 is not 70.00000029 ms)
        let ms = |seconds: f32| (seconds as f64 * 1e6).round() / 1e3;
        let mut found = Vec::new();
        let mut hidden: Vec<Pseudo> = Vec::new();
        for pseudo in pseudos {
            // (an old or a new image that is not there, and what has `display: none` or is in such a one)
            let made = view_transition_pseudo(&self.tree.dom, root, &pseudo);
            if pseudo != Pseudo::ViewTransition && made.is_none() {
                continue;
            }
            let Some(style) = self.pseudo_style_for_query(root, pseudo.clone()) else { continue };
            if style.get_box().clone_display().is_none() || made.is_some_and(|made| hidden.iter().any(|h| made.parent.matches(h))) {
                hidden.push(pseudo);
                continue;
            }
            let ui = style.get_ui();
            let _scope = TreeScope::enter(&self.tree);
            for (i, name) in ui.animation_name_iter().enumerate() {
                let Some(name) = name.as_atom() else { continue };
                // (the group's keyframes are the transition's own, in no sheet)
                let own = matches!(pseudo, Pseudo::ViewTransitionGroup(_)) && name.starts_with(keyframes::GROUP_ANIMATION_PREFIX);
                if !own && self.stylist.lookup_keyframes(name, self.tree.handle(root)).is_none() {
                    continue;
                }
                found.push(ViewTransitionAnimation {
                    pseudo: cssparser::ToCss::to_css_string(&pseudo),
                    name: name.to_string(),
                    duration: ms(ui.animation_duration_mod(i).seconds()),
                    delay: ms(ui.animation_delay_mod(i).seconds()),
                    iterations: ui.animation_iteration_count_mod(i).0 as f64,
                    direction: match ui.animation_direction_mod(i) {
                        Direction::Normal => "normal",
                        Direction::Reverse => "reverse",
                        Direction::Alternate => "alternate",
                        Direction::AlternateReverse => "alternate-reverse",
                    },
                    fill: match ui.animation_fill_mode_mod(i) {
                        FillMode::None => "none",
                        FillMode::Forwards => "forwards",
                        FillMode::Backwards => "backwards",
                        FillMode::Both => "both",
                    },
                    paused: ui.animation_play_state_mod(i) == PlayState::Paused,
                });
            }
        }
        found
    }

    /// (elements with an eager pseudo-element style, `::before` styles, `::after` styles), for
    /// the memory report.
    pub fn eager_pseudo_stats(&self) -> (usize, usize, usize) {
        use style::selector_parser::PseudoElement;
        let (mut elements, mut before, mut after) = (0, 0, 0);
        for slot in self.tree.slots.iter().filter(|s| s.has_data()) {
            let data = slot.data.borrow();
            let p = &data.styles.pseudos;
            if p.is_empty() {
                continue;
            }
            elements += 1;
            before += p.get(&PseudoElement::Before).is_some() as usize;
            after += p.get(&PseudoElement::After).is_some() as usize;
        }
        (elements, before, after)
    }

    /// The computed style of an element, once `resolve` has run.
    pub fn computed(&self, id: NodeId) -> Option<ServoArc<ComputedValues>> {
        let slot = self.tree.slot(id).filter(|s| s.has_data())?;
        let data = slot.data.borrow();
        data.styles.get_primary().cloned()
    }

    /// The style `getComputedStyle` reads for an element, once `resolve` has run: its computed style,
    /// or for an element the traversal did not style (inside a `display: none` subtree) a style
    /// resolved for it alone and not kept, as Gecko's `ServoStyleSet::ResolveStyleLazily` does.
    /// `None` for a node that is not an element.
    ///
    /// Gecko: layout/style/nsComputedDOMStyle.cpp DoGetComputedStyleNoFlush.
    pub fn style_for_query(&self, id: NodeId) -> Option<ServoArc<ComputedValues>> {
        if let Some(style) = self.computed(id) {
            return Some(style);
        }
        self.tree.slot(id)?;
        let styles = self.with_style_context(|context| style::traversal::resolve_style(context, self.tree.handle(id), style::stylist::RuleInclusion::All, None, None));
        Some(styles.primary().clone())
    }

    /// The style of an element without the values of its CSS animations and transitions.
    fn style_without_animations(&self, id: NodeId) -> Option<ServoArc<ComputedValues>> {
        self.without_animations(id, None, self.style_for_query(id)?)
    }

    /// `style`, that of an element or of its `::before` or `::after`, cascaded again without the rules of
    /// its CSS animations and transitions, if it has any.
    // Gecko: ServoStyleSet::GetBaseContextForElement
    fn without_animations(&self, id: NodeId, pseudo: Option<&style::selector_parser::PseudoElement>, style: ServoArc<ComputedValues>) -> Option<ServoArc<ComputedValues>> {
        if !style.rules().has_animation_or_transition_rules() {
            return Some(style);
        }
        let rules = self.stylist.rule_tree().remove_animation_rules(style.rules());
        let parent = if pseudo.is_some() { Some(self.style_for_query(id)?) } else { None };
        Some(self.cascade_again(id, pseudo.zip(parent.as_deref()), &style, rules))
    }

    /// `style`, that of an element or of the given pseudo-element of it, which inherits from the style
    /// given with it, cascaded again with other `rules`.
    fn cascade_again(&self, id: NodeId, pseudo: Option<(&style::selector_parser::PseudoElement, &ComputedValues)>, style: &ComputedValues, rules: style::rule_tree::StrongRuleNode) -> ServoArc<ComputedValues> {
        use style::style_resolver::{PseudoElementResolution, StyleResolverForElement};
        let inputs = style::context::CascadeInputs {
            rules: Some(rules),
            visited_rules: None,
            flags: style.flags.for_cascade_inputs(),
            included_cascade_flags: style::rule_tree::RuleCascadeFlags::empty(),
        };
        if let Some((pseudo, parent)) = pseudo {
            let _scope = TreeScope::enter(&self.tree);
            let guards = StylesheetGuards { author: &self.tree.guard.read(), ua_or_user: &UA_LOCK.read() };
            return self.stylist.compute_pseudo_element_style_with_inputs(inputs, pseudo, &guards, Some(parent), Some(self.tree.handle(id)));
        }
        self.with_style_context(|context| {
            let element = self.tree.handle(id);
            context.thread_local.current_dom_depth = element.as_node().depth();
            StyleResolverForElement::new(element, context, style::stylist::RuleInclusion::All, PseudoElementResolution::IfApplicable)
                .cascade_style_and_visited_with_default_parents(inputs)
                .0
        })
    }

    /// Runs `f` with what resolving one element's style outside a traversal needs.
    fn with_style_context<'a, R>(&'a self, f: impl FnOnce(&mut style::context::StyleContext<'_, H<'a>>) -> R) -> R {
        let tree = &self.tree;
        let _scope = TreeScope::enter(tree);
        let guards = StylesheetGuards { author: &tree.guard.read(), ua_or_user: &UA_LOCK.read() };
        let shared = SharedStyleContext {
            traversal_flags: TraversalFlags::empty(),
            stylist: &self.stylist,
            options: GLOBAL_STYLE_DATA.options.clone(),
            guards,
            visited_styles_enabled: false,
            animations: self.sheet_cache.animations.clone(),
            current_time_for_animations: self.sheet_cache.animation_time,
            snapshot_map: &tree.snapshots,
            registered_speculative_painters: &NoPainters,
        };
        let mut thread_local = style::context::ThreadLocalStyleContext::new();
        let mut context = style::context::StyleContext { shared: &shared, thread_local: &mut thread_local };
        thread_state::enter(ThreadState::LAYOUT);
        let result = f(&mut context);
        thread_state::exit(ThreadState::LAYOUT);
        result
    }
}

impl Tree {
    pub fn handle(&self, id: NodeId) -> H<'_> {
        H::new(id)
    }

    pub fn slot(&self, id: NodeId) -> Option<&Slot> {
        self.slot_index(id).map(|i| &self.slots[i as usize])
    }

    /// Parse a sheet; also returns how many errors the parser reported.
    /// The `id` attribute of an element as an atom.
    pub fn id_atom(&self, node: NodeId) -> Option<&Atom> {
        let slot = self.slot_index(node)?;
        let i = self.id_atoms.binary_search_by_key(&slot, |e| e.0).ok()?;
        Some(&self.id_atoms[i].1)
    }

    /// The parsed `style=""` of an element.
    pub fn style_attr(&self, node: NodeId) -> Option<&ServoArc<Locked<PropertyDeclarationBlock>>> {
        let slot = self.slot_index(node)?;
        let i = self.style_attrs.binary_search_by_key(&slot, |e| e.0).ok()?;
        Some(&self.style_attrs[i].1)
    }

    // None as well for a node made after the tree's last attach: once `--max-flushes` is used up,
    // layout reads are answered from an older DOM that never saw it (GAPS B43's runs)
    fn slot_index(&self, node: NodeId) -> Option<u32> {
        match self.slot_of.get(node as usize).copied() {
            None | Some(u32::MAX) => None,
            Some(i) => Some(i),
        }
    }

    /// A sheet parsed from `css`, whose relative URLs are resolved against `base`; `media` is its owner's `media` attribute, parsed as Gecko's
    /// Servo_MediaList_SetText parses it (author origin, no quirks, no error reporting).
    fn make_sheet(&self, css: &str, origin: Origin, media: Option<&str>, base: &str) -> (DocumentStyleSheet, usize) {
        self.make_sheet_with_lock(css, origin, media, &self.guard, base)
    }

    /// A sheet's media list from its text (None: no list).
    fn media_list(&self, media: Option<&str>) -> MediaList {
        match media {
            None => MediaList::empty(),
            Some(text) => cssom::parse_media_list(text, &self.url_data),
        }
    }

    /// An author sheet from `css` changed by a script's CSSOM calls (`ops`), as `cssom::parse_with_ops`.
    fn make_sheet_with_ops(&self, css: &str, ops: &[mrt_dom::RuleOp], constructed: bool, media: Option<&str>, base: &str) -> (DocumentStyleSheet, usize) {
        let errors = ErrorCount::default();
        let contents = cssom::parse_with_ops(css, ops, self.url_data_of(base), &self.guard, Some(&errors), self.mode(), constructed);
        let media = self.media_list(media);
        let sheet = Stylesheet { contents: self.guard.wrap(contents), shared_lock: self.guard.clone(), media: ServoArc::new(self.guard.wrap(media)), disabled: Default::default() };
        (DocumentStyleSheet(ServoArc::new(sheet)), errors.0.load(Relaxed))
    }

    /// As `make_sheet`, guarded by `lock` (the user-agent sheets' is the process's, UA_LOCK).
    fn make_sheet_with_lock(&self, css: &str, origin: Origin, media: Option<&str>, lock: &SharedRwLock, base: &str) -> (DocumentStyleSheet, usize) {
        let errors = ErrorCount::default();
        let media = self.media_list(media);
        let sheet = DocumentStyleSheet(ServoArc::new(Stylesheet::from_str(
            css,
            self.url_data_of(base),
            origin,
            ServoArc::new(lock.wrap(media)),
            lock.clone(),
            None,
            Some(&errors),
            quirks_of(self.mode()),
            AllowImportRules::No,
        )));
        (sheet, errors.0.load(Relaxed))
    }
}

/// Stylo's style traversal, over elements only.
struct RecalcStyle<'a> {
    context: SharedStyleContext<'a>,
}

impl<E: TElement> DomTraversal<E> for RecalcStyle<'_> {
    fn process_preorder<F: FnMut(E::ConcreteNode)>(
        &self,
        context: &mut style::context::StyleContext<E>,
        node: E::ConcreteNode,
        note_child: F,
    ) {
        let Some(el) = node.as_element() else { return };
        let mut data = unsafe { el.ensure_data() };
        style::traversal::recalc_style_at(self, context, el, &mut data, note_child);
        unsafe { el.unset_dirty_descendants() };
    }

    fn needs_postorder_traversal() -> bool {
        false
    }

    fn process_postorder(&self, _context: &mut style::context::StyleContext<E>, _node: E::ConcreteNode) {
        unreachable!()
    }

    fn shared_context(&self) -> &SharedStyleContext<'_> {
        &self.context
    }
}

/// Stylo's worker threads (Gecko's StyleThreadPool, task dcb24): a flush's traversal hands them
/// subtrees when a level of the tree has more elements than Stylo's work unit, so a small restyle
/// stays on the layout thread. One pool for every document's layout thread, one traversal at a
/// time. MRT_STYLE_THREADS sets its threads; by default Gecko's count, three quarters of the cores
/// and at most 6; 1 or fewer: no pool, every traversal sequential.
static STYLE_POOL: std::sync::LazyLock<Option<Mutex<rayon::ThreadPool>>> = std::sync::LazyLock::new(|| {
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let threads = std::env::var("MRT_STYLE_THREADS").ok().and_then(|v| v.parse::<usize>().ok()).unwrap_or((cores * 3 / 4).clamp(1, 6));
    if threads <= 1 {
        return None;
    }
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .thread_name(|i| format!("StyleThread#{i}"))
        .stack_size(style::parallel::STYLE_THREAD_STACK_SIZE_KB * 1024)
        .start_handler(|_| style::thread_state::initialize_layout_worker_thread())
        .build()
        .ok()
        .map(Mutex::new)
});

thread_local! {
    /// The tree that handles on this thread refer to; set while styles are being resolved.
    static CURRENT_TREE: Cell<*const Tree> = const { Cell::new(std::ptr::null()) };
}

/// A CSS animation of a view transition's pseudo-element: its times in ms, `iterations` infinite for
/// `infinite`, and the keywords of its style.
pub struct ViewTransitionAnimation {
    pub pseudo: String,
    pub name: String,
    pub duration: f64,
    pub delay: f64,
    pub iterations: f64,
    pub direction: &'static str,
    pub fill: &'static str,
    pub paused: bool,
}

/// The box of an element that a view transition captures.
#[derive(Clone, Copy, Debug)]
pub struct CapturedBox {
    /// How many boxes a column break makes of it.
    pub fragments: usize,
    /// Its border box's size in CSS px.
    pub size: (f32, f32),
    /// What moves a box of that size from the viewport's corner to where the element is, about its own
    /// center: a 4x4 matrix by row.
    pub transform: [f32; 16],
}

impl CapturedBox {
    /// The declarations that put a `::view-transition-group()` where the element of style `style` is.
    // Gecko: ViewTransition::UpdatePseudoElementStyles
    // NOT PORTED: writing-mode (no vertical text here, GAPS C8)
    fn group_style(&self, style: &ComputedValues) -> String {
        use style::properties::LonghandId;
        let ((width, height), matrix) = (self.size, self.transform.map(|n| n.to_string()).join(", "));
        let mut css = format!("width: {width}px; height: {height}px; transform: matrix3d({matrix})");
        for property in [LonghandId::Direction, LonghandId::TextOrientation, LonghandId::MixBlendMode, LonghandId::BackdropFilter, LonghandId::ColorScheme] {
            css.push_str(&format!("; {}: {}", property.name(), computed::longhand_value(style, property)));
        }
        css
    }
}

/// An element that a view transition captures.
#[derive(Debug)]
pub struct NamedElement {
    pub id: NodeId,
    pub name: String,
    pub classes: Vec<String>,
    /// The declarations that it gives its `::view-transition-group()`.
    pub group_style: String,
}

/// A `::view-transition-*` pseudo-element of an active view transition, for its style.
struct ViewTransitionPseudo {
    /// The pseudo-element, with its `view-transition-class`es.
    pseudo: style::selector_parser::PseudoElement,
    /// The pseudo-element around it, whose style it inherits.
    parent: style::selector_parser::PseudoElement,
    rules: ViewTransitionRules,
}

/// What the style of one `::view-transition-*` pseudo-element needs besides the sheets' rules, while
/// it is computed (traits.rs reads it).
pub(crate) struct ViewTransitionRules {
    /// Whether it is its parent's only child, for `:only-child`.
    pub(crate) only_child: bool,
    /// The declarations the browser gives it, between its own sheet's and the page's.
    pub(crate) dynamic: String,
}

/// The pseudo-element `pseudo` of `element`, if a view transition has made it: `element` is the root of
/// a document with an active transition that captured the name. A `::view-transition-group()` is in
/// `::view-transition`, and has a `::view-transition-image-pair()` with the old and the new image in it.
// Gecko: ViewTransition::SetupTransitionPseudoElements (its tree and its dynamic rules),
// ViewTransition::UpdatePseudoElementStyles, ViewTransition::FindPseudo
fn view_transition_pseudo(dom: &Dom, element: NodeId, pseudo: &style::selector_parser::PseudoElement) -> Option<ViewTransitionPseudo> {
    use style::selector_parser::{PseudoElement as Pseudo, PtNameAndClassSelector};
    use style::values::AtomIdent;
    let (Pseudo::ViewTransitionGroup(argument) | Pseudo::ViewTransitionImagePair(argument) | Pseudo::ViewTransitionOld(argument) | Pseudo::ViewTransitionNew(argument)) = pseudo else {
        return None;
    };
    let transition = dom.view_transitions.get(&element)?;
    let name: &str = argument.name();
    let captured = transition.captured.iter().find(|c| *c.name == *name)?;
    let argument = PtNameAndClassSelector::new(name, captured.classes.iter().map(|c| AtomIdent::from(&**c)));
    let both = captured.old && captured.new;
    let mut group = if captured.new { captured.new_style.to_string() } else { captured.old_style.to_string() };
    if both {
        group.push_str("; animation-name: ");
        cssparser::serialize_string(&format!("{}{name}", keyframes::GROUP_ANIMATION_PREFIX), &mut group).unwrap();
    }
    let fade = |name: &str| format!("animation-name: {name}{}", if both { ", -ua-mix-blend-mode-plus-lighter" } else { "" });
    let (pseudo, parent, only_child, dynamic) = match pseudo {
        Pseudo::ViewTransitionGroup(_) => (Pseudo::ViewTransitionGroup(argument), Pseudo::ViewTransition, transition.captured.len() == 1, group),
        Pseudo::ViewTransitionImagePair(_) => {
            (Pseudo::ViewTransitionImagePair(argument.clone()), Pseudo::ViewTransitionGroup(argument), true, if both { "isolation: isolate".into() } else { String::new() })
        }
        Pseudo::ViewTransitionOld(_) if captured.old => {
            (Pseudo::ViewTransitionOld(argument.clone()), Pseudo::ViewTransitionImagePair(argument), !both, fade("-ua-view-transition-fade-out"))
        }
        Pseudo::ViewTransitionNew(_) if captured.new => {
            (Pseudo::ViewTransitionNew(argument.clone()), Pseudo::ViewTransitionImagePair(argument), !both, fade("-ua-view-transition-fade-in"))
        }
        _ => return None,
    };
    Some(ViewTransitionPseudo { pseudo, parent, rules: ViewTransitionRules { only_child, dynamic } })
}

thread_local! {
    /// The `ViewTransitionRules` of the pseudo-element whose style this thread computes.
    static VIEW_TRANSITION_RULES: std::cell::RefCell<Option<ViewTransitionRules>> = const { std::cell::RefCell::new(None) };
}

/// Puts the rules of a `::view-transition-*` pseudo-element in effect on this thread, until dropped.
struct ViewTransitionRulesScope(Option<ViewTransitionRules>);

impl ViewTransitionRulesScope {
    fn enter(rules: Option<ViewTransitionRules>) -> Self {
        ViewTransitionRulesScope(VIEW_TRANSITION_RULES.replace(rules))
    }
}

impl Drop for ViewTransitionRulesScope {
    fn drop(&mut self) {
        VIEW_TRANSITION_RULES.set(self.0.take());
    }
}

/// Makes `tree` the one handles refer to, until dropped.
struct TreeScope(*const Tree);

impl TreeScope {
    fn enter(tree: &Tree) -> TreeScope {
        TreeScope(CURRENT_TREE.with(|c| c.replace(tree)))
    }
}

impl Drop for TreeScope {
    fn drop(&mut self) {
        CURRENT_TREE.with(|c| c.set(self.0));
    }
}

/// A node of a `Tree`, as Stylo sees it: just the id, 8 bytes with padding.
///
/// Stylo's style-sharing cache requires an element type the size of a pointer, so the handle
/// cannot carry a reference to the tree next to the id. It finds the tree through
/// `CURRENT_TREE` instead, which `StyleDom::resolve` sets for the duration of the traversal.
#[derive(Clone, Copy)]
#[repr(C, align(8))]
pub struct H<'a> {
    pub(crate) id: NodeId,
    _tree: PhantomData<&'a Tree>,
}

const _: () = assert!(size_of::<H>() == 8);

impl<'a> H<'a> {
    pub(crate) fn new(id: NodeId) -> H<'a> {
        H { id, _tree: PhantomData }
    }

    pub fn id(&self) -> NodeId {
        self.id
    }

    pub(crate) fn t(&self) -> &'a Tree {
        let p = CURRENT_TREE.with(|c| c.get());
        assert!(!p.is_null(), "node handle used outside StyleDom::resolve");
        unsafe { &*p }
    }
}

impl std::fmt::Debug for H<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "H({})", self.id)
    }
}
impl PartialEq for H<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}
impl Eq for H<'_> {}
impl std::hash::Hash for H<'_> {
    fn hash<S: std::hash::Hasher>(&self, state: &mut S) {
        state.write_u32(self.id)
    }
}

/// The parsed sheets of a page, kept from one style build to the next (Gecko keeps a sheet parsed for
/// as long as its owner has it). Sheets are guarded by the cache's lock, so every build that uses
/// them shares it (`Tree::with_guard`).
///
/// It also carries the document's CSS animations and transitions and the time of its animation
/// timeline (animations.rs, B81): like the sheets, they outlive dropped style data (memory
/// pressure, hibernation), as Gecko keeps an element's animations on the element, not in its style.
pub struct SheetCache {
    guard: SharedRwLock,
    sheets: HashMap<SheetKey, (DocumentStyleSheet, usize)>,
    used: std::collections::HashSet<SheetKey>,
    animations: style::animation::DocumentAnimationSet,
    /// The timeline's time in seconds (the last refresh tick's).
    animation_time: f64,
}

impl Default for SheetCache {
    fn default() -> SheetCache {
        SheetCache { guard: SharedRwLock::new(), sheets: HashMap::new(), used: Default::default(), animations: Default::default(), animation_time: 0.0 }
    }
}

impl SheetCache {
    /// The number of sheets kept, and the bytes of their text.
    pub fn stats(&self) -> (usize, usize) {
        (self.sheets.len(), self.sheets.keys().map(|k| k.text.len()).sum())
    }
}

/// The cache key's text of a sheet whose rules a script changed: its text and the ops, so that a
/// sheet is parsed again only when either changes.
fn sheet_key_text(css: &str, ops: &[mrt_dom::RuleOp]) -> std::sync::Arc<str> {
    let mut key = String::with_capacity(css.len() + ops.len() * 16);
    key.push_str(css);
    for op in ops {
        match op {
            mrt_dom::RuleOp::Insert(i, rule) => key.push_str(&format!("\u{0}I{i}:{rule}")),
            mrt_dom::RuleOp::Delete(i) => key.push_str(&format!("\u{0}D{i}")),
            mrt_dom::RuleOp::Declaration(edit) => key.push_str(&format!("\u{0}E{edit:?}")),
        }
    }
    key.into()
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct SheetKey {
    /// (a link's text is the runtime's cache entry, shared)
    text: std::sync::Arc<str>,
    origin: u8,
    media: Option<String>,
    quirks: i32,
    base: std::sync::Arc<str>,
}

/// The lock of the user-agent sheets, shared by every page of the process (Gecko: the global
/// shared lock, `GLOBAL_STYLE_DATA.shared_lock`, which `StylesheetGuards::ua_or_user` reads).
static UA_LOCK: std::sync::LazyLock<SharedRwLock> = std::sync::LazyLock::new(SharedRwLock::new);

/// Firefox's user-agent sheets, parsed once per process for each quirks mode a page has (Gecko:
/// `GlobalStyleSheetCache`, shared by the documents of a process), with their parse error counts.
static UA_SHEETS: std::sync::LazyLock<Mutex<HashMap<i32, Vec<(&'static str, DocumentStyleSheet, usize)>>>> = std::sync::LazyLock::new(Default::default);

/// The user-agent sheets for `tree`'s quirks mode, parsed on the first call for that mode.
fn ua_sheets_for<'a>(tree: &Tree, sheets: impl Iterator<Item = &'a (&'static str, &'static str)>) -> Vec<(&'static str, DocumentStyleSheet, usize)> {
    UA_SHEETS
        .lock()
        .unwrap()
        .entry(tree.mode())
        .or_insert_with(|| sheets.map(|&(name, css)| {
            let (sheet, errors) = tree.make_sheet_with_lock(&patch_ua_sheet(css), Origin::UserAgent, None, &UA_LOCK, "");
            (name, sheet, errors)
        }).collect())
        .clone()
}

/// The size of the screen in CSS px, 0 by 0 while it is not known.
static SCREEN_SIZE: [std::sync::atomic::AtomicI32; 2] = [const { std::sync::atomic::AtomicI32::new(0) }; 2];

/// Sets the size of the screen for `device-width` and `device-height` in all documents of the process.
/// Call it before the first style build: styles that are there already do not follow it.
pub fn set_screen_size(width: i32, height: i32) {
    SCREEN_SIZE[0].store(width, Relaxed);
    SCREEN_SIZE[1].store(height, Relaxed);
}

/// The device for a style build (Gecko's nsPresContext's): a window of `viewport` CSS px, on a screen of
/// `set_screen_size` (or else as large as the window), at a device pixel ratio of 1, for a desktop, whose user prefers `preferred_color_scheme`. What has
/// `color-scheme: normal` gets the colors of `default_color_scheme`.
fn make_device(quirks: QuirksMode, viewport: (f32, f32), preferred_color_scheme: PrefersColorScheme, default_color_scheme: PrefersColorScheme) -> Device {
    let mut initial = ComputedValues::initial_values_with_font_override(Font::initial_values());
    if default_color_scheme == PrefersColorScheme::Dark {
        // (nsStyleText's DefaultColor: the pref browser.display.foreground_color.dark)
        let text = ServoArc::get_mut(&mut initial).unwrap().mutate_inherited_text();
        text.set_color(style::color::AbsoluteColor::srgb_legacy(251, 251, 254, 1.0));
    }
    let screen = match (SCREEN_SIZE[0].load(Relaxed), SCREEN_SIZE[1].load(Relaxed)) {
        (0, _) | (_, 0) => viewport,
        (width, height) => (width as f32, height as f32),
    };
    let mut device = Device::new(
        MediaType::screen(),
        quirks,
        euclid::Size2D::new(viewport.0, viewport.1),
        // device pixels: the same as CSS px, at a ratio of 1
        euclid::Size2D::new(screen.0, screen.1),
        euclid::Scale::new(1.0),
        Box::new(NoFontMetrics),
        initial,
        preferred_color_scheme,
        // a desktop: a mouse
        Default::default(),
        Default::default(),
    );
    device.set_default_color_scheme(default_color_scheme);
    device
}

/// The scheme for what has `color-scheme: normal` in document `doc` (Gecko's
/// Document::DefaultColorScheme), read from its tree as it is now. The document prefers `preferred`.
pub fn document_color_scheme(dom: &Dom, doc: NodeId, preferred: PrefersColorScheme) -> PrefersColorScheme {
    let mut metas = Vec::new();
    StyleDom::sheet_owners(dom, doc, &HashMap::new(), &mut metas);
    default_color_scheme(meta_color_scheme(dom, &metas), preferred)
}

/// Whether `document_color_scheme` is dark for a document with these `<meta>` elements, in tree order
/// (mrt-dom's `METAS_ARE_DARK`).
pub fn metas_are_dark(dom: &Dom, metas: &[NodeId], prefers_dark: bool) -> bool {
    let preferred = if prefers_dark { PrefersColorScheme::Dark } else { PrefersColorScheme::Light };
    default_color_scheme(meta_color_scheme(dom, metas), preferred) == PrefersColorScheme::Dark
}

/// The scheme of what has `color-scheme: normal` in a document whose `<meta>` elements name `meta`
/// and which prefers `preferred`.
fn default_color_scheme(meta: ColorSchemeFlags, preferred: PrefersColorScheme) -> PrefersColorScheme {
    match (meta.contains(ColorSchemeFlags::LIGHT), meta.contains(ColorSchemeFlags::DARK)) {
        (true, true) => preferred,
        (false, true) => PrefersColorScheme::Dark,
        _ => PrefersColorScheme::Light,
    }
}

/// The schemes that a document's `<meta>` elements, in tree order, name for what has `color-scheme:
/// normal`: those of the first `<meta name=color-scheme>` whose content is a valid `color-scheme`
/// value (Gecko's Document::RecomputeColorScheme).
fn meta_color_scheme(dom: &Dom, metas: &[NodeId]) -> ColorSchemeFlags {
    metas
        .iter()
        .filter(|&&m| dom.attr_in(m, 0, "name").is_some_and(|n| n.eq_ignore_ascii_case("color-scheme")))
        .find_map(|&m| cssom::parse_color_scheme(dom.attr_in(m, 0, "content")?))
        .unwrap_or(ColorSchemeFlags::empty())
}

/// The children of `node` in the flattened tree (Gecko: StyleChildrenIterator): a host's shadow
/// tree, a slot's assigned nodes (or its own children when none), anything else's children.
fn flattened_children(dom: &Dom, node: NodeId) -> Vec<NodeId> {
    let root = dom.shadow_root(node);
    if root != NONE {
        return dom.children(root).collect();
    }
    if dom.is_slot(node) && dom.containing_shadow(node) != NONE {
        let assigned = dom.assigned_nodes(node);
        if !assigned.is_empty() {
            return assigned;
        }
    }
    dom.children(node).collect()
}

/// Of `sheets` (sheet ids in their new order), the longest subsequence whose positions in `old_index`
/// increase: the sheets that can stay where they are in the stylist (patience sorting, O(n log n)).
fn longest_in_order(sheets: &[usize], old_index: &HashMap<usize, usize>) -> std::collections::HashSet<usize> {
    // tails[k]: the index in `sheets` of the smallest old position ending an increasing run of k + 1
    let mut tails: Vec<usize> = Vec::new();
    let mut prev: Vec<Option<usize>> = vec![None; sheets.len()];
    for (i, s) in sheets.iter().enumerate() {
        let pos = old_index[s];
        let k = tails.partition_point(|&t| old_index[&sheets[t]] < pos);
        prev[i] = k.checked_sub(1).map(|k| tails[k]);
        if k == tails.len() {
            tails.push(i);
        } else {
            tails[k] = i;
        }
    }
    let mut stay = std::collections::HashSet::new();
    let mut at = tails.last().copied();
    while let Some(i) = at {
        stay.insert(sheets[i]);
        at = prev[i];
    }
    stay
}
