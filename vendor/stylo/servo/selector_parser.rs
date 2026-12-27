/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

#![deny(missing_docs)]

//! Servo's selector parser.

use crate::attr::{AttrIdentifier, AttrValue};
use crate::computed_value_flags::ComputedValueFlags;
use crate::derives::*;
use crate::dom::{OpaqueNode, TElement, TNode};
use crate::invalidation::element::document_state::InvalidationMatchingData;
use crate::invalidation::element::element_wrapper::ElementSnapshot;
use crate::properties::longhands::display::computed_value::T as Display;
use crate::properties::{ComputedValues, PropertyFlags};
use crate::selector_parser::AttrValue as SelectorAttrValue;
use crate::selector_parser::{PseudoElementCascadeType, SelectorParser};
use crate::servo::shadow_parts::ShadowParts;
use crate::str::starts_with_ignore_ascii_case;
use crate::values::{serialize_atom_identifier, AtomIdent, AtomString, CustomIdent};
use crate::{Atom, CaseSensitivityExt, LocalName, Namespace, Prefix};
use cssparser::{
    match_ignore_ascii_case, CowRcStr, Parser as CssParser, ToCss, Token,
};
use dom::{DocumentState, ElementState};
use rustc_hash::FxHashMap;
use selectors::attr::{AttrSelectorOperation, CaseSensitivity, NamespaceConstraint};
use selectors::parser::SelectorParseErrorKind;
use std::fmt;
use std::ops::{Deref, DerefMut};
use style_traits::{ParseError, StyleParseErrorKind};

/// A pseudo-element, both public and private.
///
/// NB: If you add to this list, be sure to update `each_simple_pseudo_element` too.
#[derive(Clone, Debug, Eq, Hash, MallocSizeOf, PartialEq, ToShmem)]
#[allow(missing_docs)]
#[repr(u8)]
pub enum PseudoElement {
    // Eager pseudos. Keep these first, in the order of `EAGER_PSEUDOS`.
    After = 0,
    Before,
    Selection,
    // If/when :first-letter is added, update is_first_letter accordingly.

    // If/when ::first-letter or ::first-line are added, adjust our
    // property_restriction implementation to do property filtering for them.
    // Also, make sure the UA sheet has the !important rules some of the
    // APPLIES_TO_PLACEHOLDER properties expect!
    FirstLetter,

    // Non-eager pseudos.
    Backdrop,
    DetailsContent,
    Marker,
    // Parsed so that rules and selector APIs naming it are not dropped (mini runtime,
    // tab-hibernation B278). Layout never asks for its style.
    FirstLine,

    // Implemented pseudos. These pseudo elements are representing the
    // elements within an UA shadow DOM, and matching the elements with
    // their appropriate styles.
    ColorSwatch,
    FileSelectorButton,
    Placeholder,
    SliderFill,
    SliderThumb,
    SliderTrack,
    MozProgressBar,
    // Firefox's others with no argument, for style rules and getComputedStyle (mini runtime,
    // tab-hibernation B502). Layout never asks for their style.
    MozRangeTrack,
    MozRangeProgress,
    MozRangeThumb,
    MozMeterBar,
    Cue,
    TargetText,
    // Those with an argument, and `::-webkit-` names, for the same uses (mini runtime,
    // tab-hibernation B534). Layout never asks for their style either.
    Highlight(AtomIdent),
    ViewTransition,
    ViewTransitionGroup(PtNameAndClassSelector),
    ViewTransitionImagePair(PtNameAndClassSelector),
    ViewTransitionOld(PtNameAndClassSelector),
    ViewTransitionNew(PtNameAndClassSelector),
    WebkitScrollbar,
    /// `::-webkit-*` that Firefox does not know, by what follows the prefix. It parses, so that a
    /// list naming it is not dropped, and matches nothing.
    /// <https://github.com/whatwg/compat/issues/103>
    UnknownWebkit(AtomIdent),

    // Private, Servo-specific implemented pseudos. Only matchable in UA sheet.
    ServoTextControlInnerContainer,
    ServoTextControlInnerEditor,

    // Other Servo-specific pseudos.
    ServoAnonymousBox,
    ServoAnonymousTable,
    ServoAnonymousTableCell,
    ServoAnonymousTableRow,
    ServoTableGrid,
    ServoTableWrapper,
}

const LAST_PSEUDO: &PseudoElement = &PseudoElement::ServoTableWrapper;

/// The count of all pseudo-elements.
pub const PSEUDO_COUNT: usize = LAST_PSEUDO.index() + 1;

/// Which pseudo-element a computed style is for, without its argument. A page has tens of thousands of
/// computed styles, and an `Option` of this takes one byte in each, where a `PseudoElement` takes 16.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PseudoKind(std::num::NonZeroU8);

impl PseudoKind {
    /// Whether this is the kind of `pseudo`.
    #[inline]
    pub fn is(&self, pseudo: &PseudoElement) -> bool {
        *self == pseudo.kind()
    }

    /// Whether this is ::before or ::after.
    #[inline]
    pub fn is_before_or_after(&self) -> bool {
        self.is(&PseudoElement::Before) || self.is(&PseudoElement::After)
    }

    /// Whether this is ::marker.
    #[inline]
    pub fn is_marker(&self) -> bool {
        self.is(&PseudoElement::Marker)
    }
}

/// The empty name, which no identifier has, for the `*` that `::highlight()` and the view transition
/// pseudo-elements take. (Gecko writes `*` there, which an escaped `\*` is too.)
fn universal_name() -> AtomIdent {
    AtomIdent::default()
}

fn is_universal_name(name: &AtomIdent) -> bool {
    name.is_empty()
}

fn write_name<W: fmt::Write>(name: &AtomIdent, dest: &mut W) -> fmt::Result {
    if is_universal_name(name) {
        dest.write_char('*')
    } else {
        serialize_atom_identifier(&name.0, dest)
    }
}

/// The argument of the named view transition pseudo-elements, as Gecko's type of the same name: the
/// name, which is `*` when the selector gives none, then the classes.
///
/// <https://drafts.csswg.org/css-view-transitions-2/#typedef-pt-name-and-class-selector>
#[derive(Clone, Debug, Eq, Hash, MallocSizeOf, PartialEq, ToShmem)]
pub struct PtNameAndClassSelector(thin_vec::ThinVec<AtomIdent>);

impl PtNameAndClassSelector {
    /// The argument of a pseudo-element a running view transition has: its name and its classes.
    pub fn new(name: &str, classes: impl Iterator<Item = AtomIdent>) -> Self {
        Self(std::iter::once(AtomIdent::from(name)).chain(classes).collect())
    }

    /// The name; empty for `*`.
    pub fn name(&self) -> &AtomIdent {
        &self.0[0]
    }

    fn classes(&self) -> &[AtomIdent] {
        &self.0[1..]
    }

