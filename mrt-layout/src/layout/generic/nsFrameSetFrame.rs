/* rendering object for HTML <frameset> elements */
// Translated from layout/generic/nsFrameSetFrame.h and nsFrameSetFrame.cpp (GECKO_REV), with the
// rows/cols parsing of dom/html/HTMLFrameSetElement.cpp (ParseRowCol, GetRowSpec, GetColSpec) and the
// border attributes (GetFrameBorderHelper, GetBorderWidth): the layout of the cells (GAPS B387).
//
// `nsHTMLFramesetFrame` here is a handle to a frame of type FrameSet (Deref to the frame handle). Its
// Reflow is reached through the `match` on the frame type in nsLineLayoutAdapter.rs. Its children are
// made by the frame constructor (nsCSSFrameConstructor::ConstructFrameset, Gecko's Init): a subdocument
// frame for each <frame>, a frameset frame for each nested <frameset>, in the order of the cells.
//
// ADAPTER: what Init reads of the element (the row and column specs, the border width, the number of
// children) is kept per frame in FramesetData, with the sizes Reflow computes (mRowSizes, mColSizes),
// which a nested frameset's GetDesiredSize reads from its parent.
//
// NOT PORTED: the border frames (nsHTMLFramesetBorderFrame) and the blank frames of the cells left
// without a <frame> (nsHTMLFramesetBlankFrame): they only paint, and the border frames take no room
// of their own here, as the offsets skip each border's width as Gecko's Reflow does; the border
// colors and visibility, painting, dragging a border to resize (nsFramesetDrag, the mouse events,
// noresize), pagination, and the frame recreated when the number of rows or columns changes (the
// element is reframed for any change of its rows or cols: host.rs attribute_reframes). A change of
// border or frameborder is used at the element's next reframe, where Gecko reads them at its next
// reflow and asks for none at the change; a flush that rebuilds the whole frame tree (one whose
// restyle is Everything) uses it at once, where Firefox keeps the old layout until then.
use crate::nsLineLayoutAdapter::*;
use crate::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Deref;

// Gecko: dom/html/HTMLFrameSetElement.h NS_MAX_FRAMESET_SPEC_COUNT
pub const NS_MAX_FRAMESET_SPEC_COUNT: usize = 16000;
// Gecko: layout/generic/nsFrameSetFrame.cpp DEFAULT_BORDER_WIDTH_PX
const DEFAULT_BORDER_WIDTH_PX: i32 = 6;

// Gecko: dom/html/HTMLFrameSetElement.h nsFramesetUnit
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum nsFramesetUnit {
    eFramesetUnit_Fixed,
    eFramesetUnit_Percent,
    eFramesetUnit_Relative,
}
use nsFramesetUnit::*;

// Gecko: dom/html/HTMLFrameSetElement.h nsFramesetSpec
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct nsFramesetSpec {
    pub mUnit: nsFramesetUnit,
    pub mValue: i32,
}

// Gecko: layout/generic/nsFrameSetFrame.h nsFrameborder
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum nsFrameborder {
    eFrameborder_Yes,
    eFrameborder_No,
    eFrameborder_Notset,
}

// ADAPTER: the members of Gecko's nsHTMLFramesetFrame that layout reads, kept per frame (see the top
// of the file).
#[derive(Clone, Debug, Default)]
pub struct FramesetData {
    pub mRowSpecs: Vec<nsFramesetSpec>,
    pub mColSpecs: Vec<nsFramesetSpec>,
    // GetBorderWidth(aPresContext, true), in app units
    pub mBorderWidth: nscoord,
    // mNonBlankChildCount: the <frame> and <frameset> children that got a cell
    pub mNonBlankChildCount: usize,
    pub mRowSizes: Vec<nscoord>,
    pub mColSizes: Vec<nscoord>,
}

thread_local! {
    static FRAMESET_DATA: RefCell<HashMap<u32, FramesetData>> = RefCell::new(HashMap::new());
}

// ADAPTER: drops the data of every frameset frame (see DestroyFrameTree in driver.rs).
pub fn ResetFramesetData() {
    FRAMESET_DATA.with(|m| *m.borrow_mut() = HashMap::new());
}

