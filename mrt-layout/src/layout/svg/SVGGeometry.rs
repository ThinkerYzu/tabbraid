// ADAPTER (not a translation): what script reads of an SVG element's geometry, computed from the DOM and
// the element styles: SVGGraphicsElement.getBBox, and SVGTextContentElement's getComputedTextLength,
// getNumberOfChars and getSubStringLength.
//
// Gecko answers these from the SVG frames (SVGUtils::GetBBox, SVGTextFrame). Here an <svg> is a leaf (see
// SVGOuterSVGFrame.rs), so there are no such frames: every shape is turned into a path of lines and
// cubic curves, as Gecko's Path is, and its tight fill bounds are taken in the asked element's user
// space. Text is measured with the fonts and metrics the HTML layout uses.
//
// NOT DONE (GAPS B281, B456): the geometry properties and `transform` set by CSS (the attributes are
// read), textLength, rotate, textPath's path, letter-spacing and word-spacing, dominant-baseline and
// baseline-shift, vertical text, the clipping of a nested <svg>, getBBox's options argument.
use crate::nsLineLayoutAdapter::nsLayoutUtils_LineLayoutAdapter;
use crate::*;
use mrt_style::mrt_dom::{Dom, Kind, NodeId, NONE};
use mrt_style::style::properties::ComputedValues;
use mrt_style::style::servo_arc::Arc as ServoArc;
use mrt_style::StyleDom;

const kSVGNamespace: u8 = 6;

/// An affine transform, x' = a x + c y + e, y' = b x + d y + f.
#[derive(Clone, Copy)]
struct Matrix([f64; 6]);

