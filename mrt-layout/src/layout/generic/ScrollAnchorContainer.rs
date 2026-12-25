// Gecko: layout/generic/ScrollAnchorContainer.h, layout/generic/ScrollAnchorContainer.cpp
// CSS Scroll Anchoring (https://drafts.csswg.org/css-scroll-anchoring-1/): when content above the
// visible part of a scroll container is removed, grows or is inserted, the container's offset moves by
// as much, so that the anchor node stays where it was in the scroll port (GAPS B429, task f8bfa).
//
// ADAPTER: the port has no ScrollContainerFrame (GAPS B155). A scroll container is either the root
// (the viewport's root scroll frame: its scrolled frame is the canvas frame) or an element scroll
// container stand-in (driver.rs IsScrollContainerStandIn: the element's own frame stands for both the
// scroll container and its scrolled frame). The offsets are the runtime's (bridge.js's scroll state,
// given to each flush); PresShellFrames applies them after the reflow. So the containers are kept by
// `ScrollAnchors`, which also does the PresShell's part (the pending selections and adjustments),
// keyed by `ScrollAnchorScroller`, and every rectangle here is in the coordinates of the scrolled
// content: relative to the canvas for the root, relative to the container's frame with its children
// not moved by its offset for an element. The scroll port is then the visible part of that content.
// PresShellFrames calls the selections and adjustments while the children are in that state (between
// UndoElementScroll and ApplyElementScroll), so the canvas offset of the last flush does not matter.
//
// ADAPTER: horizontal-tb only: a container in a vertical writing mode keeps no anchor.
use crate::*;
use crate::driver::{ClientAreaAndScrollSize, IsScrollContainerStandIn};
use mrt_style::style::properties::ComputedValues;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

/// ADAPTER: which scroll container (see the file comment): the root, or the element scroll container
/// stand-in of an element (its node id).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum ScrollAnchorScroller {
    Root,
    Element(u32),
}

// The prefs at their defaults (modules/libpref/init/StaticPrefList.yaml).
const layout_css_scroll_anchoring_enabled: bool = true;
const layout_css_scroll_anchoring_max_consecutive_adjustments: u32 = 10;
const layout_css_scroll_anchoring_max_consecutive_adjustments_timeout_ms: u32 = 500;
const layout_css_scroll_anchoring_min_average_adjustment_threshold: u32 = 2;
const layout_css_scroll_anchoring_suppressions_enabled: bool = true;
const layout_css_scroll_anchoring_reselect_if_suboptimal: bool = true;

thread_local! {
    // ADAPTER: the frames that are the anchor node of a container (nsIFrame::IsScrollAnchor), and those
    // of them whose Destroy ran since ScrollAnchors last looked (nsIFrame::Destroy calls
    // InvalidateAnchor on the anchor's container; here ScrollAnchors does it at its next step).
    static ANCHOR_FRAMES: RefCell<HashSet<nsIFrame>> = RefCell::new(HashSet::new());
    // (with the content each was made for)
    static DESTROYED_ANCHORS: RefCell<Vec<(nsIFrame, Option<nsIContent>)>> = RefCell::new(Vec::new());
}

// Gecko: layout/generic/ScrollAnchorContainer.h ScrollAnchorContainer::ExamineResult
/**
 * Examine a frame to see if it could be a scroll anchor. Exclude means the frame and its
 * descendants are not eligible; PassThrough means the frame is not eligible but its descendants
 * may be; Traverse means the frame may be an anchor but a descendant would be better; Accept means
 * the frame is the anchor.
 */
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScrollAnchorContainer_ExamineResult {
    Exclude,
    PassThrough,
    Traverse,
    Accept,
}

// Gecko: layout/generic/ScrollAnchorContainer.h ScrollAnchorContainer::DisablingHeuristic
// The heuristic that disables scroll anchoring on a container that keeps adjusting by small amounts
// (a page that fights the adjustments).
#[derive(Default)]
pub struct ScrollAnchorContainer_DisablingHeuristic {
    // The number of consecutive scroll anchoring adjustments that have happened without a user
    // scroll.
    mConsecutiveScrollAnchoringAdjustments: u32,
    // The total length that has been adjusted by all the consecutive adjustments referenced above.
    // Note that this can grow towards zero if the adjustments are not consistent.
    mConsecutiveScrollAnchoringAdjustmentLength: nscoord,
    // The time we started checking for adjustments.
    mTimeStamp: Option<std::time::Instant>,
}

// Gecko: layout/generic/ScrollAnchorContainer.h ScrollAnchorContainer
// (the members; the methods that need the frames or the other containers are ScrollAnchors')
pub struct ScrollAnchorContainer {
    // The anchor node that we will scroll to keep in the same relative position, after layout
    // changes.
    mAnchorNode: Option<nsIFrame>,
    // The last offset of the scroll anchor node's scrollable overflow rect start edge relative to the
    // scroll-port start edge, in the block axis of the scroll frame. This is used for calculating the
    // distance to scroll to keep the anchor node in the same relative position.
    mLastAnchorOffset: nscoord,
    mHeuristic: ScrollAnchorContainer_DisablingHeuristic,
    // True if we've been disabled by the heuristic controlled by
    // layout.css.scroll-anchoring.max-consecutive-adjustments and
    // layout.css.scroll-anchoring.min-adjustment-threshold.
    mDisabled: bool,
    // True if when we selected the current scroll anchor, there were unlaid out children that could
    // be better anchor nodes after layout.
    mAnchorMightBeSubOptimal: bool,
    // True if we should recalculate our anchor node at the next chance
    mAnchorNodeIsDirty: bool,
    // True if we are applying a scroll anchor adjustment
    mApplyingAnchorAdjustment: bool,
    // True if we should suppress anchor adjustments
    mSuppressAnchorAdjustment: bool,
    // ADAPTER: the frames whose mInScrollAnchorChain this container set (SetAnchorFlags): the anchor
    // and its ancestors up to the scrolled frame, not including it.
    mAnchorChain: Vec<nsIFrame>,
}

impl Default for ScrollAnchorContainer {
    fn default() -> Self {
        ScrollAnchorContainer {
            mAnchorNode: None,
            mLastAnchorOffset: 0,
            mHeuristic: Default::default(),
            mDisabled: false,
            mAnchorMightBeSubOptimal: false,
            mAnchorNodeIsDirty: true,
            mApplyingAnchorAdjustment: false,
            mSuppressAnchorAdjustment: false,
            mAnchorChain: Vec::new(),
        }
    }
}

impl ScrollAnchorContainer {
    /// ADAPTER: nsIFrame::Destroy's `if (IsScrollAnchor(&anchor)) anchor->InvalidateAnchor();`: the
    /// frame is noted, and its container invalidates its anchor at ScrollAnchors' next step.
    pub fn NoteFrameDestroyed(aFrame: nsIFrame) {
        if ANCHOR_FRAMES.with(|a| a.borrow().contains(&aFrame)) {
            DESTROYED_ANCHORS.with(|d| d.borrow_mut().push((aFrame, aFrame.GetContent())));
        }
    }