// ADAPTER: drops the data of these frames, whose slots are about to be reused (see ReleaseFrameSlots
// in driver.rs).
pub fn ReleaseFramesetData(aFrames: &[nsIFrame]) {
    FRAMESET_DATA.with(|m| {
        let mut m = m.borrow_mut();
        for f in aFrames {
            m.remove(&f.0);
        }
    });
}

// Gecko: dom/html/HTMLFrameSetElement.cpp HTMLFrameSetElement::ParseRowCol, with GetRowSpec's and
// GetColSpec's default: one `1*` for a missing or empty attribute. `aIsInQuirks`: the document is in
// quirks mode (InNavQuirksMode), where `0*` counts as `1*`.
pub fn ParseRowCol(aValue: Option<&str>, aIsInQuirks: bool) -> Vec<nsFramesetSpec> {
    let default = vec![nsFramesetSpec { mUnit: eFramesetUnit_Relative, mValue: 1 }];
    let aValue = match aValue {
        Some(v) if !v.is_empty() => v,
        _ => return default,
    };
    // remove whitespace (Bug 33699) and quotation marks (bug 224598)
    // also remove leading/trailing commas (bug 31482)
    let spec: Vec<char> = aValue.chars().filter(|c| !matches!(c, ' ' | '\n' | '\r' | '\t' | '"' | '\'')).collect();
    let mut first = 0;
    let mut last = spec.len();
    while first < last && spec[first] == ',' {
        first += 1;
    }
    while last > first && spec[last - 1] == ',' {
        last -= 1;
    }
    let spec = &spec[first..last];

    // Count the commas. Don't count more than X commas (bug 576447).
    let mut count = 1;
    for &c in spec {
        if count >= NS_MAX_FRAMESET_SPEC_COUNT {
            break;
        }
        if c == ',' {
            count += 1;
        }
    }

    let mut specs = Vec::with_capacity(count);
    let mut start = 0;
    for i in 0..count {
        // Find our comma
        let end = spec[start.min(spec.len())..].iter().position(|&c| c == ',').map_or(spec.len(), |p| start + p);
        let _ = i;
        // Note: If end == start then it means that the token has no
        // data in it other than a terminating comma (or the end of the spec).
        // So default to a fixed width of 0.
        let mut s = nsFramesetSpec { mUnit: eFramesetUnit_Fixed, mValue: 0 };
        if end > start {
            let mut numberEnd = end;
            let ch = spec[numberEnd - 1];
            if ch == '*' {
                s.mUnit = eFramesetUnit_Relative;
                numberEnd -= 1;
            } else if ch == '%' {
                s.mUnit = eFramesetUnit_Percent;
                numberEnd -= 1;
                // check for "*%"
                if numberEnd > start && spec[numberEnd - 1] == '*' {
                    s.mUnit = eFramesetUnit_Relative;
                    numberEnd -= 1;
                }
            }

            // Translate value to an integer
            let token: String = spec[start..numberEnd].iter().collect();

            // Treat * as 1*
            if s.mUnit == eFramesetUnit_Relative && token.is_empty() {
                s.mValue = 1;
            } else {
                // Otherwise just convert to integer.
                s.mValue = nsString_ToInteger(&token).unwrap_or(0);
            }

            // Treat 0* as 1* in quirks mode (bug 40383)
            if aIsInQuirks && s.mUnit == eFramesetUnit_Relative && s.mValue == 0 {
                s.mValue = 1;
            }

            // In standards mode, just set negative sizes to zero
            if s.mValue < 0 {
                s.mValue = 0;
            }
        }
        specs.push(s);
        start = end + 1;
    }
    specs
}

