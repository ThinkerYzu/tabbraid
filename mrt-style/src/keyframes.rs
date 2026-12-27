//! The keyframes of CSS animations, for `KeyframeEffect.getKeyframes()`, the animated styles of a
//! view transition's pseudo-elements (tab-hibernation B612, 676e794f), and the values of
//! `Element.animate()` animations for `getComputedStyle` (B640, ae4415d6).
//!
//! Stylo's animation engine (animations.rs) runs the animations of elements, `::before` and `::after`,
//! and keeps computed values only. The `::view-transition-*` pseudo-elements are not in it: bridge.js
//! runs their animations and tells how far each is (`Dom::view_transitions`), and their values at that
//! progress are computed here, when a style is asked for. So are those of a script's animations of
//! any element: prelude.js runs them, and gives how far each is with the read.

use crate::{computed, StyleDom, Tree, TreeScope, UA_LOCK};
use mrt_dom::{CapturedElement, NodeId, PseudoAnimation};
use style::animation::AnimationSetKey;
use style::properties::animated_properties::{AnimationValue, AnimationValueMap};
use style::properties::longhands::animation_composition::computed_value::single_value::T as AnimationComposition;
use style::properties::{ComputedValues, Importance, LonghandId, OwnedPropertyDeclarationId, PropertyDeclaration, PropertyDeclarationBlock, PropertyDeclarationId, PropertyDeclarationIdSet};
use style::rule_tree::{CascadeLevel, CascadeOrigin};
use style::selector_parser::PseudoElement;
use style::servo_arc::Arc as ServoArc;
use style::shared_lock::{SharedRwLockReadGuard, StylesheetGuards};
use style::stylesheets::keyframes_rule::{KeyframesAnimation, KeyframesStep, KeyframesStepValue};
use style::stylesheets::layer_rule::LayerOrder;
use style::values::animated::{Animate, Procedure};
use style::values::computed::TimingFunction;
use style::values::generics::easing::BeforeFlag;
use style_traits::ToCss;

/// The start of the name of the animation that a transition gives a `::view-transition-group()`; the
/// element's `view-transition-name` follows.
pub(crate) const GROUP_ANIMATION_PREFIX: &str = "-ua-view-transition-group-anim-";

/// One keyframe as `getKeyframes()` gives it.
#[derive(Debug, PartialEq)]
pub struct KeyframeInfo {
    pub offset: f64,
    pub easing: String,
    /// "auto" when the keyframe gives none.
    pub composite: &'static str,
    /// Each property by its CSS name, in Gecko's order.
    pub values: Vec<(String, String)>,
}

/// A keyframe, with its physical longhands and custom properties. One without a declaration has the
/// element's value without its animations.
struct Keyframe {
    offset: f64,
    timing: TimingFunction,
    /// None is the animation's own (`auto`).
    composite: Option<AnimationComposition>,
    values: Vec<(OwnedPropertyDeclarationId, Option<PropertyDeclaration>)>,
}

impl Keyframe {
    fn has(&self, property: PropertyDeclarationId) -> bool {
        self.values.iter().any(|(id, _)| id.as_borrowed() == property)
    }

    /// Adds `property`'s declaration, unless the keyframe has one.
    fn add(&mut self, property: PropertyDeclarationId, declaration: Option<PropertyDeclaration>) {
        if !self.has(property) {
            self.values.push((property.to_owned(), declaration));
        }
    }
}

/// Whether a keyframe can animate `property`.
// Gecko: is_not_animatable in Servo_StyleSet_GetKeyframesForName
fn is_animated(property: PropertyDeclarationId) -> bool {
    property.is_animatable() && property != PropertyDeclarationId::Longhand(LonghandId::Display)
}

