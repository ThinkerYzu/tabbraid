/* rendering object for replaced elements with image data */
// Translated from layout/generic/nsImageFrame.h and nsImageFrame.cpp (GECKO_REV): the choice of frame
// class for an <img> (ImageFrameTypeFor and what it reads) and how its frame is sized.
//
// ADAPTER: there is no frame class. The frame is the leaf block frame the constructor makes for replaced
// elements (ConstructReplacedFrameStub), which carries nsImageFrameData as a frame
// property, which the dispatchers in nsIFrame.rs (ComputeSize, IntrinsicISize, GetIntrinsicRatio,
// IsReplaced) and nsLineLayoutAdapter.rs (GetIntrinsicSize) check first. The request's state and the
// image's natural size are the DOM's (mrt-dom's images.rs, written by bridge.js); a change of them
// reframes the element, where Gecko reframes only for the BROKEN state and else reflows.
//
// An <img> without a request is in the BROKEN state, as UpdateImageState sets it: also every image of
// a document whose images are not loaded (the reference harness blocks them:
// `permissions.default.image` = 2), and those the runtime does not load (GAPS B133).
//
// NOT PORTED: painting, decoding, the ink overflow of the broken-image icon, image maps, selection,
// `contain-intrinsic-size`, an SVG image without a size or with only a ratio (its natural size is what
// naturalWidth and naturalHeight say), density (ScaleIntrinsicSizeForDensity: no srcset here), and the
// `content: url()` case (ShouldCreateImageFrameForContentProperty: the servo configuration of Stylo has
// no image `content` on elements; the generated-image content is not ported).
use crate::*;
use mrt_style::mrt_dom::ImageState;
use mrt_style::style::servo_arc::Arc as ServoArc;

// Gecko: layout/generic/nsImageFrame.h nsImageFrame::ImageFrameType
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum nsImageFrame_ImageFrameType {
    // Image frame for an element with a `content: <image>` property.
    ForContentProperty,
    // Image frame for the image request of the element (src, srcset, ...).
    ForElementRequest,
    // No image frame at all: the element is made into an inline (and its alt text shows).
    None,
}

// Gecko: layout/generic/nsImageFrame.cpp HaveSpecifiedSize
// test if the width and height are fixed, looking at the style data
// This is used by nsImageFrame::ImageFrameTypeFor and should not be used for
// layout decisions.
fn HaveSpecifiedSize(aStylePosition: &nsStylePosition, aParams: &AnchorPosResolutionParams) -> bool {
    // check the width and height values in the reflow input's style struct
    // - if width and height are specified as either coord or percentage, then
    //   the size of the image frame is constrained
    aStylePosition.GetWidth(aParams).IsLengthPercentage() && aStylePosition.GetHeight(aParams).IsLengthPercentage()
}

// Gecko: layout/generic/nsImageFrame.cpp ImageOk
fn ImageOk(aBroken: bool) -> bool {
    !aBroken
}

// Gecko: layout/generic/nsImageFrame.cpp HasAltText
// ADAPTER: the element is an <img> (an <input type=image> is not given alt text by this runtime, see
// nsCSSFrameConstructor::FindInputData), read through the frame constructor.
fn HasAltText(aFrameConstructor: &nsCSSFrameConstructor, aElement: ContentId) -> bool {
    // We always return some alternate text for <input>, see
    // nsCSSFrameConstructor::GetAlternateTextFor.
    if aFrameConstructor.IsHTMLElement(aElement, "input") {
        return true;
    }

    MOZ_ASSERT!(aFrameConstructor.IsHTMLElement(aElement, "img"));
    // aElement.HasNonEmptyAttr(nsGkAtoms::alt)
    aFrameConstructor.GetAttr(aElement, "alt").map_or(false, |alt| !alt.is_empty())
}