    // Gecko: layout/generic/ScrollAnchorContainer.h ScrollAnchorContainer::AnchorNode
    pub fn AnchorNode(&self) -> Option<nsIFrame> {
        self.mAnchorNode
    }
}

// Gecko: layout/generic/ScrollAnchorContainer.cpp ScrollAnchorContainer::DisablingHeuristic::Reset
impl ScrollAnchorContainer_DisablingHeuristic {
    pub fn Reset(&mut self) {
        self.mConsecutiveScrollAnchoringAdjustments = 0;
        self.mConsecutiveScrollAnchoringAdjustmentLength = 0;
        self.mTimeStamp = None;
    }

    // Gecko: layout/generic/ScrollAnchorContainer.cpp ScrollAnchorContainer::DisablingHeuristic::AdjustmentMade
    // Returns true if anchoring should be disabled.
    pub fn AdjustmentMade(&mut self, aAdjustment: nscoord) -> bool {
        // A reasonably large number of times that we want to check for this. If we haven't hit this
        // limit after these many attempts we assume we'll never hit it.
        //
        // This is to prevent the number getting too large and making the limit round to zero by mere
        // precision error.
        //
        // 100k should be enough for anyone :)
        const kAnchorCheckCountLimit: u32 = 100000;

        // Zero-length adjustments are common & don't have side effects, so we don't want them to
        // consider them here; they'd bias our average towards 0.
        MOZ_ASSERT!(aAdjustment != 0, "Don't call this API for zero-length adjustments");

        let maxConsecutiveAdjustments = layout_css_scroll_anchoring_max_consecutive_adjustments;

        if maxConsecutiveAdjustments == 0 {
            return false;
        }

        // We don't high resolution for this timestamp.
        let now = std::time::Instant::now();
        let count = self.mConsecutiveScrollAnchoringAdjustments;
        self.mConsecutiveScrollAnchoringAdjustments = count.saturating_add(1);
        if count == 0 {
            MOZ_ASSERT!(self.mTimeStamp.is_none());
            self.mTimeStamp = Some(now);
        } else {
            let timeoutMs = layout_css_scroll_anchoring_max_consecutive_adjustments_timeout_ms;
            if timeoutMs != 0 && self.mTimeStamp.is_some_and(|t| (now - t).as_secs_f64() * 1000.0 > timeoutMs as f64) {
                self.Reset();
                return false;
            }
        }

        self.mConsecutiveScrollAnchoringAdjustmentLength = self.mConsecutiveScrollAnchoringAdjustmentLength.saturating_add(aAdjustment);

        let consecutiveAdjustments = self.mConsecutiveScrollAnchoringAdjustments;
        if consecutiveAdjustments < maxConsecutiveAdjustments || consecutiveAdjustments > kAnchorCheckCountLimit {
            return false;
        }

        let cssPixels = self.mConsecutiveScrollAnchoringAdjustmentLength as f64 / AppUnitsPerCSSPixel() as f64;
        let average = cssPixels / consecutiveAdjustments as f64;
        let minAverage = layout_css_scroll_anchoring_min_average_adjustment_threshold;
        if average.abs() >= minAverage as f64 {
            return false;
        }

        // NOT PORTED: the console warning ScrollAnchoringDisabledInContainer.
        true
    }
}

/// ADAPTER: what the containers read of the scroll containers that Gecko's ScrollContainerFrame
/// would hold: the canvas (the root's scrolled frame), the root element's frame, the root scroll
/// port's size and each container's offset (app units). The offsets change with the adjustments.
pub struct ScrollAnchorContext {
    pub mCanvas: nsIFrame,
    pub mRootElementFrame: Option<nsIFrame>,
    pub mViewportSize: nsSize,
    pub mPositions: HashMap<ScrollAnchorScroller, nsPoint>,
}

impl ScrollAnchorContext {
    fn GetScrollPosition(&self, aScroller: ScrollAnchorScroller) -> nsPoint {
        self.mPositions.get(&aScroller).copied().unwrap_or_default()
    }
}

/// ADAPTER: the scroll anchor containers of a document and the PresShell's part of scroll anchoring
/// (mPendingScrollAnchorSelection, FlushPendingScrollAnchorSelections and
/// FlushPendingScrollAnchorAdjustments), with the container methods that reach the frames or another
/// container (FindFor, InvalidateAnchor's forwarding). See the file comment.
#[derive(Default)]
pub struct ScrollAnchors {
    mContainers: HashMap<ScrollAnchorScroller, ScrollAnchorContainer>,
    // Gecko: PresShell::mPendingScrollAnchorSelection
    mPendingScrollAnchorSelection: HashSet<ScrollAnchorScroller>,
    // The offset each container was last laid out at: a flush that brings another one scrolled it
    // (ScrollContainerFrame::ScrollToImpl's mAnchor.UserScrolled(), for the user's and the page's
    // scrolls alike).
    mLastPositions: HashMap<ScrollAnchorScroller, nsPoint>,
}

impl ScrollAnchors {
    /// The frame of the scroll container (Gecko: ScrollAnchorContainer::Frame, the
    /// ScrollContainerFrame): the root element's frame stands for the root's (its style and writing
    /// mode); None when the element is no longer a scroll container.
    fn Frame(&self, aContext: &ScrollAnchorContext, aScroller: ScrollAnchorScroller) -> Option<nsIFrame> {
        match aScroller {
            ScrollAnchorScroller::Root => aContext.mRootElementFrame,
            ScrollAnchorScroller::Element(n) => nsIContent::FromNodeId(n).GetPrimaryFrame().filter(|&f| IsScrollContainerStandIn(f)),
        }
    }

    /// The scrolled frame (Gecko: ScrollContainerFrame::mScrolledFrame).
    fn ScrolledFrame(&self, aContext: &ScrollAnchorContext, aScroller: ScrollAnchorScroller) -> Option<nsIFrame> {
        match aScroller {
            ScrollAnchorScroller::Root => Some(aContext.mCanvas),
            ScrollAnchorScroller::Element(_) => self.Frame(aContext, aScroller),
        }
    }

    /// The scroll container of an element scroll container stand-in's frame.
    fn ScrollerOf(aFrame: nsIFrame) -> Option<ScrollAnchorScroller> {
        if !IsScrollContainerStandIn(aFrame) {
            return None;
        }
        aFrame.GetContent().filter(|c| c.Id() < kSyntheticContentBase).map(|c| ScrollAnchorScroller::Element(c.Id()))
    }

