//! `TDocument`, `TNode`, `TElement` and the selector matching trait for `H`.
//! The shape of this follows Blitz's `stylo.rs` (blitz-dom 0.2.4), which was read as a reference.

use std::ptr::NonNull;
use std::sync::atomic::Ordering::Relaxed;

use web_atoms::{local_name, LocalName, LocalNameStaticSet, Namespace, NamespaceStaticSet};
use mrt_dom::{Kind, NodeId, NONE};
use selectors::attr::{AttrSelectorOperation, CaseSensitivity, NamespaceConstraint};
use selectors::matching::{ElementSelectorFlags, MatchingContext, QuirksMode, VisitedHandlingMode};
use selectors::sink::Push;
use selectors::{Element, OpaqueElement};
use style::applicable_declarations::ApplicableDeclarationBlock;
use style::color::AbsoluteColor;
use style::context::SharedStyleContext;
use style::dom::{LayoutIterator, NodeInfo, OpaqueNode, TDocument, TElement, TNode, TShadowRoot};
use style::properties::{ComputedValues, Importance, PropertyDeclaration, PropertyDeclarationBlock};
use style::rule_tree::CascadeLevel;
use style::selector_parser::{AttrValue, Lang, NonTSPseudoClass, PseudoElement, SelectorImpl};
use style::servo::shadow_parts::ShadowParts;
use style::servo_arc::{Arc, ArcBorrow};
use style::shared_lock::{Locked, SharedRwLock};
use style::stylesheets::layer_rule::LayerOrder;
use style::stylesheets::scope_rule::ImplicitScopeRoot;
use style::values::{AtomIdent, AtomString, GenericAtomIdent};
use style::{Atom, CaseSensitivityExt};
use style_dom::ElementState;

use crate::{H, HAS_DATA};

impl<'a> H<'a> {
    fn with(&self, id: NodeId) -> Option<H<'a>> {
        (id != NONE).then_some(H::new(id))
    }

    fn node(&self) -> &'a mrt_dom::Node {
        self.t().dom.node(self.id)
    }

    fn selector_flags_now(&self) -> ElementSelectorFlags {
        ElementSelectorFlags::from_bits_truncate((self.slot_flags() & !crate::NOT_SELECTOR_FLAGS) as usize)
    }

    fn slot_flags(&self) -> u32 {
        self.t().slot(self.id).map_or(0, |s| s.flags.load(Relaxed))
    }

    fn is_el(&self) -> bool {
        self.node().kind == Kind::Element
    }

    fn name_atom(&self, name: u32) -> &'a LocalName {
        &self.t().name_atoms[name as usize]
    }

    /// The value of the attribute in no namespace with this local name.
    fn attr(&self, name: &LocalName) -> Option<&'a str> {
        let dom = &self.t().dom;
        dom.attrs_of(self.id).iter().find(|a| a.ns == 0 && self.name_atom(a.name) == name).map(|a| dom.attr_value(a))
    }

    fn has_tag(&self, name: &LocalName) -> bool {
        self.is_el() && self.name_atom(self.node().name) == name
    }

    fn classes(&self) -> impl Iterator<Item = &'a str> {
        self.attr(&local_name!("class")).unwrap_or("").split_ascii_whitespace()
    }

    fn is_link_element(&self) -> bool {
        (self.has_tag(&local_name!("a")) || self.has_tag(&local_name!("area"))) && self.attr(&local_name!("href")).is_some()
    }

    /// The color that links get from the `link` attribute of their document's body, read from the
    /// attribute as it is now.
    // Gecko: AttributeStyles::GetServoUnvisitedLinkDecl. Gecko's keeps the last color when the attribute or
    // the body goes; here the link then has its default color again, as HTML has it.
    fn body_link_color(&self) -> Option<AbsoluteColor> {
        let child = |parent: H<'a>, name: LocalName| {
            std::iter::successors(parent.first_element_child(), |e| e.next_sibling_element()).find(|e| e.is_html_element() && e.has_tag(&name))
        };
        let root = child(H::new(self.t().dom.node_document(self.id)), local_name!("html"))?;
        child(root, local_name!("body"))?.attr(&LocalName::from("link")).and_then(crate::color_attribute::parse)
    }

    /// The `<html>` element: the document's first element child.
    fn root_element(&self) -> Option<H<'a>> {
        H::new(self.t().doc).first_element_child()
    }
}

impl<'a> TDocument for H<'a> {
    type ConcreteNode = H<'a>;
    fn as_node(&self) -> H<'a> {
        *self
    }
    fn is_html_document(&self) -> bool {
        true
    }
    fn quirks_mode(&self) -> QuirksMode {
        crate::quirks_of(self.t().mode())
    }
    fn shared_lock(&self) -> &SharedRwLock {
        &self.t().guard
    }
}

impl NodeInfo for H<'_> {
    fn is_element(&self) -> bool {
        self.is_el()
    }
    fn is_text_node(&self) -> bool {
        self.node().kind == Kind::Text
    }
}

// A shadow root: its host, and the cascade data of the `<style>` elements in its tree
// (`StyleDom::add_shadow_stylesheets`; Gecko's ShadowRoot::ServoStyleRuleMap and its AuthorStyles).
impl<'a> TShadowRoot for H<'a> {
    type ConcreteNode = H<'a>;
    fn as_node(&self) -> H<'a> {
        *self
    }
    fn host(&self) -> H<'a> {
        H::new(self.t().dom.host(self.id))
    }
    fn style_data<'b>(&self) -> Option<&'b style::stylist::CascadeData>
    where
        Self: 'b,
    {
        self.t().shadow_styles.get(&self.id).map(|styles| &*styles.data)
    }
}

impl<'a> TNode for H<'a> {
    type ConcreteElement = H<'a>;
    type ConcreteDocument = H<'a>;
    type ConcreteShadowRoot = H<'a>;