// Gecko: xpcom/string/nsTSubstring.cpp ToIntegerCommon (radix 10): characters are skipped up to the
// first digit or hexadecimal letter, a '-' among them negates; then digits up to any other
// character, a leading 'x' while the value is 0 skipped. A hexadecimal letter, or an overflow, is a
// failure (None: the caller's value is 0), as is no digit at all.
fn nsString_ToInteger(aString: &str) -> Option<i32> {
    let chars: Vec<char> = aString.chars().collect();
    let mut i = 0;
    let mut negate = false;
    let mut done = false;
    while i < chars.len() && !done {
        let c = chars[i];
        i += 1;
        if c.is_ascii_hexdigit() {
            done = true;
        } else if c == '-' {
            negate = true;
        }
    }
    if !done {
        // No base 16 or base 10 digits were found.
        return None;
    }
    // Step back.
    i -= 1;
    let mut result: i64 = 0;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        if c.is_ascii_digit() {
            result = 10 * result + (c as i64 - '0' as i64);
        } else if c.is_ascii_hexdigit() {
            // Invalid base 10 digit, error out.
            return None;
        } else if (c == 'x' || c == 'X') && result == 0 {
            continue;
        } else {
            break;
        }
        if result > i32::MAX as i64 {
            // Overflow!
            return None;
        }
    }
    Some(if negate { -(result as i32) } else { result as i32 })
}

// Gecko: layout/generic/nsFrameSetFrame.cpp GetFrameBorderHelper (the frameborder attribute as
// nsGenericHTMLElement::ParseFrameborderValue parses it: yes, no, 1 or 0, ASCII case-insensitively).
pub fn GetFrameBorderHelper(aValue: Option<&str>) -> nsFrameborder {
    match aValue.map(|v| v.to_ascii_lowercase()) {
        Some(v) if v == "yes" || v == "1" => nsFrameborder::eFrameborder_Yes,
        Some(v) if v == "no" || v == "0" => nsFrameborder::eFrameborder_No,
        _ => nsFrameborder::eFrameborder_Notset,
    }
}

// Gecko: layout/generic/nsFrameSetFrame.cpp nsHTMLFramesetFrame::GetBorderWidth, for a frameset whose
// frameborder (GetFrameBorder) is `aFrameborder` and whose border attribute is `aBorder`, with its
// parent's border width (mParentBorderWidth, -1 when it has no frameset parent). The border attribute
// parses as nsAttrValue::ParseIntWithBounds(0, 100): one that is not an integer gives 0.
pub fn GetBorderWidth(aFrameborder: nsFrameborder, aBorder: Option<&str>, aParentBorderWidth: nscoord) -> nscoord {
    if aFrameborder == nsFrameborder::eFrameborder_No {
        return 0;
    }
    if let Some(attr) = aBorder {
        let intVal = ParseHTMLIntegerWithBounds(attr, 0, 100).unwrap_or(0);
        return intVal * AppUnitsPerCSSPixel();
    }
    if aParentBorderWidth >= 0 {
        return aParentBorderWidth;
    }
    DEFAULT_BORDER_WIDTH_PX * AppUnitsPerCSSPixel()
}

// Gecko: dom/base/nsAttrValue.cpp nsAttrValue::ParseIntWithBounds (nsContentUtils::ParseHTMLInteger:
// leading ASCII whitespace, an optional sign, the digits; clamped to the bounds).
fn ParseHTMLIntegerWithBounds(aValue: &str, aMin: i32, aMax: i32) -> Option<i32> {
    let v = aValue.trim_start_matches([' ', '\t', '\n', '\x0c', '\r']);
    let (negative, v) = match v.chars().next() {
        Some('-') => (true, &v[1..]),
        Some('+') => (false, &v[1..]),
        _ => (false, v),
    };
    let digits: String = v.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    let n = digits.parse::<i64>().unwrap_or(i64::MAX);
    let n = if negative { -n } else { n };
    Some(n.clamp(aMin as i64, aMax as i64) as i32)
}

// Gecko: layout/generic/nsFrameSetFrame.h nsHTMLFramesetFrame
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct nsHTMLFramesetFrame(pub nsIFrame);

impl Deref for nsHTMLFramesetFrame {
    type Target = nsIFrame;
    fn deref(&self) -> &nsIFrame {
        &self.0
    }
}

// Gecko: layout/generic/nsFrameSetFrame.cpp NS_NewHTMLFramesetFrame
// ADAPTER: frames are made by FrameTree::AddFrame; this gives one the class (see NS_NewBlockFrame).
pub fn NS_NewHTMLFramesetFrame(aFrame: nsIFrame) -> nsHTMLFramesetFrame {
    aFrame.SetType(LayoutFrameType::FrameSet);
    nsHTMLFramesetFrame(aFrame)
}