    /// Parses `[ '*' | <custom-ident> ]? [ '.' <custom-ident> ]*`, not empty and with no white space
    /// inside. `getComputedStyle`'s argument (`for_cssom`) takes only a name.
    fn parse(input: &mut CssParser, for_cssom: bool) -> Result<Self, ParseError> {
        let name = input.try_parse(|input| {
            if !for_cssom && input.try_parse(|i| i.expect_delim('*')).is_ok() {
                return Ok(universal_name());
            }
            CustomIdent::parse(input, &[]).map(|name| AtomIdent::from(&*name.0))
        });
        if for_cssom {
            return name.map(|name| Self(thin_vec::thin_vec![name]));
        }
        if name.is_err() {
            input.skip_whitespace();
        }
        let mut classes = thin_vec::ThinVec::new();
        while let Ok(class) = input.try_parse(|input| {
            if !matches!(input.next_including_whitespace()?, Token::Delim('.')) {
                return Err(ParseError::unexpected_token());
            }
            if input.try_parse(|i| i.expect_whitespace().map(|_| ())).is_ok() {
                return Err(ParseError::unexpected_token());
            }
            CustomIdent::parse(input, &[]).map(|class| AtomIdent::from(&*class.0))
        }) {
            classes.push(class);
        }
        if name.is_err() && classes.is_empty() {
            return Err(ParseError::custom(StyleParseErrorKind::UnspecifiedError));
        }
        let mut all = thin_vec::thin_vec![name.unwrap_or_else(|_| universal_name())];
        all.append(&mut classes);
        Ok(Self(all))
    }
}

impl ToCss for PtNameAndClassSelector {
    fn to_css<W>(&self, dest: &mut W) -> fmt::Result
    where
        W: fmt::Write,
    {
        write_name(self.name(), dest)?;
        for class in self.classes() {
            dest.write_char('.')?;
            serialize_atom_identifier(&class.0, dest)?;
        }
        Ok(())
    }
}

impl ToCss for PseudoElement {
    fn to_css<W>(&self, dest: &mut W) -> fmt::Result
    where
        W: fmt::Write,
    {
        use self::PseudoElement::*;
        let (name, argument) = match *self {
            ViewTransitionGroup(ref argument) => ("::view-transition-group(", argument),
            ViewTransitionImagePair(ref argument) => ("::view-transition-image-pair(", argument),
            ViewTransitionOld(ref argument) => ("::view-transition-old(", argument),
            ViewTransitionNew(ref argument) => ("::view-transition-new(", argument),
            Highlight(ref name) => {
                dest.write_str("::highlight(")?;
                write_name(name, dest)?;
                return dest.write_char(')');
            },
            UnknownWebkit(ref name) => {
                dest.write_str("::-webkit-")?;
                return serialize_atom_identifier(&name.0, dest);
            },
            _ => return dest.write_str(self.plain_text()),
        };
        dest.write_str(name)?;
        argument.to_css(dest)?;
        dest.write_char(')')
    }
}

impl PseudoElement {
    /// The text of one that takes no argument.
    fn plain_text(&self) -> &'static str {
        use self::PseudoElement::*;
        match *self {
            After => "::after",
            Before => "::before",
            Selection => "::selection",
            FirstLetter => "::first-letter",
            Backdrop => "::backdrop",
            DetailsContent => "::details-content",
            Marker => "::marker",
            FirstLine => "::first-line",
            ColorSwatch => "::-moz-color-swatch",
            FileSelectorButton => "::file-selector-button",
            Placeholder => "::placeholder",
            SliderFill => "::slider-fill",
            SliderTrack => "::slider-track",
            SliderThumb => "::slider-thumb",
            MozProgressBar => "::-moz-progress-bar",
            MozRangeTrack => "::-moz-range-track",
            MozRangeProgress => "::-moz-range-progress",
            MozRangeThumb => "::-moz-range-thumb",
            MozMeterBar => "::-moz-meter-bar",
            Cue => "::cue",
            TargetText => "::target-text",
            ServoTextControlInnerContainer => "::-servo-text-control-inner-container",
            ServoTextControlInnerEditor => "::-servo-text-control-inner-editor",
            ServoAnonymousBox => "::-servo-anonymous-box",
            ServoAnonymousTable => "::-servo-anonymous-table",
            ServoAnonymousTableCell => "::-servo-anonymous-table-cell",
            ServoAnonymousTableRow => "::-servo-anonymous-table-row",
            ServoTableGrid => "::-servo-table-grid",
            ServoTableWrapper => "::-servo-table-wrapper",
            ViewTransition => "::view-transition",
            WebkitScrollbar => "::-webkit-scrollbar",
            Highlight(..)
            | ViewTransitionGroup(..)
            | ViewTransitionImagePair(..)
            | ViewTransitionOld(..)
            | ViewTransitionNew(..)
            | UnknownWebkit(..) => unreachable!("written by to_css"),
        }
    }
}

impl ::selectors::parser::PseudoElement for PseudoElement {
    fn parses_as_element_backed(&self) -> bool {
        matches!(self, Self::DetailsContent) || self.is_named_view_transition()
    }

    // What Firefox 162 takes: the tree-abiding ones and those backed by an element.
    fn valid_after_slotted(&self) -> bool {
        matches!(
            self,
            Self::Before
                | Self::After
                | Self::Marker
                | Self::Placeholder
                | Self::FileSelectorButton
                | Self::DetailsContent
        ) || self.is_named_view_transition()
    }

    fn valid_after_before_or_after(&self) -> bool {
        matches!(self, Self::Marker)
    }

    fn is_before_or_after(&self) -> bool {
        matches!(self, Self::Before | Self::After)
    }

    fn is_in_pseudo_element_tree(&self) -> bool {
        self.is_named_view_transition()
    }

    // <https://drafts.csswg.org/css-view-transitions-2/#pseudo-element-class-additions>
    fn specificity_count(&self) -> u32 {
        match self {
            Self::ViewTransitionGroup(argument)
            | Self::ViewTransitionImagePair(argument)
            | Self::ViewTransitionOld(argument)
            | Self::ViewTransitionNew(argument) => {
                (!is_universal_name(argument.name()) || !argument.classes().is_empty()) as u32
            },
            Self::Highlight(name) => !is_universal_name(name) as u32,
            _ => 1,
        }
    }

    // The `supports_user_action_state` ones of Gecko's pseudo_elements.toml.
    fn accepts_state_pseudo_classes(&self) -> bool {
        matches!(
            self,
            Self::DetailsContent
                | Self::ColorSwatch
                | Self::FileSelectorButton
                | Self::Placeholder
                | Self::SliderFill
                | Self::SliderThumb
                | Self::SliderTrack
                | Self::MozProgressBar
                | Self::MozRangeTrack
                | Self::MozRangeProgress
                | Self::MozRangeThumb
                | Self::MozMeterBar
                | Self::WebkitScrollbar
                | Self::UnknownWebkit(..)
        ) || self.is_named_view_transition()
    }
}