impl Matrix {
    const IDENTITY: Matrix = Matrix([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    /// `aInner` applied first, then self.
    fn Then(&self, aInner: &Matrix) -> Matrix {
        let ([a, b, c, d, e, f], [p, q, r, s, t, u]) = (self.0, aInner.0);
        Matrix([a * p + c * q, b * p + d * q, a * r + c * s, b * r + d * s, a * t + c * u + e, b * t + d * u + f])
    }

    fn Map(&self, (x, y): (f64, f64)) -> (f64, f64) {
        let [a, b, c, d, e, f] = self.0;
        (a * x + c * y + e, b * x + d * y + f)
    }

    /// The `transform` attribute; the identity when it does not parse.
    fn FromAttribute(aValue: Option<&str>) -> Matrix {
        let Some(mut rest) = aValue else { return Matrix::IDENTITY };
        let mut out = Matrix::IDENTITY;
        loop {
            rest = rest.trim_start_matches(|c: char| c == ',' || c.is_ascii_whitespace());
            if rest.is_empty() {
                return out;
            }
            let (Some(open), Some(close)) = (rest.find('('), rest.find(')')) else { return Matrix::IDENTITY };
            if close < open {
                return Matrix::IDENTITY;
            }
            let v = Numbers(&rest[open + 1..close]);
            let m = match (rest[..open].trim(), v.len()) {
                ("matrix", 6) => Matrix([v[0], v[1], v[2], v[3], v[4], v[5]]),
                ("translate", 1 | 2) => Matrix([1.0, 0.0, 0.0, 1.0, v[0], v.get(1).copied().unwrap_or(0.0)]),
                ("scale", 1 | 2) => Matrix([v[0], 0.0, 0.0, v.get(1).copied().unwrap_or(v[0]), 0.0, 0.0]),
                ("rotate", 1 | 3) => {
                    let (s, c) = v[0].to_radians().sin_cos();
                    let (x, y) = if v.len() == 3 { (v[1], v[2]) } else { (0.0, 0.0) };
                    Matrix([c, s, -s, c, x - c * x + s * y, y - s * x - c * y])
                }
                ("skewX", 1) => Matrix([1.0, 0.0, v[0].to_radians().tan(), 1.0, 0.0, 0.0]),
                ("skewY", 1) => Matrix([1.0, v[0].to_radians().tan(), 0.0, 1.0, 0.0, 0.0]),
                _ => return Matrix::IDENTITY,
            };
            out = out.Then(&m);
            rest = &rest[close + 1..];
        }
    }
}

/// A union of points; empty until the first.
#[derive(Clone, Copy, Default)]
struct Bounds(Option<[f64; 4]>);

impl Bounds {
    fn Add(&mut self, (x, y): (f64, f64)) {
        self.0 = Some(match self.0 {
            Some([l, t, r, b]) => [l.min(x), t.min(y), r.max(x), b.max(y)],
            None => [x, y, x, y],
        });
    }

    fn Union(&mut self, aOther: Bounds) {
        if let Some([l, t, r, b]) = aOther.0 {
            self.Add((l, t));
            self.Add((r, b));
        }
    }
}

/// Reads a number of SVG's grammar at the start of `aText` ("1.5.5" is 1.5 and .5; "10-5" is 10 and -5).
fn ReadNumber(aText: &mut &str) -> Option<f64> {
    *aText = aText.trim_start_matches(|c: char| c == ',' || c.is_ascii_whitespace());
    let b = aText.as_bytes();
    let digits = |mut i: usize| {
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        i
    };
    let mut i = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    i = digits(i);
    if b.get(i) == Some(&b'.') {
        i = digits(i + 1);
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        let sign = i + 1 + usize::from(matches!(b.get(i + 1), Some(b'+' | b'-')));
        if digits(sign) > sign {
            i = digits(sign);
        }
    }
    let n = aText[..i].parse::<f64>().ok().filter(|n| n.is_finite())?;
    *aText = &aText[i..];
    Some(n)
}

fn Numbers(aText: &str) -> Vec<f64> {
    let mut rest = aText;
    std::iter::from_fn(|| ReadNumber(&mut rest)).collect()
}

/// Collects the fill bounds of a path under a transform. A moveto counts only once something is drawn
/// from it, or when the path is nothing but movetos.
struct PathBounds {
    mMatrix: Matrix,
    mBounds: Bounds,
    mStart: (f64, f64),
    mCurrent: (f64, f64),
    mMoved: bool,
}

impl PathBounds {
    fn new(aMatrix: Matrix) -> PathBounds {
        PathBounds { mMatrix: aMatrix, mBounds: Bounds::default(), mStart: (0.0, 0.0), mCurrent: (0.0, 0.0), mMoved: false }
    }

    fn MoveTo(&mut self, p: (f64, f64)) {
        self.mStart = p;
        self.mCurrent = p;
        self.mMoved = true;
    }

    fn LineTo(&mut self, p: (f64, f64)) {
        self.mBounds.Add(self.mMatrix.Map(self.mCurrent));
        self.mBounds.Add(self.mMatrix.Map(p));
        self.mCurrent = p;
    }

    fn Close(&mut self) {
        self.LineTo(self.mStart);
    }

    fn CurveTo(&mut self, c1: (f64, f64), c2: (f64, f64), p: (f64, f64)) {
        let m = self.mMatrix;
        let (p0, p1, p2, p3) = (m.Map(self.mCurrent), m.Map(c1), m.Map(c2), m.Map(p));
        self.mBounds.Add(p0);
        self.mBounds.Add(p3);
        let at = |t: f64| {
            let u = 1.0 - t;
            let f = |a: f64, b: f64, c: f64, d: f64| u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d;
            (f(p0.0, p1.0, p2.0, p3.0), f(p0.1, p1.1, p2.1, p3.1))
        };
        // where the derivative of x, then of y, is zero
        for [a, b, c, d] in [[p0.0, p1.0, p2.0, p3.0], [p0.1, p1.1, p2.1, p3.1]] {
            let (qa, qb, qc) = (d - 3.0 * c + 3.0 * b - a, 2.0 * (c - 2.0 * b + a), b - a);
            let roots = if qa.abs() < 1e-12 {
                if qb.abs() < 1e-12 { [f64::NAN; 2] } else { [-qc / qb, f64::NAN] }
            } else {
                let s = (qb * qb - 4.0 * qa * qc).sqrt();
                [(-qb + s) / (2.0 * qa), (-qb - s) / (2.0 * qa)]
            };
            for t in roots {
                if t > 0.0 && t < 1.0 {
                    self.mBounds.Add(at(t));
                }
            }
        }
        self.mCurrent = p;
    }

    /// An elliptical arc, as cubic curves of at most a quarter turn (SVG 2, implementation notes B.2).
    fn ArcTo(&mut self, aRadii: (f64, f64), aAngle: f64, aLarge: bool, aSweep: bool, p: (f64, f64)) {
        let (x1, y1) = self.mCurrent;
        let (mut rx, mut ry) = (aRadii.0.abs(), aRadii.1.abs());
        if (x1, y1) == p {
            return;
        }
        if rx == 0.0 || ry == 0.0 {
            return self.LineTo(p);
        }
        let (sin, cos) = aAngle.to_radians().sin_cos();
        let (dx, dy) = ((x1 - p.0) / 2.0, (y1 - p.1) / 2.0);
        let (x, y) = (cos * dx + sin * dy, -sin * dx + cos * dy);
        let lambda = (x / rx).powi(2) + (y / ry).powi(2);
        if lambda > 1.0 {
            rx *= lambda.sqrt();
            ry *= lambda.sqrt();
        }
        let den = (rx * y).powi(2) + (ry * x).powi(2);
        let mut k = (((rx * ry).powi(2) - den) / den).max(0.0).sqrt();
        if aLarge == aSweep {
            k = -k;
        }
        let (cx1, cy1) = (k * rx * y / ry, -k * ry * x / rx);
        let centre = (cos * cx1 - sin * cy1 + (x1 + p.0) / 2.0, sin * cx1 + cos * cy1 + (y1 + p.1) / 2.0);
        let from = ((y - cy1) / ry).atan2((x - cx1) / rx);
        let to = ((-y - cy1) / ry).atan2((-x - cx1) / rx);
        let turn = std::f64::consts::TAU;
        let mut sweep = to - from;
        if aSweep && sweep < 0.0 {
            sweep += turn;
        } else if !aSweep && sweep > 0.0 {
            sweep -= turn;
        }
        let n = (sweep.abs() / (turn / 4.0) - 1e-9).ceil().max(1.0) as usize;
        let step = sweep / n as f64;
        let h = 4.0 / 3.0 * (step / 4.0).tan();
        let place = |u: f64, v: f64| (cos * rx * u - sin * ry * v + centre.0, sin * rx * u + cos * ry * v + centre.1);
        for i in 0..n {
            let (s0, c0) = (from + step * i as f64).sin_cos();
            let (s1, c1) = (from + step * (i + 1) as f64).sin_cos();
            let end = if i + 1 == n { p } else { place(c1, s1) };
            self.CurveTo(place(c0 - h * s0, s0 + h * c0), place(c1 + h * s1, s1 - h * c1), end);
        }
    }

    fn Rect(&mut self, x: f64, y: f64, w: f64, h: f64) {
        self.MoveTo((x, y));
        self.LineTo((x + w, y));
        self.LineTo((x + w, y + h));
        self.LineTo((x, y + h));
        self.Close();
    }

    fn Ellipse(&mut self, cx: f64, cy: f64, rx: f64, ry: f64) {
        self.MoveTo((cx + rx, cy));
        self.ArcTo((rx, ry), 0.0, false, true, (cx - rx, cy));
        self.ArcTo((rx, ry), 0.0, false, true, (cx + rx, cy));
    }

    /// A path's `d`, up to its first error (SVG 2, error handling in path data).
    fn PathData(&mut self, aData: &str) {
        let mut rest = aData;
        let mut command = 0u8;
        // the last curve's second control point, for S and T
        let (mut cubic, mut quad): (Option<(f64, f64)>, Option<(f64, f64)>) = (None, None);
        loop {
            rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace());
            let Some(&first) = rest.as_bytes().first() else { return };
            let mut explicit = false;
            if first.is_ascii_alphabetic() {
                command = first;
                rest = &rest[1..];
                explicit = true;
            } else if command == 0 || matches!(command, b'z' | b'Z') {
                return;
            }
            if !self.mMoved && !matches!(command, b'm' | b'M') {
                return;
            }
            let relative = command.is_ascii_lowercase();
            let o = if relative { self.mCurrent } else { (0.0, 0.0) };
            let mut flag = |rest: &mut &str| {
                *rest = rest.trim_start_matches(|c: char| c == ',' || c.is_ascii_whitespace());
                let f = match rest.as_bytes().first() {
                    Some(b'0') => false,
                    Some(b'1') => true,
                    _ => return None,
                };
                *rest = &rest[1..];
                Some(f)
            };
            let point = |rest: &mut &str| Some((ReadNumber(rest)? + o.0, ReadNumber(rest)? + o.1));
            let current = self.mCurrent;
            let mirror = |p: Option<(f64, f64)>| p.map_or(current, |p| (2.0 * current.0 - p.0, 2.0 * current.1 - p.1));
            let (was_cubic, was_quad) = (cubic.take(), quad.take());
            let done = (|| {
                match command.to_ascii_uppercase() {
                    b'M' => {
                        let p = point(&mut rest)?;
                        if explicit { self.MoveTo(p) } else { self.LineTo(p) }
                    }
                    b'L' => {
                        let p = point(&mut rest)?;
                        self.LineTo(p)
                    }
                    b'H' => {
                        let x = ReadNumber(&mut rest)? + o.0;
                        self.LineTo((x, current.1))
                    }
                    b'V' => {
                        let y = ReadNumber(&mut rest)? + o.1;
                        self.LineTo((current.0, y))
                    }
                    b'C' | b'S' => {
                        let c1 = if command.to_ascii_uppercase() == b'C' { point(&mut rest)? } else { mirror(was_cubic) };
                        let (c2, p) = (point(&mut rest)?, point(&mut rest)?);
                        self.CurveTo(c1, c2, p);
                        cubic = Some(c2);
                    }
                    b'Q' | b'T' => {
                        let c = if command.to_ascii_uppercase() == b'Q' { point(&mut rest)? } else { mirror(was_quad) };
                        let p = point(&mut rest)?;
                        let third = |a: (f64, f64)| (a.0 + (c.0 - a.0) * 2.0 / 3.0, a.1 + (c.1 - a.1) * 2.0 / 3.0);
                        self.CurveTo(third(current), third(p), p);
                        quad = Some(c);
                    }
                    b'A' => {
                        let radii = (ReadNumber(&mut rest)?, ReadNumber(&mut rest)?);
                        let angle = ReadNumber(&mut rest)?;
                        let (large, sweep) = (flag(&mut rest)?, flag(&mut rest)?);
                        let p = point(&mut rest)?;
                        self.ArcTo(radii, angle, large, sweep, p);
                    }
                    b'Z' => self.Close(),
                    _ => return None,
                }
                Some(())
            })();
            if done.is_none() {
                return;
            }
        }
    }

    fn Finish(mut self) -> Bounds {
        if self.mBounds.0.is_none() && self.mMoved {
            self.mBounds.Add(self.mMatrix.Map(self.mCurrent));
        }
        self.mBounds
    }
}

/// One addressable character run of a <text>: characters of one element that follow each other with no
/// position of their own.
struct TextRun {
    mElement: NodeId,
    mText: Vec<u16>,
    mX: f64,
    mY: f64,
    mWidth: f64,
    /// The advance of the collapsible space the text ends with: in the box, not in the length.
    mTrailing: f64,
    mAscent: f64,
    mDescent: f64,
}

struct SVGGeometry<'a> {
    mStyleDom: &'a StyleDom,
    mDom: &'a Dom,
}