    // Gecko: layout/generic/ScrollAnchorContainer.cpp ScrollAnchorContainer::FindFor
    // Returns the nearest scroll anchor container that could select aFrame as an anchor node.
    // (nsLayoutUtils::GetNearestScrollContainerFrame(aFrame->GetParent(), SCROLLABLE_SAME_DOC |
    // SCROLLABLE_INCLUDE_HIDDEN))
    pub fn FindFor(aContext: &ScrollAnchorContext, aFrame: nsIFrame) -> Option<ScrollAnchorScroller> {
        let mut f = aFrame.GetParent();
        while let Some(p) = f {
            if p == aContext.mCanvas {
                return Some(ScrollAnchorScroller::Root);
            }
            if let Some(s) = Self::ScrollerOf(p) {
                return Some(s);
            }
            f = p.GetParent();
        }
        None
    }

    fn Container(&mut self, aScroller: ScrollAnchorScroller) -> &mut ScrollAnchorContainer {
        self.mContainers.entry(aScroller).or_default()
    }

    /// nsIFrame::IsInScrollAnchorChain: whether a container's anchor is this frame or a descendant of
    /// it, below the container's scrolled frame.
    pub fn IsInScrollAnchorChain(&self, aFrame: nsIFrame) -> bool {
        self.mContainers.values().any(|c| c.mAnchorChain.contains(&aFrame))
    }

    /// The scroll port in the coordinates of the scrolled content (Gecko:
    /// ScrollContainerFrame::GetVisualOptimalViewingRect, the scroll port deflated by scroll-padding):
    /// the root's is the viewport at the root offset; an element's is its padding box moved by its
    /// offset. ADAPTER: no visual viewport other than the layout one.
    fn GetVisualOptimalViewingRect(&self, aContext: &ScrollAnchorContext, aScroller: ScrollAnchorScroller) -> nsRect {
        let pos = aContext.GetScrollPosition(aScroller);
        let frame = self.Frame(aContext, aScroller);
        let mut rect = match aScroller {
            ScrollAnchorScroller::Root => nsRect::new(pos.x, pos.y, aContext.mViewportSize.width, aContext.mViewportSize.height),
            ScrollAnchorScroller::Element(_) => match frame {
                Some(f) => f.GetPaddingRectRelativeToSelf() + pos,
                None => return nsRect::default(),
            },
        };
        if let Some(f) = frame {
            rect.Deflate__nsMargin(GetScrollPadding(f, rect.Size()));
        }
        rect
    }

    // Gecko: layout/generic/ScrollAnchorContainer.cpp FindScrollAnchoringBoundingRect
    /**
     * Compute the scrollable overflow rect [1] of aCandidate relative to aScrollFrame with all
     * transforms applied.
     *
     * The specification is ambiguous about what can be selected as a scroll anchor, which makes the
     * scroll anchoring bounding rect partially undefined [2]. This code attempts to match the
     * implementation in Blink.
     *
     * An additional unspecified behavior is that any scrollable overflow before the border start
     * edge in the block axis of aScrollFrame should be clamped. This is to prevent absolutely
     * positioned descendant elements from being able to trigger scroll adjustments [3].
     *
     * [1] https://drafts.csswg.org/css-scroll-anchoring-1/#scroll-anchoring-bounding-rect
     * [2] https://github.com/w3c/csswg-drafts/issues/3478
     * [3] https://bugzilla.mozilla.org/show_bug.cgi?id=1519541
     */
    // ADAPTER: relative to the scrolled frame (see the file comment), less the offsets of the element
    // scroll containers between them, whose children are not moved here (an overflow-anchor: none
    // container the search went into). The scrollable overflow of a transformed frame is its border
    // box (the port keeps no pre-transform overflow), and that of an element scroll container stand-in
    // too (its stored overflow holds its scrolled content, which Gecko's scroll frame clips).
    fn FindScrollAnchoringBoundingRect(&self, aContext: &ScrollAnchorContext, aScrolledFrame: nsIFrame, aCandidate: nsIFrame) -> nsRect {
        MOZ_ASSERT!(nsLayoutUtils::IsProperAncestorFrame(aScrolledFrame, aCandidate));
        let mut result = if aCandidate.GetContent().is_some_and(|c| c.IsText()) {
            // This is a frame for a text node. The spec says we need to accumulate the union of all
            // line boxes in the coordinate space of the scroll frame accounting for transforms.
            //
            // To do this, we translate and accumulate the overflow rect for each text continuation to
            // the coordinate space of the nearest ancestor block frame. Then we transform the
            // resulting rect into the coordinate space of the scroll frame.
            //
            // Transforms aren't allowed on non-replaced inline boxes, so we can assume that these text
            // node continuations will have the same transform as their nearest block ancestor. And it
            // should be faster to transform their union rather than individually transforming each
            // overflow rect
            let blockAncestor = nsLayoutUtils::FindNearestBlockAncestor(aCandidate).map(|b| b.0).unwrap_or(aScrolledFrame);
            let mut bounding = nsRect::default();
            let mut continuation = Some(aCandidate.FirstContinuation());
            while let Some(c) = continuation {
                let overflowRect = c.ScrollableOverflowRect() + c.GetOffsetTo(blockAncestor);
                bounding = bounding.Union(overflowRect);
                continuation = c.GetNextContinuation();
            }
            if blockAncestor == aScrolledFrame {
                bounding
            } else {
                nsLayoutUtils::TransformFrameRectToAncestor(blockAncestor, bounding, aScrolledFrame)
            }
        } else {
            let borderRect = aCandidate.GetRectRelativeToSelf();
            let mut overflowRect =
                if aCandidate.IsTransformed() || IsScrollContainerStandIn(aCandidate) { borderRect } else { aCandidate.ScrollableOverflowRect() };

            NS_ASSERTION!(
                overflowRect.Contains__nsRect(borderRect),
                "overflow rect must include border rect, and the clamping logic here depends on that"
            );

            // Clamp the scrollable overflow rect to the border start edge on the block axis of the
            // scroll frame
            // (WritingMode::BlockDir::TB: horizontal-tb only, see CanMaintainAnchor)
            overflowRect.SetBoxY(borderRect.Y(), overflowRect.YMost());

            nsLayoutUtils::TransformFrameRectToAncestor(aCandidate, overflowRect, aScrolledFrame)
        };
        let mut f = aCandidate.GetParent();
        while let Some(p) = f {
            if p == aScrolledFrame {
                break;
            }
            if let Some(s) = Self::ScrollerOf(p) {
                let pos = aContext.GetScrollPosition(s);
                result = result - pos;
            }
            f = p.GetParent();
        }
        result
    }

    // Gecko: layout/generic/ScrollAnchorContainer.cpp FindScrollAnchoringBoundingOffset
    /**
     * Compute the offset between the scrollable overflow rect start edge of aCandidate and the
     * scroll-port start edge of aScrollContainerFrame, in the block axis of aScrollContainerFrame.
     */
    // ADAPTER: the scroll port's start edge is the offset (the scrolled content's coordinates).
    fn FindScrollAnchoringBoundingOffset(&self, aContext: &ScrollAnchorContext, aScroller: ScrollAnchorScroller, aCandidate: nsIFrame) -> nscoord {
        let Some(scrolled) = self.ScrolledFrame(aContext, aScroller) else { return 0 };
        let bounding = self.FindScrollAnchoringBoundingRect(aContext, scrolled, aCandidate);
        let origin = match aScroller {
            ScrollAnchorScroller::Root => 0,
            ScrollAnchorScroller::Element(_) => self.Frame(aContext, aScroller).map_or(0, |f| f.GetPaddingRectRelativeToSelf().y),
        };
        bounding.Y() - origin - aContext.GetScrollPosition(aScroller).y
    }