impl PseudoElement {
    /// The pseudo-element called `name` (without its colons, in any case), for a page or for the
    /// browser's own style sheets, which know a few more. Which names a page may use follows
    /// Gecko's pseudo_elements.toml, with release Firefox's prefs (mini runtime, tab-hibernation
    /// B502).
    pub fn from_name(name: &str, in_user_agent_stylesheet: bool) -> Option<Self> {
        use self::PseudoElement::*;
        let (pseudo, for_pages) = match_ignore_ascii_case! { name,
            "before" => (Before, true),
            "after" => (After, true),
            "backdrop" => (Backdrop, true),
            "selection" => (Selection, true),
            "file-selector-button" => (FileSelectorButton, true),
            "first-letter" => (FirstLetter, true),
            "first-line" => (FirstLine, true),
            "marker" => (Marker, true),
            "details-content" => (DetailsContent, true),
            "placeholder" => (Placeholder, true),
            "cue" => (Cue, true),
            "target-text" => (TargetText, true),
            "view-transition" => (ViewTransition, true),
            "-webkit-scrollbar" => (WebkitScrollbar, true),
            // Gecko's aliases, which read back under the standard name
            "-moz-selection" => (Selection, true),
            "-moz-placeholder" | "-webkit-input-placeholder" => (Placeholder, true),
            "-moz-list-bullet" | "-moz-list-number" => (Marker, true),
            "-moz-color-swatch" => (ColorSwatch, true),
            "-moz-progress-bar" => (MozProgressBar, true),
            "-moz-range-track" => (MozRangeTrack, true),
            "-moz-range-progress" => (MozRangeProgress, true),
            "-moz-range-thumb" => (MozRangeThumb, true),
            "-moz-meter-bar" => (MozMeterBar, true),
            "slider-fill" => (SliderFill, false),
            "slider-thumb" => (SliderThumb, false),
            "slider-track" => (SliderTrack, false),
            "-servo-text-control-inner-container" => (ServoTextControlInnerContainer, false),
            "-servo-text-control-inner-editor" => (ServoTextControlInnerEditor, false),
            "-servo-anonymous-box" => (ServoAnonymousBox, false),
            "-servo-anonymous-table" => (ServoAnonymousTable, false),
            "-servo-anonymous-table-row" => (ServoAnonymousTableRow, false),
            "-servo-anonymous-table-cell" => (ServoAnonymousTableCell, false),
            "-servo-table-grid" => (ServoTableGrid, false),
            "-servo-table-wrapper" => (ServoTableWrapper, false),
            _ => return None,
        };
        (for_pages || in_user_agent_stylesheet).then_some(pseudo)
    }

    /// The unknown `::-webkit-` pseudo-element called `name`, or `None` without that prefix.
    fn unknown_webkit_from_name(name: &str) -> Option<Self> {
        const PREFIX: &str = "-webkit-";
        starts_with_ignore_ascii_case(name, PREFIX)
            .then(|| Self::UnknownWebkit(AtomIdent::from(&*name[PREFIX.len()..].to_ascii_lowercase())))
    }

    /// Parses the argument of the pseudo-element called `name`, for a selector or for
    /// `getComputedStyle` (`for_cssom`).
    ///
    /// Gecko: `parse_functional_pseudo_element_with_name`.
    fn parse_functional(
        name: &str,
        input: &mut CssParser,
        for_cssom: bool,
    ) -> Result<Self, ParseError> {
        Ok(match_ignore_ascii_case! { name,
            // (`*` is newer than Gecko's code in this crate; release Firefox takes it)
            "highlight" => {
                if !for_cssom && input.try_parse(|i| i.expect_delim('*')).is_ok() {
                    Self::Highlight(universal_name())
                } else {
                    Self::Highlight(AtomIdent::from(input.expect_ident()?.as_ref()))
                }
            },
            "view-transition-group" => {
                Self::ViewTransitionGroup(PtNameAndClassSelector::parse(input, for_cssom)?)
            },
            "view-transition-image-pair" => {
                Self::ViewTransitionImagePair(PtNameAndClassSelector::parse(input, for_cssom)?)
            },
            "view-transition-old" => {
                Self::ViewTransitionOld(PtNameAndClassSelector::parse(input, for_cssom)?)
            },
            "view-transition-new" => {
                Self::ViewTransitionNew(PtNameAndClassSelector::parse(input, for_cssom)?)
            },
            _ => return Err(ParseError::custom(SelectorParseErrorKind::UnexpectedIdent)),
        })
    }

    /// Parses `getComputedStyle`'s pseudo-element argument; `None` for one that names no
    /// pseudo-element a page may use. White space around it or inside is refused, comments are not.
    ///
    /// Gecko: `Servo_ParsePseudoElement` and `PseudoElement::parse_ignore_enabled_state`.
    pub fn parse_for_computed_style(text: &str) -> Option<Self> {
        let mut input = CssParser::new(text);
        // (`expect_colon` below would skip it)
        if input.try_parse(|i| i.expect_whitespace().map(|_| ())).is_ok() {
            return None;
        }
        input.expect_colon().ok()?;
        let mut next = input.next_including_whitespace().ok()?.clone();
        let one_colon = !matches!(next, Token::Colon);
        if !one_colon {
            next = input.next_including_whitespace().ok()?.clone();
        }
        let pseudo = match next {
            Token::Ident(name) => {
                if one_colon && !selectors::parser::is_css2_pseudo_element(&name) {
                    return None;
                }
                Self::from_name(&name, false)?
            },
            Token::Function(name) if !one_colon => input
                .parse_nested_block(|input| Self::parse_functional(&name, input, true))
                .ok()?,
            _ => return None,
        };
        if input.next_including_whitespace().is_ok() || pseudo == Self::WebkitScrollbar {
            return None;
        }
        Some(pseudo)
    }
}

/// The number of eager pseudo-elements.
pub const EAGER_PSEUDO_COUNT: usize = 4;

/// The eager pseudo-elements, each at its `index()`. Keep this in sync with cascade_type.
const EAGER_PSEUDOS: [PseudoElement; EAGER_PSEUDO_COUNT] = [
    PseudoElement::After,
    PseudoElement::Before,
    PseudoElement::Selection,
    PseudoElement::FirstLetter,
];

impl PseudoElement {
    /// Gets the canonical index of this eagerly-cascaded pseudo-element.
    #[inline]
    pub fn eager_index(&self) -> usize {
        debug_assert!(self.is_eager());
        self.index()
    }

    /// An index for this pseudo-element to be indexed in an enumerated array. Those that differ
    /// only in their argument share it.
    #[inline]
    pub const fn index(&self) -> usize {
        // SAFETY: #[repr(u8)] puts the discriminant first, see
        // https://doc.rust-lang.org/std/mem/fn.discriminant.html
        unsafe { *(self as *const Self as *const u8) as usize }
    }