impl nsHTMLFramesetFrame {
    // do_QueryFrame<nsHTMLFramesetFrame>
    pub fn from_frame(aFrame: nsIFrame) -> nsHTMLFramesetFrame {
        nsHTMLFramesetFrame(aFrame)
    }
    pub fn do_QueryFrame(aFrame: Option<nsIFrame>) -> Option<nsHTMLFramesetFrame> {
        aFrame.filter(|f| f.Type() == LayoutFrameType::FrameSet).map(nsHTMLFramesetFrame)
    }

    // ADAPTER: stores what Init read for this frame (the frame constructor calls it).
    pub fn SetFramesetData(&self, aData: FramesetData) {
        FRAMESET_DATA.with(|m| m.borrow_mut().insert(self.0 .0, aData));
    }
    fn Data(&self) -> FramesetData {
        FRAMESET_DATA.with(|m| m.borrow().get(&self.0 .0).cloned().unwrap_or_default())
    }

    // Gecko: layout/generic/nsFrameSetFrame.cpp nsHTMLFramesetFrame::Scale
    // XXX should this try to allocate twips based on an even pixel boundary?
    fn Scale(aDesired: nscoord, aNumIndicies: usize, aIndicies: &[usize], aItems: &mut [nscoord]) {
        let mut actual: i32 = 0;
        // get the actual total
        for i in 0..aNumIndicies {
            actual += aItems[aIndicies[i]];
        }

        if actual > 0 {
            let factor = aDesired as f32 / actual as f32;
            actual = 0;
            // scale the items up or down
            for i in 0..aNumIndicies {
                let j = aIndicies[i];
                aItems[j] = NSToCoordRound__float(aItems[j] as f32 * factor);
                actual += aItems[j];
            }
        } else if aNumIndicies != 0 {
            // All the specs say zero width, but we have to fill up space
            // somehow.  Distribute it equally.
            let width = NSToCoordRound__float(aDesired as f32 / aNumIndicies as f32);
            actual = width * aNumIndicies as i32;
            for i in 0..aNumIndicies {
                aItems[aIndicies[i]] = width;
            }
        }

        if aNumIndicies > 0 && aDesired != actual {
            let unit = if aDesired > actual { 1 } else { -1 };
            let mut i = 0;
            while i < aNumIndicies && aDesired != actual {
                let j = aIndicies[i];
                if j < aItems.len() {
                    aItems[j] += unit;
                    actual += unit;
                }
                i += 1;
            }
        }
    }