    fn parent_node(&self) -> Option<Self> {
        self.with(self.node().parent)
    }
    fn first_child(&self) -> Option<Self> {
        self.with(self.node().first_child)
    }
    fn last_child(&self) -> Option<Self> {
        self.with(self.node().last_child)
    }
    fn prev_sibling(&self) -> Option<Self> {
        self.with(self.node().prev_sibling)
    }
    fn next_sibling(&self) -> Option<Self> {
        self.with(self.node().next_sibling)
    }
    fn owner_doc(&self) -> Self::ConcreteDocument {
        H::new(self.t().doc)
    }
    fn is_in_document(&self) -> bool {
        true
    }
    // The parent in the flattened tree (Gecko: nsINode::GetFlattenedTreeParentElementForStyle): a
    // slotted node's slot, a shadow tree's top-level node's host; none for a host's child that no slot
    // takes, which is not styled.
    fn traversal_parent(&self) -> Option<Self::ConcreteElement> {
        self.with(self.t().dom.flattened_parent(self.id)).and_then(|p| p.as_element())
    }
    fn opaque(&self) -> OpaqueNode {
        OpaqueNode(self.id as usize)
    }
    fn debug_id(self) -> usize {
        self.id as usize
    }
    fn as_element(&self) -> Option<Self::ConcreteElement> {
        self.is_el().then_some(*self)
    }
    fn as_document(&self) -> Option<Self::ConcreteDocument> {
        (self.id == self.t().doc).then_some(*self)
    }
    fn as_shadow_root(&self) -> Option<Self::ConcreteShadowRoot> {
        (self.node().kind == Kind::ShadowRoot).then_some(*self)
    }
}

impl Element for H<'_> {
    type Impl = SelectorImpl;

    fn opaque(&self) -> OpaqueElement {
        // The id plus one, as a fake pointer: ids are stable and never 0.
        OpaqueElement::from_non_null_ptr(NonNull::new((self.id + 1) as usize as *mut ()).unwrap())
    }
    // Selectors match in the DOM tree (not the flattened one): a shadow tree's top-level element has no
    // parent element.
    fn parent_element(&self) -> Option<Self> {
        self.parent_node().and_then(|p| p.as_element())
    }
    fn parent_node_is_shadow_root(&self) -> bool {
        self.parent_node().is_some_and(|p| p.node().kind == Kind::ShadowRoot)
    }
    fn containing_shadow_host(&self) -> Option<Self> {
        self.with(self.t().dom.containing_shadow(self.id)).map(|root| TShadowRoot::host(&root))
    }
    fn is_pseudo_element(&self) -> bool {
        false
    }
    fn prev_sibling_element(&self) -> Option<Self> {
        let mut cur = self.prev_sibling();
        while let Some(n) = cur {
            if n.is_el() {
                return Some(n);
            }
            cur = n.prev_sibling();
        }
        None
    }
    fn next_sibling_element(&self) -> Option<Self> {
        let mut cur = self.next_sibling();
        while let Some(n) = cur {
            if n.is_el() {
                return Some(n);
            }
            cur = n.next_sibling();
        }
        None
    }
    fn first_element_child(&self) -> Option<Self> {
        let mut cur = self.first_child();
        while let Some(n) = cur {
            if n.is_el() {
                return Some(n);
            }
            cur = n.next_sibling();
        }
        None
    }
    // (an XHTML element of an XML document matches type and attribute selectors case-sensitively)
    fn is_html_element_in_html_document(&self) -> bool {
        let dom = &self.t().dom;
        self.node().ns == mrt_dom::NS_HTML && dom.is_html_document(dom.node_document(self.id))
    }
    fn has_local_name(&self, local_name: &LocalName) -> bool {
        self.has_tag(local_name)
    }
    fn has_namespace(&self, ns: &Namespace) -> bool {
        self.t().ns_atoms[self.node().ns as usize] == *ns
    }
    fn is_same_type(&self, other: &Self) -> bool {
        self.node().name == other.node().name && self.node().ns == other.node().ns
    }

    // an attribute of this local name in the selector's namespace (none without a prefix, any for
    // `*|`), Selectors 4 #attrnmsp
    fn attr_matches(
        &self,
        ns: &NamespaceConstraint<&GenericAtomIdent<NamespaceStaticSet>>,
        local_name: &GenericAtomIdent<LocalNameStaticSet>,
        operation: &AttrSelectorOperation<&AtomString>,
    ) -> bool {
        let dom = &self.t().dom;
        dom.attrs_of(self.id).iter().any(|a| {
            if self.name_atom(a.name) != &local_name.0 {
                return false;
            }
            if let NamespaceConstraint::Specific(wanted) = ns {
                if dom.namespace_uri(a.ns) != &*wanted.0 {
                    return false;
                }
            }
            match operation {
                AttrSelectorOperation::Exists => true,
                AttrSelectorOperation::WithValue { operator, case_sensitivity, value: wanted } => {
                    operator.eval_str(dom.attr_value(a), wanted.as_ref(), *case_sensitivity)
                }
            }
        })
    }

    fn match_non_ts_pseudo_class(&self, pseudo_class: &NonTSPseudoClass, _context: &mut MatchingContext<Self::Impl>) -> bool {
        match *pseudo_class {
            NonTSPseudoClass::AnyLink | NonTSPseudoClass::Link => self.is_link_element(),
            // form controls' states (`crate::element_state_bits`, Gecko's ElementState bits)
            NonTSPseudoClass::Checked
            | NonTSPseudoClass::Indeterminate
            | NonTSPseudoClass::Valid
            | NonTSPseudoClass::Invalid
            | NonTSPseudoClass::Required
            | NonTSPseudoClass::Optional
            | NonTSPseudoClass::PlaceholderShown
            // (an open popover, a modal dialog)
            | NonTSPseudoClass::PopoverOpen
            | NonTSPseudoClass::Modal
            | NonTSPseudoClass::MozInert
            | NonTSPseudoClass::MozTopmostModal => self.state().intersects(pseudo_class.state_flag()),
            NonTSPseudoClass::ActiveViewTransition => self.t().dom.view_transitions.contains_key(&self.id),
            // (as Gecko_HasActiveViewTransitionTypes: one of the names is an active type)
            NonTSPseudoClass::ActiveViewTransitionType(ref types) => {
                self.t().dom.view_transitions.get(&self.id).is_some_and(|transition| types.iter().any(|t| transition.types.iter().any(|active| **active == ***t)))
            }
            // the DEFINED state bit (see `state`)
            NonTSPseudoClass::CustomState(ref state) => self.has_custom_state(&state.0),
            NonTSPseudoClass::Defined => self.t().dom.is_defined(self.id),
            NonTSPseudoClass::Disabled => self.t().dom.disabled_state(self.id) == Some(true),
            NonTSPseudoClass::Enabled => self.t().dom.disabled_state(self.id) == Some(false),
            NonTSPseudoClass::Lang(ref range) => self.match_element_lang(None, range),
            NonTSPseudoClass::Target => {
                let dom = &self.t().dom;
                dom.target_element(dom.node_document(self.id)) == self.id
            }
            // Gecko: Gecko_IsTableBorderNonzero (html.css writes `:-moz-table-border-nonzero`, see patch_ua_sheet)
            NonTSPseudoClass::ServoNonZeroBorder => {
                self.has_tag(&local_name!("table"))
                    && self.attr(&local_name!("border")).is_some_and(|v| {
                        let t = v.trim_start_matches([' ', '\t', '\n', '\x0c', '\r']);
                        let t = t.strip_prefix('+').unwrap_or(t);
                        let digits: String = t.chars().take_while(|c| c.is_ascii_digit()).collect();
                        // not an integer, or an integer other than zero
                        digits.is_empty() || digits.parse::<u64>().map_or(true, |n| n != 0)
                    })
            }
            // Nothing is hovered, active or focused in a page nobody interacts with. :read-only,
            // :read-write, :default, :in-range, :out-of-range, :user-valid and :user-invalid: NOT
            // PORTED (GAPS B310).
            _ => false,
        }
    }

    fn match_pseudo_element(&self, _pe: &PseudoElement, _context: &mut MatchingContext<Self::Impl>) -> bool {
        false
    }

    fn apply_selector_flags(&self, flags: ElementSelectorFlags) {
        let own = flags.for_self();
        if !own.is_empty() {
            if let Some(slot) = self.t().slot(self.id) {
                slot.flags.fetch_or(own.bits() as u32, Relaxed);
            }
        }
        let parent = flags.for_parent();
        if !parent.is_empty() {
            if let Some(slot) = self.parent_node().and_then(|p| self.t().slot(p.id)) {
                slot.flags.fetch_or(parent.bits() as u32, Relaxed);
            }
        }
    }

    fn is_link(&self) -> bool {
        self.has_tag(&local_name!("a"))
    }
    fn is_html_slot_element(&self) -> bool {
        self.t().dom.is_slot(self.id)
    }
    // The slot whatever the shadow root's mode (::slotted, Gecko's GetAssignedSlot).
    fn assigned_slot(&self) -> Option<Self> {
        self.with(self.t().dom.assigned_slot(self.id))
    }
    fn has_id(&self, id: &AtomIdent, case_sensitivity: CaseSensitivity) -> bool {
        if self.t().selector_only {
            return self.attr(&local_name!("id")).is_some_and(|mine| eq_text(case_sensitivity, mine, id));
        }
        self.t().id_atom(self.id).is_some_and(|mine| case_sensitivity.eq_atom(mine, id))
    }
    fn has_class(&self, name: &AtomIdent, case_sensitivity: CaseSensitivity) -> bool {
        self.classes().any(|c| eq_text(case_sensitivity, c, name))
    }
    // `exportparts="inner: outer, name"` (Gecko: ShadowParts::GetReverse): the inner name for an
    // outer one.
    fn imported_part(&self, name: &AtomIdent) -> Option<AtomIdent> {
        let parts = ShadowParts::parse(self.attr(&local_name!("exportparts"))?);
        parts.imported_part(&name.0).map(|inner| AtomIdent::cast(inner).clone())
    }
    fn is_part(&self, name: &AtomIdent) -> bool {
        self.attr(&local_name!("part")).is_some_and(|p| p.split_ascii_whitespace().any(|n| n == &**name))
    }
    // Selectors 4 #the-empty-pseudo as Gecko's Element::IsEmpty: no child but comments,
    // processing instructions and empty text
    fn is_empty(&self) -> bool {
        let dom = &self.t().dom;
        dom.children(self.id).all(|c| match dom.node(c).kind {
            Kind::Comment => true,
            Kind::Text => dom.node(c).len == 0,
            _ => false,
        })
    }
    fn is_root(&self) -> bool {
        self.node().parent == self.t().doc
    }
    fn has_custom_state(&self, name: &AtomIdent) -> bool {
        self.t().dom.custom_states(self.id).iter().any(|s| **s == ***name)
    }
    fn add_element_unique_hashes(&self, _filter: &mut selectors::bloom::BloomFilter) -> bool {
        false
    }
}