    /// This pseudo-element without its argument.
    #[inline]
    pub fn kind(&self) -> PseudoKind {
        PseudoKind(std::num::NonZeroU8::MIN.saturating_add(self.index() as u8))
    }

    /// Creates a pseudo-element from an eager index.
    #[inline]
    pub fn from_eager_index(i: usize) -> Self {
        let result = EAGER_PSEUDOS[i].clone();
        debug_assert!(result.is_eager() && result.index() == i);
        result
    }

    /// Whether the current pseudo element is ::before or ::after.
    #[inline]
    pub fn is_before_or_after(&self) -> bool {
        self.is_before() || self.is_after()
    }

    /// Whether this is an unknown ::-webkit- pseudo-element.
    #[inline]
    pub fn is_unknown_webkit_pseudo_element(&self) -> bool {
        matches!(self, PseudoElement::UnknownWebkit(..))
    }

    /// Whether this is one of the view transition pseudo-elements that take a name.
    #[inline]
    pub fn is_named_view_transition(&self) -> bool {
        matches!(
            self,
            Self::ViewTransitionGroup(..)
                | Self::ViewTransitionImagePair(..)
                | Self::ViewTransitionOld(..)
                | Self::ViewTransitionNew(..)
        )
    }

    /// Whether a rule for `selector` applies to this pseudo-element: the same one, or the same with
    /// the name `*`, and with no class this one lacks. Only the pseudo-elements of a running view
    /// transition have classes (mrt-style's `pseudo_style_for_query`).
    ///
    /// Gecko: `PseudoElement::matches`.
    pub fn matches(&self, selector: &PseudoElement) -> bool {
        match (self, selector) {
            (Self::ViewTransitionGroup(own), Self::ViewTransitionGroup(wanted))
            | (Self::ViewTransitionImagePair(own), Self::ViewTransitionImagePair(wanted))
            | (Self::ViewTransitionOld(own), Self::ViewTransitionOld(wanted))
            | (Self::ViewTransitionNew(own), Self::ViewTransitionNew(wanted)) => {
                (is_universal_name(wanted.name()) || own.name() == wanted.name())
                    && wanted.classes().iter().all(|class| own.classes().contains(class))
            },
            (Self::Highlight(own), Self::Highlight(wanted)) => {
                is_universal_name(wanted) || own == wanted
            },
            _ => self == selector,
        }
    }

    /// Whether this pseudo-element is the ::marker pseudo.
    #[inline]
    pub fn is_marker(&self) -> bool {
        *self == PseudoElement::Marker
    }

    /// Whether this pseudo-element is the ::selection pseudo.
    #[inline]
    pub fn is_selection(&self) -> bool {
        *self == PseudoElement::Selection
    }

    /// Whether this pseudo-element is the ::before pseudo.
    #[inline]
    pub fn is_before(&self) -> bool {
        *self == PseudoElement::Before
    }

    /// Whether this pseudo-element is the ::after pseudo.
    #[inline]
    pub fn is_after(&self) -> bool {
        *self == PseudoElement::After
    }

    /// Whether the current pseudo element is :first-letter
    #[inline]
    pub fn is_first_letter(&self) -> bool {
        *self == PseudoElement::FirstLetter
    }

    /// Whether the current pseudo element is :first-line
    #[inline]
    pub fn is_first_line(&self) -> bool {
        *self == PseudoElement::FirstLine
    }

    /// Whether this pseudo-element is representing the color swatch
    /// inside an `<input>` element.
    #[inline]
    pub fn is_color_swatch(&self) -> bool {
        *self == PseudoElement::ColorSwatch
    }

    /// Whether this pseudo-element is eagerly-cascaded.
    #[inline]
    pub fn is_eager(&self) -> bool {
        self.cascade_type() == PseudoElementCascadeType::Eager
    }

    /// Whether this pseudo-element is lazily-cascaded.
    #[inline]
    pub fn is_lazy(&self) -> bool {
        self.cascade_type() == PseudoElementCascadeType::Lazy
    }

    /// Whether this pseudo-element is for an anonymous box.
    pub fn is_anon_box(&self) -> bool {
        self.is_precomputed()
    }

    /// Whether this pseudo-element skips flex/grid container display-based
    /// fixup.
    #[inline]
    pub fn skip_item_display_fixup(&self) -> bool {
        !self.is_before_or_after()
    }

    /// Whether this pseudo-element is precomputed.
    #[inline]
    pub fn is_precomputed(&self) -> bool {
        self.cascade_type() == PseudoElementCascadeType::Precomputed
    }

    /// Returns which kind of cascade type has this pseudo.
    ///
    /// See the documentation for `PseudoElementCascadeType` for how we choose
    /// which cascade type to use.
    ///
    /// Note: Keep eager pseudos in sync with `EAGER_PSEUDO_COUNT` and
    /// `EMPTY_PSEUDO_ARRAY` in `style/data.rs`
    #[inline]
    pub fn cascade_type(&self) -> PseudoElementCascadeType {
        match *self {
            PseudoElement::After
            | PseudoElement::Before
            | PseudoElement::FirstLetter
            | PseudoElement::Selection => PseudoElementCascadeType::Eager,
            PseudoElement::Backdrop
            | PseudoElement::ColorSwatch
            | PseudoElement::FileSelectorButton
            | PseudoElement::Marker
            | PseudoElement::FirstLine
            | PseudoElement::Placeholder
            | PseudoElement::DetailsContent
            | PseudoElement::SliderFill
            | PseudoElement::SliderThumb
            | PseudoElement::SliderTrack
            | PseudoElement::MozProgressBar
            | PseudoElement::MozRangeTrack
            | PseudoElement::MozRangeProgress
            | PseudoElement::MozRangeThumb
            | PseudoElement::MozMeterBar
            | PseudoElement::Cue
            | PseudoElement::TargetText
            | PseudoElement::Highlight(..)
            | PseudoElement::ViewTransition
            | PseudoElement::ViewTransitionGroup(..)
            | PseudoElement::ViewTransitionImagePair(..)
            | PseudoElement::ViewTransitionOld(..)
            | PseudoElement::ViewTransitionNew(..)
            | PseudoElement::WebkitScrollbar
            | PseudoElement::UnknownWebkit(..)
            | PseudoElement::ServoTextControlInnerContainer
            | PseudoElement::ServoTextControlInnerEditor => PseudoElementCascadeType::Lazy,
            PseudoElement::ServoAnonymousBox
            | PseudoElement::ServoAnonymousTable
            | PseudoElement::ServoAnonymousTableCell
            | PseudoElement::ServoAnonymousTableRow
            | PseudoElement::ServoTableGrid
            | PseudoElement::ServoTableWrapper => PseudoElementCascadeType::Precomputed,
        }
    }

    /// Covert non-canonical pseudo-element to canonical one, and keep a
    /// canonical one as it is.
    pub fn canonical(&self) -> PseudoElement {
        self.clone()
    }