/// The keyframes of an `@keyframes` rule for an element of style `style`, whose
/// `animation-timing-function` for it is `timing`.
// Gecko: servo/ports/geckolib/glue.rs Servo_StyleSet_GetKeyframesForName, but a keyframe made for the
// properties that the first or the last one lacks replaces what is under it, as in Firefox 162
// NOT PORTED: keyframes at a place of a named timeline range (no scroll or view timelines here)
fn keyframes_of_rule(animation: &KeyframesAnimation, style: &ComputedValues, timing: &TimingFunction, guard: &SharedRwLockReadGuard) -> Vec<Keyframe> {
    let writing_mode = style.writing_mode;
    let mut animated = PropertyDeclarationIdSet::default();
    for property in animation.properties_changed.iter() {
        animated.insert(property.to_physical(writing_mode));
    }
    let of_step = |step: &KeyframesStep| {
        let own = step.get_animation_timing_function(guard).map(|t| t.to_computed_value_without_context());
        (own.unwrap_or_else(|| timing.clone()), step.get_animation_composition(guard))
    };
    let mut keyframes: Vec<Keyframe> = Vec::new();
    // Backwards, so that a later rule for the same place wins
    let mut set_here = PropertyDeclarationIdSet::default();
    let mut at = -1.0;
    for step in animation.steps.iter().rev() {
        let offset = step.start_offset.percentage.0 as f64;
        if offset != at {
            set_here = PropertyDeclarationIdSet::default();
            at = offset;
        }
        let KeyframesStepValue::Declarations { block } = &step.value else {
            // (no keyframe at 0% or 100%)
            let values = animated.iter().map(|property| (property.to_owned(), None)).collect();
            keyframes.insert(0, Keyframe { offset, timing: timing.clone(), composite: Some(AnimationComposition::Replace), values });
            continue;
        };
        let (own_timing, composite) = of_step(step);
        let same = keyframes.iter().take_while(|k| k.offset == offset).position(|k| k.timing == own_timing && k.composite == composite);
        let index = same.unwrap_or_else(|| {
            keyframes.insert(0, Keyframe { offset, timing: own_timing, composite, values: Vec::new() });
            0
        });
        for declaration in block.read_with(guard).normal_declaration_iter().rev() {
            let property = declaration.id().to_physical(writing_mode);
            if is_animated(property) && !set_here.contains(property) {
                keyframes[index].add(property, Some(declaration.to_physical(writing_mode)));
                set_here.insert(property);
            }
        }
    }
    for offset in [0.0, 1.0] {
        fill_missing(&mut keyframes, offset, &animated, timing);
    }
    keyframes
}

/// Gives the properties in `animated` that no keyframe at `offset` (0 or 1) has a keyframe there.
// Gecko: fill_in_missing_keyframe_values, Gecko_GetOrCreateInitialKeyframe, Gecko_GetOrCreateFinalKeyframe
fn fill_missing(keyframes: &mut Vec<Keyframe>, offset: f64, animated: &PropertyDeclarationIdSet, timing: &TimingFunction) {
    let missing: Vec<_> = animated.iter().filter(|&p| !keyframes.iter().any(|k| k.offset == offset && k.has(p))).map(|p| p.to_owned()).collect();
    if missing.is_empty() {
        return;
    }
    let plain = |k: &Keyframe| k.offset == offset && k.timing == *timing && matches!(k.composite, None | Some(AnimationComposition::Replace));
    let index = keyframes.iter().position(plain).unwrap_or_else(|| {
        let index = keyframes.iter().rposition(|k| k.offset <= offset).map_or(0, |i| i + 1);
        keyframes.insert(index, Keyframe { offset, timing: timing.clone(), composite: Some(AnimationComposition::Replace), values: Vec::new() });
        index
    });
    keyframes[index].values.extend(missing.into_iter().map(|property| (property, None)));
}

impl Tree {
    /// The declarations in `css` that a keyframe can have, by physical property, the last one of each.
    fn keyframe_declarations(&self, css: &str, style: &ComputedValues) -> Vec<(OwnedPropertyDeclarationId, Option<PropertyDeclaration>)> {
        let block = style::properties::parse_style_attribute(css, &self.url_data, None, crate::quirks_of(0), style::stylesheets::CssRuleType::Style);
        let mut values: Vec<(OwnedPropertyDeclarationId, Option<PropertyDeclaration>)> = Vec::new();
        for declaration in block.normal_declaration_iter() {
            let property = declaration.id().to_physical(style.writing_mode);
            if is_animated(property) {
                values.retain(|(id, _)| id.as_borrowed() != property);
                values.push((property.to_owned(), Some(declaration.to_physical(style.writing_mode))));
            }
        }
        values
    }

    /// The keyframes that a transition gives the group of `captured`: from the old element's place, size
    /// and backdrop filter to those of the group's style.
    // Gecko: ViewTransition.cpp BuildGroupKeyframes, ViewTransition::GetGroupKeyframes
    fn group_keyframes(&self, captured: &CapturedElement, style: &ComputedValues, timing: &TimingFunction) -> Vec<Keyframe> {
        let old = self.keyframe_declarations(&captured.old_style, style);
        let animated = [LonghandId::Transform, LonghandId::Width, LonghandId::Height, LonghandId::BackdropFilter];
        let from: Vec<_> = animated.iter().filter_map(|&l| old.iter().find(|(id, _)| id.as_borrowed() == PropertyDeclarationId::Longhand(l)).cloned()).collect();
        let to = from.iter().map(|(id, _)| (id.clone(), None)).collect();
        [(0.0, from), (1.0, to)].map(|(offset, values)| Keyframe { offset, timing: timing.clone(), composite: None, values }).into()
    }