    // Gecko: layout/generic/nsFrameSetFrame.cpp nsHTMLFramesetFrame::CalculateRowCol
    /**
     * Translate the rows/cols specs into an array of integer sizes for
     * each cell in the frameset. Sizes are allocated based on the priorities of the
     * specifier - fixed sizes have the highest priority, percentage sizes have the
     * next highest priority and relative sizes have the lowest.
     */
    pub fn CalculateRowCol(aSize: nscoord, aSpecs: &[nsFramesetSpec], aValues: &mut Vec<nscoord>) {
        aValues.clear();
        aValues.resize(aSpecs.len(), 0);

        let mut fixedTotal: i32 = 0;
        let mut fixed = Vec::with_capacity(aSpecs.len());
        let mut percent = Vec::with_capacity(aSpecs.len());
        let mut relativeSums: i32 = 0;
        let mut relative = Vec::with_capacity(aSpecs.len());

        // initialize the fixed, percent, relative indices, allocate the fixed sizes
        // and zero the others
        for (i, spec) in aSpecs.iter().enumerate() {
            aValues[i] = 0;
            match spec.mUnit {
                eFramesetUnit_Fixed => {
                    aValues[i] = nsPresContext::CSSPixelsToAppUnits__int32_t(spec.mValue);
                    fixedTotal += aValues[i];
                    fixed.push(i);
                }
                eFramesetUnit_Percent => percent.push(i),
                eFramesetUnit_Relative => {
                    relative.push(i);
                    relativeSums += spec.mValue;
                }
            }
        }

        // scale the fixed sizes if they total too much (or too little and there
        // aren't any percent or relative)
        if fixedTotal > aSize || (fixedTotal < aSize && percent.is_empty() && relative.is_empty()) {
            Self::Scale(aSize, fixed.len(), &fixed, aValues);
            return;
        }

        let percentMax = aSize - fixedTotal;
        let mut percentTotal: i32 = 0;
        // allocate the percentage sizes from what is left over from the fixed
        // allocation
        for &j in &percent {
            aValues[j] = NSToCoordRound__float(aSpecs[j].mValue as f32 * aSize as f32 / 100.0f32);
            percentTotal += aValues[j];
        }

        // scale the percent sizes if they total too much (or too little and there
        // aren't any relative)
        if percentTotal > percentMax || (percentTotal < percentMax && relative.is_empty()) {
            Self::Scale(percentMax, percent.len(), &percent, aValues);
            return;
        }

        let relativeMax = percentMax - percentTotal;
        let mut relativeTotal: i32 = 0;
        // allocate the relative sizes from what is left over from the percent
        // allocation
        for &j in &relative {
            aValues[j] = NSToCoordRound__float(aSpecs[j].mValue as f32 * relativeMax as f32 / relativeSums as f32);
            relativeTotal += aValues[j];
        }

        // scale the relative sizes if they take up too much or too little
        if relativeTotal != relativeMax {
            Self::Scale(relativeMax, relative.len(), &relative, aValues);
        }
    }

    // Gecko: layout/generic/nsFrameSetFrame.cpp nsHTMLFramesetFrame::GetDesiredSize
    // (physical sizes: the writing mode does not change which is the width here)
    fn GetDesiredSize(&self, aPresContext: &nsPresContext) -> nsSize {
        match nsHTMLFramesetFrame::do_QueryFrame(self.GetParent()) {
            // (paginated: NOT PORTED)
            None => aPresContext.GetVisibleArea().Size(),
            Some(framesetParent) => framesetParent.GetSizeOfChild(self.0),
        }
    }

    // Gecko: layout/generic/nsFrameSetFrame.cpp nsHTMLFramesetFrame::GetSizeOfChildAt
    // only valid for non border children
    fn GetSizeOfChildAt(aData: &FramesetData, aIndexInParent: usize) -> (nsSize, (usize, usize)) {
        let numCols = aData.mColSpecs.len();
        let numRows = aData.mRowSpecs.len();
        let row = aIndexInParent / numCols;
        let col = aIndexInParent - (row * numCols); // remainder from dividing index by NumCols()
        if row < numRows && col < numCols && row < aData.mRowSizes.len() && col < aData.mColSizes.len() {
            (nsSize::new(aData.mColSizes[col], aData.mRowSizes[row]), (col, row))
        } else {
            (nsSize::new(0, 0), (0, 0))
        }
    }

    // Gecko: layout/generic/nsFrameSetFrame.cpp nsHTMLFramesetFrame::GetSizeOfChild
    // only valid for non border children
    fn GetSizeOfChild(&self, aChild: nsIFrame) -> nsSize {
        // Reflow only creates children frames for <frameset> and <frame> content.
        // this assumption is used here
        let data = self.Data();
        let mut child = nsContainerFrame::from_frame(self.0).mFrames().FirstChild();
        let mut i = 0;
        while let Some(c) = child {
            if c == aChild {
                return Self::GetSizeOfChildAt(&data, i).0;
            }
            i += 1;
            child = c.GetNextSibling();
        }
        nsSize::new(0, 0)
    }