    /// Stub, only Gecko needs this
    pub fn pseudo_info(&self) {
        ()
    }

    /// Property flag that properties must have to apply to this pseudo-element.
    #[inline]
    pub fn property_restriction(&self) -> Option<PropertyFlags> {
        Some(match self {
            PseudoElement::FirstLetter => PropertyFlags::APPLIES_TO_FIRST_LETTER,
            PseudoElement::FirstLine => PropertyFlags::APPLIES_TO_FIRST_LINE,
            PseudoElement::Marker if crate::pref!("layout.css.marker.restricted") => {
                PropertyFlags::APPLIES_TO_MARKER
            },
            PseudoElement::Placeholder => PropertyFlags::APPLIES_TO_PLACEHOLDER,
            PseudoElement::Cue => PropertyFlags::APPLIES_TO_CUE,
            _ => return None,
        })
    }

    /// Whether this pseudo-element should actually exist if it has
    /// the given styles.
    pub fn should_exist(&self, style: &ComputedValues) -> bool {
        let display = style.get_box().clone_display();
        if display == Display::None {
            return false;
        }
        if self.is_before_or_after() && style.ineffective_content_property() {
            return false;
        }

        true
    }

    /// Whether this pseudo-element is the ::highlight pseudo.
    pub fn is_highlight(&self) -> bool {
        matches!(self, PseudoElement::Highlight(..))
    }

    /// Whether this pseudo-element takes an argument.
    #[inline]
    pub fn has_argument(&self) -> bool {
        self.is_highlight() || self.is_named_view_transition()
    }

    /// Whether this pseudo-element is the ::target-text pseudo.
    #[inline]
    pub fn is_target_text(&self) -> bool {
        *self == PseudoElement::TargetText
    }

    /// Whether this is a highlight pseudo-element that is styled lazily during
    /// painting rather than during the restyle traversal. These pseudos need
    /// explicit repaint triggering when their styles change.
    #[inline]
    pub fn is_lazy_painted_highlight_pseudo(&self) -> bool {
        self.is_selection() || self.is_highlight() || self.is_target_text()
    }

    /// Whether this pseudo-element is "element-backed", which means that it inherits from its regular
    /// flat tree parent, which might not be the originating element.
    #[inline]
    pub fn is_element_backed(&self) -> bool {
        use selectors::parser::PseudoElement;
        self.parses_as_element_backed()
            || matches!(
                self,
                Self::Placeholder
                    | Self::ColorSwatch
                    | Self::FileSelectorButton
                    | Self::SliderFill
                    | Self::SliderThumb
                    | Self::SliderTrack
                    | Self::MozProgressBar
                    | Self::MozRangeTrack
                    | Self::MozRangeProgress
                    | Self::MozRangeThumb
                    | Self::MozMeterBar
                    | Self::ServoTextControlInnerContainer
                    | Self::ServoTextControlInnerEditor,
            ) || self.is_named_view_transition()
    }
}