    // Gecko: layout/generic/ScrollAnchorContainer.cpp ScrollAnchorContainer::CanMaintainAnchor
    // Returns true if this scroll frame can maintain an anchor node at the moment.
    pub fn CanMaintainAnchor(&self, aContext: &ScrollAnchorContext, aScroller: ScrollAnchorScroller) -> bool {
        if !layout_css_scroll_anchoring_enabled {
            return false;
        }

        // If we've been disabled due to heuristics, we don't anchor anymore.
        if self.mContainers.get(&aScroller).is_some_and(|c| c.mDisabled) {
            return false;
        }

        let frame = self.Frame(aContext, aScroller);
        if aScroller != ScrollAnchorScroller::Root && frame.is_none() {
            return false;
        }

        // Don't select a scroll anchor if the scroll frame has `overflow-anchor: none`.
        // ADAPTER: the root scroll frame's style is an anonymous box's, where overflow-anchor (not
        // inherited) is auto; an element's is its own.
        if let (ScrollAnchorScroller::Element(_), Some(f)) = (aScroller, frame) {
            if f.Style().get_box().clone_overflow_anchor() != mrt_style::style::computed_values::overflow_anchor::T::Auto {
                return false;
            }
        }

        // ADAPTER: horizontal-tb only.
        if frame.is_some_and(|f| f.GetWritingMode().IsVertical()) {
            return false;
        }

        // Or if the scroll frame has not been scrolled from the logical origin of the block axis.
        // This is not in the specification [1], but Blink does this [2].
        //
        // [1] https://github.com/w3c/csswg-drafts/issues/3319
        // [2]
        // https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/scroll_anchor.cc;l=551;drc=f1eab630d343484302ee9bea91f515f1a1dd0891
        let pos = aContext.GetScrollPosition(aScroller);
        let blockOffset = pos.y;
        if blockOffset == 0 {
            return false;
        }

        // Or if there is perspective that could affect the scrollable overflow rect for descendant
        // frames. This is not in the specification as Blink doesn't share this behavior with
        // perspective [1].
        //
        // [1] https://github.com/w3c/csswg-drafts/issues/3322
        if let (ScrollAnchorScroller::Element(_), Some(f)) = (aScroller, frame) {
            if !matches!(f.Style().get_box().clone_perspective(), mrt_style::style::values::generics::box_::GenericPerspective::None) {
                return false;
            }
        }

        true
    }

    // Gecko: layout/generic/ScrollAnchorContainer.cpp SetAnchorFlags
    // ADAPTER: the chain is recorded on the container (mAnchorChain) and the anchor in ANCHOR_FRAMES.
    fn SetAnchorFlags(&mut self, aContext: &ScrollAnchorContext, aScroller: ScrollAnchorScroller, aAnchorNode: nsIFrame, aInScrollAnchorChain: bool) {
        let scrolled = self.ScrolledFrame(aContext, aScroller);
        let container = self.Container(aScroller);
        if aInScrollAnchorChain {
            container.mAnchorChain.clear();
            let mut frame = Some(aAnchorNode);
            while let Some(f) = frame {
                if Some(f) == scrolled {
                    break;
                }
                container.mAnchorChain.push(f);
                frame = f.GetParent();
            }
            ANCHOR_FRAMES.with(|a| a.borrow_mut().insert(aAnchorNode));
        } else {
            container.mAnchorChain.clear();
            ANCHOR_FRAMES.with(|a| a.borrow_mut().remove(&aAnchorNode));
        }
        // NOT PORTED: layout.css.scroll-anchoring.highlight (it paints the anchor).
    }

    // Gecko: layout/generic/ScrollAnchorContainer.cpp ScrollAnchorContainer::SelectAnchor
    /**
     * Find a suitable anchor node among the descendants of the scrollable frame. This should only be
     * called after the scroll anchor has been invalidated.
     */
    pub fn SelectAnchor(&mut self, aContext: &ScrollAnchorContext, aScroller: ScrollAnchorScroller) {
        let Some(scrolled) = self.ScrolledFrame(aContext, aScroller) else { return };
        MOZ_ASSERT!(self.Container(aScroller).mAnchorNodeIsDirty);

        // Select a new scroll anchor
        let oldAnchor = self.Container(aScroller).mAnchorNode;
        let anchor = if self.CanMaintainAnchor(aContext, aScroller) { self.FindAnchorIn(aContext, aScroller, scrolled) } else { None };
        let container = self.Container(aScroller);
        container.mAnchorNode = anchor;
        container.mAnchorMightBeSubOptimal = anchor.is_some_and(|a| a.HasAnyStateBits(NS_FRAME_HAS_DIRTY_CHILDREN));

        // Update the anchor flags if needed
        if oldAnchor != anchor {
            // Unset all flags for the old scroll anchor
            if let Some(old) = oldAnchor {
                self.SetAnchorFlags(aContext, aScroller, old, false);
            }

            // Set all flags for the new scroll anchor
            if let Some(new) = anchor {
                // Anchor selection will never select a descendant of a nested scroll frame which
                // maintains an anchor, so we can set flags without conflicting with other scroll
                // anchor containers.
                self.SetAnchorFlags(aContext, aScroller, new, true);
            }
        }

        // Calculate the position to use for scroll adjustments
        let offset = match anchor {
            Some(a) => self.FindScrollAnchoringBoundingOffset(aContext, aScroller, a),
            None => 0,
        };
        let container = self.Container(aScroller);
        container.mLastAnchorOffset = offset;
        container.mAnchorNodeIsDirty = false;
    }

    // Gecko: layout/generic/ScrollAnchorContainer.cpp ScrollAnchorContainer::UserScrolled
    /**
     * Notify the scroll anchor container that its scroll frame has been scrolled by a user and
     * should invalidate itself.
     */
    pub fn UserScrolled(&mut self, aContext: &ScrollAnchorContext, aScroller: ScrollAnchorScroller) {
        if self.Container(aScroller).mApplyingAnchorAdjustment {
            return;
        }
        self.InvalidateAnchor(aContext, aScroller, true);

        // (layout.css.scroll-anchoring.reset-heuristic-during-animation is false, and there is no
        // APZ scroll)
        self.Container(aScroller).mHeuristic.Reset();
    }