    // Gecko: layout/generic/nsFrameSetFrame.cpp nsHTMLFramesetFrame::ReflowPlaceChild
    fn ReflowPlaceChild(&self, aChild: nsIFrame, aPresContext: &nsPresContext, aReflowInput: &ReflowInput, aOffset: nsPoint, aSize: nsSize) {
        // reflow the child
        let mut reflowInput = ReflowInput::new__nsPresContext_ReflowInput_nsIFrame_LogicalSize_Maybe_InitFlags_StyleSizeOverrides_ComputeSizeFlags_AnchorPosResolutionCache(
            aPresContext,
            aReflowInput,
            aChild,
            LogicalSize::new__WritingMode_nsSize(aChild.GetWritingMode(), aSize),
            None,
            EnumSet::default(),
            StyleSizeOverrides::default(),
            ComputeSizeFlags::default(),
            std::ptr::null_mut(),
        );
        let bp = reflowInput.ComputedPhysicalBorderPadding();
        reflowInput.SetComputedWidth(0.max(aSize.width - bp.LeftRight()));
        reflowInput.SetComputedHeight(0.max(aSize.height - bp.TopBottom()));
        let mut reflowOutput = ReflowOutput::new__ReflowInput(aReflowInput);
        *reflowOutput.Width_mut() = aSize.width;
        *reflowOutput.Height_mut() = aSize.height;
        let mut status = nsReflowStatus::new();

        nsContainerFrame::from_frame(self.0).ReflowChild__nsIFrame_nsPresContext_ReflowOutput_ReflowInput_nscoord_nscoord_ReflowChildFlags_nsReflowStatus_nsOverflowContinuationTracker(
            aChild,
            aPresContext,
            &mut reflowOutput,
            &reflowInput,
            aOffset.x,
            aOffset.y,
            nsIFrame_ReflowChildFlags::Default,
            &mut status,
            None,
        );
        NS_ASSERTION!(status.IsComplete(), "bad status");

        // Place and size the child
        *reflowOutput.Width_mut() = aSize.width;
        *reflowOutput.Height_mut() = aSize.height;
        nsContainerFrame::FinishReflowChild__nsIFrame_nsPresContext_ReflowOutput_ReflowInput_nscoord_nscoord_ReflowChildFlags(
            aChild,
            aPresContext,
            &reflowOutput,
            Some(&reflowInput),
            aOffset.x,
            aOffset.y,
            nsIFrame_ReflowChildFlags::Default,
        );
    }