/// The type used for storing `:lang` arguments: a list, as Gecko's (mini runtime, tab-hibernation B533).
#[derive(Clone, Debug, Eq, Hash, MallocSizeOf, PartialEq, ToCss, ToShmem)]
#[css(comma)]
pub struct Lang(#[css(iterable)] pub Box<[AtomIdent]>);

/// The type used to store the state argument to the `:state` pseudo-class.
#[derive(Clone, Debug, Eq, Hash, MallocSizeOf, PartialEq, ToCss, ToShmem)]
pub struct CustomState(pub AtomIdent);

/// A non tree-structural pseudo-class.
/// See https://drafts.csswg.org/selectors-4/#structural-pseudos
#[derive(Clone, Debug, Eq, Hash, MallocSizeOf, PartialEq, ToShmem)]
#[allow(missing_docs)]
pub enum NonTSPseudoClass {
    Active,
    ActiveViewTransition,
    /// The `:active-view-transition-type()` pseudo-class (mini runtime, tab-hibernation B603):
    /// <https://drafts.csswg.org/css-view-transitions-2/#the-active-view-transition-type-pseudo>
    ActiveViewTransitionType(Box<[AtomIdent]>),
    AnyLink,
    Autofill,
    Checked,
    /// The :state` pseudo-class.
    CustomState(CustomState),
    Default,
    Defined,
    Disabled,
    Enabled,
    Focus,
    FocusWithin,
    FocusVisible,
    Fullscreen,
    Hover,
    InRange,
    Indeterminate,
    Invalid,
    Lang(Lang),
    Link,
    Modal,
    MozInert,
    MozMeterOptimum,
    MozMeterSubOptimum,
    MozMeterSubSubOptimum,
    MozTopmostModal,
    Open,
    Optional,
    OutOfRange,
    PlaceholderShown,
    PopoverOpen,
    ReadOnly,
    ReadWrite,
    Required,
    ServoNonZeroBorder,
    Target,
    UserInvalid,
    UserValid,
    Valid,
    Visited,
}

impl ::selectors::parser::NonTSPseudoClass for NonTSPseudoClass {
    #[inline]
    fn is_active_or_hover(&self) -> bool {
        matches!(*self, NonTSPseudoClass::Active | NonTSPseudoClass::Hover)
    }

    #[inline]
    fn is_user_action_state(&self) -> bool {
        matches!(
            *self,
            NonTSPseudoClass::Active | NonTSPseudoClass::Hover | NonTSPseudoClass::Focus
        )
    }

    fn visit<V>(&self, _: &mut V) -> bool {
        true
    }
}

impl ToCss for NonTSPseudoClass {
    fn to_css<W>(&self, dest: &mut W) -> fmt::Result
    where
        W: fmt::Write,
    {
        use self::NonTSPseudoClass::*;
        if let Lang(ref lang) = *self {
            dest.write_str(":lang(")?;
            style_traits::ToCss::to_css(lang, &mut style_traits::CssWriter::new(dest))?;
            return dest.write_char(')');
        }

        dest.write_str(match *self {
            Self::Active => ":active",
            Self::ActiveViewTransition => ":active-view-transition",
            Self::ActiveViewTransitionType(ref types) => {
                dest.write_str(":active-view-transition-type(")?;
                for (i, name) in types.iter().enumerate() {
                    if i > 0 {
                        dest.write_str(", ")?;
                    }
                    serialize_atom_identifier(&name.0, dest)?;
                }
                return dest.write_char(')');
            },
            Self::AnyLink => ":any-link",
            Self::Autofill => ":autofill",
            Self::Checked => ":checked",
            Self::CustomState(ref state) => {
                dest.write_str(":state(")?;
                state.0.to_css(dest)?;
                return dest.write_char(')');
            },
            Self::Default => ":default",
            Self::Defined => ":defined",
            Self::Disabled => ":disabled",
            Self::Enabled => ":enabled",
            Self::Focus => ":focus",
            Self::FocusVisible => ":focus-visible",
            Self::FocusWithin => ":focus-within",
            Self::Fullscreen => ":fullscreen",
            Self::Hover => ":hover",
            Self::InRange => ":in-range",
            Self::Indeterminate => ":indeterminate",
            Self::Invalid => ":invalid",
            Self::Link => ":link",
            Self::Modal => ":modal",
            Self::MozInert => ":-moz-inert",
            Self::MozMeterOptimum => ":-moz-meter-optimum",
            Self::MozMeterSubOptimum => ":-moz-meter-sub-optimum",
            Self::MozMeterSubSubOptimum => ":-moz-meter-sub-sub-optimum",
            Self::MozTopmostModal => ":-moz-topmost-modal",
            Self::Open => ":open",
            Self::Optional => ":optional",
            Self::OutOfRange => ":out-of-range",
            Self::PlaceholderShown => ":placeholder-shown",
            Self::PopoverOpen => ":popover-open",
            Self::ReadOnly => ":read-only",
            Self::ReadWrite => ":read-write",
            Self::Required => ":required",
            Self::ServoNonZeroBorder => ":-servo-nonzero-border",
            Self::Target => ":target",
            Self::UserInvalid => ":user-invalid",
            Self::UserValid => ":user-valid",
            Self::Valid => ":valid",
            Self::Visited => ":visited",
            Self::Lang(_) => unreachable!(),
        })
    }
}

impl NonTSPseudoClass {
    /// Gets a given state flag for this pseudo-class. This is used to do
    /// selector matching, and it's set from the DOM.
    pub fn state_flag(&self) -> ElementState {
        match *self {
            Self::Active => ElementState::ACTIVE,
            Self::ActiveViewTransition | Self::ActiveViewTransitionType(_) => {
                ElementState::ACTIVE_VIEW_TRANSITION
            },
            Self::AnyLink => ElementState::VISITED_OR_UNVISITED,
            Self::Autofill => ElementState::AUTOFILL,
            Self::Checked => ElementState::CHECKED,
            Self::Default => ElementState::DEFAULT,
            Self::Defined => ElementState::DEFINED,
            Self::Disabled => ElementState::DISABLED,
            Self::Enabled => ElementState::ENABLED,
            Self::Focus => ElementState::FOCUS,
            Self::FocusVisible => ElementState::FOCUSRING,
            Self::FocusWithin => ElementState::FOCUS_WITHIN,
            Self::Fullscreen => ElementState::FULLSCREEN,
            Self::Hover => ElementState::HOVER,
            Self::InRange => ElementState::INRANGE,
            Self::Indeterminate => ElementState::INDETERMINATE,
            Self::Invalid => ElementState::INVALID,
            Self::Link => ElementState::UNVISITED,
            Self::Modal => ElementState::MODAL,
            Self::MozInert => ElementState::INERT,
            Self::MozMeterOptimum => ElementState::OPTIMUM,
            Self::MozMeterSubOptimum => ElementState::SUB_OPTIMUM,
            Self::MozMeterSubSubOptimum => ElementState::SUB_SUB_OPTIMUM,
            Self::MozTopmostModal => ElementState::TOPMOST_MODAL,
            Self::Open => ElementState::OPEN,
            Self::Optional => ElementState::OPTIONAL_,
            Self::OutOfRange => ElementState::OUTOFRANGE,
            Self::PlaceholderShown => ElementState::PLACEHOLDER_SHOWN,
            Self::PopoverOpen => ElementState::POPOVER_OPEN,
            Self::ReadOnly => ElementState::READONLY,
            Self::ReadWrite => ElementState::READWRITE,
            Self::Required => ElementState::REQUIRED,
            Self::Target => ElementState::URLTARGET,
            Self::UserInvalid => ElementState::USER_INVALID,
            Self::UserValid => ElementState::USER_VALID,
            Self::Valid => ElementState::VALID,
            Self::Visited => ElementState::VISITED,
            Self::CustomState(_) | Self::Lang(_) | Self::ServoNonZeroBorder => {
                ElementState::empty()
            },
        }
    }

    /// Get the document state flag associated with a pseudo-class, if any.
    pub fn document_state_flag(&self) -> DocumentState {
        DocumentState::empty()
    }

    /// Returns true if the given pseudoclass should trigger style sharing cache revalidation.
    pub fn needs_cache_revalidation(&self) -> bool {
        self.state_flag().is_empty()
    }
}

/// The abstract struct we implement the selector parser implementation on top
/// of.
#[derive(Clone, Debug, MallocSizeOf, PartialEq)]
pub struct SelectorImpl;

/// A set of extra data to carry along with the matching context, either for
/// selector-matching or invalidation.
#[derive(Debug, Default)]
pub struct ExtraMatchingData<'a> {
    /// The invalidation data to invalidate doc-state pseudo-classes correctly.
    pub invalidation_data: InvalidationMatchingData,

    /// The invalidation bits from matching container queries. These are here
    /// just for convenience mostly.
    pub cascade_input_flags: ComputedValueFlags,

    /// The style of the originating element in order to evaluate @container
    /// size queries affecting pseudo-elements.
    pub originating_element_style: Option<&'a ComputedValues>,
}

impl ::selectors::SelectorImpl for SelectorImpl {
    type PseudoElement = PseudoElement;
    type NonTSPseudoClass = NonTSPseudoClass;

    type ExtraMatchingData<'a> = ExtraMatchingData<'a>;
    type AttrValue = AtomString;
    type Identifier = AtomIdent;
    type LocalName = LocalName;
    type NamespacePrefix = Prefix;
    type NamespaceUrl = Namespace;
    type BorrowedLocalName = web_atoms::LocalName;
    type BorrowedNamespaceUrl = web_atoms::Namespace;
}

impl<'a, 'i> ::selectors::Parser<'i> for SelectorParser<'a> {
    type Impl = SelectorImpl;
    type Error = StyleParseErrorKind;

    #[inline]
    fn parse_nth_child_of(&self) -> bool {
        crate::pref!("layout.css.nth-child-of.enabled")
    }

    #[inline]
    fn parse_is_and_where(&self) -> bool {
        true
    }

    #[inline]
    fn parse_has(&self) -> bool {
        // The selector APIs take :has() even with the pref off: they match directly and need no
        // invalidation, which style rules would (mini runtime, tab-hibernation B278 and B76).
        self.for_dom_apis || crate::pref!("layout.css.has-selector.enabled")
    }

    #[inline]
    fn parse_parent_selector(&self) -> bool {
        true
    }

    #[inline]
    fn parse_part(&self) -> bool {
        true
    }

    #[inline]
    fn allow_forgiving_selectors(&self) -> bool {
        !self.for_supports_rule
    }

