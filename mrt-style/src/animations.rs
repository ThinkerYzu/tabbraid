//! The document's CSS animations and transitions on its animation timeline (tab-hibernation B81,
//! ca52c).
//!
//! Stylo's Servo animation engine does the work: during a restyle it starts, updates and cancels
//! each element's animations and transitions in the document's `DocumentAnimationSet`, and the
//! element's animation and transition rules (traits.rs) give their values at the timeline's time.
//! What Servo's script thread adds is here (servo/components/script/animations.rs): the timeline
//! moves at each refresh tick (`set_animation_time`), which starts the pending animations, iterates
//! and finishes the running ones and marks their elements for a restyle; after a restyle
//! (`finish_animations`) an element no longer in the document loses its animations, and the
//! canceled and new ones are reported. Each change of state is an event, kept until the runtime
//! takes them (`take_animation_events`) and dispatches them at its next tick.
//!
//! Gecko keeps an element's animations on the element (EffectSet), so they outlive its style data:
//! the set is in the sheet cache, which outlives dropped style data too. An element moved with
//! `moveBefore` is still connected when the next flush ends, so it keeps them.

use crate::StyleDom;
use mrt_dom::NodeId;
use style::animation::{AnimationSetKey, AnimationState, ElementAnimationSet, KeyframesIterationState};
use style::invalidation::element::restyle_hints::RestyleHint;
use style::properties::animated_properties::AnimationValue;
use style::selector_parser::PseudoElement;

/// An animation or transition event for the runtime to dispatch.
pub struct AnimationEvent {
    pub node: NodeId,
    /// "", "::before" or "::after".
    pub pseudo: &'static str,
    /// The event type: transitionrun, transitionstart, transitionend, transitioncancel,
    /// animationstart, animationiteration, animationend or animationcancel.
    pub kind: &'static str,
    /// The animation's name, or the transition's property.
    pub name: String,
    /// The event's elapsedTime, in seconds.
    pub elapsed: f64,
}

/// One of an element's animations or transitions, as `getAnimations()` reports it.
pub struct AnimationInfo {
    /// Which one it is (Stylo's `Animation::number`, `Transition::number`).
    pub number: u64,
    pub node: NodeId,
    pub pseudo: &'static str,
    /// Whether it is a CSS animation (else a CSS transition).
    pub css_animation: bool,
    /// The animation's name, or the transition's property.
    pub name: String,
    /// Its start time and current time on the timeline, in milliseconds.
    pub start_time: f64,
    pub current_time: f64,
    /// "running", "paused" or "finished".
    pub play_state: &'static str,
    /// The longhands it animates.
    pub properties: Vec<String>,
    /// A transition's start and end value, as its two keyframes have them.
    pub transition_values: Option<[String; 2]>,
}

/// `value` as `getKeyframes()` gives it (Gecko's Servo_AnimationValue_Uncompute).
fn keyframe_text(value: &AnimationValue) -> String {
    let mut out = String::new();
    let _ = value.uncompute().to_css(&mut out);
    out
}

/// `playState` of an animation or transition in this state; an idle or canceled one is in no list.
fn play_state(state: &AnimationState) -> &'static str {
    match state {
        AnimationState::Paused(_) => "paused",
        AnimationState::Finished => "finished",
        AnimationState::Canceled | AnimationState::Idle { .. } => "idle",
        AnimationState::Pending | AnimationState::Running => "running",
    }
}

fn pseudo_name(key: &AnimationSetKey) -> &'static str {
    match key.pseudo_element {
        Some(PseudoElement::Before) => "::before",
        Some(PseudoElement::After) => "::after",
        _ => "",
    }
}

fn iteration_of(state: &KeyframesIterationState) -> f64 {
    match *state {
        KeyframesIterationState::Finite(current, _) | KeyframesIterationState::Infinite(current) => current,
    }
}

/// Servo's add_animation_event: the elapsedTime of an animation event (seconds, no -0).
fn animation_elapsed(animation: &style::animation::Animation, kind: &str, now: f64) -> f64 {
    let iteration = iteration_of(&animation.iteration_state);
    let active = match animation.iteration_state {
        KeyframesIterationState::Finite(_, max) => max * animation.duration,
        KeyframesIterationState::Infinite(_) => f64::MAX,
    };
    let elapsed = match kind {
        "animationiteration" => iteration * animation.duration,
        "animationstart" => (-animation.delay).max(0.).min(active),
        "animationend" => active,
        _ => iteration * animation.duration + (now - animation.started_at).max(0.),
    };
    elapsed.abs()
}

/// Servo's add_transition_event: the elapsedTime of a transition event.
fn transition_elapsed(transition: &style::animation::Transition, kind: &str, now: f64) -> f64 {
    let duration = transition.property_animation.duration;
    let elapsed = match kind {
        "transitionrun" | "transitionstart" => duration.min((-transition.delay).max(0.)),
        "transitionend" => duration,
        _ => (now - transition.start_time).max(0.),
    };
    elapsed.abs()
}