    // Gecko: layout/generic/nsFrameSetFrame.cpp nsHTMLFramesetFrame::Reflow
    // (the border frames, their visibility and colors, and the edge visibility: NOT PORTED, see the
    // top of the file)
    pub fn Reflow(&self, aPresContext: &nsPresContext, aDesiredSize: &mut ReflowOutput, aReflowInput: &ReflowInput, aStatus: &mut nsReflowStatus) {
        self.MarkInReflow();
        MOZ_ASSERT!(aStatus.IsEmpty(), "Caller should pass a fresh reflow status!");

        if let Some(parent) = self.GetParent() {
            parent.AddStateBits(NS_FRAME_CONTAINS_RELATIVE_BSIZE);
        }

        // Always get the size so that the caller knows how big we are
        let desired = self.GetDesiredSize(aPresContext);
        *aDesiredSize.Width_mut() = desired.width;
        *aDesiredSize.Height_mut() = desired.height;

        let mut width = if desired.width <= aReflowInput.AvailableWidth() { desired.width } else { aReflowInput.AvailableWidth() };
        let mut height = if desired.height <= aReflowInput.AvailableHeight() { desired.height } else { aReflowInput.AvailableHeight() };

        let mut data = self.Data();
        let numCols = data.mColSpecs.len() as i32;
        let numRows = data.mRowSpecs.len() as i32;

        // subtract out the width of all of the potential borders. There are
        // only borders between <frame>s. There are none on the edges (e.g the
        // leftmost <frame> has no left border).
        let borderWidth = data.mBorderWidth;

        width -= (numCols - 1) * borderWidth;
        if width < 0 {
            width = 0;
        }

        height -= (numRows - 1) * borderWidth;
        if height < 0 {
            height = 0;
        }

        let colSpecs = data.mColSpecs.clone();
        let rowSpecs = data.mRowSpecs.clone();
        Self::CalculateRowCol(width, &colSpecs, &mut data.mColSizes);
        Self::CalculateRowCol(height, &rowSpecs, &mut data.mRowSizes);
        // (stored before the children's reflow: a nested frameset's GetDesiredSize reads them)
        self.SetFramesetData(data.clone());

        // reflow the children
        let mut lastRow = 0;
        let mut offset = nsPoint::new(0, 0);
        let mut lastSize = nsSize::new(0, 0);
        let mut child = nsContainerFrame::from_frame(self.0).mFrames().FirstChild();
        for childX in 0..data.mNonBlankChildCount {
            let Some(kid) = child else { break };
            let (size, cellIndex) = Self::GetSizeOfChildAt(&data, childX);
            if lastRow != cellIndex.1 {
                // changed to next row
                offset.x = 0;
                offset.y += lastSize.height;
                // (the horizontal border frame: NOT PORTED)
                offset.y += borderWidth;
            } else if cellIndex.0 > 0 {
                // moved to next col in same row
                // (the vertical border frame of the first row: NOT PORTED)
                offset.x += borderWidth;
            }

            self.ReflowPlaceChild(kid, aPresContext, aReflowInput, offset, size);

            lastRow = cellIndex.1;
            lastSize = size;
            offset.x += size.width;
            child = kid.GetNextSibling();
        }

        aDesiredSize.SetOverflowAreasToDesiredBounds();
        self.0.FinishAndStoreOverflow__ReflowOutput_nsStyleDisplay(aDesiredSize, Some(&aReflowInput.mStyleDisplay));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(u: nsFramesetUnit, v: i32) -> nsFramesetSpec {
        nsFramesetSpec { mUnit: u, mValue: v }
    }

    #[test]
    fn parse_row_col() {
        assert_eq!(ParseRowCol(None, false), vec![spec(eFramesetUnit_Relative, 1)]);
        assert_eq!(ParseRowCol(Some(""), false), vec![spec(eFramesetUnit_Relative, 1)]);
        assert_eq!(
            ParseRowCol(Some(" 100, *,20%, 2*, *% ,"), false),
            vec![spec(eFramesetUnit_Fixed, 100), spec(eFramesetUnit_Relative, 1), spec(eFramesetUnit_Percent, 20), spec(eFramesetUnit_Relative, 2), spec(eFramesetUnit_Relative, 1)]
        );
        // an empty token is a fixed 0; 0* is 1* only in quirks mode; negative sizes are 0
        assert_eq!(ParseRowCol(Some("10,,0*,-5"), false), vec![spec(eFramesetUnit_Fixed, 10), spec(eFramesetUnit_Fixed, 0), spec(eFramesetUnit_Relative, 0), spec(eFramesetUnit_Fixed, 0)]);
        assert_eq!(ParseRowCol(Some("0*"), true), vec![spec(eFramesetUnit_Relative, 1)]);
    }

    #[test]
    fn calculate_row_col() {
        // the rows of bench/bridge-cases/frameset.html: 100,*,20% of 878 px less two 4 px borders
        let mut v = Vec::new();
        nsHTMLFramesetFrame::CalculateRowCol(870 * 60, &ParseRowCol(Some("100,*,20%"), false), &mut v);
        assert_eq!(v, vec![100 * 60, 596 * 60, 174 * 60]);
        // fixed sizes only: scaled to fill
        nsHTMLFramesetFrame::CalculateRowCol(300, &ParseRowCol(Some("100,50"), false), &mut v);
        assert_eq!(v, vec![200, 100]);
    }

    #[test]
    fn border_width() {
        assert_eq!(GetBorderWidth(nsFrameborder::eFrameborder_Yes, None, -1), 6 * 60);
        assert_eq!(GetBorderWidth(nsFrameborder::eFrameborder_Yes, Some("4"), -1), 4 * 60);
        assert_eq!(GetBorderWidth(nsFrameborder::eFrameborder_Yes, Some("x"), -1), 0);
        assert_eq!(GetBorderWidth(nsFrameborder::eFrameborder_Yes, Some("500"), -1), 100 * 60);
        assert_eq!(GetBorderWidth(nsFrameborder::eFrameborder_Yes, None, 4 * 60), 4 * 60);
        assert_eq!(GetBorderWidth(nsFrameborder::eFrameborder_No, Some("4"), -1), 0);
    }
}