    fn parse_non_ts_pseudo_class(
        &self,
        name: CowRcStr<'i>,
    ) -> Result<NonTSPseudoClass, ParseError> {
        let pseudo_class = match_ignore_ascii_case! { &name,
            "active" => NonTSPseudoClass::Active,
            "active-view-transition" => NonTSPseudoClass::ActiveViewTransition,
            "any-link" => NonTSPseudoClass::AnyLink,
            "autofill" => NonTSPseudoClass::Autofill,
            "checked" => NonTSPseudoClass::Checked,
            "default" => NonTSPseudoClass::Default,
            "defined" => NonTSPseudoClass::Defined,
            "disabled" => NonTSPseudoClass::Disabled,
            "enabled" => NonTSPseudoClass::Enabled,
            "focus" => NonTSPseudoClass::Focus,
            "focus-visible" => NonTSPseudoClass::FocusVisible,
            "focus-within" => NonTSPseudoClass::FocusWithin,
            "fullscreen" => NonTSPseudoClass::Fullscreen,
            "hover" => NonTSPseudoClass::Hover,
            "indeterminate" => NonTSPseudoClass::Indeterminate,
            "invalid" => NonTSPseudoClass::Invalid,
            "link" => NonTSPseudoClass::Link,
            "modal" => NonTSPseudoClass::Modal,
            "open" => NonTSPseudoClass::Open,
            "optional" => NonTSPseudoClass::Optional,
            "out-of-range" => NonTSPseudoClass::OutOfRange,
            "placeholder-shown" => NonTSPseudoClass::PlaceholderShown,
            "popover-open" => NonTSPseudoClass::PopoverOpen,
            "read-only" => NonTSPseudoClass::ReadOnly,
            "read-write" => NonTSPseudoClass::ReadWrite,
            "required" => NonTSPseudoClass::Required,
            "target" => NonTSPseudoClass::Target,
            "user-invalid" => NonTSPseudoClass::UserInvalid,
            "user-valid" => NonTSPseudoClass::UserValid,
            "valid" => NonTSPseudoClass::Valid,
            "visited" => NonTSPseudoClass::Visited,
            "-moz-meter-optimum" => NonTSPseudoClass::MozMeterOptimum,
            "-moz-meter-sub-optimum" => NonTSPseudoClass::MozMeterSubOptimum,
            "-moz-meter-sub-sub-optimum" => NonTSPseudoClass::MozMeterSubSubOptimum,
            // (the browser's own sheets only, as in Gecko: mini runtime, tab-hibernation B642)
            "-moz-inert" if self.in_user_agent_stylesheet() => NonTSPseudoClass::MozInert,
            "-moz-topmost-modal" if self.in_user_agent_stylesheet() => NonTSPseudoClass::MozTopmostModal,
            "-servo-nonzero-border" => {
                if !self.in_user_agent_stylesheet() {
                    return Err(ParseError::custom(
                        SelectorParseErrorKind::UnexpectedIdent
                    ))
                }
                NonTSPseudoClass::ServoNonZeroBorder
            },
            _ => return Err(ParseError::custom(SelectorParseErrorKind::UnexpectedIdent)),
        };

        Ok(pseudo_class)
    }

    fn parse_non_ts_functional_pseudo_class(
        &self,
        name: CowRcStr<'i>,
        parser: &mut CssParser<'i>,
        _after_part: bool,
    ) -> Result<NonTSPseudoClass, ParseError> {
        let pseudo_class = match_ignore_ascii_case! { &name,
            "lang" => {
                let ranges = parser.parse_comma_separated(|input| {
                    Ok(AtomIdent::from(input.expect_ident_or_string()?.as_ref()))
                })?;
                NonTSPseudoClass::Lang(Lang(ranges.into()))
            },
            "state" => {
                let result = AtomIdent::from(parser.expect_ident()?.as_ref());
                NonTSPseudoClass::CustomState(CustomState(result))
            },
            "active-view-transition-type" => {
                let types = parser.parse_comma_separated(|input| {
                    CustomIdent::parse(input, &[]).map(|name| AtomIdent::from(&*name.0))
                })?;
                NonTSPseudoClass::ActiveViewTransitionType(types.into())
            },
            _ => return Err(ParseError::custom(SelectorParseErrorKind::UnexpectedIdent)),
        };

        Ok(pseudo_class)
    }

    fn parse_pseudo_element(&self, name: CowRcStr<'i>) -> Result<PseudoElement, ParseError> {
        let known = PseudoElement::from_name(&name, self.in_user_agent_stylesheet());
        // `@supports` says no to every `::-webkit-` name that is not an alias
        let pseudo = if self.for_supports_rule {
            known.filter(|p| *p != PseudoElement::WebkitScrollbar)
        } else {
            known.or_else(|| PseudoElement::unknown_webkit_from_name(&name))
        };
        pseudo.ok_or_else(|| ParseError::custom(SelectorParseErrorKind::UnexpectedIdent))
    }

    fn parse_functional_pseudo_element(
        &self,
        name: CowRcStr<'i>,
        parser: &mut CssParser<'i>,
    ) -> Result<PseudoElement, ParseError> {
        PseudoElement::parse_functional(&name, parser, false)
    }

    fn default_namespace(&self) -> Option<Namespace> {
        self.namespaces.default.as_ref().map(|ns| ns.clone())
    }

    fn namespace_for_prefix(&self, prefix: &Prefix) -> Option<Namespace> {
        self.namespaces.prefixes.get(prefix).cloned()
    }

    fn parse_host(&self) -> bool {
        true
    }

    fn parse_slotted(&self) -> bool {
        true
    }
}

impl SelectorImpl {
    /// A helper to traverse each eagerly cascaded pseudo-element, executing
    /// `fun` on it.
    #[inline]
    pub fn each_eagerly_cascaded_pseudo_element<F>(mut fun: F)
    where
        F: FnMut(PseudoElement),
    {
        for i in 0..EAGER_PSEUDO_COUNT {
            fun(PseudoElement::from_eager_index(i));
        }
    }
}

/// A map from elements to snapshots for the Servo style back-end.
#[derive(Debug)]
pub struct SnapshotMap(FxHashMap<OpaqueNode, ServoElementSnapshot>);

impl SnapshotMap {
    /// Create a new empty `SnapshotMap`.
    pub fn new() -> Self {
        SnapshotMap(FxHashMap::default())
    }

    /// Get a snapshot given an element.
    pub fn get<T: TElement>(&self, el: &T) -> Option<&ServoElementSnapshot> {
        self.0.get(&el.as_node().opaque())
    }
}