    // Gecko: layout/generic/ScrollAnchorContainer.cpp ScrollAnchorContainer::AdjustmentMade
    fn AdjustmentMade(&mut self, aScroller: ScrollAnchorScroller, aAdjustment: nscoord) {
        let container = self.Container(aScroller);
        MOZ_ASSERT!(!container.mDisabled, "How?");
        container.mDisabled = container.mHeuristic.AdjustmentMade(aAdjustment);
    }

    // Gecko: layout/generic/ScrollAnchorContainer.cpp ScrollAnchorContainer::SuppressAdjustments
    /**
     * Notify the scroll anchor container that it should suppress any scroll adjustment that may
     * happen after the next layout flush.
     */
    pub fn SuppressAdjustments(&mut self, aContext: &ScrollAnchorContext, aScroller: ScrollAnchorScroller) {
        self.Container(aScroller).mSuppressAnchorAdjustment = true;

        // Forward to our parent if appropriate, that is, if we don't maintain an anchor, and we can't
        // maintain one.
        //
        // Note that we need to check !CanMaintainAnchor(), instead of just whether our frame is in
        // the anchor chain of our ancestor as InvalidateAnchor() does, given some suppression
        // triggers apply even for nodes that are not in the anchor chain.
        if self.Container(aScroller).mAnchorNode.is_none() && !self.CanMaintainAnchor(aContext, aScroller) {
            if let Some(parent) = self.Frame(aContext, aScroller).filter(|_| aScroller != ScrollAnchorScroller::Root).and_then(|f| Self::FindFor(aContext, f)) {
                self.SuppressAdjustments(aContext, parent);
            }
        }
    }

    // Gecko: layout/generic/ScrollAnchorContainer.cpp ScrollAnchorContainer::InvalidateAnchor
    /**
     * Notify that a scroll anchor node has been destroyed, or that the anchor node should be
     * reselected (`aSchedule`: ScheduleSelection::Yes).
     */
    pub fn InvalidateAnchor(&mut self, aContext: &ScrollAnchorContext, aScroller: ScrollAnchorScroller, aSchedule: bool) {
        if let Some(anchor) = self.Container(aScroller).mAnchorNode {
            self.SetAnchorFlags(aContext, aScroller, anchor, false);
        } else if let Some(scrolled) = self.ScrolledFrame(aContext, aScroller).filter(|_| aScroller != ScrollAnchorScroller::Root) {
            if self.IsInScrollAnchorChain(scrolled) {
                // We don't maintain an anchor, and our scrolled frame is in the anchor chain of an
                // ancestor. Invalidate that anchor.
                //
                // NOTE: Intentionally not forwarding aSchedule: Scheduling is always safe and not
                // doing so is just an optimization.
                if let Some(parent) = Self::FindFor(aContext, scrolled) {
                    self.InvalidateAnchor(aContext, parent, true);
                }
            }
        }
        let container = self.Container(aScroller);
        container.mAnchorNode = None;
        container.mAnchorMightBeSubOptimal = false;
        container.mAnchorNodeIsDirty = true;
        container.mLastAnchorOffset = 0;

        if !self.CanMaintainAnchor(aContext, aScroller) || !aSchedule {
            return;
        }

        // Frame()->PresShell()->PostPendingScrollAnchorSelection(this);
        self.mPendingScrollAnchorSelection.insert(aScroller);
    }

    // Gecko: layout/generic/ScrollAnchorContainer.cpp ScrollAnchorContainer::ApplyAdjustments
    /**
     * Apply compensating scroll adjustments to keep the anchor node in the same relative position
     * after the scroll anchor's frames change.
     */
    // ADAPTER: the new offset goes to aContext.mPositions (ScrollToInternal: clamped to the scroll
    // range and to whole CSS pixels, as the runtime's offsets are); true when it moved.
    pub fn ApplyAdjustments(&mut self, aContext: &mut ScrollAnchorContext, aScroller: ScrollAnchorScroller) -> bool {
        let pos = aContext.GetScrollPosition(aScroller);
        let c = self.Container(aScroller);
        // (NOT PORTED: HasPendingScrollRestoration, IsProcessingScrollEvent (the pref that checks it
        // is false) and a smooth scroll by script, which the runtime does not tell the layout)
        if c.mAnchorNode.is_none() || c.mAnchorNodeIsDirty || c.mDisabled || pos == nsPoint::default() {
            if c.mSuppressAnchorAdjustment {
                c.mSuppressAnchorAdjustment = false;
                self.InvalidateAnchor(aContext, aScroller, true);
            }
            return false;
        }
        let anchor = c.mAnchorNode.unwrap();

        let current = self.FindScrollAnchoringBoundingOffset(aContext, aScroller, anchor);
        let logicalAdjustment = current - self.Container(aScroller).mLastAnchorOffset;

        let maybeInvalidate = |this: &mut Self, aContext: &ScrollAnchorContext| {
            if this.Container(aScroller).mAnchorMightBeSubOptimal && layout_css_scroll_anchoring_reselect_if_suboptimal {
                this.InvalidateAnchor(aContext, aScroller, true);
            }
        };

        if logicalAdjustment == 0 {
            self.Container(aScroller).mSuppressAnchorAdjustment = false;
            maybeInvalidate(self, aContext);
            return false;
        }

        if self.Container(aScroller).mSuppressAnchorAdjustment {
            self.Container(aScroller).mSuppressAnchorAdjustment = false;
            self.InvalidateAnchor(aContext, aScroller, true);
            maybeInvalidate(self, aContext);
            return false;
        }

        self.AdjustmentMade(aScroller, logicalAdjustment);

        // (WritingMode::BlockDir::TB)
        let physicalAdjustment = nsPoint::new(0, logicalAdjustment);

        MOZ_ASSERT!(!self.Container(aScroller).mApplyingAnchorAdjustment);
        self.Container(aScroller).mApplyingAnchorAdjustment = true;
        let target = pos + physicalAdjustment;
        let newPos = nsPoint::new(pos.x, self.ClampScrollY(aContext, aScroller, target.y));
        aContext.mPositions.insert(aScroller, newPos);
        self.mLastPositions.insert(aScroller, newPos);
        self.Container(aScroller).mApplyingAnchorAdjustment = false;

        // NOT PORTED: PresShell::RootScrollFrameAdjusted (the visual viewport follows).

        // The anchor position may not be in the same relative position after adjustment. Update
        // ourselves so we have consistent state.
        let offset = self.FindScrollAnchoringBoundingOffset(aContext, aScroller, anchor);
        self.Container(aScroller).mLastAnchorOffset = offset;
        maybeInvalidate(self, aContext);
        newPos != pos
    }

    /// ADAPTER: ScrollContainerFrame::ScrollToInternal's clamping of a block offset, for the runtime:
    /// whole CSS pixels within the scroll range, as bridge.js's pageScrollTo and elementScrollTo give
    /// (the root's range: the larger of the root element's scroll size and border box, less the
    /// viewport; an element's: its scroll size less its client size, each rounded).
    fn ClampScrollY(&self, aContext: &ScrollAnchorContext, aScroller: ScrollAnchorScroller, aY: nscoord) -> nscoord {
        let px = AppUnitsPerCSSPixel() as f64;
        let max = self.ScrollRange(aContext, aScroller).unwrap_or_default().y as f64 / px;
        let y = (aY as f64 / px).round().clamp(0.0, max);
        (y * px) as nscoord
    }