impl nsImageFrame {
    // Gecko: layout/generic/nsImageFrame.cpp nsImageFrame::ImageFrameTypeFor
    // Check if we want to use an image frame or just let the frame constructor make
    // us into an inline, and if so, which kind of image frame should we create.
    // ADAPTER: takes the frame constructor, which is how the DOM is read here.
    pub fn ImageFrameTypeFor(aFrameConstructor: &nsCSSFrameConstructor, aElement: ContentId, aStyle: &ServoArc<ComputedStyle>) -> nsImageFrame_ImageFrameType {
        // ShouldCreateImageFrameForContentProperty: NOT PORTED (see the top of this file).

        // Element::State()'s BROKEN (nsImageLoadingContent::UpdateImageState)
        let broken = matches!(aFrameConstructor.GetImageState(aElement), None | Some(ImageState::Broken));
        if ImageOk(broken) {
            // Image is fine or loading; do the image frame thing
            return nsImageFrame_ImageFrameType::ForElementRequest;
        }

        // aStyle.StyleUIReset()->mMozForceBrokenImageIcon: NOT PORTED (the servo configuration of
        // Stylo has no -moz-force-broken-image-icon; no sheet of Firefox sets it either).

        if !HasAltText(aFrameConstructor, aElement) {
            return nsImageFrame_ImageFrameType::ForElementRequest;
        }

        // FIXME(emilio, bug 1788767): We definitely don't reframe when
        // HaveSpecifiedSize changes...
        if nsPresContext::Current().CompatibilityMode() == eCompatibility_NavQuirks && HaveSpecifiedSize(&nsStylePosition::new(aStyle.clone()), &AnchorPosResolutionParams) {
            return nsImageFrame_ImageFrameType::ForElementRequest;
        }

        nsImageFrame_ImageFrameType::None
    }
}

// Gecko: layout/generic/nsImageFrame.h nsImageFrame
// ADAPTER: its functions take the frame and its data, so the class is an empty marker.
pub struct nsImageFrame;

// ADAPTER: the id of the frame property (7400..7499 are the SVG frames').
const knsImageFrameDataPropertyId: u32 = 7500;

pub fn nsImageFrameDataProperty() -> FramePropertyDescriptor<nsImageFrameData> {
    FramePropertyDescriptor::new(knsImageFrameDataPropertyId)
}

// Gecko: layout/generic/nsImageFrame.cpp ICON_SIZE, ICON_PADDING, ALT_BORDER_WIDTH
const ICON_SIZE: i32 = 16;
const ICON_PADDING: i32 = 3;
const ALT_BORDER_WIDTH: i32 = 1;

// Gecko: layout/generic/nsImageFrame.h mIntrinsicSize, mIntrinsicRatio (without containment)
#[derive(Clone, Copy, Debug)]
pub struct nsImageFrameData {
    pub mIntrinsicSize: IntrinsicSize,
    pub mIntrinsicRatio: AspectRatio,
}

impl nsImageFrameData {
    // Gecko: layout/generic/nsImageFrame.cpp nsImageFrame::ComputeIntrinsicSize and
    // ComputeIntrinsicRatioForImage.
    pub fn ForElement(aFrameConstructor: &nsCSSFrameConstructor, aElement: ContentId, aStyle: &ServoArc<ComputedStyle>) -> nsImageFrameData {
        use mrt_style::style::values::generics::position::PreferredRatio;
        let state = aFrameConstructor.GetImageState(aElement);
        if let Some(ImageState::Loaded { width, height }) = state {
            let px = |v: u32| nsPresContext::CSSPixelsToAppUnits__float(v as f32);
            return nsImageFrameData {
                mIntrinsicSize: IntrinsicSize { width: Some(px(width)), height: Some(px(height)) },
                mIntrinsicRatio: AspectRatio::FromSize__float_float_UseBoxSizing(width as f32, height as f32, UseBoxSizing::No),
            };
        }
        // ShouldShowBrokenImageIcon (<img alt=""> has no icon)
        let icon = state == Some(ImageState::Broken) && aFrameConstructor.GetAttr(aElement, "alt") != Some("");

        // ShouldUseMappedAspectRatio is true with a request; without one the image has the size 0x0, but
        // still the ratio, which GetAspectRatio takes from the style in Gecko. ADAPTER: the ratio of the width and height
        // attributes is not mapped to the style (mrt-style's traits.rs), so it is taken from them here,
        // unless the style has an aspect-ratio of its own.
        let ar = nsStylePosition::new(aStyle.clone()).mAspectRatio();
        let hasRatio = matches!(ar.ratio, PreferredRatio::Ratio(_));
        let mapped = if hasRatio || !ar.auto { AspectRatio::default() } else { nsImageFrameData::MappedAspectRatio(aFrameConstructor, aElement) };

        let edgeLengthToUse = nsPresContext::CSSPixelsToAppUnits__int32_t(ICON_SIZE + (2 * (ICON_PADDING + ALT_BORDER_WIDTH)));
        let mIntrinsicSize = if icon {
            IntrinsicSize { width: Some(edgeLengthToUse), height: Some(edgeLengthToUse) }
        } else if state.is_some() && (hasRatio || mapped.operator_bool()) {
            IntrinsicSize::default()
        } else {
            IntrinsicSize { width: Some(0), height: Some(0) }
        };
        let mIntrinsicRatio = if mapped.operator_bool() || !icon {
            mapped
        } else {
            AspectRatio::FromSize__float_float_UseBoxSizing(1.0, 1.0, UseBoxSizing::No)
        };
        nsImageFrameData { mIntrinsicSize, mIntrinsicRatio }
    }