impl StyleDom {
    fn animation_event(&mut self, key: &AnimationSetKey, kind: &'static str, name: String, elapsed: f64) {
        self.animation_events.push(AnimationEvent { node: key.node.0 as NodeId, pseudo: pseudo_name(key), kind, name, elapsed });
    }

    /// Move the timeline to `now` (seconds), as a refresh tick does (Servo's
    /// update_for_new_timeline_value): pending animations whose start time came start, running
    /// ones iterate and finish. The elements of every animation that was ticking are marked to be
    /// restyled at the next `resolve`, with their values at the new time.
    pub fn set_animation_time(&mut self, now: f64) {
        self.sheet_cache.animation_time = now;
        let animations = self.sheet_cache.animations.clone();
        let mut sets = animations.sets.write();
        let mut restyle = Vec::new();
        let mut keys: Vec<AnimationSetKey> = sets.keys().cloned().collect();
        keys.sort_by_key(|k| (k.node.0, pseudo_name(k)));
        for key in keys {
            let set: &mut ElementAnimationSet = sets.get_mut(&key).unwrap();
            if !set.needs_animation_ticks() {
                continue;
            }
            restyle.push(key.node.0 as NodeId);
            let mut events = Vec::new();
            for animation in set.animations.iter_mut() {
                if animation.state == AnimationState::Pending && animation.started_at <= now {
                    animation.state = AnimationState::Running;
                    events.push(("animationstart", animation.name.to_string(), animation_elapsed(animation, "animationstart", now)));
                }
            }
            for transition in set.transitions.iter_mut() {
                if transition.state == AnimationState::Pending && transition.start_time <= now {
                    transition.state = AnimationState::Running;
                    let name = transition.property_animation.property_id().name().to_string();
                    events.push(("transitionstart", name, transition_elapsed(transition, "transitionstart", now)));
                }
            }
            for animation in set.animations.iter_mut() {
                // an iteration the timeline crossed, or one a restyle moved to (a new negative
                // delay seeks the animation: update_from_other), once per tick, as Gecko's
                // CSSAnimation::QueueEvents compares the current iteration with the last tick's
                let id = (key.clone(), animation.name.to_string());
                let iterated = animation.iterate_if_necessary(now);
                let current = iteration_of(&animation.iteration_state);
                let last = self.animation_iterations.insert(id, current);
                if iterated || (animation.state == AnimationState::Running && last.is_some_and(|l| current > l) && !animation.has_ended(now)) {
                    events.push(("animationiteration", animation.name.to_string(), animation_elapsed(animation, "animationiteration", now)));
                }
            }
            for animation in set.animations.iter_mut() {
                if animation.state == AnimationState::Running && animation.has_ended(now) {
                    animation.state = AnimationState::Finished;
                    events.push(("animationend", animation.name.to_string(), animation_elapsed(animation, "animationend", now)));
                }
            }
            for transition in set.transitions.iter_mut() {
                if transition.state == AnimationState::Running && transition.has_ended(now) {
                    transition.state = AnimationState::Finished;
                    let name = transition.property_animation.property_id().name().to_string();
                    events.push(("transitionend", name, transition_elapsed(transition, "transitionend", now)));
                }
            }
            for (kind, name, elapsed) in events {
                self.animation_event(&key, kind, name, elapsed);
            }
        }
        drop(sets);
        restyle.dedup();
        for node in restyle {
            self.restyle_for_animation(node);
        }
    }

    /// Mark `node` for a restyle with its rules matched again (which reads its animation and
    /// transition rules at the timeline's time), as Servo's script marks an animating node dirty.
    fn restyle_for_animation(&self, node: NodeId) {
        let dom = &self.tree.dom;
        if !dom.is_connected_to(node, self.tree.doc) {
            return;
        }
        let Some(slot) = self.tree.slot(node).filter(|s| s.has_data()) else { return };
        slot.data.borrow_mut().hint.insert(RestyleHint::RESTYLE_SELF);
        self.note_dirty_ancestors(node);
    }