    /// The largest offset of a scroll container on each axis, in app units of whole CSS pixels
    /// (Gecko: ScrollContainerFrame::GetLayoutScrollRange; see ClampScrollY); None when the element
    /// is not a scroll container or has no frame.
    pub fn ScrollRange(&self, aContext: &ScrollAnchorContext, aScroller: ScrollAnchorScroller) -> Option<nsPoint> {
        let px = AppUnitsPerCSSPixel() as f64;
        let frame = self.Frame(aContext, aScroller)?;
        let (cw, ch, sw, sh) = ClientAreaAndScrollSize(frame);
        let range = |content: f64, port: f64| ((content.round() - port.round()).max(0.0) * px) as nscoord;
        Some(match aScroller {
            ScrollAnchorScroller::Root => {
                let (size, port) = (frame.GetSize(), aContext.mViewportSize);
                nsPoint::new(
                    range(sw.max(size.width as f64 / px), port.width as f64 / px),
                    range(sh.max(size.height as f64 / px), port.height as f64 / px),
                )
            }
            ScrollAnchorScroller::Element(_) => nsPoint::new(range(sw, cw), range(sh, ch)),
        })
    }

    // Gecko: layout/generic/ScrollAnchorContainer.cpp ScrollAnchorContainer::ExamineAnchorCandidate
    // Examines a frame to see if it could be a scroll anchor (see ExamineResult).
    // ADAPTER: content Gecko would make chrome-only (native anonymous) is the port's synthetic
    // content (the ::marker container and its text); its text is excluded, its elements are pseudo-
    // elements. Anonymous boxes are the frames without content (see ComputedStyle_LineLayoutAdapter).
    fn ExamineAnchorCandidate(&self, aContext: &ScrollAnchorContext, aScroller: ScrollAnchorScroller, aScrolled: nsIFrame, aFrame: nsIFrame) -> ScrollAnchorContainer_ExamineResult {
        use ScrollAnchorContainer_ExamineResult::*;
        let content = aFrame.GetContent();
        let isText = content.is_some_and(|c| c.IsText());
        let isContinuation = aFrame.GetPrevContinuation().is_some();

        if isText && isContinuation {
            return Exclude;
        }

        // Check if the author has opted out of scroll anchoring for this frame and its descendants.
        if aFrame.Style().get_box().clone_overflow_anchor() == mrt_style::style::computed_values::overflow_anchor::T::None {
            return Exclude;
        }

        // Sticky positioned elements can move with the scroll frame, making them unsuitable scroll
        // anchors. This isn't in the specification yet [1], but matches Blink's implementation.
        //
        // [1] https://github.com/w3c/csswg-drafts/issues/3319
        if aFrame.IsStickyPositioned() {
            return Exclude;
        }

        // The frame for a <br> element has a non-zero area, but Blink treats them as if they have no
        // area, so exclude them specially.
        if aFrame.IsBrFrame() {
            return Exclude;
        }

        // Exclude frames that aren't accessible to content.
        let isChrome = content.is_some_and(|c| c.Id() >= kSyntheticContentBase);
        let isPseudo = !isText;
        if isChrome && !isPseudo {
            return Exclude;
        }

        let isReplaced = aFrame.IsReplaced();
        let isNonReplacedInline = aFrame.StyleDisplay().IsInlineInsideStyle() && !isReplaced;

        let isAnonBox = content.is_none();

        // See if this frame has or could maintain its own anchor node.
        let isScrollableWithAnchor = match Self::ScrollerOf(aFrame) {
            Some(s) => self.mContainers.get(&s).is_some_and(|c| c.mAnchorNode.is_some()) || self.CanMaintainAnchor(aContext, s),
            None => false,
        };

        // We don't allow scroll anchors to be selected inside of nested scrollable frames which
        // maintain an anchor node as it's not clear how an anchor adjustment should apply to multiple
        // scrollable frames.
        //
        // It is important to descend into _some_ scrollable frames, specially overflow: hidden, as
        // those don't generally maintain their own anchors, and it is a common case in the wild where
        // scroll anchoring ought to work.
        //
        // We also don't allow scroll anchors to be selected inside of replaced elements (like <img>,
        // <video>, <svg>...) as they behave atomically. SVG uses a different layout model than CSS,
        // and the specification doesn't say it should apply anyway.
        //
        // [1] https://github.com/w3c/csswg-drafts/issues/3477
        let canDescend = !isScrollableWithAnchor && !isReplaced;

        // Non-replaced inline boxes (including ruby frames) and anon boxes are not acceptable anchors,
        // so we descend if possible, or otherwise exclude them altogether.
        if !isText && (isNonReplacedInline || isAnonBox) {
            if canDescend {
                return PassThrough;
            }
            return Exclude;
        }

        // Find the scroll anchoring bounding rect.
        let rect = self.FindScrollAnchoringBoundingRect(aContext, aScrolled, aFrame);

        // Check if this frame is visible in the scroll port. This will exclude rects with zero sized
        // area. The specification is ambiguous about this [1], but this matches Blink's
        // implementation.
        //
        // [1] https://github.com/w3c/csswg-drafts/issues/3483
        let mut visibleRect = nsRect::default();
        if !visibleRect.IntersectRect(rect, self.GetVisualOptimalViewingRect(aContext, aScroller)) {
            return Exclude;
        }

        // It's not clear what the scroll anchoring bounding rect is, for elements fragmented in the
        // block direction (e.g. across column or page breaks).
        //
        // Inline-fragmented elements other than text shouldn't get here because of the
        // isNonReplacedInline check.
        //
        // For text nodes that are fragmented, it's specified that we need to consider the union of
        // its line boxes.
        //
        // So for text nodes we handle them by including the union of line boxes in the bounding rect
        // of the primary frame, and not selecting any continuations.
        //
        // For block-outside elements we choose to consider the bounding rect of each frame
        // individually, allowing ourselves to descend into any frame, but only selecting a frame if
        // it's not a continuation.
        if canDescend && isContinuation {
            return PassThrough;
        }

        // If this frame is fully visible, then select it as the scroll anchor.
        if visibleRect.IsEqualEdges(rect) {
            return Accept;
        }

        // If we can't descend into this frame, then select it as the scroll anchor.
        if !canDescend {
            return Accept;
        }

        // It must be partially visible and we can descend into this frame. Examine its children for a
        // better scroll anchor or fall back to this one.
        Traverse
    }