impl<'a> SVGGeometry<'a> {
    fn Tag(&self, aNode: NodeId) -> &'a str {
        let n = self.mDom.node(aNode);
        if n.kind == Kind::Element && n.ns == kSVGNamespace { self.mDom.tag(aNode) } else { "" }
    }

    fn Attr(&self, aNode: NodeId, aName: &str) -> Option<&'a str> {
        self.mDom.get_attribute(aNode, aName)
    }

    fn Style(&self, aNode: NodeId) -> Option<ServoArc<ComputedValues>> {
        self.mStyleDom.style_for_query(aNode)
    }

    fn IsDisplayNone(&self, aNode: NodeId) -> bool {
        self.Style(aNode).is_none_or(|s| s.clone_display().is_none())
    }

    /// Whether Gecko would have a frame for the element: connected, and no `display: none` from it up;
    /// with `aDisplayed`, no never-rendered element (<defs>, <clipPath>, ...) from it up either.
    fn HasFrame(&self, aNode: NodeId, aDisplayed: bool) -> bool {
        if !self.mStyleDom.tree.is_connected(aNode) {
            return false;
        }
        let mut n = aNode;
        while n != NONE {
            if self.mDom.node(n).kind == Kind::Element
                && ((aDisplayed && matches!(self.Tag(n), "defs" | "symbol" | "clipPath" | "mask" | "pattern" | "marker" | "linearGradient" | "radialGradient" | "title" | "desc" | "metadata"))
                    || self.IsDisplayNone(n))
            {
                return false;
            }
            n = self.mDom.flattened_parent(n);
        }
        true
    }

    /// The size percentages of `aNode` resolve against: its nearest <svg>'s viewBox or size.
    fn Viewport(&self, aNode: NodeId) -> (f64, f64) {
        let mut n = self.mDom.flattened_parent(aNode);
        while n != NONE && self.Tag(n) != "svg" {
            n = self.mDom.flattened_parent(n);
        }
        if n == NONE {
            return (0.0, 0.0);
        }
        if let Some(v) = self.Attr(n, "viewBox").map(Numbers).filter(|v| v.len() == 4 && v[2] >= 0.0 && v[3] >= 0.0) {
            return (v[2], v[3]);
        }
        self.SvgSize(n)
    }

    /// An <svg>'s own size: its frame's, or for a nested one its attributes'.
    fn SvgSize(&self, aSvg: NodeId) -> (f64, f64) {
        if let Some(frame) = nsIContent::FromNodeId(aSvg).GetPrimaryFrame() {
            let r = frame.GetContentRectRelativeToSelf();
            return (f64::from(r.width) / 60.0, f64::from(r.height) / 60.0);
        }
        let (w, h) = (self.Attr(aSvg, "width").unwrap_or("100%"), self.Attr(aSvg, "height").unwrap_or("100%"));
        (self.Length(aSvg, w, 0), self.Length(aSvg, h, 1))
    }

    /// A length attribute's value in user units; a percentage is of the viewport's width (axis 0), height
    /// (1) or diagonal (2). 0 when it does not parse.
    fn Length(&self, aNode: NodeId, aValue: &str, aAxis: u8) -> f64 {
        let mut unit = aValue.trim();
        let Some(n) = ReadNumber(&mut unit) else { return 0.0 };
        let font = || self.Style(aNode).map_or(16.0, |s| f64::from(s.get_font().clone_font_size().computed_size().px()));
        match unit {
            "" | "px" => n,
            "%" => {
                let (w, h) = self.Viewport(aNode);
                n / 100.0 * match aAxis { 0 => w, 1 => h, _ => ((w * w + h * h) / 2.0).sqrt() }
            }
            "em" => n * font(),
            "ex" => n * font() * 0.5,
            "pt" => n * 4.0 / 3.0,
            "pc" => n * 16.0,
            "cm" => n * 96.0 / 2.54,
            "mm" => n * 96.0 / 25.4,
            "in" => n * 96.0,
            _ => 0.0,
        }
    }

    fn LengthAttr(&self, aNode: NodeId, aName: &str, aAxis: u8) -> f64 {
        self.Attr(aNode, aName).map_or(0.0, |v| self.Length(aNode, v, aAxis))
    }

    /// The bounds of an element's content under `aMatrix`, which takes its user space to the asked
    /// element's. `aDepth` ends a <use> cycle.
    fn ContentBounds(&self, aNode: NodeId, aMatrix: Matrix, aDepth: u32) -> Bounds {
        let mut path = PathBounds::new(aMatrix);
        let len = |name: &str, axis: u8| self.LengthAttr(aNode, name, axis);
        match self.Tag(aNode) {
            "rect" | "image" | "foreignObject" => {
                let (w, h) = (len("width", 0), len("height", 1));
                if w > 0.0 && h > 0.0 {
                    path.Rect(len("x", 0), len("y", 1), w, h);
                }
            }
            "circle" => {
                let r = len("r", 2);
                if r > 0.0 {
                    path.Ellipse(len("cx", 0), len("cy", 1), r, r);
                }
            }
            "ellipse" => {
                let radius = |name: &str, axis: u8| self.Attr(aNode, name).filter(|v| v.trim() != "auto").map(|v| self.Length(aNode, v, axis));
                let (rx, ry) = (radius("rx", 0), radius("ry", 1));
                let (rx, ry) = (rx.or(ry).unwrap_or(0.0), ry.or(rx).unwrap_or(0.0));
                if rx > 0.0 && ry > 0.0 {
                    path.Ellipse(len("cx", 0), len("cy", 1), rx, ry);
                }
            }
            "line" => {
                path.MoveTo((len("x1", 0), len("y1", 1)));
                path.LineTo((len("x2", 0), len("y2", 1)));
            }
            "polyline" | "polygon" => {
                let points = Numbers(self.Attr(aNode, "points").unwrap_or(""));
                for (i, p) in points.chunks_exact(2).enumerate() {
                    if i == 0 { path.MoveTo((p[0], p[1])) } else { path.LineTo((p[0], p[1])) }
                }
            }
            "path" => path.PathData(self.Attr(aNode, "d").unwrap_or("")),
            "text" => return self.TextBounds(aNode, aNode, aMatrix),
            "tspan" | "textPath" => {
                let mut text = aNode;
                while text != NONE && self.Tag(text) != "text" {
                    text = self.mDom.node(text).parent;
                }
                return if text == NONE { Bounds::default() } else { self.TextBounds(text, aNode, aMatrix) };
            }
            "use" => return self.UseBounds(aNode, aMatrix, aDepth),
            "svg" | "g" | "a" | "switch" => {
                let mut out = Bounds::default();
                for kid in self.mDom.flattened_children(aNode) {
                    out.Union(self.ChildBounds(kid, aMatrix, aDepth));
                }
                return out;
            }
            _ => {}
        }
        path.Finish()
    }

    /// The bounds a child adds to its container's, its own transform included.
    fn ChildBounds(&self, aNode: NodeId, aMatrix: Matrix, aDepth: u32) -> Bounds {
        let tag = self.Tag(aNode);
        if tag.is_empty() || self.IsDisplayNone(aNode) {
            return Bounds::default();
        }
        let mut m = aMatrix.Then(&Matrix::FromAttribute(self.Attr(aNode, "transform")));
        if tag == "svg" {
            m = m.Then(&self.NestedSvgMatrix(aNode, self.SvgSize(aNode)));
        }
        self.ContentBounds(aNode, m, aDepth)
    }

    /// From an inner <svg>'s or a <symbol>'s viewBox space to the space it is placed in.
    fn NestedSvgMatrix(&self, aNode: NodeId, (w, h): (f64, f64)) -> Matrix {
        let place = Matrix([1.0, 0.0, 0.0, 1.0, self.LengthAttr(aNode, "x", 0), self.LengthAttr(aNode, "y", 1)]);
        let Some(v) = self.Attr(aNode, "viewBox").map(Numbers).filter(|v| v.len() == 4 && v[2] > 0.0 && v[3] > 0.0) else {
            return place;
        };
        let (mut sx, mut sy) = (w / v[2], h / v[3]);
        let aspect = self.Attr(aNode, "preserveAspectRatio").unwrap_or("xMidYMid meet");
        let (mut tx, mut ty) = (0.0, 0.0);
        if !aspect.trim_start().starts_with("none") {
            let s = if aspect.contains("slice") { sx.max(sy) } else { sx.min(sy) };
            let share = |min: &str, max: &str| if aspect.contains(min) { 0.0 } else if aspect.contains(max) { 1.0 } else { 0.5 };
            tx = (w - v[2] * s) * share("xMin", "xMax");
            ty = (h - v[3] * s) * share("YMin", "YMax");
            (sx, sy) = (s, s);
        }
        place.Then(&Matrix([sx, 0.0, 0.0, sy, tx - v[0] * sx, ty - v[1] * sy]))
    }

    fn UseBounds(&self, aNode: NodeId, aMatrix: Matrix, aDepth: u32) -> Bounds {
        let href = self.Attr(aNode, "href").or_else(|| self.Attr(aNode, "xlink:href"));
        let Some(id) = href.and_then(|h| h.trim().strip_prefix('#')).filter(|_| aDepth < 8) else { return Bounds::default() };
        let mut stack = vec![self.mDom.tree_root(aNode)];
        let mut target = None;
        while let Some(n) = stack.pop() {
            if self.mDom.node(n).kind == Kind::Element && self.Attr(n, "id") == Some(id) {
                target = Some(n);
                break;
            }
            let at = stack.len();
            stack.extend(self.mDom.children(n));
            stack[at..].reverse();
        }
        let Some(target) = target else { return Bounds::default() };
        let m = aMatrix.Then(&Matrix([1.0, 0.0, 0.0, 1.0, self.LengthAttr(aNode, "x", 0), self.LengthAttr(aNode, "y", 1)]));
        if !matches!(self.Tag(target), "symbol" | "svg") {
            return self.ChildBounds(target, m, aDepth + 1);
        }
        let size = |name: &str, axis: u8| self.Length(aNode, self.Attr(aNode, name).or_else(|| self.Attr(target, name)).unwrap_or("100%"), axis);
        let m = m.Then(&self.NestedSvgMatrix(target, (size("width", 0), size("height", 1))));
        let mut out = Bounds::default();
        for kid in self.mDom.children(target) {
            out.Union(self.ChildBounds(kid, m, aDepth + 1));
        }
        out
    }

    /// The font metrics of an element's text, by its style and language.
    fn FontMetrics(&self, aNode: NodeId) -> Option<nsFontMetrics> {
        let style = self.Style(aNode)?;
        let language = nsIContent::FromNodeId(aNode).mLanguage();
        Some(nsLayoutUtils::GetFontMetricsForComputedStyleAndLanguage(&style, &nsPresContext::Current(), 1.0, NS_FONT_VARIANT_WIDTH_NORMAL, false, language))
    }

    fn Width(aText: &[u16], aMetrics: &nsFontMetrics) -> f64 {
        f64::from(aMetrics.GetWidth__char16_t_ptr_uint32_t_DrawTarget_ptr(aText, aText.len() as u32, None)) / 60.0
    }

    /// Appends the text of `aNode`, white space collapsed as its style says, as (element, unit) pairs.
    fn CollectText(&self, aNode: NodeId, aOut: &mut Vec<(NodeId, u16)>, aSpans: &mut Vec<(NodeId, usize, usize)>, aCollapsible: &mut bool) {
        let from = aOut.len();
        let preserve = GetComputedPropertyValue(self.mStyleDom, aNode, None, "white-space-collapse").starts_with("preserve") || self.Attr(aNode, "xml:space") == Some("preserve");
        for kid in self.mDom.children(aNode) {
            match self.mDom.node(kid).kind {
                Kind::Text => {
                    for u in self.mDom.text_of(kid).encode_utf16() {
                        let space = matches!(u, 0x20 | 0x09 | 0x0a | 0x0d);
                        if space && !preserve {
                            if aOut.last().is_some_and(|l| l.1 != 0x20) {
                                aOut.push((aNode, 0x20));
                                *aCollapsible = true;
                            }
                        } else {
                            aOut.push((aNode, if space { 0x20 } else { u }));
                            *aCollapsible = false;
                        }
                    }
                }
                Kind::Element if matches!(self.Tag(kid), "tspan" | "textPath" | "a") && !self.IsDisplayNone(kid) => self.CollectText(kid, aOut, aSpans, aCollapsible),
                _ => {}
            }
        }
        aSpans.push((aNode, from, aOut.len()));
    }

    /// A <text> laid out: its runs, positioned by x, y, dx, dy and text-anchor.
    fn TextRuns(&self, aText: NodeId) -> Vec<TextRun> {
        let (mut chars, mut spans, mut collapsible) = (Vec::new(), Vec::new(), false);
        self.CollectText(aText, &mut chars, &mut spans, &mut collapsible);
        let trailing = collapsible && chars.last().is_some_and(|c| c.1 == 0x20);
        let count = chars.len() - usize::from(trailing);
        // each character's own positions; an inner element's (earlier in `spans`) win
        let mut at: Vec<[Option<f64>; 4]> = vec![[None; 4]; count];
        for &(node, from, _) in &spans {
            for (i, (name, axis)) in [("x", 0), ("y", 1), ("dx", 0), ("dy", 1)].into_iter().enumerate() {
                let Some(list) = self.Attr(node, name) else { continue };
                for (n, v) in list.split(|c: char| c == ',' || c.is_ascii_whitespace()).filter(|v| !v.is_empty()).enumerate() {
                    if let Some(slot) = at.get_mut(from + n) {
                        slot[i].get_or_insert_with(|| self.Length(node, v, axis));
                    }
                }
            }
        }
        let mut runs: Vec<TextRun> = Vec::new();
        let mut metrics: std::collections::HashMap<NodeId, Option<nsFontMetrics>> = Default::default();
        let (mut x, mut y, mut chunk) = (0.0, 0.0, 0);
        let mut i = 0;
        while i < count {
            let element = chars[i].0;
            let mut end = i + 1;
            while end < count && chars[end].0 == element && at[end] == [None; 4] {
                end += 1;
            }
            let [ax, ay, dx, dy] = at[i];
            if ax.is_some() || ay.is_some() {
                self.Anchor(&mut runs[chunk..]);
                chunk = runs.len();
            }
            x = ax.unwrap_or(x) + dx.unwrap_or(0.0);
            y = ay.unwrap_or(y) + dy.unwrap_or(0.0);
            let text: Vec<u16> = chars[i..end].iter().map(|c| c.1).collect();
            let fm = metrics.entry(element).or_insert_with(|| self.FontMetrics(element));
            let Some(fm) = fm else { return runs };
            let width = Self::Width(&text, fm);
            // (a fallback font's ascent and descent count, as in nsTextFrame::ReflowText)
            let measured = fm.MeasureString(&text);
            let extent = |font: nscoord, run: f64| f64::from(font).max(run.ceil()) / 60.0;
            let space = if trailing && end == count { Self::Width(&[0x20], fm) } else { 0.0 };
            runs.push(TextRun {
                mElement: element,
                mText: text,
                mX: x,
                mY: y,
                mWidth: width,
                mTrailing: space,
                mAscent: extent(fm.MaxAscent(), measured.mAscent),
                mDescent: extent(fm.MaxDescent(), measured.mDescent),
            });
            x += width;
            i = end;
        }
        self.Anchor(&mut runs[chunk..]);
        runs
    }

    /// Moves a text chunk by its text-anchor, that of its first character's element.
    fn Anchor(&self, aChunk: &mut [TextRun]) {
        let (Some(first), Some(last)) = (aChunk.first(), aChunk.last()) else { return };
        let width = last.mX + last.mWidth - first.mX;
        let value = |name: &str| GetComputedPropertyValue(self.mStyleDom, first.mElement, None, name);
        let share = match value("text-anchor").as_str() {
            "middle" => 0.5,
            "end" => 1.0,
            _ => 0.0,
        };
        let share = if value("direction") == "rtl" { 1.0 - share } else { share };
        for run in aChunk {
            run.mX -= width * share;
        }
    }

    /// Whether `aNode` is `aAncestor` or in it.
    fn IsIn(&self, aNode: NodeId, aAncestor: NodeId) -> bool {
        let mut n = aNode;
        while n != NONE && n != aAncestor {
            n = self.mDom.node(n).parent;
        }
        n == aAncestor
    }

    fn TextBounds(&self, aText: NodeId, aWithin: NodeId, aMatrix: Matrix) -> Bounds {
        let mut out = Bounds::default();
        for run in self.TextRuns(aText).iter().filter(|r| self.IsIn(r.mElement, aWithin)) {
            let mut path = PathBounds::new(aMatrix);
            path.Rect(run.mX, run.mY - run.mAscent, run.mWidth + run.mTrailing, run.mAscent + run.mDescent);
            out.Union(path.Finish());
        }
        out
    }

    /// The runs of the <text> `aNode` is or is in, those inside `aNode` only.
    fn OwnRuns(&self, aNode: NodeId) -> Vec<TextRun> {
        let mut text = aNode;
        while text != NONE && self.Tag(text) != "text" {
            text = self.mDom.node(text).parent;
        }
        if text == NONE || !self.HasFrame(aNode, false) {
            return Vec::new();
        }
        self.TextRuns(text).into_iter().filter(|r| self.IsIn(r.mElement, aNode)).collect()
    }
}