impl Deref for SnapshotMap {
    type Target = FxHashMap<OpaqueNode, ServoElementSnapshot>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for SnapshotMap {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

/// Servo's version of an element snapshot.
#[derive(Debug, Default, MallocSizeOf)]
pub struct ServoElementSnapshot {
    /// The stored state of the element.
    pub state: Option<ElementState>,
    /// The set of stored attributes and its values.
    pub attrs: Option<Vec<(AttrIdentifier, AttrValue)>>,
    /// The set of changed attributes and its values.
    pub changed_attrs: Vec<LocalName>,
    /// Whether the class attribute changed or not.
    pub class_changed: bool,
    /// Whether the id attribute changed or not.
    pub id_changed: bool,
    /// Whether other attributes other than id or class changed or not.
    pub other_attributes_changed: bool,
    /// The custom states (`:state()`) before the change, if they changed (mini runtime, GAPS B464).
    pub custom_states: Option<Vec<AtomIdent>>,
}

impl ServoElementSnapshot {
    /// Create an empty element snapshot.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns whether the id attribute changed or not.
    pub fn id_changed(&self) -> bool {
        self.id_changed
    }

    /// Returns whether the class attribute changed or not.
    pub fn class_changed(&self) -> bool {
        self.class_changed
    }

    /// Returns whether other attributes other than id or class changed or not.
    pub fn other_attr_changed(&self) -> bool {
        self.other_attributes_changed
    }

    // A snapshot of only the element's state has no attributes (`attrs` is None): its old attributes
    // are its current ones, so reads find nothing, as in Gecko's snapshot without
    // `Flags::Attributes`. Stylesheet invalidation reads the old class and id without checking
    // `has_attrs()` (mini runtime, tab-hibernation task dee0e).
    fn get_attr(&self, namespace: &Namespace, name: &LocalName) -> Option<&AttrValue> {
        self.attrs
            .as_ref()?
            .iter()
            .find(|&&(ref ident, _)| ident.local_name == *name && ident.namespace == *namespace)
            .map(|&(_, ref v)| v)
    }

    /// Executes the callback once for each attribute that changed.
    #[inline]
    pub fn each_attr_changed<F>(&self, mut callback: F)
    where
        F: FnMut(&LocalName),
    {
        for name in &self.changed_attrs {
            callback(name)
        }
    }

    fn any_attr_ignore_ns<F>(&self, name: &LocalName, mut f: F) -> bool
    where
        F: FnMut(&AttrValue) -> bool,
    {
        self.attrs.as_ref().is_some_and(|attrs| {
            attrs
                .iter()
                .any(|&(ref ident, ref v)| ident.local_name == *name && f(v))
        })
    }
}

impl ElementSnapshot for ServoElementSnapshot {
    fn state(&self) -> Option<ElementState> {
        self.state.clone()
    }

    fn has_attrs(&self) -> bool {
        self.attrs.is_some()
    }

    fn id_attr(&self) -> Option<&Atom> {
        self.get_attr(&ns!(), &local_name!("id"))
            .map(|v| v.as_atom())
    }

    fn is_part(&self, part_name: &AtomIdent) -> bool {
        self.get_attr(&ns!(), &local_name!("part"))
            .is_some_and(|v| {
                v.as_tokens()
                    .iter()
                    .any(|atom| CaseSensitivity::CaseSensitive.eq_atom(atom, part_name))
            })
    }

    // From the `exportparts` before the change, as Gecko's snapshot (mini runtime, GAPS B476).
    fn imported_part(&self, name: &AtomIdent) -> Option<AtomIdent> {
        let list = self.get_attr(&ns!(), &local_name!("exportparts"))?;
        ShadowParts::parse(list)
            .imported_part(&name.0)
            .map(|inner| AtomIdent::cast(inner).clone())
    }

    fn has_class(&self, name: &AtomIdent, case_sensitivity: CaseSensitivity) -> bool {
        self.get_attr(&ns!(), &local_name!("class"))
            .map_or(false, |v| {
                v.as_tokens()
                    .iter()
                    .any(|atom| case_sensitivity.eq_atom(atom, name))
            })
    }

    fn each_class<F>(&self, mut callback: F)
    where
        F: FnMut(&AtomIdent),
    {
        if let Some(v) = self.get_attr(&ns!(), &local_name!("class")) {
            for class in v.as_tokens() {
                callback(AtomIdent::cast(class));
            }
        }
    }

    fn lang_attr(&self) -> Option<SelectorAttrValue> {
        self.get_attr(&ns!(xml), &local_name!("lang"))
            .or_else(|| self.get_attr(&ns!(), &local_name!("lang")))
            .map(|v| SelectorAttrValue::from(v as &str))
    }

    /// Returns true if the snapshot has stored state for custom states
    #[inline]
    fn has_custom_states(&self) -> bool {
        self.custom_states.is_some()
    }

    /// Returns true if the snapshot has a given CustomState
    #[inline]
    fn has_custom_state(&self, state: &AtomIdent) -> bool {
        self.custom_states.as_ref().is_some_and(|states| states.contains(state))
    }

    #[inline]
    fn each_custom_state<F>(&self, callback: F)
    where
        F: FnMut(&AtomIdent),
    {
        self.custom_states.iter().flatten().for_each(callback);
    }
}

impl ServoElementSnapshot {
    /// selectors::Element::attr_matches
    pub fn attr_matches(
        &self,
        ns: &NamespaceConstraint<&Namespace>,
        local_name: &LocalName,
        operation: &AttrSelectorOperation<&AtomString>,
    ) -> bool {
        match *ns {
            NamespaceConstraint::Specific(ref ns) => self
                .get_attr(ns, local_name)
                .map_or(false, |value| value.eval_selector(operation)),
            NamespaceConstraint::Any => {
                self.any_attr_ignore_ns(local_name, |value| value.eval_selector(operation))
            },
        }
    }
}

/// Returns whether the language is matched, as defined by
/// [RFC 4647](https://tools.ietf.org/html/rfc4647#section-3.3.2).
pub fn extended_filtering(tag: &str, range: &str) -> bool {
    range.split(',').any(|lang_range| {
        // step 1
        let mut range_subtags = lang_range.split('\x2d');
        let mut tag_subtags = tag.split('\x2d');

        // step 2
        // Note: [Level-4 spec](https://drafts.csswg.org/selectors/#lang-pseudo) check for wild card
        if let (Some(range_subtag), Some(tag_subtag)) = (range_subtags.next(), tag_subtags.next()) {
            if !(range_subtag.eq_ignore_ascii_case(tag_subtag)
                || range_subtag.eq_ignore_ascii_case("*"))
            {
                return false;
            }
        }

        let mut current_tag_subtag = tag_subtags.next();

        // step 3
        for range_subtag in range_subtags {
            // step 3a
            if range_subtag == "*" {
                continue;
            }
            match current_tag_subtag.clone() {
                Some(tag_subtag) => {
                    // step 3c
                    if range_subtag.eq_ignore_ascii_case(tag_subtag) {
                        current_tag_subtag = tag_subtags.next();
                        continue;
                    }
                    // step 3d
                    if tag_subtag.len() == 1 {
                        return false;
                    }
                    // else step 3e - continue with loop
                    current_tag_subtag = tag_subtags.next();
                    if current_tag_subtag.is_none() {
                        return false;
                    }
                },
                // step 3b
                None => {
                    return false;
                },
            }
        }
        // step 4
        true
    })
}