    // Gecko: layout/generic/ScrollAnchorContainer.cpp ScrollAnchorContainer::FindAnchorIn
    // Find the first selectable anchor in a frame's child lists, in DOM order.
    fn FindAnchorIn(&self, aContext: &ScrollAnchorContext, aScroller: ScrollAnchorScroller, aFrame: nsIFrame) -> Option<nsIFrame> {
        let scrolled = self.ScrolledFrame(aContext, aScroller)?;
        // Visit the child lists of this frame
        // ADAPTER: the container's lists and the base class's (the absolute lists), each once.
        let mut lists = Vec::new();
        aFrame.GetChildLists(&mut lists);
        aFrame.nsIFrame_GetChildLists(&mut lists);
        let mut seen = HashSet::new();
        for list in &lists {
            if !seen.insert(list.mID) {
                continue;
            }
            // Skip child lists that contain out-of-flow frames, we'll visit them by following
            // placeholders in the in-flow lists so that we visit these frames in DOM order.
            // XXX do we actually need to exclude FrameChildListID::OverflowOutOfFlow too?
            if list.mID == FrameChildListID::Absolute || list.mID == FrameChildListID::Float || list.mID == FrameChildListID::OverflowOutOfFlow {
                continue;
            }

            // Search the child list, and return if we selected an anchor
            if let Some(anchor) = self.FindAnchorInList(aContext, aScroller, scrolled, &list.mList) {
                return Some(anchor);
            }
        }

        // The spec requires us to do an extra pass to visit absolutely positioned frames a second
        // time after all the children of their containing block have been visited.
        //
        // It's not clear why this is needed [1], but it matches Blink's implementation, and is needed
        // for a WPT test.
        //
        // [1] https://github.com/w3c/csswg-drafts/issues/3465
        if let Some(absPosList) = lists.iter().find(|l| l.mID == FrameChildListID::Absolute) {
            if let Some(anchor) = self.FindAnchorInList(aContext, aScroller, scrolled, &absPosList.mList) {
                return Some(anchor);
            }
        }

        None
    }

    // Gecko: layout/generic/ScrollAnchorContainer.cpp ScrollAnchorContainer::FindAnchorInList
    fn FindAnchorInList(&self, aContext: &ScrollAnchorContext, aScroller: ScrollAnchorScroller, aScrolled: nsIFrame, aFrameList: &nsFrameList) -> Option<nsIFrame> {
        use ScrollAnchorContainer_ExamineResult::*;
        for mut child in aFrameList {
            // If this is a placeholder, try to follow it to the out of flow frame.
            let realFrame = nsPlaceholderFrame::GetRealFrameFor(child);
            if child != realFrame {
                // If the out of flow frame is not a descendant of our scroll frame, then it must have
                // a different containing block and cannot be an anchor node.
                if !nsLayoutUtils::IsProperAncestorFrame(aScrolled, realFrame) {
                    continue;
                }
                child = realFrame;
            }

            // Perform the candidate examination algorithm
            let examine = self.ExamineAnchorCandidate(aContext, aScroller, aScrolled, child);

            // See the comment before the definition of `ExamineResult` in
            // `ScrollAnchorContainer.h` for an explanation of this behavior.
            match examine {
                Exclude => continue,
                PassThrough => {
                    let Some(candidate) = self.FindAnchorIn(aContext, aScroller, child) else { continue };
                    return Some(candidate);
                }
                Traverse => {
                    let Some(candidate) = self.FindAnchorIn(aContext, aScroller, child) else { return Some(child) };
                    return Some(candidate);
                }
                Accept => return Some(child),
            }
        }
        None
    }

    /// ADAPTER: what the runtime's flush tells about the offsets before the reflow: a container whose
    /// offset differs from the one it was last laid out at was scrolled (by the owner in the tab or by
    /// the page: ScrollContainerFrame::ScrollToImpl's mAnchor.UserScrolled()); and the anchors whose
    /// frames were destroyed since are invalidated (nsIFrame::Destroy). Containers whose element is no
    /// longer a scroll container are forgotten.
    pub fn NoteScrollPositions(&mut self, aContext: &ScrollAnchorContext) {
        let destroyed = DESTROYED_ANCHORS.with(|d| std::mem::take(&mut *d.borrow_mut()));
        for (frame, content) in destroyed {
            let owner = self.mContainers.iter().find(|(_, c)| c.mAnchorNode == Some(frame)).map(|(&s, _)| s);
            if let Some(s) = owner {
                // (its frames are gone: the chain is dropped without touching them)
                ANCHOR_FRAMES.with(|a| a.borrow_mut().remove(&frame));
                self.Container(s).mAnchorChain.clear();
                self.Container(s).mAnchorNode = None;
                // ADAPTER: the port rebuilds an element's frames for any restyle that changes its
                // layout, where Gecko reflows the frames it has (only a few changes, display or
                // position from or to absolute, reconstruct them). When the anchor's content has a
                // frame again in the same scroll container, it stays the anchor, with its last offset
                // and any suppression, as it would in Gecko; otherwise it is reselected.
                let scrolled = self.ScrolledFrame(aContext, s);
                let successor = content
                    .and_then(|c| c.GetPrimaryFrame())
                    .filter(|&f| f != frame && scrolled.is_some_and(|sf| nsLayoutUtils::IsProperAncestorFrame(sf, f)));
                match successor {
                    Some(new) => {
                        self.Container(s).mAnchorNode = Some(new);
                        self.SetAnchorFlags(aContext, s, new, true);
                    }
                    None => self.InvalidateAnchor(aContext, s, true),
                }
            }
        }
        let gone: Vec<ScrollAnchorScroller> =
            self.mContainers.keys().copied().filter(|&s| s != ScrollAnchorScroller::Root && self.Frame(aContext, s).is_none()).collect();
        for s in gone {
            if let Some(c) = self.mContainers.remove(&s) {
                if let Some(a) = c.mAnchorNode {
                    ANCHOR_FRAMES.with(|set| set.borrow_mut().remove(&a));
                }
            }
            self.mPendingScrollAnchorSelection.remove(&s);
            self.mLastPositions.remove(&s);
        }
        let mut scrollers: Vec<ScrollAnchorScroller> = aContext.mPositions.keys().chain(self.mLastPositions.keys()).copied().collect();
        scrollers.sort();
        scrollers.dedup();
        for s in scrollers {
            let now = aContext.GetScrollPosition(s);
            let last = self.mLastPositions.get(&s).copied().unwrap_or_default();
            if now != last {
                if s == ScrollAnchorScroller::Root || self.Frame(aContext, s).is_some() {
                    self.UserScrolled(aContext, s);
                }
                if now == nsPoint::default() {
                    self.mLastPositions.remove(&s);
                } else {
                    self.mLastPositions.insert(s, now);
                }
            }
        }
    }