/// `getBBox()` of an SVG graphics element, [x, y, width, height] in its user space; zeros for an element
/// that is not rendered or has nothing to draw. Style and layout are flushed by the caller.
pub fn GetSVGBBox(aStyleDom: &StyleDom, aElement: NodeId) -> [f64; 4] {
    let g = SVGGeometry { mStyleDom: aStyleDom, mDom: &aStyleDom.tree.dom };
    if !g.HasFrame(aElement, true) {
        return [0.0; 4];
    }
    // (Gecko's boxes are floats)
    let f = |v: f64| f64::from(v as f32);
    g.ContentBounds(aElement, Matrix::IDENTITY, 0).0.map_or([0.0; 4], |[l, t, r, b]| [f(l), f(t), f(r - l), f(b - t)])
}

/// The number of UTF-16 units of an SVG text content element's rendered text, and the advance of
/// `aCount` of them from `aStart`.
pub fn GetSVGTextLength(aStyleDom: &StyleDom, aElement: NodeId, aStart: usize, aCount: usize) -> (usize, f64) {
    let g = SVGGeometry { mStyleDom: aStyleDom, mDom: &aStyleDom.tree.dom };
    let (mut chars, mut length) = (0, 0.0);
    let end = aStart.saturating_add(aCount);
    for run in g.OwnRuns(aElement) {
        let n = run.mText.len();
        let (from, to) = (aStart.clamp(chars, chars + n) - chars, end.clamp(chars, chars + n) - chars);
        if from == 0 && to == n {
            length += run.mWidth;
        } else if from < to {
            if let Some(fm) = g.FontMetrics(run.mElement) {
                length += SVGGeometry::Width(&run.mText[from..to], &fm);
            }
        }
        chars += n;
    }
    (chars, f64::from(length as f32))
}