    /// The keyframes of a script's animation.
    fn script_keyframes(&self, animation: &PseudoAnimation, style: &ComputedValues) -> Vec<Keyframe> {
        let timing = |easing: &str| {
            let css = format!("animation-timing-function: {easing}");
            let block = style::properties::parse_style_attribute(&css, &self.url_data, None, crate::quirks_of(0), style::stylesheets::CssRuleType::Style);
            match block.declarations().first() {
                Some(PropertyDeclaration::AnimationTimingFunction(value)) => value.0[0].to_computed_value_without_context(),
                _ => TimingFunction::Keyword(style::values::generics::easing::TimingKeyword::Linear),
            }
        };
        let mut keyframes: Vec<Keyframe> = animation.keyframes.iter().map(|k| Keyframe {
            offset: k.offset,
            timing: timing(&k.easing),
            composite: composition(&k.composite),
            values: self.keyframe_declarations(&k.css, style),
        }).collect();
        let mut animated = PropertyDeclarationIdSet::default();
        for (property, _) in keyframes.iter().flat_map(|k| &k.values) {
            animated.insert(property.as_borrowed());
        }
        for offset in [0.0, 1.0] {
            fill_missing(&mut keyframes, offset, &animated, &timing("linear"));
        }
        keyframes
    }
}

/// A `composite` of Web Animations; None for `auto`.
fn composition(text: &str) -> Option<AnimationComposition> {
    match text {
        "replace" => Some(AnimationComposition::Replace),
        "add" => Some(AnimationComposition::Add),
        "accumulate" => Some(AnimationComposition::Accumulate),
        _ => None,
    }
}

/// The value at `progress` of a property whose keyframes have `values`: offset, easing and value, by offset.
// Gecko: KeyframeEffect::ComposeStyle's choice of a segment, Servo_AnimationCompose
fn value_at(values: &[(f64, &TimingFunction, AnimationValue)], progress: f64) -> Option<AnimationValue> {
    let last = values.len().checked_sub(2)?;
    let from = values[..=last].iter().rposition(|(offset, ..)| *offset <= progress).unwrap_or(0);
    let ((start, timing, a), (end, _, b)) = (&values[from], &values[from + 1]);
    if start == end {
        return Some(if progress < *start { a.clone() } else { b.clone() });
    }
    // (the epsilon is of Gecko's ComputedTimingFunction::GetPortion)
    let progress = timing.calculate_output((progress - start) / (end - start), BeforeFlag::Unset, 1e-7);
    Some(a.animate(b, Procedure::Interpolate { progress }).unwrap_or_else(|()| if progress < 0.5 { a.clone() } else { b.clone() }))
}

impl StyleDom {
    /// `getKeyframes()` of the CSS animation called `name` on an element, or on its pseudo-element
    /// `pseudo`. None when its style names no such animation, or there are no such keyframes.
    // Gecko: KeyframeEffect::GetKeyframes
    pub fn css_animation_keyframes(&self, id: NodeId, pseudo: Option<PseudoElement>, name: &str) -> Option<Vec<KeyframeInfo>> {
        let style = match &pseudo {
            Some(pseudo) => self.pseudo_style_without_animations(id, pseudo)?,
            None => self.style_without_animations(id)?,
        };
        let keyframes = self.keyframes_named(id, pseudo.as_ref(), &style, name)?.0;
        let text = |(property, declaration): &(OwnedPropertyDeclarationId, Option<PropertyDeclaration>)| {
            let id = property.as_borrowed();
            let mut out = String::new();
            match declaration {
                // (variables have their values in it)
                Some(declaration) => {
                    let block = PropertyDeclarationBlock::with_one(declaration.clone(), Importance::Normal);
                    let _ = block.single_value_to_css(&computed::lookup_property(&id.name())?, &mut out, Some(&style), &self.stylist);
                }
                None => {
                    let _ = AnimationValue::from_computed_values(id, &style)?.uncompute().to_css(&mut out);
                }
            }
            Some((id.name().to_string(), out))
        };
        Some(keyframes.iter().map(|k| KeyframeInfo {
            offset: k.offset,
            easing: k.timing.to_css_string(),
            composite: match k.composite {
                None => "auto",
                Some(AnimationComposition::Replace) => "replace",
                Some(AnimationComposition::Add) => "add",
                Some(AnimationComposition::Accumulate) => "accumulate",
            },
            values: k.values.iter().filter_map(text).collect(),
        }).collect())
    }