    // Gecko: layout/base/PresShell.cpp PresShell::FlushPendingScrollAnchorSelections
    // (at the start of PresShell::DoReflow)
    pub fn FlushPendingScrollAnchorSelections(&mut self, aContext: &ScrollAnchorContext) {
        let mut pending: Vec<ScrollAnchorScroller> = self.mPendingScrollAnchorSelection.drain().collect();
        pending.sort();
        for scroll in pending {
            if self.ScrolledFrame(aContext, scroll).is_some() && self.Container(scroll).mAnchorNodeIsDirty {
                self.SelectAnchor(aContext, scroll);
            }
        }
    }

    // Gecko: layout/base/PresShell.cpp PresShell::FlushPendingScrollAnchorAdjustments
    // (after PresShell::ProcessReflowCommands' reflow). ADAPTER: every container that has an anchor
    // (Gecko posts each scroll container that its reflow reached, ScrollContainerFrame::DidReflow); the
    // ones whose offset moved are returned.
    pub fn FlushPendingScrollAnchorAdjustments(&mut self, aContext: &mut ScrollAnchorContext) -> Vec<ScrollAnchorScroller> {
        let mut scrollers: Vec<ScrollAnchorScroller> = self.mContainers.keys().copied().collect();
        scrollers.sort();
        let mut moved = Vec::new();
        for scroll in scrollers {
            if self.ApplyAdjustments(aContext, scroll) {
                moved.push(scroll);
            }
        }
        moved
    }

    /// The suppression triggers and the overflow-anchor changes of a restyle (Gecko:
    /// nsIFrame::DidSetComputedStyle and RestyleManager::ProcessPostTraversal's
    /// AddPendingScrollAnchorSuppression), called with each restyled element's old style on its frame
    /// and its new style: before the frames change. Returns the elements whose after-change scroll
    /// anchor container is to be suppressed once the frames are rebuilt (AfterFrameChanges).
    /// https://drafts.csswg.org/css-scroll-anchoring/#suppression-triggers
    pub fn NoteStyleChange(&mut self, aContext: &ScrollAnchorContext, aElement: u32, aNewStyle: Option<&ComputedValues>) -> bool {
        let frame = nsIContent::FromNodeId(aElement).GetPrimaryFrame();
        let oldStyle = frame.map(|f| f.Style());
        let mut suppressAfter = false;
        if let (Some(f), Some(old), Some(new)) = (frame, oldStyle.as_ref(), aNewStyle) {
            // (nsIFrame::DidSetComputedStyle)
            let mut needScrollAnchorSuppression = false;

            let (om, nm) = (old.get_margin(), new.get_margin());
            if om.margin_top != nm.margin_top || om.margin_right != nm.margin_right || om.margin_bottom != nm.margin_bottom || om.margin_left != nm.margin_left {
                needScrollAnchorSuppression = true;
            }

            let (op, np) = (old.get_padding(), new.get_padding());
            if op.padding_top != np.padding_top || op.padding_right != np.padding_right || op.padding_bottom != np.padding_bottom || op.padding_left != np.padding_left {
                needScrollAnchorSuppression = true;
            }

            if old.get_box().clone_overflow_anchor() != new.get_box().clone_overflow_anchor() {
                if let Some(container) = Self::FindFor(aContext, f) {
                    self.InvalidateAnchor(aContext, container, true);
                }
                if let Some(s) = Self::ScrollerOf(f) {
                    self.InvalidateAnchor(aContext, s, true);
                }
            }

            if self.IsInScrollAnchorChain(f) {
                let (opos, npos) = (old.get_position(), new.get_position());
                if !needScrollAnchorSuppression
                    && (opos.top != npos.top
                        || opos.right != npos.right
                        || opos.bottom != npos.bottom
                        || opos.left != npos.left
                        || opos.width != npos.width
                        || opos.min_width != npos.min_width
                        || opos.max_width != npos.max_width
                        || opos.height != npos.height
                        || opos.min_height != npos.min_height
                        || opos.max_height != npos.max_height
                        || old.get_box().clone_position() != new.get_box().clone_position()
                        || old.get_box().clone_transform() != new.get_box().clone_transform())
                {
                    needScrollAnchorSuppression = true;
                }

                if needScrollAnchorSuppression && layout_css_scroll_anchoring_suppressions_enabled {
                    if let Some(container) = Self::FindFor(aContext, f) {
                        self.SuppressAdjustments(aContext, container);
                    }
                }
            }
        }
        // (ProcessPostTraversal, for a reframe: from or to an absolutely positioned style)
        if let Some(new) = aNewStyle {
            let absPos = |s: &ComputedValues| {
                use mrt_style::style::computed_values::position::T as P;
                matches!(s.get_box().clone_position(), P::Absolute | P::Fixed)
            };
            let wasAbsPos = oldStyle.as_ref().is_some_and(|s| absPos(s));
            if wasAbsPos != absPos(new) && layout_css_scroll_anchoring_suppressions_enabled {
                // We want to suppress adjustments the current (before-change) scroll anchor container
                // now, and save a reference to the content node so that we can suppress them in the
                // after-change scroll anchor .
                if let Some(container) = frame.and_then(|f| Self::FindFor(aContext, f)) {
                    self.SuppressAdjustments(aContext, container);
                }
                suppressAfter = true;
            }
        }
        suppressAfter
    }

    /// After the frames changed: the after-change suppressions NoteStyleChange asked for.
    pub fn AfterFrameChanges(&mut self, aContext: &ScrollAnchorContext, aElements: &[u32]) {
        for &element in aElements {
            if let Some(frame) = nsIContent::FromNodeId(element).GetPrimaryFrame() {
                if let Some(container) = Self::FindFor(aContext, frame) {
                    self.SuppressAdjustments(aContext, container);
                }
            }
        }
    }

    /// Every container forgets its anchor (the frames are being destroyed together).
    pub fn Destroy(&mut self) {
        for c in self.mContainers.values() {
            if let Some(a) = c.mAnchorNode {
                ANCHOR_FRAMES.with(|set| set.borrow_mut().remove(&a));
            }
        }
        self.mContainers.clear();
        self.mPendingScrollAnchorSelection.clear();
        DESTROYED_ANCHORS.with(|d| d.borrow_mut().clear());
    }
}

/// The scroll-padding of a scroll container, resolved against its scroll port (Gecko:
/// ScrollContainerFrame::GetScrollPadding; auto is 0).
fn GetScrollPadding(aFrame: nsIFrame, aPort: nsSize) -> nsMargin {
    use mrt_style::style::values::generics::length::GenericLengthPercentageOrAuto as LPA;
    let style = aFrame.Style();
    let p = style.get_padding();
    let resolve = |v: &mrt_style::style::values::computed::NonNegativeLengthPercentageOrAuto, basis: nscoord| -> nscoord {
        match v {
            LPA::Auto => 0,
            LPA::LengthPercentage(lp) => lp.0.Resolve(basis),
        }
    };
    nsMargin::new(
        resolve(&p.scroll_padding_top, aPort.height),
        resolve(&p.scroll_padding_right, aPort.width),
        resolve(&p.scroll_padding_bottom, aPort.height),
        resolve(&p.scroll_padding_left, aPort.width),
    )
}