/// The children of an element in the flattened tree: its own children by their sibling links, or,
/// for a shadow host or a slot with assigned nodes, the list `Dom::flattened_children` gives.
pub enum Children<'a> {
    Siblings(Option<H<'a>>),
    List(std::vec::IntoIter<NodeId>),
}

impl<'a> Iterator for Children<'a> {
    type Item = H<'a>;
    fn next(&mut self) -> Option<H<'a>> {
        match self {
            Children::Siblings(next) => {
                let cur = (*next)?;
                *next = cur.next_sibling();
                Some(cur)
            }
            Children::List(ids) => ids.next().map(H::new),
        }
    }
}

impl<'a> TElement for H<'a> {
    type ConcreteNode = H<'a>;
    type TraversalChildrenIterator = Children<'a>;

    fn as_node(&self) -> H<'a> {
        *self
    }
    // `@scope` without a prelude in a shadow tree's sheet: NOT PORTED (no scope root, GAPS B308).
    fn implicit_scope_for_sheet_in_shadow_root(_host: OpaqueElement, _sheet_index: usize) -> Option<ImplicitScopeRoot> {
        None
    }
    // Inherit from the parent in the flattened tree: the host for a shadow tree's top-level element,
    // the slot for a slotted one (Gecko's wrapper: `flattened_tree_parent`; Stylo's default is the DOM
    // parent).
    fn inheritance_parent(&self) -> Option<Self> {
        TElement::traversal_parent(self)
    }
    // Gecko: StyleChildrenIterator, the flattened tree's children.
    fn traversal_children(&self) -> LayoutIterator<Children<'a>> {
        let dom = &self.t().dom;
        if dom.shadow_root(self.id) != NONE || dom.is_slot(self.id) {
            return LayoutIterator(Children::List(dom.flattened_children(self.id).into_iter()));
        }
        LayoutIterator(Children::Siblings(self.first_child()))
    }
    fn is_html_element(&self) -> bool {
        self.node().ns == mrt_dom::NS_HTML
    }
    fn is_mathml_element(&self) -> bool {
        self.node().ns == 5
    }
    fn is_svg_element(&self) -> bool {
        self.node().ns == 6
    }
    fn style_attribute(&self) -> Option<ArcBorrow<'_, Locked<PropertyDeclarationBlock>>> {
        self.t().style_attr(self.id).map(|b| b.borrow_arc())
    }
    // Gecko: Element::State (nsIContent state flags). A link is unvisited here (there is no history);
    // Stylo puts the rules with :link and :any-link in a bucket that it reads only for an element
    // whose state has VISITED_OR_UNVISITED, so a rule like `:any-link { ... }` (html.css, ua.css) needs
    // this to match anything.
    fn state(&self) -> ElementState {
        // (`crate::element_state_bits`, which the restyle recorder snapshots too)
        ElementState::from_bits_retain(crate::element_state_bits(&self.t().dom, self.id))
    }
    fn has_part_attr(&self) -> bool {
        self.attr(&local_name!("part")).is_some()
    }
    fn exports_any_part(&self) -> bool {
        self.attr(&local_name!("exportparts")).is_some()
    }
    // The names Stylo collects the ::part() rules of the outer trees by (rule_collector.rs). Its
    // defaults for these two give none.
    fn each_part<F: FnMut(&AtomIdent)>(&self, mut callback: F) {
        for name in self.attr(&local_name!("part")).unwrap_or("").split_ascii_whitespace() {
            callback(&AtomIdent::from(name));
        }
    }
    // Gecko: ShadowParts::Get
    fn each_exported_part<F: FnMut(&AtomIdent)>(&self, name: &AtomIdent, callback: F) {
        if let Some(list) = self.attr(&local_name!("exportparts")) {
            ShadowParts::parse(list).for_each_exported_part(&name.0, callback);
        }
    }
    fn id(&self) -> Option<&Atom> {
        self.t().id_atom(self.id)
    }
    fn each_class<F: FnMut(&AtomIdent)>(&self, mut callback: F) {
        for c in self.classes() {
            let atom = Atom::from(c);
            callback(AtomIdent::cast(&atom));
        }
    }
    fn each_attr_name<F: FnMut(&style::LocalName)>(&self, mut callback: F) {
        for a in self.t().dom.attrs_of(self.id) {
            callback(&GenericAtomIdent(self.name_atom(a.name).clone()));
        }
    }
    // Gecko: Element::HasDirtyDescendantsForServo and the snapshot flags (ELEMENT_HAS_SNAPSHOT,
    // ELEMENT_HANDLED_SNAPSHOT), in the slot's flags
    fn has_dirty_descendants(&self) -> bool {
        self.slot_flags() & crate::HAS_DIRTY_DESCENDANTS != 0
    }
    fn has_snapshot(&self) -> bool {
        self.slot_flags() & crate::HAS_SNAPSHOT != 0
    }
    fn handled_snapshot(&self) -> bool {
        self.slot_flags() & crate::HANDLED_SNAPSHOT != 0
    }
    unsafe fn set_handled_snapshot(&self) {
        if let Some(slot) = self.t().slot(self.id) {
            slot.flags.fetch_or(crate::HANDLED_SNAPSHOT, Relaxed);
        }
    }
    unsafe fn set_dirty_descendants(&self) {
        if let Some(slot) = self.t().slot(self.id) {
            slot.flags.fetch_or(crate::HAS_DIRTY_DESCENDANTS, Relaxed);
        }
    }
    unsafe fn unset_dirty_descendants(&self) {
        if let Some(slot) = self.t().slot(self.id) {
            slot.flags.fetch_and(!crate::HAS_DIRTY_DESCENDANTS, Relaxed);
        }
    }
    fn store_children_to_process(&self, _n: isize) {
        unimplemented!()
    }
    fn did_process_child(&self) -> isize {
        unimplemented!()
    }

    unsafe fn ensure_data(&self) -> style::data::ElementDataMut<'_> {
        let slot = self.t().slot(self.id).expect("not an element");
        let mut data = slot.data.borrow_mut();
        if !slot.has_data() {
            *data = style::data::ElementData { damage: style::selector_parser::RestyleDamage::all(), ..Default::default() };
            slot.flags.fetch_or(HAS_DATA, Relaxed);
        }
        data
    }
    unsafe fn clear_data(&self) {
        let slot = self.t().slot(self.id).expect("not an element");
        *slot.data.borrow_mut() = Default::default();
        slot.flags.fetch_and(!HAS_DATA, Relaxed);
    }
    fn has_data(&self) -> bool {
        self.t().slot(self.id).is_some_and(|s| s.has_data())
    }
    fn borrow_data(&self) -> Option<style::data::ElementDataRef<'_>> {
        let slot = self.t().slot(self.id).filter(|s| s.has_data())?;
        Some(slot.data.borrow())
    }
    fn mutate_data(&self) -> Option<style::data::ElementDataMut<'_>> {
        let slot = self.t().slot(self.id).filter(|s| s.has_data())?;
        Some(slot.data.borrow_mut())
    }
    fn skip_item_display_fixup(&self) -> bool {
        false
    }
    // The runtime's CSS animations and transitions (B81, ca52c) are Stylo's Servo ones: the
    // document's animation set is in the style context (StyleDom::animations), as Servo's layout
    // element reads it.
    fn may_have_animations(&self) -> bool {
        true
    }
    fn has_animations(&self, context: &SharedStyleContext) -> bool {
        self.has_css_animations(context, None) || self.has_css_transitions(context, None)
    }
    fn has_css_animations(&self, context: &SharedStyleContext, pe: Option<PseudoElement>) -> bool {
        context.animations.has_active_animations(&style::animation::AnimationSetKey::new(style::dom::OpaqueNode(self.id as usize), pe))
    }
    fn has_css_transitions(&self, context: &SharedStyleContext, pe: Option<PseudoElement>) -> bool {
        context.animations.has_active_transitions(&style::animation::AnimationSetKey::new(style::dom::OpaqueNode(self.id as usize), pe))
    }
    fn animation_rule(&self, context: &SharedStyleContext) -> Option<Arc<Locked<PropertyDeclarationBlock>>> {
        let key = style::animation::AnimationSetKey::new_for_non_pseudo(style::dom::OpaqueNode(self.id as usize));
        context.animations.get_animation_declarations(&key, context.current_time_for_animations, &self.t().guard)
    }
    fn transition_rule(&self, context: &SharedStyleContext) -> Option<Arc<Locked<PropertyDeclarationBlock>>> {
        let key = style::animation::AnimationSetKey::new_for_non_pseudo(style::dom::OpaqueNode(self.id as usize));
        context.animations.get_transition_declarations(&key, context.current_time_for_animations, &self.t().guard)
    }
    // Where a change in a slot's shadow tree restyles what `::slotted()` rules match there.
    fn slotted_nodes(&self) -> Vec<H<'a>> {
        self.t().dom.assigned_nodes(self.id).into_iter().map(H::new).collect()
    }
    fn shadow_root(&self) -> Option<H<'a>> {
        self.with(self.t().dom.shadow_root(self.id))
    }
    fn containing_shadow(&self) -> Option<H<'a>> {
        self.with(self.t().dom.containing_shadow(self.id))
    }
    // Gecko: Gecko_LangValue
    fn lang_attr(&self) -> Option<AttrValue> {
        self.t().dom.lang_attribute(self.id).map(AttrValue::from)
    }
    // Gecko: Gecko_MatchLang. Stylo's invalidation gives `override_lang`, the language from before a
    // change of `lang`: without it, a sibling that a :lang() rule no longer reaches keeps the style.
    fn match_element_lang(&self, override_lang: Option<Option<AttrValue>>, ranges: &Lang) -> bool {
        let dom = &self.t().dom;
        match override_lang {
            Some(Some(lang)) => ranges.0.iter().any(|range| mrt_dom::lang_matches(&lang, range)),
            Some(None) => ranges.0.iter().any(|range| dom.content_language_matches(dom.node_document(self.id), range)),
            None => ranges.0.iter().any(|range| dom.matches_lang(self.id, range)),
        }
    }
    fn is_html_document_body_element(&self) -> bool {
        self.has_tag(&local_name!("body")) && self.root_element().is_some_and(|r| r.id == self.node().parent)
    }

    fn styles_only_child_pseudo_element(&self) -> bool {
        crate::VIEW_TRANSITION_RULES.with_borrow(|rules| rules.as_ref().is_some_and(|rules| rules.only_child))
    }

    // Gecko: Gecko_GetViewTransitionDynamicRule
    fn synthesize_view_transition_dynamic_rules<V>(&self, rules: &mut V)
    where
        V: Push<ApplicableDeclarationBlock>,
    {
        let css = crate::VIEW_TRANSITION_RULES.with_borrow(|rules| rules.as_ref().map(|rules| rules.dynamic.clone()));
        let Some(css) = css.filter(|css| !css.is_empty()) else { return };
        let block = style::properties::parse_style_attribute(&css, &self.t().url_data, None, crate::quirks_of(0), style::stylesheets::CssRuleType::Style);
        let block = Arc::new(crate::UA_LOCK.wrap(block));
        rules.push(ApplicableDeclarationBlock::from_declarations(block, CascadeLevel::new(style::rule_tree::CascadeOrigin::UA), LayerOrder::root()));
    }

    fn synthesize_presentational_hints_for_legacy_attributes<V>(&self, _visited_handling: VisitedHandlingMode, hints: &mut V)
    where
        V: Push<ApplicableDeclarationBlock>,
    {
        use mrt_dom::HtmlDimension;
        use style::values::generics::{length::Size, NonNegative};
        use style::values::specified::{LengthPercentage, NoCalcLength};

        // All of the element's hints go into one block (Gecko: one mapped-attribute declaration block per
        // element), interned below so that elements with the same hints share it.
        let combined = std::cell::RefCell::new(PropertyDeclarationBlock::new());
        let push_block = |block: PropertyDeclarationBlock| {
            let mut combined = combined.borrow_mut();
            for (decl, importance) in block.declaration_importance_iter() {
                combined.push(decl.clone(), importance);
            }
        };
        let push = |decl: PropertyDeclaration| {
            combined.borrow_mut().push(decl, Importance::Normal);
        };
        // A presentational hint written as CSS text (Gecko builds these with MappedDeclarationsBuilder).
        let quirks = crate::quirks_of(self.t().mode());
        let push_css = |css: &str| {
            push_block(style::properties::parse_style_attribute(css, &self.t().url_data, None, quirks, style::stylesheets::CssRuleType::Style))
        };
        // HTML's rules for parsing a non-negative integer: leading digits (after white space and an optional
        // plus sign), whatever follows is ignored.
        fn html_uint(value: &str) -> Option<u32> {
            let v = value.trim_start_matches([' ', '\t', '\n', '\x0c', '\r']);
            let v = v.strip_prefix('+').unwrap_or(v);
            let digits: String = v.chars().take_while(|c| c.is_ascii_digit()).collect();
            if digits.is_empty() {
                return None;
            }
            Some(digits.parse::<u32>().unwrap_or(u32::MAX).min(1_000_000))
        }
        // A dimension attribute as a CSS length or percentage (Gecko: MapDimensionAttributeInto).
        let length_percentage = |d: HtmlDimension| match d {
            HtmlDimension::Integer(v) | HtmlDimension::Pixels(v) => LengthPercentage::Length(NoCalcLength::from_px(v as f32)),
            HtmlDimension::Percent(v) => LengthPercentage::Percentage(style::values::specified::NoCalcPercentage::new(v as f32 / 100.0)),
        };

        let tag = self.node().name;
        let tag = self.name_atom(tag);
        let is_image_input = || *tag == local_name!("input") && self.t().dom.get_attribute(self.id, "type").is_some_and(|t| t.eq_ignore_ascii_case("image"));
        // The elements whose mapping functions call MapImageAlignAttributeInto, MapImageMarginAttributeInto
        // and MapImageBorderAttributeInto (Gecko: MapAttributesIntoRule of HTMLImageElement,
        // HTMLObjectElement, HTMLEmbedElement, HTMLIFrameElement and HTMLMarqueeElement, and
        // HTMLInputElement::ImageInputMapAttributesIntoRule). HTMLSelectElement calls the first too, but
        // never parses its `align`, so that maps to nothing.
        let is_html = self.is_html_element();
        let is_image = is_html && (*tag == local_name!("img") || *tag == local_name!("object") || is_image_input());
        let is_embed = is_html && *tag == local_name!("embed");
        let maps_image_align = is_image || is_embed || is_html && *tag == local_name!("iframe");
        let maps_cell_align = is_html && matches!(&**tag, "td" | "th" | "tr" | "thead" | "tbody" | "tfoot" | "col" | "colgroup");
        let maps_div_align = is_html && matches!(&**tag, "div" | "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6");
        let maps_image_margin = is_image || is_embed || is_html && &**tag == "marquee";
        for a in self.t().dom.attrs_of(self.id) {
            let name = self.name_atom(a.name);
            let value = self.t().dom.attr_value(a);
            // Gecko: nsGenericHTMLElement::MapImageMarginAttributeInto
            if maps_image_margin && a.ns == 0 && (&**name == "hspace" || &**name == "vspace") {
                if let Some(d) = mrt_dom::parse_html_dimension(value) {
                    let d = match d {
                        HtmlDimension::Integer(v) | HtmlDimension::Pixels(v) => format!("{v}px"),
                        HtmlDimension::Percent(v) => format!("{v}%"),
                    };
                    let (start, end) = if &**name == "hspace" { ("left", "right") } else { ("top", "bottom") };
                    push_css(&format!("margin-{start}:{d};margin-{end}:{d}"));
                }
            }
            // Gecko: nsGenericHTMLElement::MapImageBorderAttributeInto. A value that does not parse is a
            // border of 0px, still solid.
            if is_image && a.ns == 0 && *name == local_name!("border") {
                let v = value.trim_start_matches([' ', '\t', '\n', '\x0c', '\r']);
                let v = v.strip_prefix('+').unwrap_or(v);
                let n: i32 = v.split(|c: char| !c.is_ascii_digit()).next().and_then(|d| d.parse().ok()).unwrap_or(0);
                push_css(&format!("border-width:{n}px;border-style:solid;border-color:currentcolor"));
            }
            if *name == local_name!("align") {
                let lower = value.to_ascii_lowercase();
                if maps_image_align {
                    // Gecko: nsGenericHTMLElement::MapImageAlignAttributeInto (ParseAlignValue)
                    match lower.as_str() {
                        "left" => push_css("float:left"),
                        "right" => push_css("float:right"),
                        "texttop" => push_css("alignment-baseline:text-top"),
                        "top" => push_css("baseline-shift:top"),
                        "middle" | "center" => push_css("alignment-baseline:-moz-middle-with-baseline"),
                        "absmiddle" | "abscenter" => push_css("alignment-baseline:middle"),
                        "absbottom" => push_css("baseline-shift:bottom"),
                        // (`bottom` is the baseline on purpose)
                        "bottom" | "baseline" => push_css("alignment-baseline:baseline"),
                        _ => {}
                    }
                } else if is_html && *tag == local_name!("table") {
                    // Gecko: nsGenericHTMLElement::MapTableHAlignAttributeInto
                    match lower.as_str() {
                        "center" => push_css("margin-left:auto;margin-right:auto"),
                        "left" => push_css("float:left"),
                        "right" => push_css("float:right"),
                        _ => {}
                    }
                } else if is_html && *tag == local_name!("hr") {
                    // Gecko: HTMLHRElement::MapAttributesIntoRule (align)
                    match lower.as_str() {
                        "left" => push_css("margin-left:0;margin-right:auto"),
                        "right" => push_css("margin-left:auto;margin-right:0"),
                        "center" => push_css("margin-left:auto;margin-right:auto"),
                        _ => {}
                    }
                } else if is_html && *tag == local_name!("caption") {
                    // Gecko: HTMLTableCaptionElement::MapAttributesIntoRule
                    match lower.as_str() {
                        v @ ("top" | "bottom") => push_css(&format!("caption-side:{v}")),
                        _ => {}
                    }
                } else if maps_div_align || maps_cell_align {
                    // Gecko: nsGenericHTMLElement::MapDivAlignAttributeInto and
                    // MapTableCellHAlignAttributeInto
                    use style::values::computed::text::TextAlign as Keyword;
                    use style::values::specified::TextAlign;
                    let k = match lower.as_str() {
                        "left" => Some(Keyword::MozLeft),
                        "right" => Some(Keyword::MozRight),
                        "center" | "middle" => Some(Keyword::MozCenter),
                        "justify" => Some(Keyword::Justify),
                        "absmiddle" if maps_cell_align => Some(Keyword::Center),
                        _ => None,
                    };
                    if let Some(k) = k {
                        push(PropertyDeclaration::TextAlign(TextAlign::Keyword(k)));
                    }
                }
            }
            // Gecko: nsGenericHTMLElement::MapTableVAlignAttributeInto. Each value sets one of the two
            // longhands of `vertical-align` and leaves the other as it is.
            if *name == local_name!("valign") && [local_name!("td"), local_name!("th"), local_name!("tr"), local_name!("thead"), local_name!("tbody"), local_name!("tfoot")].contains(tag) {
                match value.to_ascii_lowercase().as_str() {
                    v @ ("top" | "bottom") => push_css(&format!("baseline-shift:{v}")),
                    v @ ("middle" | "baseline") => push_css(&format!("alignment-baseline:{v}")),
                    _ => {}
                }
            }
            // Gecko: HTMLBRElement::MapAttributesIntoRule
            if is_html && a.ns == 0 && &**tag == "br" && &**name == "clear" {
                match value.to_ascii_lowercase().as_str() {
                    v @ ("left" | "right") => push_css(&format!("clear:{v}")),
                    "all" | "both" => push_css("clear:both"),
                    _ => {}
                }
            }
            // Gecko: HTMLTableElement::MapAttributesIntoRule (cellspacing, border)
            if *tag == local_name!("table") {
                if *name == local_name!("cellspacing") {
                    if let Some(n) = html_uint(value) {
                        push_css(&format!("border-spacing:{n}px"));
                    }
                }
                if *name == local_name!("border") {
                    // border = 1 pixel default
                    let n = html_uint(value).unwrap_or(1);
                    push_css(&format!("border-top-width:{n}px;border-right-width:{n}px;border-bottom-width:{n}px;border-left-width:{n}px"));
                }
            }
            // Gecko: HTMLTableCellElement::MapAttributesIntoRule (nowrap). In quirks mode a width that is a
            // nonzero integer takes its place: the text wraps, and the width is the cell's least one
            // (GetISizeInfo in BasicTableLayoutStrategy.rs).
            if is_html && a.ns == 0 && *name == local_name!("nowrap") && matches!(&**tag, "td" | "th") {
                let width = || self.attr(&local_name!("width")).and_then(mrt_dom::parse_html_dimension);
                let wraps = quirks == QuirksMode::Quirks && width().is_some_and(|d| matches!(d, HtmlDimension::Integer(_)) && !d.is_zero());
                if !wraps {
                    push_css("text-wrap-mode:nowrap");
                }
            }
            // The width and height attributes that are the CSS width and height (Gecko:
            // nsGenericHTMLElement::MapWidthAttributeInto, MapHeightAttributeInto and
            // MapImageSizeAttributesInto, called from each element's MapAttributesIntoRule).
            //
            // Zero is no value for a cell and for a table's width (ParseNonzeroHTMLDimension), and a row group
            // takes only an integer (HTMLTableSectionElement::MapAttributesIntoRule). The aspect ratio that some
            // of the elements take from the two attributes (`aspect-ratio: auto w / h`) is not a hint here:
            // nsImageFrame reads it from the attributes.
            if is_html && a.ns == 0 && (*name == local_name!("width") || *name == local_name!("height")) {
                let is_width = *name == local_name!("width");
                let maps = match &**tag {
                    "table" | "td" | "th" | "img" | "iframe" | "embed" | "object" | "video" | "marquee" => true,
                    "col" | "colgroup" | "hr" => is_width,
                    "tr" | "thead" | "tbody" | "tfoot" => !is_width,
                    "input" => is_image_input(),
                    _ => false,
                };
                let takes = |d: HtmlDimension| match &**tag {
                    "td" | "th" => !d.is_zero(),
                    "table" => !is_width || !d.is_zero(),
                    "thead" | "tbody" | "tfoot" => matches!(d, HtmlDimension::Integer(_)),
                    _ => true,
                };
                let d = if maps {
                    mrt_dom::parse_html_dimension(value).filter(|&d| takes(d)).map(length_percentage)
                } else if &**tag == "canvas" {
                    // Gecko maps no CSS size here: the frame takes the canvas's own size, an integer. There
                    // is no such frame yet (GAPS B110).
                    html_uint(value).map(|n| LengthPercentage::Length(NoCalcLength::from_px(n as f32)))
                } else {
                    None
                };
                if let Some(d) = d {
                    let d = Size::LengthPercentage(NonNegative(d));
                    push(if is_width { PropertyDeclaration::Width(d) } else { PropertyDeclaration::Height(d) });
                }
            }
            // Gecko: SVGSVGElement (mapped attributes `width` and `height` of the outer <svg>, SVG 2 section on
            // geometry properties): the attributes are the CSS width and height. A number without a unit is
            // a length in px; other units (em, pt, ...) are CSS lengths as written. An invalid value is ignored.
            if (*name == local_name!("width") || *name == local_name!("height")) && *tag == local_name!("svg") {
                let value = value.trim();
                let is_number = value.parse::<f32>().is_ok();
                let css_name = if *name == local_name!("width") { "width" } else { "height" };
                if is_number && value.parse::<f32>().map_or(false, |v| v >= 0.0) {
                    push_css(&format!("{css_name}:{value}px"));
                } else if !is_number && value.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
                    push_css(&format!("{css_name}:{value}"));
                }
            }
            // Gecko: SVGElement's mapped attributes (SVGElement::IsAttributeMapped, SVGMappedAttrParser): a
            // presentation attribute is its CSS property, a number without a unit being a length in px.
            // Only the ones that decide the size and place of text, and what is rendered, are mapped: the
            // rest (fill, stroke, ...) are the viewer's to draw (GAPS B456).
            if a.ns == 0 && self.node().ns == 6 {
                match &**name {
                    "font-size" | "letter-spacing" | "word-spacing" => {
                        let value = value.trim();
                        let unit = if value.parse::<f32>().is_ok() { "px" } else { "" };
                        push_css(&format!("{}:{value}{unit}", &**name));
                    }
                    "font-family" | "font-style" | "font-weight" | "font-stretch" | "font-variant" | "text-anchor" | "direction" | "display" | "visibility" => {
                        push_css(&format!("{}:{value}", &**name));
                    }
                    _ => {}
                }
            }
            // Gecko: nsGenericHTMLElement::MapBackgroundInto. The URL was resolved when the attribute was
            // set (background.rs); one that is not valid maps to nothing.
            if a.ns == 0 && &**name == "background" && crate::background::maps_background(&self.t().dom, self.id) {
                if let Some((_, Some(url))) = self.t().dom.background_urls.get(&self.id) {
                    push_css(&format!("background-image:url(\"{}\")", url.replace('\\', "\\\\").replace('"', "\\\"")));
                }
            }
            if *name == local_name!("bgcolor") {
                if let Some(color) = crate::color_attribute::parse(value) {
                    push(PropertyDeclaration::BackgroundColor(style::values::specified::Color::from_absolute_color(color)));
                }
            }
            if *name == local_name!("hidden") {
                push(PropertyDeclaration::Display(style::values::specified::Display::None));
            }
        }

        let push_color = |color: AbsoluteColor| {
            push(PropertyDeclaration::Color(style::values::specified::ColorPropertyValue(style::values::specified::Color::from_absolute_color(color))));
        };

        // Gecko: HTMLBodyElement::MapAttributesIntoRule (text)
        if is_html && *tag == local_name!("body") {
            if let Some(color) = self.attr(&LocalName::from("text")).and_then(crate::color_attribute::parse) {
                push_color(color);
            }
        }

        // Gecko: GeckoElement::synthesize_presentational_hints_for_legacy_attributes (the hints of a link).
        // The body's `vlink` and `alink` give nothing: no link is visited or active here (`state`).
        if self.is_link_element() {
            if let Some(color) = self.body_link_color() {
                push_color(color);
            }
        }

        // Gecko: HTMLHRElement::MapAttributesIntoRule (size, color, noshade)
        //
        // A plain rule has its size as height, inside the inset border of html.css. One with a color or
        // noshade is only a border, half of the size on each side and round at the ends, or a single line at
        // the top when half of the size is less than a pixel.
        if is_html && *tag == local_name!("hr") {
            let size = self.attr(&local_name!("size")).and_then(|v| mrt_dom::parse_html_integer(v, 1, 1000));
            let color = self.attr(&local_name!("color")).and_then(crate::color_attribute::parse);
            if color.is_some() || self.attr(&LocalName::from("noshade")).is_some() {
                match size.map_or(1.0, |n| n as f32 / 2.0) {
                    side if side < 1.0 => push_css("height:auto;border-top-width:1px;border-top-style:solid"),
                    side => push_css(&format!("height:auto;border-width:{side}px;border-style:solid;border-radius:10000px")),
                }
            } else if let Some(n) = size {
                push_css(&format!("height:{n}px"));
            }
            if let Some(color) = color {
                push_color(color);
            }
        }

        // Gecko: HTMLFontElement::MapAttributesIntoRule (face, size, color). In quirks mode a color also
        // overrides the one of the link's underline. The viewer paints that, but it shows in the computed
        // text-decoration-line, which is then the empty string.
        if is_html && *tag == local_name!("font") {
            if let Some(families) = self.attr(&local_name!("face")).and_then(crate::cssom::parse_font_families) {
                push(PropertyDeclaration::FontFamily(families));
            }
            if let Some(size) = self.attr(&local_name!("size")).and_then(mrt_dom::parse_legacy_font_size) {
                push(PropertyDeclaration::FontSize(style::values::specified::FontSize::from_html_size(size)));
            }
            if let Some(color) = self.attr(&local_name!("color")).and_then(crate::color_attribute::parse) {
                push_color(color);
                if quirks == QuirksMode::Quirks {
                    push(PropertyDeclaration::TextDecorationLine(style::values::specified::TextDecorationLine::COLOR_OVERRIDE));
                }
            }
        }

        // Gecko: HTMLTableCellElement::WalkContentStyleRules and HTMLTableElement::BuildInheritedAttributes: a
        // cell takes its padding from the `cellpadding` of its table (the cell's parent is a row, whose
        // parent is the table or a row group).
        if *tag == local_name!("td") || *tag == local_name!("th") {
            let is = |h: &H<'_>, n: LocalName| h.has_tag(&n);
            let row = self.with(self.node().parent).filter(|r| is(r, local_name!("tr")));
            let table = row.and_then(|r| self.with(r.node().parent)).and_then(|g| {
                if is(&g, local_name!("table")) {
                    Some(g)
                } else if is(&g, local_name!("thead")) || is(&g, local_name!("tbody")) || is(&g, local_name!("tfoot")) {
                    self.with(g.node().parent).filter(|t| is(t, local_name!("table")))
                } else {
                    None
                }
            });
            if let Some(n) = table.and_then(|t| t.attr(&local_name!("cellpadding"))).and_then(html_uint) {
                push_css(&format!("padding:{n}px"));
            }
        }

        // Intern the block by its CSS text (Gecko: AttributeStyles::UniqueMappedAttributes). Stylo
        // compares hint blocks by pointer, so a fresh block per element would give every such element
        // its own rule node and keep it out of the style sharing cache.
        let combined = combined.into_inner();
        if combined.is_empty() {
            return;
        }
        let mut key = String::new();
        let _ = combined.to_css(&mut key);
        let block = self
            .t()
            .pres_hint_blocks
            .lock()
            .unwrap()
            .entry(key)
            .or_insert_with(|| Arc::new(self.t().guard.wrap(combined)))
            .clone();
        hints.push(ApplicableDeclarationBlock::from_declarations(block, CascadeLevel::new(style::rule_tree::CascadeOrigin::PresHints), LayerOrder::root()));
    }

    /// The value of an attribute, for CSS `attr()`. Attributes in a namespace are not kept apart in the
    /// arena (the parser gives them prefixed names), so only the null namespace is found.
    fn get_attr(&self, attr: &style::LocalName, namespace: &style::Namespace) -> Option<String> {
        if !namespace.is_empty() {
            return None;
        }
        self.attr(&LocalName::from(&**attr)).map(str::to_owned)
    }

    fn local_name(&self) -> &LocalName {
        self.name_atom(self.node().name)
    }
    fn namespace(&self) -> &Namespace {
        &self.t().ns_atoms[self.node().ns as usize]
    }
    fn query_container_size(&self, _display: &style::values::specified::Display) -> euclid::default::Size2D<Option<app_units::Au>> {
        // Container queries are off for now: no sizes known.
        Default::default()
    }
    fn each_custom_state<F: FnMut(&AtomIdent)>(&self, mut callback: F) {
        for name in self.t().dom.custom_states(self.id) {
            callback(&AtomIdent::from(&**name));
        }
    }
    fn has_selector_flags(&self, flags: ElementSelectorFlags) -> bool {
        self.selector_flags_now().contains(flags)
    }
    fn relative_selector_search_direction(&self) -> ElementSelectorFlags {
        let flags = self.selector_flags_now();
        for dir in [
            ElementSelectorFlags::RELATIVE_SELECTOR_SEARCH_DIRECTION_ANCESTOR_SIBLING,
            ElementSelectorFlags::RELATIVE_SELECTOR_SEARCH_DIRECTION_ANCESTOR,
            ElementSelectorFlags::RELATIVE_SELECTOR_SEARCH_DIRECTION_SIBLING,
        ] {
            if flags.contains(dir) {
                return dir;
            }
        }
        ElementSelectorFlags::empty()
    }
}

#[allow(dead_code)]
fn _unused(_: &ComputedValues, _: VisitedHandlingMode) {}

/// `case_sensitivity.eq_atom` of an attribute's text and an atom, without interning the text (an
/// atom of the servo build is its string): querySelectorAll tests every element's classes, and an
/// atom for each took a lock and a hash (task 9caa0).
fn eq_text(case_sensitivity: CaseSensitivity, text: &str, atom: &Atom) -> bool {
    match case_sensitivity {
        CaseSensitivity::CaseSensitive => text == &**atom,
        CaseSensitivity::AsciiCaseInsensitive => text.eq_ignore_ascii_case(atom),
    }
}