    /// The keyframes of the CSS animation called `name` in `style`, which is `id`'s or its
    /// pseudo-element's, and the composition of those that give none.
    fn keyframes_named(&self, id: NodeId, pseudo: Option<&PseudoElement>, style: &ComputedValues, name: &str) -> Option<(Vec<Keyframe>, AnimationComposition)> {
        let ui = style.get_ui();
        let index = ui.animation_name_iter().enumerate().filter(|(_, n)| n.as_atom().is_some_and(|n| **n == *name)).map(|(i, _)| i).last()?;
        let (timing, composite) = (ui.animation_timing_function_mod(index), ui.animation_composition_mod(index));
        if let (Some(PseudoElement::ViewTransitionGroup(_)), Some(captured)) = (pseudo, name.strip_prefix(GROUP_ANIMATION_PREFIX)) {
            let transition = self.tree.dom.view_transitions.get(&id)?;
            let captured = transition.captured.iter().find(|c| *c.name == *captured && c.old && c.new)?;
            return Some((self.tree.group_keyframes(captured, style, &timing), composite));
        }
        let _scope = TreeScope::enter(&self.tree);
        let rule = self.stylist.lookup_keyframes(&style::Atom::from(name), self.tree.handle(id))?;
        // (the browser's own rules and the page's have different locks)
        let (author, own) = (self.tree.guard.read(), UA_LOCK.read());
        let is_own = rule.steps.iter().any(|step| matches!(&step.value, KeyframesStepValue::Declarations { block } if block.is_read_with(&own)));
        Some((keyframes_of_rule(rule, style, &timing, if is_own { &own } else { &author }), composite))
    }

    /// `style`, which is that of `pseudo` of the root element `root` and inherits from `parent`, with the
    /// values of the animations that bridge.js runs on it.
    // Gecko: the EffectCompositor's animation rule of the pseudo-element
    pub(crate) fn animated_pseudo_style(&self, root: NodeId, pseudo: &PseudoElement, parent: &ComputedValues, style: ServoArc<ComputedValues>) -> ServoArc<ComputedValues> {
        let Some(transition) = self.tree.dom.view_transitions.get(&root) else { return style };
        let is_on_it = |a: &&PseudoAnimation| PseudoElement::parse_for_computed_style(&a.pseudo).is_some_and(|animated| pseudo.matches(&animated));
        let animations: Vec<_> = transition.animations.iter().filter(is_on_it).collect();
        if animations.is_empty() {
            return style;
        }
        // The keyframes are of the style that it has while nothing around it is animated either, as in Firefox
        let Some((base, base_parent, _)) = self.lazy_pseudo_style(root, pseudo, false) else { return style };
        let mut values = AnimationValueMap::default();
        for animation in animations {
            let (keyframes, composite) = match animation.name.as_deref() {
                Some(name) => match self.keyframes_named(root, Some(pseudo), &base, name) {
                    Some(found) => found,
                    None => continue,
                },
                None => (self.tree.script_keyframes(animation, &base), composition(&animation.composite).unwrap_or(AnimationComposition::Replace)),
            };
            self.add_animation_values(root, Some((pseudo, &base_parent)), &base, &keyframes, composite, animation.progress, &mut values);
        }
        if values.is_empty() {
            return style;
        }
        self.with_animation_rule(root, Some((pseudo, parent)), &style, CascadeOrigin::Animations, &PropertyDeclarationBlock::from_animation_value_map(&values))
    }