    /// After a `resolve` (Servo's do_post_reflow_update): the animations of an element that is
    /// no longer rendered in the document (removed, `display: none` or in such a subtree) are
    /// canceled, as Gecko's are (Servo's layout cancels them there);
    /// canceled ones are reported and dropped (one that script canceled stays, idle), new transitions
    /// reported (`transitionrun`).
    pub fn finish_animations(&mut self) {
        let now = self.sheet_cache.animation_time;
        let animations = self.sheet_cache.animations.clone();
        let mut sets = animations.sets.write();
        let mut keys: Vec<AnimationSetKey> = sets.keys().cloned().collect();
        keys.sort_by_key(|k| (k.node.0, pseudo_name(k)));
        for key in keys {
            let node = key.node.0 as NodeId;
            let styled = self.tree.dom.is_connected_to(node, self.tree.doc)
                && self.computed(node).is_some_and(|style| !style.get_box().clone_display().is_none());
            let set = sets.get_mut(&key).unwrap();
            if !styled {
                set.cancel_all_animations();
            }
            let mut events = Vec::new();
            for transition in &set.transitions {
                if transition.state == AnimationState::Canceled {
                    let name = transition.property_animation.property_id().name().to_string();
                    events.push(("transitioncancel", name, transition_elapsed(transition, "transitioncancel", now)));
                }
            }
            for animation in &set.animations {
                if animation.state == AnimationState::Canceled {
                    events.push(("animationcancel", animation.name.to_string(), animation_elapsed(animation, "animationcancel", now)));
                }
            }
            set.clear_canceled_animations();
            // (one that script canceled stays: Animation::state)
            for animation in set.animations.iter_mut() {
                if let AnimationState::Idle { reported } = &mut animation.state {
                    if !std::mem::replace(reported, true) {
                        events.push(("animationcancel", animation.name.to_string(), animation_elapsed(animation, "animationcancel", now)));
                    }
                }
                animation.is_new = false;
            }
            for transition in set.transitions.iter_mut() {
                if transition.is_new {
                    transition.is_new = false;
                    let name = transition.property_animation.property_id().name().to_string();
                    events.push(("transitionrun", name, transition_elapsed(transition, "transitionrun", now)));
                }
            }
            if set.is_empty() {
                sets.remove(&key);
            }
            let names: Vec<String> = sets.get(&key).map(|set| set.animations.iter().map(|a| a.name.to_string()).collect()).unwrap_or_default();
            self.animation_iterations.retain(|(k, name), _| k != &key || names.contains(name));
            for (kind, name, elapsed) in events {
                self.animation_events.push(AnimationEvent { node, pseudo: pseudo_name(&key), kind, name, elapsed });
            }
        }
    }

    /// The events since the last call, in the order they happened.
    pub fn take_animation_events(&mut self) -> Vec<AnimationEvent> {
        std::mem::take(&mut self.animation_events)
    }

    /// Whether an animation or transition is pending or running: the refresh driver must tick.
    pub fn needs_animation_ticks(&self) -> bool {
        self.sheet_cache.animations.sets.read().values().any(|s| s.needs_animation_ticks())
    }

    /// Until when the refresh ticks may leave this document's animations unstyled: the timeline
    /// time (seconds) of the next start, iteration or end of a pending or running animation or
    /// transition; None when one of them animates a property that is not compositor-animatable,
    /// or when the next tick has bookkeeping to do whatever its time: an animation's events not
    /// looked at yet since a restyle started or sought it (a new negative delay changes its
    /// iteration without the timeline crossing one), or one already over.
    ///
    /// Gecko runs an animation of compositor-animatable properties only on the compositor and
    /// throttles its main-thread restyle at each tick (KeyframeEffect::CanThrottle), but still
    /// queues its events at the tick that crosses them (CSSAnimation::QueueEvents). Here the
    /// viewer's Firefox animates the copy itself, so a tick that crosses no event changes nothing a
    /// page can see without reading style or layout, and such a read brings the timeline to the
    /// tick's time first (mrt-js host.rs `flush_document`). The set is Gecko's
    /// nsCSSPropertyIDSet::CompositorAnimatables without background-color, whose compositor
    /// animation sits behind a pref.
    pub fn throttled_animations_until(&self) -> Option<f64> {
        const COMPOSITOR: [&str; 10] = [
            "opacity", "transform", "translate", "rotate", "scale",
            "offset-path", "offset-distance", "offset-rotate", "offset-anchor", "offset-position",
        ];
        let compositor = |name: &str| COMPOSITOR.contains(&name);
        // (Servo's AnimationState::needs_to_be_ticked, private to it)
        let ticking = |state: &AnimationState| matches!(state, AnimationState::Running | AnimationState::Pending);
        let sets = self.sheet_cache.animations.sets.read();
        let now = self.sheet_cache.animation_time;
        let mut until = f64::INFINITY;
        for (key, set) in sets.iter() {
            for a in set.animations.iter().filter(|a| ticking(&a.state)) {
                if !a.properties_changed.iter().all(|p| compositor(&p.name())) {
                    return None;
                }
                let seen = self.animation_iterations.get(&(key.clone(), a.name.to_string()));
                if seen != Some(&iteration_of(&a.iteration_state)) || a.has_ended(now) {
                    return None;
                }
                // pending: it starts at started_at; running: it iterates or ends by the end of the
                // current iteration (Animation::iterate_if_necessary, has_ended)
                until = until.min(if a.state == AnimationState::Pending { a.started_at } else { a.started_at + a.duration });
            }
            for t in set.transitions.iter().filter(|t| ticking(&t.state)) {
                if !compositor(&t.property_animation.property_id().name()) {
                    return None;
                }
                until = until.min(if t.state == AnimationState::Pending { t.start_time } else { t.start_time + t.property_animation.duration });
            }
        }
        Some(until)
    }