/// The frame Gecko has for an element inside an <svg>, where the port has none.
#[derive(Clone, Copy, PartialEq)]
pub enum SVGFrameKind {
    None,
    /// One that is never drawn itself (NS_FRAME_IS_NONDISPLAY): a <defs>, a gradient, what is in them.
    NonDisplay,
    Display,
}

/// The kind of frame Gecko has for an element inside an <svg>, where the port has none (the outer <svg>
/// is a leaf). None for an element that is not inside one.
///
/// Gecko: layout/base/nsCSSFrameConstructor.cpp FindSVGData and FindElementData, the cases that suppress
/// the frame. ADAPTER: decided from the DOM and the styles. Not done: the conditional processing
/// attributes, and an HTML element's own reasons to have no frame in a <foreignObject>.
pub fn FrameInsideSVG(aStyleDom: &StyleDom, aElement: NodeId) -> SVGFrameKind {
    let g = SVGGeometry { mStyleDom: aStyleDom, mDom: &aStyleDom.tree.dom };
    if !aStyleDom.tree.is_connected(aElement) || g.Style(aElement).is_none_or(|s| s.clone_display().is_none() || s.clone_display().is_contents()) {
        return SVGFrameKind::None;
    }
    g.FrameKind(aElement)
}

impl SVGGeometry<'_> {
    /// `FrameInsideSVG` for a connected element that has a box by its own `display`.
    fn FrameKind(&self, aNode: NodeId) -> SVGFrameKind {
        // the element whose frame is the parent: the nearest that is not display: contents
        let mut parent = self.mDom.flattened_parent(aNode);
        while parent != NONE {
            if self.mDom.node(parent).kind == Kind::Element {
                if self.IsDisplayNone(parent) {
                    return SVGFrameKind::None;
                }
                if !self.Style(parent).is_some_and(|s| s.clone_display().is_contents()) {
                    break;
                }
            }
            parent = self.mDom.flattened_parent(parent);
        }
        if parent == NONE {
            return SVGFrameKind::None;
        }
        let (tag, parentTag) = (self.Tag(aNode), self.Tag(parent));
        let parentKind = if nsIContent::FromNodeId(parent).GetPrimaryFrame().is_none() {
            self.FrameKind(parent)
        } else if parentTag == "svg" {
            SVGFrameKind::Display
        } else {
            // (only an <svg> is a leaf: a child of another frame has its own or none)
            SVGFrameKind::None
        };
        if parentKind == SVGFrameKind::None || !self.HasFrameIn(aNode, tag, parent, parentTag) {
            return SVGFrameKind::None;
        }
        // the tags whose frames draw; Gecko makes a container that is never drawn for any other
        let draws = matches!(tag, "" | "svg" | "g" | "switch" | "polygon" | "polyline" | "circle" | "ellipse" | "line" | "rect" | "path" | "text" | "tspan" | "textPath" | "foreignObject" | "a" | "use" | "image");
        if draws { parentKind } else { SVGFrameKind::NonDisplay }
    }

    /// Whether an element that is not hidden gets a frame in that of `aParent`.
    fn HasFrameIn(&self, aNode: NodeId, aTag: &str, aParent: NodeId, aParentTag: &str) -> bool {
        let isSVG = self.mDom.node(aNode).ns == kSVGNamespace;
        if aParentTag.is_empty() || aParentTag == "foreignObject" {
            return !isSVG || aTag == "svg";
        }
        if !isSVG || matches!(aTag, "desc" | "title" | "metadata" | "animate" | "animateMotion" | "animateTransform" | "set") {
            return false;
        }
        // in a <text>, only text content elements, which are nowhere else
        if matches!(aParentTag, "text" | "tspan" | "textPath") || (aParentTag == "a" && self.IsWithinSVGText(aParent)) {
            return matches!(aTag, "tspan" | "a") || (aTag == "textPath" && aParentTag == "text");
        }
        // gradients have only stops, filters only primitives, and some primitives only their children
        let isPrimitiveChild = matches!(aTag, "feDistantLight" | "fePointLight" | "feSpotLight" | "feFuncR" | "feFuncG" | "feFuncB" | "feFuncA" | "feMergeNode");
        let isPrimitive = aTag.starts_with("fe") && !isPrimitiveChild;
        !matches!(aTag, "tspan" | "textPath")
            && (aTag == "stop") == matches!(aParentTag, "linearGradient" | "radialGradient")
            && isPrimitive == (aParentTag == "filter")
            && isPrimitiveChild == matches!(aParentTag, "feComponentTransfer" | "feDiffuseLighting" | "feMerge" | "feSpecularLighting")
    }

    /// Whether an <a> is in a <text>, other <a>s left out.
    fn IsWithinSVGText(&self, aNode: NodeId) -> bool {
        let mut n = aNode;
        while n != NONE && self.Tag(n) == "a" {
            n = self.mDom.flattened_parent(n);
        }
        n != NONE && matches!(self.Tag(n), "text" | "tspan" | "textPath")
    }
}