    /// `style`, that of an element or of its pseudo-element, with the values of the script's `animations`
    /// on it, the last one on top. They are over its CSS animations and transitions.
    // Gecko: EffectCompositor::GetServoAnimationRule, for both levels
    pub fn script_animated_style(&self, id: NodeId, pseudo: Option<&PseudoElement>, style: ServoArc<ComputedValues>, animations: &[PseudoAnimation]) -> Option<ServoArc<ComputedValues>> {
        let parent = if pseudo.is_some() { Some(self.style_for_query(id)?) } else { None };
        let pseudo_and_parent = pseudo.zip(parent.as_deref());
        let base = self.without_animations(id, pseudo, style.clone())?;
        let (mut values, transitions) = {
            let key = AnimationSetKey { node: style::dom::OpaqueNode(id as usize), pseudo_element: pseudo.cloned() };
            let (animations, now) = (&self.sheet_cache.animations, self.sheet_cache.animation_time);
            let values = animations.sets.read().get(&key).and_then(|set| set.get_value_map_for_active_animations(now));
            (values.unwrap_or_default(), animations.get_transition_declarations(&key, now, &self.tree.guard))
        };
        for animation in animations {
            let keyframes = self.tree.script_keyframes(animation, &base);
            let composite = composition(&animation.composite).unwrap_or(AnimationComposition::Replace);
            self.add_animation_values(id, pseudo_and_parent, &base, &keyframes, composite, animation.progress, &mut values);
        }
        if values.is_empty() {
            return Some(style);
        }
        let mut animated = self.with_animation_rule(id, pseudo_and_parent, &style, CascadeOrigin::Animations, &PropertyDeclarationBlock::from_animation_value_map(&values));
        // The transitions' level is above, but a property that an animation has too is the animation's
        if let Some(transitions) = transitions {
            let mut others = PropertyDeclarationBlock::new();
            for declaration in transitions.read_with(&self.tree.guard.read()).normal_declaration_iter() {
                if !values.contains_key(&declaration.id().to_owned()) {
                    others.push(declaration.clone(), Importance::Normal);
                }
            }
            animated = self.with_animation_rule(id, pseudo_and_parent, &animated, CascadeOrigin::Transitions, &others);
        }
        Some(animated)
    }

    /// Puts the values of one animation at `progress` in `values`, which has those of the animations
    /// under it.
    fn add_animation_values(&self, id: NodeId, pseudo: Option<(&PseudoElement, &ComputedValues)>, style: &ServoArc<ComputedValues>, keyframes: &[Keyframe], composite: AnimationComposition, progress: f64, values: &mut AnimationValueMap) {
        // Each keyframe's values are read from the style that its declarations give
        let styles: Vec<_> = keyframes.iter().map(|k| {
            let mut block = PropertyDeclarationBlock::new();
            for declaration in k.values.iter().filter_map(|(_, declaration)| declaration.as_ref()) {
                block.push(declaration.clone(), Importance::Normal);
            }
            if block.is_empty() { style.clone() } else { self.with_animation_rule(id, pseudo, style, CascadeOrigin::Animations, &block) }
        }).collect();
        let mut animated = PropertyDeclarationIdSet::default();
        for (property, _) in keyframes.iter().flat_map(|k| &k.values) {
            animated.insert(property.as_borrowed());
        }
        for property in animated.iter() {
            let under = values.get(&property.to_owned()).cloned().or_else(|| AnimationValue::from_computed_values(property, style));
            let of_property: Vec<_> = keyframes.iter().zip(&styles).filter_map(|(k, keyframe_style)| {
                let (_, declaration) = k.values.iter().find(|(id, _)| id.as_borrowed() == property)?;
                let value = match declaration {
                    Some(_) => AnimationValue::from_computed_values(property, keyframe_style)?,
                    None => AnimationValue::from_computed_values(property, style)?,
                };
                let procedure = match k.composite.unwrap_or(composite) {
                    AnimationComposition::Replace => None,
                    AnimationComposition::Add => Some(Procedure::Add),
                    AnimationComposition::Accumulate => Some(Procedure::Accumulate { count: 1 }),
                };
                let value = match (procedure, &under) {
                    (Some(procedure), Some(under)) => under.animate(&value, procedure).unwrap_or(value),
                    _ => value,
                };
                Some((k.offset, &k.timing, value))
            }).collect();
            if let Some(value) = value_at(&of_property, progress) {
                values.insert(property.to_owned(), value);
            }
        }
    }

    /// The style of an element, or of the pseudo-element given with the style that it inherits from,
    /// cascaded again with only `block` at the level of `origin`, the animations or the transitions.
    fn with_animation_rule(&self, id: NodeId, pseudo: Option<(&PseudoElement, &ComputedValues)>, style: &ServoArc<ComputedValues>, origin: CascadeOrigin, block: &PropertyDeclarationBlock) -> ServoArc<ComputedValues> {
        let block = ServoArc::new(self.tree.guard.wrap(block.clone()));
        let rules = {
            let guards = StylesheetGuards { author: &self.tree.guard.read(), ua_or_user: &UA_LOCK.read() };
            let mut important_changed = false;
            self.stylist.rule_tree().update_rule_at_level(CascadeLevel::new(origin), LayerOrder::root(), Some(block.borrow_arc()), style.rules(), &guards, &mut important_changed)
        };
        rules.map_or_else(|| style.clone(), |rules| self.cascade_again(id, pseudo, style, rules))
    }
}