    /// The document's animations and transitions, for `getAnimations()`: by element in node
    /// order, its transitions first, then its animations in the order of `animation-name`, the
    /// element's own before its pseudo-elements'. Idle ones and finished ones without an effect are
    /// left out.
    pub fn animation_list(&self) -> Vec<AnimationInfo> {
        let now = self.sheet_cache.animation_time;
        let sets = self.sheet_cache.animations.sets.read();
        let mut keys: Vec<&AnimationSetKey> = sets.keys().collect();
        keys.sort_by_key(|k| (k.node.0, pseudo_name(k)));
        let mut out = Vec::new();
        for key in keys {
            let set = &sets[key];
            for t in &set.transitions {
                if t.state == AnimationState::Canceled {
                    continue;
                }
                let start = (t.start_time - t.delay) * 1000.0;
                out.push(AnimationInfo { number: t.number, node: key.node.0 as NodeId, pseudo: pseudo_name(key), css_animation: false,
                    name: t.property_animation.property_id().name().to_string(), start_time: start, current_time: now * 1000.0 - start,
                    play_state: play_state(&t.state), properties: vec![t.property_animation.property_id().name().to_string()],
                    transition_values: Some([&t.property_animation.from, &t.property_animation.to].map(keyframe_text)) });
            }
            for a in &set.animations {
                if matches!(a.state, AnimationState::Canceled | AnimationState::Idle { .. }) || a.is_finished_without_fill() {
                    continue;
                }
                let start = (a.started_at - a.delay - iteration_of(&a.iteration_state) * a.duration) * 1000.0;
                let current = match a.state {
                    AnimationState::Paused(p) => (a.delay + (iteration_of(&a.iteration_state) + p) * a.duration) * 1000.0,
                    _ => now * 1000.0 - start,
                };
                out.push(AnimationInfo { number: a.number, node: key.node.0 as NodeId, pseudo: pseudo_name(key), css_animation: true,
                    name: a.name.to_string(), start_time: start, current_time: current, play_state: play_state(&a.state),
                    properties: a.properties_changed.iter().map(|p| p.name().to_string()).collect(), transition_values: None });
            }
        }
        out
    }

    /// The computed value of `property` of an element, as `commitStyles()` writes it: a `transform` has
    /// its functions, where `getComputedStyle` gives their matrix. "" when nothing can animate it.
    // Gecko: Servo_AnimationValue_Uncompute, for Animation::CommitStyles
    pub fn committed_value(&self, id: NodeId, property: &str) -> String {
        let property = crate::computed::lookup_property(property);
        let value = property.as_ref().and_then(|p| p.as_shorthand().err()).zip(self.style_for_query(id));
        value.and_then(|(property, style)| AnimationValue::from_computed_values(property, &style)).map_or_else(String::new, |v| keyframe_text(&v))
    }

    /// `playState` of the CSS animation with this number on `node` or one of its pseudo-elements: "idle"
    /// when it was canceled or is gone. Also for a finished one that `animation_list` leaves out.
    pub fn animation_play_state(&self, node: NodeId, number: u64) -> &'static str {
        let sets = self.sheet_cache.animations.sets.read();
        let mut animations = sets.iter().filter(|(key, _)| key.node.0 as NodeId == node).flat_map(|(_, set)| &set.animations);
        animations.find(|a| a.number == number).map_or("idle", |a| play_state(&a.state))
    }

    /// `animation.cancel()` for the CSS animation or transition with this number on `node` or one of its
    /// pseudo-elements (Web Animations: it is canceled, its element restyled without it, an
    /// `animationcancel` or `transitioncancel` reported at the next `finish_animations`). Also for a
    /// finished one that `animation_list` leaves out. Nothing when it is gone.
    pub fn cancel_animation(&mut self, node: NodeId, number: u64) {
        let animations = self.sheet_cache.animations.clone();
        let mut sets = animations.sets.write();
        for (_, set) in sets.iter_mut().filter(|(key, _)| key.node.0 as NodeId == node) {
            set.cancel_animation_from_script(number);
            if let Some(t) = set.transitions.iter_mut().find(|t| t.number == number) {
                t.state = AnimationState::Canceled;
                set.dirty = true;
            }
        }
        drop(sets);
        self.restyle_for_animation(node);
    }
}