    // Gecko: dom/html/nsGenericHTMLElement.cpp MapAspectRatioInto: the ratio of the `width` and `height`
    // attributes when both are numbers and not percentages.
    fn MappedAspectRatio(aFrameConstructor: &nsCSSFrameConstructor, aElement: ContentId) -> AspectRatio {
        let number = |aName: &str| -> Option<f32> {
            let value = aFrameConstructor.GetAttr(aElement, aName)?.trim_start_matches([' ', '\t', '\n', '\x0c', '\r']);
            let end = value.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(value.len());
            if value[end..].starts_with('%') { None } else { value[..end].parse().ok() }
        };
        match (number("width"), number("height")) {
            (Some(w), Some(h)) => AspectRatio::FromSize__float_float_UseBoxSizing(w, h, UseBoxSizing::No),
            _ => AspectRatio::default(),
        }
    }
}

impl nsImageFrame {
    // Gecko: layout/generic/nsImageFrame.h nsImageFrame::GetIntrinsicSize, with FinishIntrinsicSize
    pub fn GetIntrinsicSize(aFrame: nsIFrame, aData: &nsImageFrameData) -> IntrinsicSize {
        let axes = aFrame.GetContainSizeAxes();
        let vertical = aFrame.GetWritingMode().IsVertical();
        let (widthContained, heightContained) = if vertical { (axes.mBContained, axes.mIContained) } else { (axes.mIContained, axes.mBContained) };
        IntrinsicSize {
            width: if widthContained { Some(0) } else { aData.mIntrinsicSize.width },
            height: if heightContained { Some(0) } else { aData.mIntrinsicSize.height },
        }
    }

    // Gecko: layout/generic/nsImageFrame.h nsImageFrame::GetIntrinsicRatio
    pub fn GetIntrinsicRatio(aFrame: nsIFrame, aData: &nsImageFrameData) -> AspectRatio {
        let axes = aFrame.GetContainSizeAxes();
        if axes.mIContained || axes.mBContained { AspectRatio::default() } else { aData.mIntrinsicRatio }
    }

    // Gecko: layout/generic/nsImageFrame.cpp nsImageFrame::IntrinsicISize
    pub fn IntrinsicISize(aFrame: nsIFrame, aData: &nsImageFrameData) -> nscoord {
        let size = nsImageFrame::GetIntrinsicSize(aFrame, aData);
        (if aFrame.GetWritingMode().IsVertical() { size.height } else { size.width }).unwrap_or(0)
    }

    // Gecko: layout/generic/nsImageFrame.cpp nsImageFrame::ComputeSize
    pub fn ComputeSize(
        aFrame: nsIFrame,
        aData: &nsImageFrameData,
        aSizingInput: &SizeComputationInput,
        aWM: WritingMode,
        aCBSize: LogicalSize,
        aMargin: LogicalSize,
        aBorderPadding: LogicalSize,
        aSizeOverrides: &StyleSizeOverrides,
        aFlags: ComputeSizeFlags,
    ) -> nsIFrame_SizeComputationResult {
        let intrinsicSize = nsImageFrame::GetIntrinsicSize(aFrame, aData);
        nsIFrame_SizeComputationResult {
            mLogicalSize: aFrame.ComputeSizeWithIntrinsicDimensions(aSizingInput.mRenderingContext, aWM, &intrinsicSize, aFrame.GetAspectRatio(), aCBSize, aMargin, aBorderPadding, aSizeOverrides, aFlags),
            mAspectRatioUsage: nsIFrame_AspectRatioUsage::None,
        }
    }
}
