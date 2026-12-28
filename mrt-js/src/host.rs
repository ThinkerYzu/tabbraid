//! The DOM side of the bindings: the `mrt_dom_*` functions the C++ layer calls (glue/mrt_js.h).
//! Every pointer they get or give is valid only for the call (strings out live in `scratch`).

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, LazyLock, Mutex};
use std::ffi::{c_char, c_void};

use crate::flushrec::FrameOp;
use mrt_layout::driver::{BoundingClientRectInCSSPixels, ClientAreaAndScrollSize, ConstructFramesTrackingMode, DestroyFrameTree, IntersectionMargin, PresShellFrames, ReflowFrames, ResolveIntersectionMargin};
use mrt_layout::{nsPoint, nsRect, nsSize};
use mrt_style::mrt_dom::{Dom, Kind, NodeId, FORM_MODAL, FORM_OPEN_DIALOG, FORM_POPOVER_OPEN, FORM_SHOWN, FORM_TEXT_EDITOR, NONE};
use mrt_style::restyle::{RestyleOp, RestyleRecorder};
use mrt_style::style::queries::values::PrefersColorScheme;
use mrt_style::{element_state_bits, match_selector, query_selector, SheetCache, StyleDom};

/// What the base URL of a document comes from (`Host::document_urls`).
#[derive(PartialEq)]
struct DocumentUrls {
    /// The URL that its `<base href>` resolves against, and its base URL without one.
    url: String,
    /// The base URL that it has only until its first `<base href>`; "" for none.
    inherited: String,
    /// Whether `url` is the base URL of the parent's document, as it is now: a srcdoc frame's.
    follows_parent: bool,
}

/// The Rust half of a page: the DOM and what the callbacks need between calls.
pub struct Host {
    pub dom: Dom,
    /// Each document's active parser (HTML's "active parser"): the page's load parser, under
    /// `DOCUMENT` until the document is parsed (`Page::parse_step`), and the script-created parser
    /// of each document that document.open opened and document.close has not finished, with
    /// whether it is script-created.
    pub(crate) parsers: HashMap<NodeId, (mrt_style::mrt_dom::DocumentParser, bool)>,
    /// The string handed out last.
    scratch: String,
    /// The result of the last query.
    results: Vec<NodeId>,
    pub console: Vec<String>,
    /// The animation timeline's time in seconds: the last refresh tick's that asked for it
    /// (`__mrtComputed` op 6). Each document's layout moves its timeline there at its next flush.
    animation_time: f64,
    /// The CSS animation and transition events the flushes reported and the page has not taken yet
    /// (op 3), each a JSON row `[node, pseudo, type, name, elapsedTime]`.
    animation_events: Vec<String>,
    /// Whether the last refresh tick moved the timeline without restyling the animations (op 6,
    /// Gecko's throttled animations).
    throttled_tick: bool,
    /// While set, flushes leave the throttled animations as the last restyle left them: during the
    /// throttled tick's own flushes, and its observers' geometry (`intersections`,
    /// `resize_observer_boxes`), as Gecko's refresh driver flushes layout without them
    /// (ChangesToFlush(FlushType::Layout, false)). A read of the page's scripts restyles them.
    throttled_flush: bool,
    /// See `mrt_dom_set_moving`.
    moving: bool,
    pub echo_console: bool,
    /// Bumped by every change of the DOM; a document's boxes are for one generation.
    generation: u64,
    /// How many of those changes were only of a control's form state (`mrt_dom_set_form_state`), which
    /// only selectedOptions' members depend on (`members_generation`).
    form_state_changes: u64,
    /// How many were only of an element's attribute, which a list of the tree's nodes does not depend
    /// on (`tree_generation`).
    attribute_changes: u64,
    /// The changes of each attribute of `MEMBER_ATTRIBUTES`, for the lists that depend on that
    /// attribute (`named_generation`).
    member_attribute_changes: [u64; MEMBER_ATTRIBUTES.len()],
    pub flushes: usize,
    /// Layout reads answered with the boxes of an older DOM because `max_flushes` was used up.
    pub stale_reads: usize,
    /// Flushes allowed before layout reads get the last boxes (each flush lays out the whole page,
    /// GAPS B9; a real site reads layout after nearly every change).
    pub max_flushes: usize,
    /// Flushes whose layout panicked (a feature that is not ported, GAPS C); they answer no boxes.
    pub layout_panics: usize,
    /// Layout threads started: one per document laid out (the page's and each frame's), and another
    /// after a panic.
    pub layout_threads: usize,
    /// The sheet of each stylesheet `<link>` whose load succeeded, by element: an entry of
    /// `LINKED_SHEETS`. Node-id state outside the arena (DESIGN, "Page state outside the arena").
    pub link_sheets: HashMap<NodeId, Arc<str>>,
    /// The URLs that the base URL of each document with a window comes from, by document, as bridge.js
    /// gives them (`mrt_dom_document_url`): what a `background` attribute is resolved against, and the
    /// URLs of its styles (GAPS B511, B543, B546). A restored window gives them again.
    document_urls: HashMap<NodeId, DocumentUrls>,
    /// The parsed rules of the sheets a script changed through the CSSOM (insertRule, deleteRule), by
    /// sheet (`SheetKey`): Gecko keeps a StyleSheet's parsed rules, and so insertRule parses one rule.
    /// Computed from the page state (the owner's text or linked sheet, the rules in the arena, a
    /// constructed sheet's text), so dropped with the kept style and parsed again when read.
    cssom: HashMap<SheetKey, mrt_style::cssom::CssomSheet>,
    /// The one sheet in `cssom` that is there only because script read it (its rules or a rule's
    /// declaration) and did not change it (`read_sheet`): kept until a read parses another sheet,
    /// so a script that reads one sheet's rules' styles in a loop parses it once, not per read
    /// (task 1e33a: Yahoo's 20 ms timer read 1,484 declarations of large sheets per run, 2.2 ms
    /// each), while reads of many sheets hold one extra parsed copy at most.
    cssom_read: Option<SheetKey>,
    /// For each `<style>` or `<link>` whose sheet bridge.js made an object for, how many times the
    /// element got a new sheet since (`sheet_replaced`): its CSSStyleSheet object is made again then,
    /// as Gecko's `sheet` is a new object.
    sheet_generations: HashMap<NodeId, u32>,
    /// How many times a style sheet of any document was replaced or edited, which no `RestyleOp` says.
    sheet_changes: u64,
    /// The layout of each document with a window, by document: the page's (`DOCUMENT`), and one per
    /// frame window's document (DESIGN, "The frames' layout (S5)"), as Gecko has a PresShell per
    /// document. Computed results, not page state.
    shells: BTreeMap<NodeId, PresShell>,
    /// The page document's root scroll offset in app units: the bridge tab's (realsite --interactive),
    /// or where the page's scrollTo put it (bridge.js). Frame documents do not scroll.
    root_scroll: (i32, i32),
    /// Each scrolled element scroll container's offset in app units (bridge.js, task 0bec4), and a
    /// number that changes with any of them, for the boxes read at them.
    element_scroll: std::collections::BTreeMap<NodeId, (i32, i32)>,
    element_scroll_generation: u64,
    /// The offsets scroll anchoring moved since bridge.js last took them (GAPS B429): the document
    /// for the root, or the element, and the new offset in app units (already in root_scroll and
    /// element_scroll), and the axes on which it was clamped to a shorter scroll range (1: x, 2: y).
    scroll_adjustments: Vec<(NodeId, (i32, i32), i32)>,
    /// The frame documents whose size changed since the last resize steps (Gecko's
    /// PresShell::mResizeEventPending), in the order the changes were found.
    resizes: Vec<NodeId>,
    /// See `take_media_changes`.
    media_changes: Vec<NodeId>,
    /// Stage 6's bridge: requests out on stdout, replies in on stdin (one JSON line each).
    pub bridge: bool,
    pub(crate) checkpoint_services: bool,
    /// (task c9ec5) the binary graph section the checkpoint writer handed over
    /// (mrt_checkpoint_graph_out), until the save takes it
    pub(crate) checkpoint_graph: Option<Vec<u8>>,
    /// (task ecc1f) the heap image the writer made (mrt_checkpoint_heap_out), until the save takes it
    pub(crate) checkpoint_heap: Option<Vec<u8>>,
    fetch_channels: std::collections::HashMap<u32, crate::direct_fetch::FetchChannel>,
    fetch_reports: Vec<String>,
    /// Calls made over the direct channels since the launcher last heard: live fetch jobs, image
    /// jobs, document.cookie (task ba430), Web Crypto (task 4ea38), WebSocket calls (task 8b043),
    /// localStorage (task fe183), IndexedDB (task 9a797), permissions and navigator.storage (task 6a3e0)
    direct_job_calls: [usize; 8],
    /// Bridge requests sent.
    pub bridge_calls: usize,
    /// The nodes the viewer's copy may need again since bridge.js last took them (`take_mirror_dirty`,
    /// task 9caa0, GAPS A23): a node whose text, attributes or shadow root changed, and the parent of
    /// each node inserted or removed, by script or by the parser. Element state is left out: the copy
    /// has no hover or focus of the page's. Past `MIRROR_DIRTY_MAX` marks only `mirror_overflow` is
    /// kept, and the copy is walked whole.
    mirror_dirty: std::collections::HashSet<NodeId>,
    mirror_overflow: bool,
    /// The page's dedicated workers (worker.rs), each on a thread of its own.
    pub workers: crate::worker::Workers,
    /// What workers handed over and the page has not taken yet, by worker id (worker.rs).
    pub worker_pending: Vec<(usize, Vec<String>)>,
    /// In a worker's own Host: what it hands its parent at the end of the task (`__mrtWorkerOut`).
    pub worker_out: Vec<String>,
    /// In a worker's own Host, once it is set up: its channels to its parent's thread (worker.rs).
    pub(crate) worker_turns: Option<crate::worker::Turns>,
    /// (task 355af) the page was opted in to persistent checkpoints (`checkpoint::prepare`): each
    /// worker it starts records its own baseline before its script runs, so a save can take it too.
    pub checkpoint_workers: bool,
}

unsafe extern "C" {
    fn mrt_js_parser_inserted(parent: u32, child: u32);
    fn mrt_js_parser_will_remove(parent: u32, child: u32);
    fn mrt_js_shadow_disabled(element: u32, name: *const u8, len: usize) -> i32;
}

/// The document parser's changes to the page's tree (mrt-dom's ParserObserver), told to the page as
/// the DOM funnels below tell it of a script's (`mrt_dom_insert`, `mrt_dom_remove`, the text and
/// attribute setters): the sheets, the restyle log, the frame ops and the generation here, the
/// mutation observers and what waits for the parser's stop in the C++ layer. Gecko's tree operations
/// notify the same way (nsHtml5TreeOperation::Append and the others).
pub(crate) struct ParserNotifier {
    pub(crate) host: *mut Host,
}

impl mrt_style::mrt_dom::ParserObserver for ParserNotifier {
    fn shadow_disabled(&mut self, host_el: NodeId) -> bool {
        let h = unsafe { &mut *self.host };
        if h.dom.node(host_el).ns != mrt_style::mrt_dom::NS_HTML {
            return false;
        }
        let name = h.dom.tag(host_el);
        unsafe { mrt_js_shadow_disabled(host_el, name.as_ptr(), name.len()) != 0 }
    }

    fn inserted(&mut self, node: NodeId) {
        let h = unsafe { &mut *self.host };
        let parent = h.dom.node(node).parent;
        h.sheets_moved(parent, node);
        h.base_element_changed(node);
        form_state_changed(h, node, parent);
        h.restyle(node, |r, d| r.content_inserted(d, node));
        h.frame_op(node, FrameOp::Inserted(node));
        h.slots_inserted(node);
        h.mirror_touch(parent);
        h.changed();
        unsafe { mrt_js_parser_inserted(parent, node) };
    }

    fn will_remove(&mut self, node: NodeId) {
        let h = unsafe { &mut *self.host };
        let parent = h.dom.node(node).parent;
        unsafe { mrt_js_parser_will_remove(parent, node) };
        form_state_will_change(h, node, parent, None);
        h.restyle(node, |r, d| r.content_will_be_removed(d, node));
        h.mirror_touch(parent);
        h.frame_will_be_removed(node);
        h.sheets_moved(parent, node);
        h.changed();
    }

    fn text_changed(&mut self, node: NodeId) {
        let h = unsafe { &mut *self.host };
        let parent = h.dom.node(node).parent;
        if parent != NONE && h.dom.node(parent).kind == Kind::Element && h.dom.tag(parent) == "style" {
            h.sheet_replaced(parent);
        }
        form_state_changed(h, node, parent);
        h.restyle(node, |r, d| r.character_data_changed(d, node));
        h.frame_op(node, FrameOp::TextChanged(node));
        h.mirror_touch(node);
        h.changed();
    }

    fn attributes_added(&mut self, node: NodeId, names: &[String]) {
        // (after the change, so the restyle log has no snapshot of the element before it: everything
        // is restyled; only a second <html> or <body> tag does this)
        let h = unsafe { &mut *self.host };
        h.restyle(node, |r, _| r.everything());
        h.mirror_touch(node);
        for name in names {
            h.sheet_attribute_changed(node, name);
            h.frame_op(node, FrameOp::AttrChanged(node, name.clone()));
        }
        h.changed();
    }
}

/// The attributes that decide the members of a list which says so (`Host::named_generation`), in the
/// order of native_lists.h's `LD_CLASS` and the bits after it.
const MEMBER_ATTRIBUTES: [&str; 6] = ["class", "form", "href", "id", "name", "type"];

/// A style sheet the CSSOM reaches: a `<style>` or `<link>` element's (by element), or a constructed
/// one (by sheet id).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum SheetKey {
    Owner(NodeId),
    Constructed(u32),
}

/// Gecko's initial size of a frame's document before the parent's layout gives it one: a frame laid
/// out at another size gets a `resize` at the next refresh tick (measured in release Firefox, bridge
/// case frame-layout).
const INITIAL_FRAME_SIZE: (i32, i32) = (300, 150);

/// What a frame element gives the document in it.
#[derive(Clone, Copy)]
struct Subdocument {
    /// Its size in CSS px (nsSubDocumentFrame::GetSubdocumentSize).
    size: (i32, i32),
    /// The scheme it prefers (`StyleDom::embedded_color_scheme`).
    color_scheme: PrefersColorScheme,
}

/// A document's layout, Gecko's PresShell: its style data and frames on a layout thread of its own
/// (mrt-style and mrt-layout keep one document per thread), its viewport, and what the DOM's changes
/// since its last flush invalidate.
struct PresShell {
    /// The frame element whose document this is: NONE for the page, and for a root window (its
    /// embedder is in another runtime, and its size is the one it was opened with).
    frame: NodeId,
    /// Its viewport in CSS px. A frame's comes from its parent's last flush (the frame element's
    /// content box, nsSubDocumentFrame); None while the frame element has no frame (display: none),
    /// when Gecko's document has no pres shell: no boxes, and `innerWidth` 0.
    viewport: Option<(i32, i32)>,
    /// The scheme the document prefers. A frame's comes from its parent's last flush, as its size
    /// does, and stays while the frame element has no frame; the page's from `set_page_color_scheme`.
    color_scheme: PrefersColorScheme,
    /// The size a frame's document has for its `resize` events: INITIAL_FRAME_SIZE when its window
    /// opens, None while its next size comes with a new pres shell, without an event: after its frame
    /// element had no frame, and for a new document until its first layout.
    resize_size: Option<(i32, i32)>,
    /// Whether this is a frame's new document whose first size is not known yet: its parent has not been
    /// flushed since (Host::settle_first_sizes). Not a hidden frame's, whose size is known to be none.
    awaits_first_size: bool,
    /// What the DOM's changes since the last flush invalidate in its styles (Gecko's RestyleManager,
    /// mrt_style::restyle); the next flush hands the ops to the layout thread.
    restyle: RestyleRecorder,
    /// What the DOM's changes since the last flush do to the frames (FrameOp); the next flush hands them
    /// to the layout thread with the restyle ops.
    frame_ops: Vec<FrameOp>,
    /// How many of `frame_ops` the layout thread's side tables have already (`sync_unstyled`).
    synced_frame_ops: usize,
    /// `Host::sheet_changes` at the last flush.
    flushed_sheet_changes: u64,
    /// How many of `frame_ops`, from the first, are known to leave style and frames as they are: each is
    /// looked at once, however many flushes are skipped before one that takes them.
    quiet_frame_ops: usize,
    /// The thread that styles and lays the document out, keeping its style data (and the parsed sheets,
    /// GAPS B41) from one flush to the next: computed results, not page state, dropped by
    /// `drop_kept_style` but for the parsed sheets (SPEC decision 22). Started by the first flush; a
    /// flush whose layout panicked ends it.
    layout_thread: Option<LayoutThread>,
    /// The parsed sheets kept through hibernation (SPEC decision 22), for the next layout thread.
    /// They carry the document's CSS animations and transitions too (mrt_style::animations).
    kept_sheets: Option<SheetCache>,
    /// The animation time the layout thread's timeline is at, and whether it has an animation or
    /// transition that is pending or running (the refresh driver must tick), from its last flush.
    animation_time: f64,
    animating: bool,
    /// Until when (timeline seconds) a refresh tick may move the timeline without restyling the
    /// document's animations, all of them compositor-animatable (`StyleDom::throttled_animations_until`),
    /// from its last flush; None when every tick must restyle them.
    throttled_until: Option<f64>,
    /// For one DOM generation and viewport, the elements whose boxes were read since its flush: the
    /// bounding client rect (x, y, width, height), then the client area and scroll size (clientWidth,
    /// clientHeight, scrollWidth, scrollHeight), in CSS px; None for an element without a frame. Filled
    /// as layout reads ask (`layout_box`), from the layout thread's frames: reading every element's
    /// after each flush cost as much as the reflow on Google Images (task 9caa0).
    boxes: Option<(u64, Option<(i32, i32)>, HashMap<NodeId, Option<[f64; 8]>>)>,
    /// Whether `boxes` has every element's that has a frame, so that the others have none: after
    /// the layout panicked, or the frames were dropped with the boxes kept (`drop_kept_style`).
    boxes_complete: bool,
    /// The root scroll offset the boxes were read at (app units): they are in client coordinates.
    boxes_scroll: (i32, i32),
    /// The element scroll generation the boxes were read at.
    boxes_element_scroll: u64,
    /// What each frame element of the document gives its own document, from the last flush.
    subdocuments: HashMap<NodeId, Subdocument>,
    /// The offset rectangles and computed values read since the flush `boxes` is for, kept and
    /// dropped with them (task dcb24: one of Google Images' tasks reads ~1600 of them, each a round
    /// trip to the layout thread, with nothing changed in between).
    reads: LayoutReads,
}

/// See `PresShell::reads`.
#[derive(Default)]
struct LayoutReads {
    offsets: HashMap<NodeId, Option<(NodeId, [i32; 4])>>,
    client_rects: HashMap<NodeId, String>,
    computed: ComputedReads,
    /// Those of elements without style data (inside a `display: none` subtree). Their style is resolved
    /// at each read, so any attribute change can alter it, one that skips the flush too.
    computed_unstyled: ComputedReads,
}

/// Which value of a property `PresShell::computed_value` reads.
enum ValueRead {
    /// What `getComputedStyle` gives.
    Resolved,
    /// The same with these animations of a script in effect on the element or pseudo-element. It is not
    /// kept, because the animations move on.
    Animated(Vec<mrt_style::mrt_dom::PseudoAnimation>),
    /// What `commitStyles()` writes: the computed value (`StyleDom::committed_value`).
    Committed,
    /// "1" for an inert element (`StyleDom::is_inert`), else "". The name is not read.
    Inert,
}

/// Computed values by element, pseudo-element and property name.
type ComputedReads = HashMap<(NodeId, Option<mrt_style::style::selector_parser::PseudoElement>, String), String>;

impl PresShell {
    /// The frame ops since the last flush; the log starts again.
    fn take_frame_ops(&mut self) -> Vec<FrameOp> {
        self.synced_frame_ops = 0;
        self.quiet_frame_ops = 0;
        std::mem::take(&mut self.frame_ops)
    }

    /// The document's size is current, its parent's layout flushed: if it is its first one, another
    /// is a change from now on, with a `resize`. (A parent with nothing to flush gives no size:
    /// set_frame_size is not called then.)
    fn settle_size(&mut self) {
        self.resize_size = self.resize_size.or(self.viewport);
        self.awaits_first_size = false;
    }

    fn new(frame: NodeId, viewport: Option<(i32, i32)>) -> PresShell {
        PresShell {
            frame,
            viewport,
            color_scheme: PrefersColorScheme::Light,
            resize_size: Some(INITIAL_FRAME_SIZE),
            awaits_first_size: false,
            restyle: RestyleRecorder::default(),
            frame_ops: Vec::new(),
            synced_frame_ops: 0,
            flushed_sheet_changes: 0,
            quiet_frame_ops: 0,
            layout_thread: None,
            kept_sheets: None,
            animation_time: 0.0,
            animating: false,
            throttled_until: None,
            boxes: None,
            boxes_complete: false,
            boxes_scroll: (0, 0),
            reads: LayoutReads::default(),
            boxes_element_scroll: 0,
            subdocuments: HashMap::new(),
        }
    }
}

impl Host {
    pub fn new(dom: Dom) -> Host {
        mrt_style::mrt_dom::METAS_ARE_DARK.get_or_init(|| mrt_style::metas_are_dark);
        crate::pattern::install();
        let mut shells = BTreeMap::new();
        shells.insert(mrt_style::mrt_dom::DOCUMENT, PresShell::new(NONE, Some(crate::viewport())));
        let mut dom = dom;
        dom.set_document_viewport(mrt_style::mrt_dom::DOCUMENT, Some(crate::viewport()));
        Host {
            dom,
            parsers: HashMap::new(),
            scratch: String::new(),
            results: Vec::new(),
            console: Vec::new(),
            animation_time: 0.0,
            throttled_tick: false,
            throttled_flush: false,
            animation_events: Vec::new(),
            moving: false,
            echo_console: false,
            generation: 0,
            form_state_changes: 0,
            attribute_changes: 0,
            member_attribute_changes: [0; MEMBER_ATTRIBUTES.len()],
            flushes: 0,
            stale_reads: 0,
            max_flushes: usize::MAX,
            layout_panics: 0,
            layout_threads: 0,
            link_sheets: HashMap::new(),
            document_urls: HashMap::new(),
            cssom: HashMap::new(),
            cssom_read: None,
            sheet_generations: HashMap::new(),
            sheet_changes: 0,
            shells,
            root_scroll: (0, 0),
            element_scroll: Default::default(),
            element_scroll_generation: 0,
            scroll_adjustments: Vec::new(),
            resizes: Vec::new(),
            media_changes: Vec::new(),
            bridge: false,
            checkpoint_services: false,
            checkpoint_graph: None,
            checkpoint_heap: None,
            fetch_channels: std::collections::HashMap::new(),
            fetch_reports: Vec::new(),
            direct_job_calls: [0; 8],
            bridge_calls: 0,
            mirror_dirty: Default::default(),
            mirror_overflow: false,
            workers: Default::default(),
            worker_pending: Vec::new(),
            worker_out: Vec::new(),
            worker_turns: None,
            checkpoint_workers: false,
        }
    }

    pub(crate) fn give_string(&mut self, s: String, out: *mut *const c_char, len: *mut usize) {
        self.give(s, out, len)
    }

    fn give(&mut self, s: String, out: *mut *const c_char, len: *mut usize) {
        self.scratch = s;
        unsafe {
            *out = self.scratch.as_ptr() as *const c_char;
            *len = self.scratch.len();
        }
    }

    /// Drop the style data the layout threads keep (see `layout_thread`) but for the parsed sheets
    /// (`KeepStyle`); the next flush of each document styles everything.
    pub fn drop_kept_style(&mut self) {
        self.cssom.clear();
        self.cssom_read = None;
        for shell in self.shells.values_mut() {
            if let Some(thread) = &shell.layout_thread {
                // the boxes of the last flush still answer layout reads until the DOM changes: all of
                // them read first, as the frames go
                if let Some(cached) = shell.boxes.as_mut().filter(|_| !shell.boxes_complete) {
                    let (dom, boxes) = thread.boxes(std::mem::take(&mut self.dom), None);
                    self.dom = dom;
                    cached.2 = boxes.into_iter().map(|(n, b)| (n, Some(b))).collect();
                    shell.boxes_complete = true;
                }
                // (the frames read the DOM while they are destroyed: it goes to the thread and back)
                self.dom = thread.drop_style(std::mem::take(&mut self.dom));
            }
            shell.restyle.reset(HashMap::new(), Default::default());
            shell.take_frame_ops();
        }
    }

    /// Hibernate every document's layout (DESIGN, "Hibernation of a frame (S6)"): the page's and each
    /// frame document's style data, frames and boxes dropped and its layout thread ended, as Gecko's
    /// hidden document viewer destroys its PresShell and, through nsSubDocumentFrame::Destroy's
    /// nsHideViewer, those of the frames in the same process. Each document keeps its size (the
    /// docshell's) and the size it had for `resize` events, so the wake fires none, and its parsed
    /// sheets (SPEC decision 22), so the wake does not parse them again.
    pub fn hibernate(&mut self) {
        self.cssom.clear();
        self.cssom_read = None;
        for shell in self.shells.values_mut() {
            // (MRT_KEEP_STYLE=rules keeps the thread, with its rule tables)
            if keep_style() == KeepStyle::Rules {
                if let Some(thread) = &shell.layout_thread {
                    self.dom = thread.drop_style(std::mem::take(&mut self.dom));
                }
            } else if let Some(thread) = shell.layout_thread.take() {
                self.dom = thread.drop_style(std::mem::take(&mut self.dom));
                shell.kept_sheets = thread.join();
            }
            shell.restyle.reset(HashMap::new(), Default::default());
            shell.take_frame_ops();
            shell.boxes = None;
            shell.reads = LayoutReads::default();
        }
    }

    /// The documents whose layout thread is running now (hibernate stops them all).
    pub fn layouts_live(&self) -> usize {
        self.shells.values().filter(|shell| shell.layout_thread.is_some()).count()
    }

    /// Every document's layout brought up to the DOM (each flushed after its parent), and each one's
    /// boxes: the documents with a layout, by document id.
    pub fn flush_all(&mut self) -> BTreeMap<NodeId, HashMap<NodeId, [f64; 8]>> {
        let docs: Vec<NodeId> = self.shells.keys().copied().collect();
        let mut all = BTreeMap::new();
        for doc in docs {
            if self.flush_document(doc) && self.shells[&doc].boxes.is_some() {
                let shell = &self.shells[&doc];
                let boxes = match &shell.layout_thread {
                    _ if shell.boxes_complete => shell.boxes.as_ref().unwrap().2.iter().filter_map(|(&n, b)| Some((n, (*b)?))).collect(),
                    Some(thread) => {
                        let (dom, boxes) = thread.boxes(std::mem::take(&mut self.dom), None);
                        self.dom = dom;
                        boxes
                    }
                    None => HashMap::new(),
                };
                all.insert(doc, boxes);
            }
        }
        all
    }

    /// The page document's root scroll offset, in CSS px (bridge.js's scroll state): the next layout
    /// read flushes with it, and reads in client coordinates (PresShellFrames::SetRootScrollPosition).
    pub fn set_root_scroll(&mut self, x: f64, y: f64) {
        // CSSPixel::ToAppUnits: NSToCoordRoundWithClamp
        let au = |v: f64| (v * 60.0 + 0.5).floor().clamp(i32::MIN as f64, i32::MAX as f64) as i32;
        self.root_scroll = (au(x), au(y));
    }

    /// The offsets layout moved (see `scroll_adjustments`), taken: the root's with the
    /// document's id. With `flush`, the page document's layout is flushed first, as a read of a
    /// scroll offset does in Gecko (nsGlobalWindowOuter::GetScrollXY, Element::ScrollTop).
    pub fn take_scroll_adjustments(&mut self, flush: bool) -> Vec<(NodeId, (i32, i32), i32)> {
        if flush && self.shells.contains_key(&mrt_style::mrt_dom::DOCUMENT) {
            self.flush_document(mrt_style::mrt_dom::DOCUMENT);
        }
        std::mem::take(&mut self.scroll_adjustments)
    }

    /// An element scroll container's scroll offset, in CSS px (bridge.js's element scroll state): the
    /// next layout read flushes with it (PresShellFrames::ApplyElementScroll); (0, 0) forgets it.
    pub fn set_element_scroll(&mut self, id: NodeId, x: f64, y: f64) {
        let au = |v: f64| (v * 60.0 + 0.5).floor().clamp(i32::MIN as f64, i32::MAX as f64) as i32;
        let offset = (au(x), au(y));
        let old = if offset == (0, 0) { self.element_scroll.remove(&id) } else { self.element_scroll.insert(id, offset) };
        if old.unwrap_or((0, 0)) != offset {
            self.element_scroll_generation += 1;
        }
    }

    /// The page state this Host keeps outside the arena, for a persistent checkpoint (task 0f662): the
    /// root and element scroll offsets (app units), each sheet owner's sheet generation (bridge.js's
    /// CSSStyleSheet objects are checked against it) and the text of each loaded linked sheet. The
    /// rest of the Host is computed from the DOM (style, layout, the parsed CSSOM copies) or belongs
    /// to the process (channels, workers).
    pub(crate) fn checkpoint_state(&self) -> serde_json::Value {
        let mut generations: Vec<_> = self.sheet_generations.iter().map(|(&n, &g)| [n, g]).collect();
        generations.sort();
        let mut links: Vec<_> = self.link_sheets.iter().map(|(&n, text)| serde_json::json!([n, &**text])).collect();
        links.sort_by_key(|l| l[0].as_u64());
        serde_json::json!({
            "rootScroll": [self.root_scroll.0, self.root_scroll.1],
            "elementScroll": self.element_scroll.iter().map(|(&n, &(x, y))| [n as i64, x as i64, y as i64]).collect::<Vec<_>>(),
            "sheetGenerations": generations,
            "linkSheets": links,
        })
    }

    /// Put back what [`Host::checkpoint_state`] saved, on a Host over the restored arena, before any
    /// script runs. False when a field is malformed or names a node the arena does not have; the
    /// caller then refuses the image.
    pub(crate) fn restore_checkpoint_state(&mut self, state: &serde_json::Value, max_bytes: usize) -> bool {
        let node = |v: &serde_json::Value| v.as_u64().and_then(|n| NodeId::try_from(n).ok()).filter(|&n| n != NONE && (n as usize) < self.dom.nodes.len());
        let coord = |v: &serde_json::Value| v.as_i64().and_then(|n| i32::try_from(n).ok());
        let (Some(root), Some(scrolls), Some(generations), Some(links)) = (
            state["rootScroll"].as_array().filter(|r| r.len() == 2),
            state["elementScroll"].as_array(),
            state["sheetGenerations"].as_array(),
            state["linkSheets"].as_array(),
        ) else {
            return false;
        };
        let (Some(x), Some(y)) = (coord(&root[0]), coord(&root[1])) else { return false };
        let mut element_scroll = BTreeMap::new();
        for item in scrolls {
            let item = item.as_array().filter(|i| i.len() == 3);
            let Some((n, x, y)) = item.and_then(|i| Some((node(&i[0])?, coord(&i[1])?, coord(&i[2])?))) else { return false };
            if self.dom.node(n).kind != Kind::Element || element_scroll.insert(n, (x, y)).is_some() {
                return false;
            }
        }
        let mut sheet_generations = HashMap::new();
        for item in generations {
            let item = item.as_array().filter(|i| i.len() == 2);
            let Some((n, g)) = item.and_then(|i| Some((node(&i[0])?, u32::try_from(i[1].as_u64()?).ok()?))) else { return false };
            if sheet_generations.insert(n, g).is_some() {
                return false;
            }
        }
        let mut link_sheets = HashMap::new();
        for item in links {
            let item = item.as_array().filter(|i| i.len() == 2);
            let Some((n, text)) = item.and_then(|i| Some((node(&i[0])?, i[1].as_str()?))) else { return false };
            if text.len() > max_bytes || link_sheets.insert(n, Arc::<str>::from(text)).is_some() {
                return false;
            }
        }
        self.root_scroll = (x, y);
        if element_scroll != self.element_scroll {
            self.element_scroll = element_scroll;
            self.element_scroll_generation += 1;
        }
        self.sheet_generations = sheet_generations;
        self.link_sheets = link_sheets;
        self.drop_layout_cache();
        true
    }

    /// Forget the boxes of the last flushes.
    pub fn drop_layout_cache(&mut self) {
        for shell in self.shells.values_mut() {
            shell.boxes = None;
            shell.reads = LayoutReads::default();
        }
    }

    /// (task 64af4) A root window's viewport (a window with no frame element, laid out at its frame's
    /// size in its embedder's runtime): what a checkpoint makes it again at.
    pub(crate) fn root_viewport(&self, doc: NodeId) -> Option<(i32, i32)> {
        self.shells.get(&doc).filter(|s| s.frame == NONE).and_then(|s| s.viewport)
    }

    /// A frame window's document `doc` was made (the window of frame element `frame`, or a root window
    /// when `frame` is NONE, laid out at `size`): it gets its layout.
    pub fn window_opened(&mut self, doc: NodeId, frame: NodeId, size: (i32, i32)) {
        let viewport = if frame == NONE { Some(size) } else { None };
        let mut shell = PresShell::new(frame, viewport);
        // a frame navigated to another origin gets a new window (its old one closes after): the
        // docshell, and so the size its document had, are the frame's (window_document_changed)
        if let Some(old) = self.shells.values().find(|s| frame != NONE && s.frame == frame) {
            shell.viewport = old.viewport;
            shell.color_scheme = old.color_scheme;
            shell.resize_size = None;
            shell.awaits_first_size = true;
        }
        self.dom.set_document_viewport(doc, shell.viewport);
        self.new_document_prefers(doc, shell.color_scheme);
        self.shells.insert(doc, shell);
    }

    /// A frame's window got a new document (a `src` or `srcdoc` loaded into it): the old document's
    /// layout goes, the size its window had stays (Gecko makes the new document's PresShell at the
    /// docshell's size). The frame element's document may have nothing to flush, so nothing else would
    /// give the new one its size (task ad430); if it has, a layout read flushes it first, as ever, and
    /// the size that gives is the new document's first one, not a change (no `resize`, task 0ed87).
    pub fn window_document_changed(&mut self, old: NodeId, doc: NodeId) {
        let Some(shell) = self.shells.get(&old) else { return };
        let (frame, viewport, color_scheme) = (shell.frame, shell.viewport, shell.color_scheme);
        // (the size the frame has, also if the old document has not been flushed at it; of a frame known
        // to be hidden, none)
        let color_viewport = viewport.or(self.dom.document_viewport(old).map(|_| (0, 0)));
        self.window_closed(old);
        self.dom.set_document_viewport(doc, color_viewport);
        self.document_urls.remove(&old);
        self.dom.bases.documents.remove(&old);
        self.dom.bases.attribute_documents.remove(&old);
        let mut shell = PresShell::new(frame, viewport);
        shell.color_scheme = color_scheme;
        shell.resize_size = None;
        shell.awaits_first_size = true;
        self.new_document_prefers(doc, color_scheme);
        self.shells.insert(doc, shell);
    }

    /// Document `doc`, just parsed for a frame, prefers `scheme`. The parser did not know that, so the
    /// default values of its color inputs are computed again.
    fn new_document_prefers(&mut self, doc: NodeId, scheme: PrefersColorScheme) {
        if scheme == PrefersColorScheme::Dark {
            self.dom.dark_documents.insert(doc);
            self.dom.keep_color_schemes_of_new(doc);
        }
    }

    /// A frame window closed: its document's layout goes (Gecko destroys its PresShell).
    pub fn window_closed(&mut self, doc: NodeId) {
        if doc == mrt_style::mrt_dom::DOCUMENT {
            return;
        }
        if let Some(mut shell) = self.shells.remove(&doc) {
            if let Some(thread) = shell.layout_thread.take() {
                self.dom = thread.drop_style(std::mem::take(&mut self.dom));
                thread.join();
            }
        }
        self.resizes.retain(|&d| d != doc);
        self.media_changes.retain(|&d| d != doc);
        self.dom.dark_documents.remove(&doc);
        self.dom.set_document_viewport(doc, None);
    }

    /// The document whose layout a change of `node` goes to: the one whose tree has it (a node outside
    /// every document's tree changes no layout). With no frame documents, always the page's, as before
    /// frames were laid out.
    fn shell_document(&self, node: NodeId) -> Option<NodeId> {
        if self.shells.len() == 1 {
            return Some(mrt_style::mrt_dom::DOCUMENT);
        }
        let root = self.dom.shadow_including_root(node);
        self.shells.contains_key(&root).then_some(root)
    }

    /// An attribute of element `id` changed: the attributes that make a `<style>` a new sheet
    /// (HTMLStyleElement::AfterSetAttr: `title`, `media`, `type`) or a link load again
    /// (HTMLLinkElement::AfterSetAttr; bridge.js loads it, `mrt_dom_link_sheet`).
    /// So does another `style` text or `<base href>` for its base URL (`mrt_dom::BaseUrls`).
    fn sheet_attribute_changed(&mut self, id: NodeId, name: &str) {
        match name {
            "href" => self.base_element_changed(id),
            // (the same text set again is not parsed again)
            "style" => {
                if self.dom.bases.attributes.get(&id).is_some_and(|(text, _)| self.dom.get_attribute(id, "style") != Some(&**text)) {
                    self.dom.bases.attributes.remove(&id);
                }
            }
            _ => {}
        }
        let replaces = match self.dom.tag(id) {
            "style" => matches!(name, "title" | "media" | "type"),
            "link" => matches!(name, "href" | "rel" | "title" | "media" | "type" | "disabled" | "crossorigin"),
            _ => false,
        };
        if replaces && self.dom.node(id).ns == mrt_style::mrt_dom::NS_HTML {
            self.sheet_replaced(id);
        }
    }

    /// The CSSOM's parsed rules of `key`'s sheet, parsed now from the page state if they are not kept.
    /// A read of `key`'s rules (CSSOM op 1, or a declaration read of op 8): its parse stays in
    /// `cssom` as the read sheet (`cssom_read`) unless script changed it, and the read sheet before,
    /// if it is another, goes (it was parsed only for reading; its page state is unchanged).
    fn read_sheet(&mut self, key: SheetKey) {
        if self.cssom_read == Some(key) || self.cssom.contains_key(&key) {
            return;
        }
        if let Some(old) = self.cssom_read.replace(key) {
            self.cssom.remove(&old);
        }
    }

    /// A change to `key`'s rules through the CSSOM: its parse is kept from then on, as Gecko keeps
    /// a StyleSheet's rules, so it is no longer only the read sheet.
    fn edit_sheet(&mut self, key: SheetKey) {
        if self.cssom_read == Some(key) {
            self.cssom_read = None;
        }
    }

    fn cssom_sheet(&mut self, key: SheetKey) -> &mut mrt_style::cssom::CssomSheet {
        let dom = &self.dom;
        let link_sheets = &self.link_sheets;
        self.cssom.entry(key).or_insert_with(|| {
            use mrt_style::cssom::CssomSheet;
            match key {
                SheetKey::Constructed(id) => {
                    let sheet = &dom.constructed_sheets[id as usize];
                    CssomSheet::parse(&sheet.text, &sheet.ops, dom.mode, true)
                }
                SheetKey::Owner(owner) => {
                    let state = dom.owner_sheet(owner);
                    let ops = state.map_or(&[][..], |s| &s.ops[..]);
                    // (the text as mrt_style's owner_sheet reads it)
                    match state.and_then(|s| s.base.as_deref()) {
                        Some(base) => CssomSheet::parse(base, ops, dom.mode, false),
                        None if dom.is_linked_sheet_owner(owner) => CssomSheet::parse(link_sheets.get(&owner).map_or("", |s| s), ops, dom.mode, false),
                        None => {
                            let text: String = dom.children(owner).filter(|&c| dom.node(c).kind == Kind::Text).map(|c| dom.text_of(c)).collect();
                            CssomSheet::parse(&text, ops, dom.mode, false)
                        }
                    }
                }
            }
        })
    }

    /// `owner` got a new sheet, as Gecko's LinkStyle::UpdateStyleSheetInternal makes one when a
    /// `<style>`'s text, `media` or `type` changes, when the element enters or leaves a document,
    /// and when a link loads again: what script did to the old sheet (its rules, `disabled`) goes,
    /// and bridge.js's next `sheet` is a new object.
    fn sheet_replaced(&mut self, owner: NodeId) {
        self.sheet_changes += 1;
        self.dom.drop_owner_sheet(owner);
        self.dom.bases.styles.remove(&owner);
        self.cssom.remove(&SheetKey::Owner(owner));
        if let Some(g) = self.sheet_generations.get_mut(&owner) {
            *g += 1;
        }
    }

    /// A child list change under `parent` that moves `child`'s subtree into or out of a tree: the
    /// sheet of a `<style>` parent (its text) and of every sheet owner in the subtree is made again.
    /// Only owners whose sheet script reached are looked for (the others have no state to drop).
    fn sheets_moved(&mut self, parent: NodeId, child: NodeId) {
        if parent != NONE && self.dom.node(parent).kind == Kind::Element && self.dom.tag(parent) == "style" {
            self.sheet_replaced(parent);
        }
        if self.sheet_generations.is_empty() && self.dom.owner_sheets.is_empty() && self.dom.bases.styles.is_empty() {
            return;
        }
        let inside = |dom: &Dom, mut n: NodeId| {
            while n != NONE {
                if n == child {
                    return true;
                }
                n = dom.node(n).parent;
            }
            false
        };
        let mut owners: Vec<NodeId> = self.sheet_generations.keys().chain(self.dom.owner_sheets.keys()).chain(self.dom.bases.styles.keys()).copied().filter(|&o| inside(&self.dom, o)).collect();
        owners.sort();
        owners.dedup();
        for owner in owners {
            self.sheet_replaced(owner);
        }
    }

    /// `node` changed in what the viewer's copy shows of it (see `mirror_dirty`).
    fn mirror_touch(&mut self, node: NodeId) {
        if self.mirror_overflow || node == NONE {
            return;
        }
        if self.mirror_dirty.len() >= MIRROR_DIRTY_MAX {
            self.mirror_dirty = Default::default();
            self.mirror_overflow = true;
            return;
        }
        self.mirror_dirty.insert(node);
    }

    /// The marks since the last call (`mirror_dirty`), which start again; None after an overflow.
    pub fn take_mirror_dirty(&mut self) -> Option<Vec<NodeId>> {
        let overflow = std::mem::take(&mut self.mirror_overflow);
        let dirty = std::mem::take(&mut self.mirror_dirty);
        (!overflow).then(|| dirty.into_iter().collect())
    }

    /// Tell the restyle log of `node`'s document about a change (`record` gets it and the DOM).
    fn restyle(&mut self, node: NodeId, record: impl FnOnce(&mut RestyleRecorder, &Dom)) {
        if let Some(doc) = self.shell_document(node) {
            record(&mut self.shells.get_mut(&doc).unwrap().restyle, &self.dom);
        }
    }

    /// The restyle log of `node`'s document, if it has one.
    fn restyle_log(&self, node: NodeId) -> Option<&RestyleRecorder> {
        self.shell_document(node).map(|doc| &self.shells[&doc].restyle)
    }

    /// Every change of the DOM goes through here: the boxes are out of date. (The restyle recorder
    /// was told what changed, as Gecko's PresShell gets its notifications.)
    fn changed(&mut self) {
        // a log no flush will read, once the budget is used up, is kept as one op
        if self.flushes >= self.max_flushes {
            for shell in self.shells.values_mut() {
                shell.restyle.everything();
                shell.take_frame_ops();
            }
        }
        self.generation += 1;
    }

    /// A sheet in use was edited, disabled or adopted.
    fn sheets_edited(&mut self) {
        self.sheet_changes += 1;
        self.changed();
    }

    /// A change of attribute `name` of an element, and of nothing else in the tree.
    fn attribute_written(&mut self, name: &str) {
        self.changed();
        self.attribute_changes += 1;
        if let Some(i) = MEMBER_ATTRIBUTES.iter().position(|&a| a == name) {
            self.member_attribute_changes[i] += 1;
        }
    }

    /// `child` was inserted: the host whose shadow tree it is in is restyled and reframed if a slot in
    /// `child`'s subtree took the nodes of another slot.
    ///
    /// The insertion alone reframes only what is new, and the other slot now shows its fallback
    /// content, which had no style and no frames (GAPS B582). The nodes' own style data is cleared too:
    /// clearing the host's subtree stops at the new slot, which has none yet.
    ///
    /// So is the host that `child` itself went into, if it is the first node of a slot that showed its
    /// fallback content until now (GAPS B648).
    fn slots_inserted(&mut self, child: NodeId) {
        if self.dom.replaces_fallback_content(child) {
            self.fallback_content_changes(self.dom.node(child).parent);
        }
        let nodes = self.dom.nodes_taken_by_slots(child);
        if nodes.is_empty() {
            return;
        }
        let host_el = self.dom.host(self.dom.containing_shadow(child));
        self.restyle(host_el, |r, _| r.nodes_change_slot(host_el, &nodes));
        self.frame_op(host_el, FrameOp::Reframe(host_el));
    }

    /// A connected node is about to leave its parent: what the frames need to know of the DOM then
    /// (mrt_layout::RemovedContent).
    fn frame_will_be_removed(&mut self, child: NodeId) {
        let n = self.dom.node(child);
        if n.parent == NONE {
            return;
        }
        let Some(doc) = self.shell_document(child) else { return };
        if !self.dom.is_connected_to(child, doc) {
            return;
        }
        let (parent, prev, next) = (n.parent, n.prev_sibling, n.next_sibling);
        let removed = FrameOp::Removed(mrt_layout::RemovedContent {
            mChild: child,
            mContainer: parent,
            mPrevSibling: prev,
            mNextSibling: next,
            mPrevSiblingHasPrevSibling: prev != NONE && self.dom.node(prev).prev_sibling != NONE,
            mNextSiblingHasNextSibling: next != NONE && self.dom.node(next).next_sibling != NONE,
        });
        self.shells.get_mut(&doc).unwrap().frame_ops.push(removed);
        self.slots_will_be_removed(child);
        if self.dom.replaces_fallback_content(child) {
            self.fallback_content_changes(parent);
        }
    }

    /// The fallback content of a slot in `host_el`'s shadow tree is about to be shown, because the
    /// slot's last node goes, or is no longer shown, because it got its first one.
    ///
    /// The host is restyled and reframed: content that is not shown has no style and no frames, and
    /// content that no longer is would keep its frames (GAPS B648).
    fn fallback_content_changes(&mut self, host_el: NodeId) {
        self.restyle(host_el, |r, _| r.slot_assignment_changed(host_el));
        self.frame_op(host_el, FrameOp::Reframe(host_el));
    }

    /// `child` is about to leave its parent: the host whose shadow tree it is in is restyled and
    /// reframed if a slot in `child`'s subtree holds nodes.
    ///
    /// The layout thread applies the removal once the DOM has changed. The slot has no nodes by then,
    /// so their frames would not be found under it and would stay (GAPS B530).
    fn slots_will_be_removed(&mut self, child: NodeId) {
        let nodes = self.dom.nodes_slotted_under(child);
        if nodes.is_empty() {
            return;
        }
        let host_el = self.dom.host(self.dom.containing_shadow(child));
        self.restyle(host_el, |r, _| r.nodes_change_slot(host_el, &nodes));
        self.frame_op(host_el, FrameOp::Reframe(host_el));
    }

    /// The children of a shadow host whose slot attribute `name` of `id` decides, with their slots:
    /// `id` itself for its `slot`, the nodes a slot holds for that slot's `name`. Empty for any other
    /// attribute. Read before and after a change of the attribute, for `slots_changed`.
    fn slotted_by_attribute(&self, id: NodeId, name: &str) -> Vec<(NodeId, NodeId)> {
        match name {
            "slot" => match self.dom.assigned_slot(id) {
                NONE => Vec::new(),
                slot => vec![(id, slot)],
            },
            "name" if self.dom.is_slot(id) => self.dom.nodes_slotted_under(id).into_iter().map(|n| (n, id)).collect(),
            _ => Vec::new(),
        }
    }

    /// Call after a change of attribute `name` of `id`, with what `slotted_by_attribute` gave before
    /// it: if nodes went into, out of or between slots, their host is restyled. `attribute_reframes`
    /// has it reframed.
    ///
    /// A child that no slot took has no style data, and the attribute's own restyle skips such
    /// elements, so without this it would get no box when a slot takes it (GAPS B582).
    fn slots_changed(&mut self, id: NodeId, name: &str, before: Vec<(NodeId, NodeId)>) {
        let after = self.slotted_by_attribute(id, name);
        if before == after {
            return;
        }
        let nodes: Vec<NodeId> = before.iter().chain(&after).map(|s| s.0).collect();
        let host_el = self.dom.node(nodes[0]).parent;
        self.restyle(host_el, |r, _| r.nodes_change_slot(host_el, &nodes));
    }

    /// A node was inserted, or another frame op, if the node is connected (the frames of a detached
    /// subtree are built when it is inserted).
    fn frame_op(&mut self, node: NodeId, op: FrameOp) {
        if let Some(doc) = self.shell_document(node) {
            if self.dom.is_connected_to(node, doc) {
                self.shells.get_mut(&doc).unwrap().frame_ops.push(op);
            }
        }
    }

    /// The document whose layout answers a layout read of `node`: the one whose tree has it.
    fn layout_document(&self, node: NodeId) -> Option<NodeId> {
        let root = self.dom.shadow_including_root(node);
        self.shells.contains_key(&root).then_some(root)
    }

    /// The layout of document `doc` brought up to the DOM, as Gecko's FlushPendingNotifications(Layout):
    /// a frame's parent document first (Document::FlushPendingNotifications flushes it, so the frame's
    /// size is current), then the document if it has a viewport. Whether it has boxes.
    fn flush_document(&mut self, doc: NodeId) -> bool {
        let Some(shell) = self.shells.get(&doc) else { return false };
        let frame = shell.frame;
        if frame != NONE {
            let parent = self.dom.shadow_including_root(frame);
            if parent != doc && self.shells.contains_key(&parent) {
                self.flush_document(parent);
            } else {
                // a frame element out of every laid-out document: no frame, no pres shell
                self.set_frame_size(doc, None);
            }
        }
        let shell = self.shells.get_mut(&doc).unwrap();
        let Some(viewport) = shell.viewport else {
            return false;
        };
        shell.settle_size();
        self.dom.set_document_viewport(doc, Some(viewport));
        let shell = self.shells.get_mut(&doc).unwrap();
        let scroll = if doc == mrt_style::mrt_dom::DOCUMENT { self.root_scroll } else { (0, 0) };
        // (a refresh tick that left the animations unstyled, `throttled_tick`, moved the timeline
        // without a change of generation: the next read styles them at the tick's time, as Gecko's
        // style flush does for throttled animations)
        let stale = shell.boxes.as_ref().is_none_or(|b| b.0 != self.generation || b.1 != Some(viewport))
            || shell.boxes_scroll != scroll
            || shell.boxes_element_scroll != self.element_scroll_generation
            || (shell.animating && shell.animation_time != self.animation_time && !self.throttled_flush);
        // Only attribute changes since the last flush that neither restyle, reframe nor touch a form
        // control (B222: Google sets one before each of its getComputedStyle reads): the flush would
        // leave style and frames as they are, as Gecko's does with nothing dirty, so the last flush's
        // boxes stay; the ops wait for the next flush. An element without style data records no restyle,
        // so its computed values are read again (B601; `sync_unstyled` readies the style tree for that).
        let unchanged = stale
            && shell.boxes.as_ref().is_some_and(|b| b.1 == Some(viewport))
            && shell.boxes_scroll == scroll
            && shell.boxes_element_scroll == self.element_scroll_generation
            && shell.layout_thread.is_some()
            && shell.restyle.is_empty()
            // (a new `media` on a `<style>` is such an attribute, and makes another sheet)
            && shell.flushed_sheet_changes == self.sheet_changes
            && !shell.frame_ops.is_empty()
            && shell.frame_ops[shell.quiet_frame_ops..].iter().all(|op| match op {
                FrameOp::AttrChanged(n, name) => {
                    attribute_reframes(&self.dom, *n, name).is_none() && form_control_ancestor(&self.dom, self.dom.node(*n).parent).is_none()
                }
                _ => false,
            });
        if unchanged {
            let generation = self.generation;
            let shell = self.shells.get_mut(&doc).unwrap();
            if let Some(b) = shell.boxes.as_mut() {
                b.0 = generation;
            }
            shell.quiet_frame_ops = shell.frame_ops.len();
            shell.reads.computed_unstyled.clear();
        } else if stale && shell.boxes.is_some() && self.flushes >= self.max_flushes {
            self.stale_reads += 1;
        } else if stale {
            self.flushes += 1;
            self.update_base(doc);
            mrt_style::background::resolve_backgrounds(&mut self.dom, doc);
            let shell = self.shells.get_mut(&doc).unwrap();
            // the DOM goes to the layout thread for the flush and comes back with the boxes (nothing
            // else runs meanwhile); the frames read it while they are built and reflowed
            let request = LayoutRequest {
                animation_time: (shell.animation_time != self.animation_time).then_some(self.animation_time),
                doc,
                viewport,
                color_scheme: shell.color_scheme,
                dom: std::mem::take(&mut self.dom),
                link_sheets: self.link_sheets.clone(),
                ops: shell.restyle.take_ops(),
                frame_ops: shell.take_frame_ops(),
                flush: self.flushes,
                scroll,
                element_scroll: self.element_scroll.iter().map(|(&n, &o)| (n, o)).collect(),
            };
            if shell.layout_thread.is_none() {
                self.layout_threads += 1;
            }
            let thread = shell.layout_thread.get_or_insert_with(|| LayoutThread::start(shell.kept_sheets.take()));
            let reply = thread.flush(request);
            self.dom = reply.dom;
            // scroll anchoring or a shorter scroll range moved these: the runtime's offsets follow, so the next flush neither
            // reads the boxes as stale nor takes the move for a scroll, and bridge.js takes them
            let mut scroll = scroll;
            for &(node, offset, clamped) in &reply.scroll_adjustments {
                if node == doc {
                    if doc == mrt_style::mrt_dom::DOCUMENT {
                        self.root_scroll = offset;
                        scroll = offset;
                    }
                } else {
                    if offset == (0, 0) { self.element_scroll.remove(&node); } else { self.element_scroll.insert(node, offset); }
                    self.element_scroll_generation += 1;
                }
                // (one of the same kind replaces the last: bridge.js composes only different kinds)
                match self.scroll_adjustments.iter_mut().rfind(|a| a.0 == node) {
                    Some(last) if last.2 == clamped => last.1 = offset,
                    _ => self.scroll_adjustments.push((node, offset, clamped)),
                }
            }
            if !reply.computed.is_empty() { self.animation_events.push(reply.computed); }
            shell.flushed_sheet_changes = self.sheet_changes;
            shell.animation_time = self.animation_time;
            shell.animating = reply.animating;
            shell.throttled_until = reply.throttled_until;
            shell.boxes_complete = reply.boxes.is_none();
            let subdocuments = match reply.boxes {
                Some(_) => {
                    let (flags, styled) = reply.restyle_state;
                    shell.restyle.reset(flags, styled);
                    reply.subdocuments
                }
                // the layout panicked (a feature that is not ported, GAPS C): the thread has ended,
                // with the frames it had; the next flush starts another
                None => {
                    self.layout_panics += 1;
                    shell.layout_thread.take().unwrap().join();
                    shell.restyle.reset(HashMap::new(), Default::default());
                    HashMap::new()
                }
            };
            shell.boxes = Some((self.generation, Some(viewport), HashMap::new()));
            shell.reads = LayoutReads::default();
            shell.boxes_scroll = scroll;
            shell.boxes_element_scroll = self.element_scroll_generation;
            shell.subdocuments = subdocuments;
            self.update_frames(doc);
        }
        true
    }

    /// Bring the style tree of `doc` up to the attributes changed since its last flush, for a read that
    /// resolves the style of an element without style data. Call it after `flush_document`.
    ///
    /// Selectors and presentational hints read the DOM itself, except for what the tree keeps parsed:
    /// `id`, `style` and the URL of `background`. A change of any other attribute costs nothing here.
    fn sync_unstyled(&mut self, doc: NodeId) {
        let shell = self.shells.get_mut(&doc).unwrap();
        let synced = std::mem::replace(&mut shell.synced_frame_ops, shell.frame_ops.len());
        let (mut parsed, mut background) = (Vec::new(), false);
        for op in shell.frame_ops[synced..].iter() {
            match op {
                FrameOp::AttrChanged(n, name) if matches!(name.as_str(), "id" | "style") => parsed.push(*n),
                FrameOp::AttrChanged(_, name) if name == "background" => background = true,
                _ => {}
            }
        }
        if background || !parsed.is_empty() {
            self.update_base(doc);
        }
        if background {
            mrt_style::background::resolve_backgrounds(&mut self.dom, doc);
        }
        if parsed.is_empty() {
            return;
        }
        if let Some(thread) = &self.shells[&doc].layout_thread {
            self.dom = thread.sync_attributes(std::mem::take(&mut self.dom), parsed);
        }
    }

    /// `doc`'s base URL, for the URLs of its styles, as its URL and its `<base>` elements give it now.
    fn update_base(&mut self, doc: NodeId) {
        if let Some(urls) = self.document_urls.get(&doc) {
            if mrt_style::base_url::update_base(&mut self.dom, doc, &urls.url, &urls.inherited) {
                self.parent_base_changed(doc);
            }
        }
    }

    /// The base URL of `parent` changed: the documents of its srcdoc frames, and of those in them, follow
    /// it now, because what is set in them from here on resolves against the new one (GAPS B626).
    fn parent_base_changed(&mut self, parent: NodeId) {
        let Some(base) = self.dom.bases.documents.get(&parent).cloned() else { return };
        let follows = |doc: &NodeId| self.document_urls.get(doc).is_some_and(|urls| urls.follows_parent);
        let frames: Vec<NodeId> = self.shells.iter()
            .filter(|(doc, s)| s.frame != NONE && self.dom.node_document(s.frame) == parent && follows(doc))
            .map(|(&doc, _)| doc).collect();
        for doc in frames {
            // (with the old one first: a <base href> set since the last flush keeps the URL it resolves to)
            self.update_base(doc);
            let Some(urls) = self.document_urls.get_mut(&doc) else { continue };
            urls.url = base.to_string();
            if mrt_style::base_url::follow_parent_base(&mut self.dom, doc, &urls.url, &urls.inherited) {
                self.parent_base_changed(doc);
            }
        }
    }

    /// `node` was inserted, is out of the tree again or has another href: a `<base>`, or one in its
    /// subtree, can change its document's base URL.
    fn base_element_changed(&mut self, node: NodeId) {
        // (few documents have a <base>, so few subtrees are searched)
        if self.dom.names.find("base").is_none() {
            return;
        }
        let mut stack = vec![node];
        while let Some(n) = stack.pop() {
            if self.dom.is_html_element(n, "base") {
                return self.update_base(self.dom.node_document(node));
            }
            stack.extend(self.dom.children(n));
        }
    }

    /// After a flush of `parent`: each frame document whose frame element is in it gets the size the
    /// flush gave it (nsSubDocumentFrame::Reflow's SetPositionAndSize), and the scheme it prefers.
    fn update_frames(&mut self, parent: NodeId) {
        let frames: Vec<(NodeId, NodeId)> = self.shells.iter().filter(|(_, s)| s.frame != NONE).map(|(&d, s)| (d, s.frame)).collect();
        for (doc, frame) in frames {
            if doc != parent && self.dom.shadow_including_root(frame) == parent {
                let given = self.shells[&parent].subdocuments.get(&frame).copied();
                self.set_frame_size(doc, given.map(|s| s.size));
                if let Some(given) = given {
                    self.set_color_scheme(doc, given.color_scheme);
                }
            }
        }
    }

    /// Frame document `doc` gets `size` from its frame element (None: the element has no frame). A
    /// size other than the one it had queues a `resize` for the next refresh tick, as
    /// PresShell::ResizeReflow does for a document that has had its initial reflow.
    ///
    /// The viewport that color inputs go by takes the first size at once, a later one at the document's own
    /// next flush (Gecko's PresShell::SetLayoutViewportSize delays it). A document whose frame is hidden has
    /// none, and one shown again starts at the initial size.
    fn set_frame_size(&mut self, doc: NodeId, size: Option<(i32, i32)>) {
        match (size, self.dom.document_viewport(doc)) {
            (None, _) => self.dom.set_document_viewport(doc, Some((0, 0))),
            (Some(size), None) => self.dom.set_document_viewport(doc, Some(size)),
            (Some(_), Some((0, 0))) => self.dom.set_document_viewport(doc, Some(INITIAL_FRAME_SIZE)),
            _ => {}
        }
        let shell = self.shells.get_mut(&doc).unwrap();
        shell.viewport = size;
        shell.awaits_first_size = false;
        match (shell.resize_size, size) {
            (_, None) => shell.resize_size = None,
            (None, Some(s)) => shell.resize_size = Some(s),
            (Some(old), Some(s)) if old != s => {
                shell.resize_size = Some(s);
                if !self.resizes.contains(&doc) {
                    self.resizes.push(doc);
                }
                self.media_changed(doc);
            }
            _ => {}
        }
    }

    /// Document `doc` prefers `scheme` from now on. Another one than before restyles it at its next
    /// flush, and its media query lists are looked at in the next refresh tick.
    // Gecko: nsPresContext::SetColorSchemeOverride
    fn set_color_scheme(&mut self, doc: NodeId, scheme: PrefersColorScheme) {
        let shell = self.shells.get_mut(&doc).unwrap();
        if shell.color_scheme == scheme {
            return;
        }
        shell.color_scheme = scheme;
        if scheme == PrefersColorScheme::Dark { self.dom.dark_documents.insert(doc) } else { self.dom.dark_documents.remove(&doc) };
        shell.boxes = None;
        shell.reads = LayoutReads::default();
        self.media_changed(doc);
    }

    /// What the media queries of `doc` are about changed: see `take_media_changes`.
    fn media_changed(&mut self, doc: NodeId) {
        if !self.media_changes.contains(&doc) {
            self.media_changes.push(doc);
        }
    }

    /// The scheme the page prefers: dark for a frame in a runtime of its own whose frame element, in
    /// its embedder's runtime, gives it that (`prefers_dark` there).
    pub fn set_page_color_scheme(&mut self, dark: bool) {
        self.set_color_scheme(mrt_style::mrt_dom::DOCUMENT, if dark { PrefersColorScheme::Dark } else { PrefersColorScheme::Light });
    }

    /// Whether document `doc` prefers a dark scheme, its parent's layout flushed as for `viewport_of`.
    /// For a frame element, whether it makes its document prefer one; None when it has no frame.
    pub fn prefers_dark(&mut self, doc: NodeId) -> Option<bool> {
        self.viewport_of(doc);
        let scheme = if self.dom.node(doc).kind == Kind::Element {
            let parent = self.layout_document(doc)?;
            self.shells[&parent].subdocuments.get(&doc)?.color_scheme
        } else {
            self.preferred_color_scheme(doc)
        };
        Some(scheme == PrefersColorScheme::Dark)
    }

    /// Whether the media query list `query` matches in document `doc`, its parent's layout flushed as for
    /// `viewport_of`. A document without a viewport has one of 0 by 0.
    pub fn media_matches(&mut self, doc: NodeId, query: &str) -> bool {
        let (width, height) = self.viewport_of(doc).unwrap_or((0, 0));
        mrt_style::cssom::media_matches(query, (width as f32, height as f32), self.preferred_color_scheme(doc))
    }

    /// The scheme `doc` prefers, as its parent's last flush left it: light for one without a layout.
    fn preferred_color_scheme(&self, doc: NodeId) -> PrefersColorScheme {
        self.shells.get(&doc).map_or(PrefersColorScheme::Light, |s| s.color_scheme)
    }

    /// The boxes of `node` (see PresShell::boxes): its document's layout flushed first. None when it
    /// has no frame, or its document has no layout.
    fn layout_box(&mut self, node: NodeId) -> Option<[f64; 8]> {
        let doc = self.layout_document(node)?;
        if !self.flush_document(doc) {
            return None;
        }
        let shell = self.shells.get_mut(&doc).unwrap();
        let cached = shell.boxes.as_mut()?;
        if let Some(b) = cached.2.get(&node) {
            return *b;
        }
        if shell.boxes_complete {
            return None;
        }
        let b = match &shell.layout_thread {
            Some(thread) => {
                let (dom, mut boxes) = thread.boxes(std::mem::take(&mut self.dom), Some(node));
                self.dom = dom;
                boxes.remove(&node)
            }
            None => None,
        };
        cached.2.insert(node, b);
        b
    }

    /// Whether `node` has a frame now, as the last flush left it: no layout is done. None when its
    /// document has no layout to ask, before its first flush and after `hibernate`.
    fn has_frame_unflushed(&mut self, node: NodeId) -> Option<bool> {
        let Some(doc) = self.layout_document(node) else { return Some(false) };
        let shell = &self.shells[&doc];
        if shell.viewport.is_none() {
            return Some(false);
        }
        if let Some(cached) = shell.boxes.as_ref().filter(|_| shell.boxes_complete) {
            return Some(matches!(cached.2.get(&node), Some(Some(_))));
        }
        let thread = shell.layout_thread.as_ref()?;
        let (dom, boxes) = thread.boxes(std::mem::take(&mut self.dom), Some(node));
        self.dom = dom;
        Some(boxes.contains_key(&node))
    }

    /// Whether element `node`, as the last flush left it, has a frame, is visible and is not inert, and no change of
    /// the DOM since then can have changed that. No layout is done; false when only a flush can tell.
    fn is_surely_visible(&mut self, node: NodeId) -> bool {
        let Some(doc) = self.layout_document(node) else { return false };
        if !self.dom.in_flat_tree(node) { return false; }
        let mut ancestors = std::collections::HashSet::new();
        let mut n = node;
        while n != NONE && ancestors.insert(n) { n = self.dom.flattened_parent(n); }
        let shell = &self.shells[&doc];
        if shell.flushed_sheet_changes != self.sheet_changes || !shell.restyle.is_styled(node) || shell.restyle.may_restyle(&self.dom, &ancestors) {
            return false;
        }
        // (what hides or shows with no change of style: a closed <details>, another slot)
        let reframed = shell.frame_ops.iter().any(|op| match op {
            FrameOp::AttrChanged(n, name) => matches!(name.as_str(), "open" | "slot" | "name") && ancestors.contains(n),
            FrameOp::Reframe(n) => ancestors.contains(n),
            _ => false,
        });
        if reframed || self.has_frame_unflushed(node) != Some(true) {
            return false;
        }
        let Some(thread) = &self.shells[&doc].layout_thread else { return false };
        let (dom, visibility) = thread.computed_value(std::mem::take(&mut self.dom), node, None, "visibility", ValueRead::Resolved);
        let (dom, inert) = thread.computed_value(dom, node, None, "", ValueRead::Inert);
        self.dom = dom;
        visibility == "visible" && inert.is_empty()
    }

    /// The attached viewer resized the top-level viewport. The next flush updates
    /// media queries and frames; resize delivery uses the existing refresh path.
    pub fn resize_page(&mut self, width: i32, height: i32) {
        crate::set_viewport(width, height);
        self.set_frame_size(mrt_style::mrt_dom::DOCUMENT, Some((width, height)));
        self.dom.set_document_viewport(mrt_style::mrt_dom::DOCUMENT, Some((width, height)));
    }

    /// The viewport of document `doc` in CSS px, its layout flushed (a frame's size depends on its
    /// parent's layout): what `innerWidth` and `innerHeight` give (nsGlobalWindowOuter::GetInnerSize).
    /// None when it has no pres shell (a frame element without a frame, or no layout at all). For a
    /// frame element, the size it gives its document (its content box), its document flushed.
    pub fn viewport_of(&mut self, doc: NodeId) -> Option<(i32, i32)> {
        if self.dom.node(doc).kind == Kind::Element {
            let parent = self.layout_document(doc)?;
            self.flush_document(parent);
            return self.shells[&parent].subdocuments.get(&doc).map(|s| s.size);
        }
        if doc == mrt_style::mrt_dom::DOCUMENT {
            return Some(crate::viewport());
        }
        self.shells.get(&doc)?;
        let frame = self.shells[&doc].frame;
        if frame != NONE {
            let parent = self.dom.shadow_including_root(frame);
            if parent != doc && self.shells.contains_key(&parent) {
                self.flush_document(parent);
            } else {
                self.set_frame_size(doc, None);
            }
        }
        let shell = self.shells.get_mut(&doc).unwrap();
        shell.settle_size();
        let viewport = shell.viewport;
        self.dom.set_document_viewport(doc, Some(viewport.unwrap_or((0, 0))));
        viewport
    }

    /// The frame documents whose size changed since the last call (the resize steps of a refresh tick).
    pub fn take_resizes(&mut self) -> Vec<NodeId> {
        std::mem::take(&mut self.resizes)
    }

    /// The documents whose size or preferred scheme changed since the last call: a refresh tick
    /// evaluates their media query lists (Document::EvaluateMediaQueriesAndReportChanges).
    pub fn take_media_changes(&mut self) -> Vec<NodeId> {
        std::mem::take(&mut self.media_changes)
    }

    /// Whether a document waits for `take_media_changes`.
    pub fn media_changes_pending(&self) -> bool {
        !self.media_changes.is_empty()
    }

    /// Whether a resize is waiting for the resize steps.
    pub fn resizes_pending(&self) -> bool {
        !self.resizes.is_empty()
    }

    /// The DOM's generation (see `generation`).
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The generation of the tree and its attributes: it stays the same when only a control's form
    /// state changes, so a script that selects each of a select's options keeps its list of them.
    pub fn members_generation(&self) -> u64 {
        self.generation - self.form_state_changes
    }

    /// The generation of the tree alone: it also stays the same when an attribute is written, so a
    /// script that disables each of a select's options keeps its list of them.
    pub fn tree_generation(&self) -> u64 {
        self.members_generation() - self.attribute_changes
    }

    /// The generation of the tree and of some attributes: bit i of `attributes` is
    /// `MEMBER_ATTRIBUTES[i]`. It stays the same when any other attribute is written, so a script that
    /// disables each of a form's controls keeps its list of them.
    pub fn named_generation(&self, attributes: u32) -> u64 {
        let changes = self.member_attribute_changes.iter().enumerate();
        self.tree_generation() + changes.filter(|(i, _)| attributes >> i & 1 != 0).map(|(_, n)| n).sum::<u64>()
    }

    /// The layout phase of a refresh tick for the frames: every document that has a frame document of
    /// this runtime flushed, so that their sizes are current (Gecko's refresh driver flushes layout on
    /// each tick; here only the parents of frames are, for their `resize` events).
    pub fn flush_frame_parents(&mut self) {
        let parents: std::collections::BTreeSet<NodeId> = self
            .shells
            .values()
            .filter(|s| s.frame != NONE)
            .map(|s| self.dom.shadow_including_root(s.frame))
            .filter(|p| self.shells.contains_key(p))
            .collect();
        for parent in parents {
            self.flush_document(parent);
        }
        for (&doc, shell) in &mut self.shells {
            shell.settle_size();
            self.dom.set_document_viewport(doc, Some(shell.viewport.unwrap_or((0, 0))));
        }
    }

    /// Before a frame's load event: the frame documents that still wait for their first size get it
    /// (Gecko has laid a new document out by then), so that a size set in a load handler is a change.
    /// With none waiting nothing is flushed: a flush here can join two changes of another frame's size,
    /// each with its `resize`, into one.
    pub fn settle_first_sizes(&mut self) {
        let waiting: Vec<NodeId> = self.shells.iter().filter(|(_, s)| s.awaits_first_size).map(|(&d, _)| d).collect();
        for doc in waiting {
            self.viewport_of(doc);
        }
    }

    /// `getComputedStyle(node, pseudo).getPropertyValue(name)`: style and layout flushed (as a layout
    /// read), then the value from its document's layout thread (mrt_layout::GetComputedPropertyValue).
    /// "" when the last flush's layout panicked, or the node's document has no layout, or
    /// another value of the property (`ValueRead`).
    fn computed_value(&mut self, node: NodeId, pseudo: Option<mrt_style::style::selector_parser::PseudoElement>, name: &str, read: ValueRead) -> String {
        let doc = self.layout_document(node).unwrap_or(mrt_style::mrt_dom::DOCUMENT);
        if !self.flush_document(doc) {
            return String::new();
        }
        let key = (node, pseudo.clone(), name.to_string());
        let shell = &self.shells[&doc];
        let styled = shell.restyle.is_styled(node);
        let reads = if styled { &shell.reads.computed } else { &shell.reads.computed_unstyled };
        let kept = matches!(read, ValueRead::Resolved);
        if let Some(v) = reads.get(&key).filter(|_| kept) {
            return v.clone();
        }
        if !styled {
            self.sync_unstyled(doc);
        }
        let Some(thread) = &self.shells[&doc].layout_thread else {
            return String::new();
        };
        let (dom, value) = thread.computed_value(std::mem::take(&mut self.dom), node, pseudo, name, read);
        self.dom = dom;
        let shell = self.shells.get_mut(&doc).unwrap();
        if kept && shell.boxes.is_some() {
            let reads = if styled { &mut shell.reads.computed } else { &mut shell.reads.computed_unstyled };
            reads.insert(key, value.clone());
        }
        value
    }

    /// Whether `getComputedStyle(node)` has a style to read: an element in the flat tree of a document
    /// with a layout. Nothing is flushed.
    fn has_computed_style(&self, node: NodeId) -> bool {
        valid(self, node) && self.dom.node(node).kind == Kind::Element && self.layout_document(node).is_some() && self.dom.in_flat_tree(node)
    }

    /// An SVG element's geometry for script (`svg_geometry`), style and layout flushed first; "" when its
    /// document has no layout.
    fn svg_geometry(&mut self, node: NodeId, text: Option<(usize, usize)>) -> String {
        let Some(doc) = self.layout_document(node) else { return String::new() };
        if !self.flush_document(doc) {
            return String::new();
        }
        self.sync_unstyled(doc);
        let Some(thread) = &self.shells[&doc].layout_thread else { return String::new() };
        let (dom, value) = thread.svg_geometry(std::mem::take(&mut self.dom), node, text);
        self.dom = dom;
        value
    }

    /// An element's client rectangles (`client_rects` below), style and layout flushed first; "none"
    /// when it has no box or its document no layout.
    fn client_rects(&mut self, node: NodeId) -> String {
        let none = "none".to_string();
        let Some(doc) = self.layout_document(node) else { return none };
        if !self.flush_document(doc) {
            return none;
        }
        if let Some(rects) = self.shells[&doc].reads.client_rects.get(&node) {
            return rects.clone();
        }
        let Some(thread) = &self.shells[&doc].layout_thread else { return none };
        let (dom, rects) = thread.client_rects(std::mem::take(&mut self.dom), node);
        self.dom = dom;
        let shell = self.shells.get_mut(&doc).unwrap();
        if shell.boxes.is_some() {
            shell.reads.client_rects.insert(node, rects.clone());
        }
        rects
    }

    /// The client rectangles of a range (`range_rects` below), or with `union` the one around them,
    /// style and layout flushed first; "" when its document has no layout.
    fn range_rects(&mut self, range: mrt_layout::driver::RangeBoundaries, union: bool) -> String {
        let Some(doc) = self.layout_document(range.mStart.0) else { return String::new() };
        if !self.flush_document(doc) {
            return String::new();
        }
        let Some(thread) = &self.shells[&doc].layout_thread else { return String::new() };
        let (dom, rects) = thread.range_rects(std::mem::take(&mut self.dom), range, union);
        self.dom = dom;
        rects
    }

    /// The answer to `query` about the document of `node` and its view transitions, style and layout
    /// flushed first; `none` when the document has no layout.
    fn view_transition(&mut self, node: NodeId, query: ViewTransitionQuery, none: &str) -> String {
        let Some(doc) = self.layout_document(node) else { return none.into() };
        // (asked at every navigation: a frame without a sheet needs no style and layout for the answer)
        if matches!(query, ViewTransitionQuery::Rule) && !mrt_style::StyleDom::may_have_sheets(&self.dom, doc) {
            return none.into();
        }
        if !self.flush_document(doc) {
            return none.into();
        }
        let Some(thread) = &self.shells[&doc].layout_thread else { return none.into() };
        let (dom, answer) = thread.view_transition(std::mem::take(&mut self.dom), query);
        self.dom = dom;
        answer
    }

    /// The keyframes of the CSS animation called `name` on `node` or its pseudo-element
    /// (`css_animation_keyframes` below), style flushed first; "" for none.
    fn css_animation_keyframes(&mut self, node: NodeId, pseudo: Option<mrt_style::style::selector_parser::PseudoElement>, name: &str) -> String {
        let Some(doc) = self.layout_document(node) else { return String::new() };
        if !self.flush_document(doc) {
            return String::new();
        }
        let Some(thread) = &self.shells[&doc].layout_thread else { return String::new() };
        let (dom, rows) = thread.css_animation_keyframes(std::mem::take(&mut self.dom), node, pseudo, name);
        self.dom = dom;
        rows
    }

    /// `playState` of the CSS animation with this number on `node` or its pseudo-elements
    /// (`StyleDom::animation_play_state`), style flushed first.
    fn animation_play_state(&mut self, node: NodeId, number: u64) -> String {
        let Some(doc) = self.layout_document(node) else { return "idle".into() };
        if !self.flush_document(doc) {
            return "idle".into();
        }
        let Some(thread) = &self.shells[&doc].layout_thread else { return "idle".into() };
        let (dom, state) = thread.animation_play_state(std::mem::take(&mut self.dom), node, number);
        self.dom = dom;
        state
    }

    /// `cancel()` of the CSS animation or transition with this number on `node` or its pseudo-elements
    /// (`StyleDom::cancel_animation`), style flushed first.
    fn cancel_animation(&mut self, node: NodeId, number: u64) {
        let Some(doc) = self.layout_document(node) else { return };
        if !self.flush_document(doc) {
            return;
        }
        let Some(thread) = &self.shells[&doc].layout_thread else { return };
        self.dom = thread.cancel_animation(std::mem::take(&mut self.dom), node, number);
        self.changed();
    }

    /// Makes `transition` the active view transition of the document whose root element is `root`, or
    /// ends it (None); what `:active-view-transition` and its types match restyles. What it captured
    /// changes only the pseudo-elements' styles, which are computed when they are read.
    // Gecko: Document::StartViewTransition and ViewTransition::ClearActiveTransition (the root's
    // ACTIVE_VIEW_TRANSITION state)
    fn set_view_transition(&mut self, root: NodeId, mut transition: Option<mrt_style::mrt_dom::ActiveViewTransition>) {
        let was = self.dom.view_transitions.get(&root);
        if let (Some(was), Some(transition)) = (was, &mut transition) {
            transition.animations = was.animations.clone();
        }
        if was == transition.as_ref() {
            return;
        }
        let same_types = was.map(|t| &t.types) == transition.as_ref().map(|t| &t.types);
        if was.is_some() != transition.is_some() {
            let bits = element_state_bits(&self.dom, root);
            self.restyle(root, |r, _| r.state_will_change(root, bits));
        } else if !same_types {
            // (the root's state stays, so only this tells of a rule for a type)
            self.restyle(root, |r, _| r.view_transition_types_changed(root));
        }
        match transition {
            Some(transition) => drop(self.dom.view_transitions.insert(root, transition)),
            None => drop(self.dom.view_transitions.remove(&root)),
        }
        self.forget_pseudo_styles(root);
        if !same_types {
            self.changed();
        }
    }

    /// Where the animations on the pseudo-elements of the active view transition are now.
    fn set_view_transition_animations(&mut self, root: NodeId, animations: Vec<mrt_style::mrt_dom::PseudoAnimation>) {
        let Some(transition) = self.dom.view_transitions.get_mut(&root) else { return };
        if transition.animations != animations {
            transition.animations = animations;
            self.forget_pseudo_styles(root);
        }
    }

    /// The computed values read from the pseudo-elements of `root` are no longer those they have.
    fn forget_pseudo_styles(&mut self, root: NodeId) {
        let Some(shell) = self.layout_document(root).and_then(|doc| self.shells.get_mut(&doc)) else { return };
        for reads in [&mut shell.reads.computed, &mut shell.reads.computed_unstyled] {
            reads.retain(|(node, pseudo, _), _| *node != root || pseudo.is_none());
        }
    }

    /// A mouse event's offset from its target (`offset_coords` below), style and layout flushed first;
    /// "none" when the document has no layout, "" when its last flush failed. Without `flush`, from the
    /// frames as the last flush left them, whatever the DOM did since, unless something scrolled.
    fn offset_coords(&mut self, node: NodeId, client: (f64, f64), flush: bool) -> String {
        let Some(doc) = self.layout_document(node) else { return "none".to_string() };
        let scroll = if doc == mrt_style::mrt_dom::DOCUMENT { self.root_scroll } else { (0, 0) };
        let shell = &self.shells[&doc];
        let scrolled = shell.boxes.is_none() || shell.boxes_scroll != scroll || shell.boxes_element_scroll != self.element_scroll_generation;
        if (flush || scrolled) && !self.flush_document(doc) {
            return String::new();
        }
        let Some(thread) = &self.shells[&doc].layout_thread else { return String::new() };
        let (dom, value) = thread.offset_coords(std::mem::take(&mut self.dom), node, client);
        self.dom = dom;
        value
    }

    /// What a ResizeObserver reads of each of `nodes` (PresShellFrames::ResizeObserverBoxes), in the
    /// order asked, from each node's document's layout thread: with `flush`, the document flushed
    /// once first; without, its frames as the last flush left them, whatever the DOM did since (the
    /// thread reads only the frames and their style, which a later flush has not touched yet). Zeros
    /// for a node without a frame or whose document has no layout.
    pub fn resize_observer_boxes(&mut self, nodes: &[NodeId], flush: bool) -> Vec<[f64; 11]> {
        self.throttled_flush = self.throttled_tick;
        let out = self.resize_observer_boxes_flushed(nodes, flush);
        self.throttled_flush = false;
        out
    }

    fn resize_observer_boxes_flushed(&mut self, nodes: &[NodeId], flush: bool) -> Vec<[f64; 11]> {
        let mut out = vec![[0.0; 11]; nodes.len()];
        // by document: each is flushed once, then asked for its nodes
        let mut by_doc: std::collections::BTreeMap<NodeId, Vec<usize>> = Default::default();
        for (i, &node) in nodes.iter().enumerate() {
            if let Some(doc) = self.layout_document(node) {
                by_doc.entry(doc).or_default().push(i);
            }
        }
        for (doc, indices) in by_doc {
            if flush && !self.flush_document(doc) {
                continue;
            }
            let Some(thread) = &self.shells[&doc].layout_thread else { continue };
            let asked: Vec<NodeId> = indices.iter().map(|&i| nodes[i]).collect();
            let (dom, boxes) = thread.resize_observer_boxes(std::mem::take(&mut self.dom), asked);
            self.dom = dom;
            for (&i, b) in indices.iter().zip(boxes) {
                out[i] = b;
            }
        }
        out
    }

    /// `elementFromPoint` (`multiple` false) and `elementsFromPoint` of `root`, a document or a shadow
    /// root, at (x, y) in CSS px: the elements under the point, the topmost first.
    ///
    /// Gecko: dom/base/DocumentOrShadowRoot.cpp QueryNodesFromPoint and QueryNodesFromRect: none for
    /// a negative coordinate; the owner document's layout flushed; the frames' nodes
    /// (PresShellFrames::NodesFromPoint), a Text node answered by its parent (by the host when that is
    /// a shadow root) for elementFromPoint and skipped for elementsFromPoint; each retargeted against
    /// `root` (DocumentOrShadowRoot::Retarget: up through the shadow hosts until the node is in
    /// `root`'s tree; a node never in it is skipped); a node equal to the one before dropped.
    /// ADAPTER: no SVG text frames (QueryNodesFromRect's exception for them).
    pub fn nodes_from_point(&mut self, root: NodeId, x: f32, y: f32, multiple: bool) -> Vec<NodeId> {
        let mut out = Vec::new();
        // As per the spec, we return null if either coord is negative.
        if x < 0.0 || y < 0.0 {
            return out;
        }
        // CSSPixelsToAppUnits: NSToCoordRoundWithClamp
        let au = |v: f32| (v * 60.0 + 0.5).floor().min(i32::MAX as f32) as i32;
        let point = (au(x), au(y));
        let doc = self.dom.shadow_including_root(root);
        if !self.shells.contains_key(&doc) || !self.flush_document(doc) {
            return out;
        }
        let Some((w, h)) = self.viewport_of(doc) else { return out };
        let Some(thread) = self.shells.get(&doc).and_then(|s| s.layout_thread.as_ref()) else { return out };
        let (dom, hits) = thread.nodes_from_point(std::mem::take(&mut self.dom), point, (w * 60, h * 60));
        self.dom = dom;
        for node in hits {
            let mut node = node;
            if self.dom.node(node).kind != Kind::Element {
                // If this helper is called via ElementsFromPoint, we need to make sure
                // our frame is an element. Otherwise return whatever the top frame is
                // even if it isn't the top-painted element.
                if multiple {
                    continue;
                }
                node = self.dom.node(node).parent;
                if node != NONE && self.dom.node(node).kind == Kind::ShadowRoot {
                    node = self.dom.host(node);
                }
            }
            // DocumentOrShadowRoot::Retarget
            let mut cur = node;
            while cur != NONE && self.dom.tree_root(cur) != root {
                let shadow = self.dom.containing_shadow(cur);
                cur = if shadow == NONE { NONE } else { self.dom.host(shadow) };
            }
            if cur != NONE && out.last() != Some(&cur) {
                out.push(cur);
                if !multiple {
                    break;
                }
            }
        }
        out
    }

    /// `innerText` of element `node`: its rendered text from its composed document's frames, or its
    /// textContent when it is not rendered or that document has no layout.
    ///
    /// Gecko: dom/html/nsGenericHTMLElement.cpp nsGenericHTMLElement::GetInnerText: style flushed,
    /// layout flushed when a frame is dirty, then `IsRendered()` chooses between
    /// nsRange::GetInnerTextNoFlush (PresShellFrames::InnerText) and GetTextContentInternal.
    /// ADAPTER: the flush is the runtime's whole-document flush (flush_document), which does nothing
    /// when the DOM has not changed since the last one; Gecko reflows only when this element's frames
    /// or their ancestors are dirty, so a read after a change elsewhere flushes here and not there
    /// (GAPS B116).
    pub fn inner_text(&mut self, node: NodeId) -> String {
        let text = (|| {
            let doc = self.layout_document(node)?;
            if !self.flush_document(doc) {
                return None;
            }
            let thread = self.shells.get(&doc)?.layout_thread.as_ref()?;
            let (dom, text) = thread.inner_text(std::mem::take(&mut self.dom), node);
            self.dom = dom;
            text
        })();
        text.unwrap_or_else(|| self.dom.text_content(node))
    }

    /// Asks document `doc`'s frames the questions of an IntersectionObserver's update, after its
    /// layout was flushed: one answer per question, empty when it has no layout.
    fn ask_intersections(&mut self, doc: NodeId, asks: Vec<IntersectionAsk>, scroll_margin: &IntersectionMargin) -> Vec<Vec<i32>> {
        let n = asks.len();
        let Some(thread) = self.shells.get(&doc).and_then(|s| s.layout_thread.as_ref()) else { return vec![Vec::new(); n] };
        let (dom, answers) = thread.intersections(std::mem::take(&mut self.dom), asks, *scroll_margin);
        self.dom = dom;
        answers
    }

    /// The geometry of an IntersectionObserver's update for each of `targets`, as
    /// DOMIntersectionObserver::ComputeInput and Intersect compute it, in app units: 14 numbers each
    /// (whether it was computed, rootBounds x, y, width, height, the target's rectangle, whether it
    /// intersects, the intersection rectangle). `root` is NONE for the implicit root (the viewport of
    /// the top document of `owner`, the observer's document, in this runtime), or an element or a
    /// document. Not computed (0, then zeros) where Intersect returns early: no root frame, no target
    /// frame, a target in another document than an explicit root, or not inside an element root.
    /// Layout is flushed first, as the refresh tick's layout phase does before the update. A target
    /// in a frame document with the implicit root has its intersection clipped by its viewport and
    /// the ancestors of its frame element, document by document (ComputeTheIntersection's walk across
    /// documents), and given back relative to its own viewport (step 6).
    /// ADAPTER: a frame of another origin runs in a runtime of its own, whose top document is its
    /// own; Firefox would clip it by the visible rect its parent process gives it.
    pub fn intersections(&mut self, owner: NodeId, root: NodeId, root_margin: &IntersectionMargin, scroll_margin: &IntersectionMargin, targets: &[NodeId]) -> Vec<[f64; 14]> {
        // (the refresh tick's observations: a throttled tick's animations stay as they were)
        self.throttled_flush = self.throttled_tick;
        let out = self.intersections_flushed(owner, root, root_margin, scroll_margin, targets);
        self.throttled_flush = false;
        out
    }

    fn intersections_flushed(&mut self, owner: NodeId, root: NodeId, root_margin: &IntersectionMargin, scroll_margin: &IntersectionMargin, targets: &[NodeId]) -> Vec<[f64; 14]> {
        let mut out = vec![[0.0; 14]; targets.len()];
        let au = |v: i32| v * 60;
        let edge_inclusive = |a: [i32; 4], b: [i32; 4]| -> Option<[i32; 4]> {
            nsRect::new(a[0], a[1], a[2], a[3]).EdgeInclusiveIntersection(nsRect::new(b[0], b[1], b[2], b[3])).map(|r| [r.x, r.y, r.width, r.height])
        };
        // the root's document and rectangle (ComputeInput)
        let implicit = root == NONE;
        let root_doc = if implicit {
            let mut doc = self.layout_document(owner);
            while let Some(d) = doc {
                let frame = self.shells[&d].frame;
                if frame == NONE {
                    break;
                }
                match self.layout_document(frame) {
                    Some(parent) if parent != d => doc = Some(parent),
                    _ => break,
                }
            }
            doc
        } else if self.dom.node(root).kind == Kind::Element {
            self.layout_document(root)
        } else {
            self.shells.contains_key(&root).then_some(root)
        };
        let Some(root_doc) = root_doc else { return out };
        if !self.flush_document(root_doc) {
            return out;
        }
        let root_rect = if !implicit && self.dom.node(root).kind == Kind::Element {
            let answer = self.ask_intersections(root_doc, vec![IntersectionAsk::RootRect(root)], scroll_margin).remove(0);
            if answer.is_empty() {
                return out;
            }
            [answer[0], answer[1], answer[2], answer[3]]
        } else {
            let Some((w, h)) = self.viewport_of(root_doc) else { return out };
            [0, 0, au(w), au(h)]
        };
        let mut bounds = nsRect::new(root_rect[0], root_rect[1], root_rect[2], root_rect[3]);
        bounds.Inflate__nsMargin(ResolveIntersectionMargin(root_margin, nsSize::new(root_rect[2], root_rect[3])));
        if implicit {
            bounds.Inflate__nsMargin(ResolveIntersectionMargin(scroll_margin, nsSize::new(root_rect[2], root_rect[3])));
        }
        let root_bounds = [bounds.x, bounds.y, bounds.width, bounds.height];
        let root_element = if !implicit && self.dom.node(root).kind == Kind::Element { root } else { NONE };
        // the targets, by document (Intersect)
        let mut by_doc: BTreeMap<NodeId, Vec<usize>> = BTreeMap::new();
        for (i, &target) in targets.iter().enumerate() {
            let Some(doc) = self.layout_document(target) else { continue };
            // 2.2: an explicit root's targets are in its document
            if !implicit && doc != root_doc {
                continue;
            }
            by_doc.entry(doc).or_default().push(i);
        }
        for (doc, indices) in by_doc {
            if !self.flush_document(doc) {
                continue;
            }
            let asks = indices.iter().map(|&i| IntersectionAsk::Target(targets[i], if doc == root_doc { root_element } else { NONE })).collect();
            let answers = self.ask_intersections(doc, asks, scroll_margin);
            for (&i, answer) in indices.iter().zip(answers) {
                if answer.is_empty() {
                    continue;
                }
                let target_rect = [answer[0], answer[1], answer[2], answer[3]];
                let mut rect = (answer.len() == 8).then(|| [answer[4], answer[5], answer[6], answer[7]]);
                // up through the frame documents to the root's (implicit root only)
                let (mut d, mut origin) = (doc, (0, 0));
                while d != root_doc {
                    let Some(r) = rect else { break };
                    let frame = self.shells[&d].frame;
                    let parent = if frame == NONE { None } else { self.layout_document(frame) };
                    let (Some(parent), Some((w, h))) = (parent, self.viewport_of(d)) else {
                        rect = None;
                        break;
                    };
                    // the document's viewport (its root scroll frame's port, with the scroll margin)
                    let mut port = nsRect::new(0, 0, au(w), au(h));
                    port.Inflate__nsMargin(ResolveIntersectionMargin(scroll_margin, nsSize::new(au(w), au(h))));
                    rect = edge_inclusive(r, [port.x, port.y, port.width, port.height]);
                    let Some(r) = rect else { break };
                    let mut answers = self.ask_intersections(parent, vec![IntersectionAsk::Origin(frame)], scroll_margin);
                    let o = answers.remove(0);
                    if o.is_empty() {
                        rect = None;
                        break;
                    }
                    origin = (origin.0 + o[0], origin.1 + o[1]);
                    let moved = [r[0] + o[0], r[1] + o[1], r[2], r[3]];
                    let clipped = self.ask_intersections(parent, vec![IntersectionAsk::ClipFrom(frame, moved)], scroll_margin).remove(0);
                    rect = (!clipped.is_empty()).then(|| [clipped[0], clipped[1], clipped[2], clipped[3]]);
                    d = parent;
                }
                // 5: the root bounds; 6: back to the target's document
                let intersection = rect.and_then(|r| edge_inclusive(r, root_bounds)).map(|r| [r[0] - origin.0, r[1] - origin.1, r[2], r[3]]);
                let o = &mut out[i];
                o[0] = 1.0;
                for k in 0..4 {
                    o[1 + k] = root_bounds[k] as f64;
                    o[5 + k] = target_rect[k] as f64;
                }
                if let Some(r) = intersection {
                    o[9] = 1.0;
                    for k in 0..4 {
                        o[10 + k] = r[k] as f64;
                    }
                }
            }
        }
        out
    }

    /// `offsetParent` and the offset rectangle of an element (Element::GetOffsetRect): style and
    /// layout flushed, then the answer from its document's layout thread. None when it has no frame
    /// or its document no layout.
    fn offset_rect(&mut self, node: NodeId) -> Option<(NodeId, [i32; 4])> {
        let doc = self.layout_document(node)?;
        if !self.flush_document(doc) {
            return None;
        }
        if let Some(o) = self.shells[&doc].reads.offsets.get(&node) {
            return *o;
        }
        let thread = self.shells[&doc].layout_thread.as_ref()?;
        let (dom, offsets) = thread.offset_rect(std::mem::take(&mut self.dom), node);
        self.dom = dom;
        let shell = self.shells.get_mut(&doc).unwrap();
        if shell.boxes.is_some() {
            shell.reads.offsets.insert(node, offsets);
        }
        offsets
    }
}

/// A change of the DOM, as the layout thread gets it (DESIGN, "Incremental style and layout"). Node ids
/// stay valid after a removal (GAPS B10), so a change can name a node that is no longer in the tree.
/// What a flush hands the layout thread.
struct LayoutRequest {
    /// The time to move the animation timeline to before the restyle (seconds), when it moved.
    animation_time: Option<f64>,
    /// The document laid out (Tree::doc) and its viewport.
    doc: NodeId,
    viewport: (i32, i32),
    /// The scheme the document prefers.
    color_scheme: PrefersColorScheme,
    dom: Dom,
    link_sheets: HashMap<NodeId, Arc<str>>,
    /// What the changes since the last flush invalidate (mrt_style::restyle).
    ops: Vec<RestyleOp>,
    /// What they do to the frames.
    frame_ops: Vec<FrameOp>,
    /// The flush's number, for MRT_VERIFY_INCREMENTAL.
    flush: usize,
    /// The root scroll offset in app units (PresShellFrames::SetRootScrollPosition).
    scroll: (i32, i32),
    /// The element scroll containers' offsets in app units (PresShellFrames::ApplyElementScroll).
    element_scroll: Vec<(NodeId, (i32, i32))>,
}

/// What a ViewTransition message asks: what a view transition captures now (`view_transition_names`),
/// the animations of the active one of the document with this root element
/// (`view_transition_animations`), or the document's `@view-transition` rule (`view_transition_rule`).
enum ViewTransitionQuery {
    Names,
    Animations(NodeId),
    Rule,
}

/// What it gives back: the DOM, and unless the layout panicked the boxes and what the restyle
/// recorder reads (the selector flags, the styled elements).
struct LayoutReply {
    dom: Dom,
    /// On a Flush: the scroll containers that scroll anchoring moved (PresShellFrames'
    /// mScrollAdjustments, GAPS B429): the document for the root, or the element, and its new offset
    /// in app units.
    scroll_adjustments: Vec<(NodeId, (i32, i32), i32)>,
    /// The answer to a Boxes query; for a flush, Some (empty) when its layout did not panic.
    boxes: Option<HashMap<NodeId, [f64; 8]>>,
    restyle_state: (HashMap<NodeId, u32>, std::collections::HashSet<NodeId>),
    /// A ComputedValue or Animations answer; on a Flush, the animation events' JSON rows (empty
    /// when none).
    computed: String,
    /// On a Flush: whether an animation or transition is pending or running.
    animating: bool,
    /// On a Flush: until when its refresh ticks need not restyle it (see
    /// `StyleDom::throttled_animations_until`), None when they must.
    throttled_until: Option<f64>,
    /// What each frame element gives its document.
    subdocuments: HashMap<NodeId, Subdocument>,
    /// The answer to an OffsetRect query.
    offsets: Option<(NodeId, [i32; 4])>,
    /// The answer to a ResizeObserverBoxes query, one per node asked.
    resize_boxes: Vec<[f64; 11]>,
    /// The answers to an Intersections query, one per question (see IntersectionAsk).
    intersections: Vec<Vec<i32>>,
    /// The answer to a NodesFromPoint query.
    hits: Vec<NodeId>,
    /// The answer to an InnerText query: None when the element is not rendered.
    inner_text: Option<String>,
}

enum LayoutMessage {
    Flush(LayoutRequest),
    /// Drop the style data kept between flushes (it is computed: the next flush styles everything).
    /// It comes with the page's DOM, which the frames read while they are destroyed, and which goes back.
    DropStyle(Dom),
    /// `getComputedStyle(node, pseudo).getPropertyValue(name)` right after a flush: the DOM is the one
    /// the flush gave back, unchanged since, and goes back with the value.
    ComputedValue { dom: Dom, node: NodeId, pseudo: Option<mrt_style::style::selector_parser::PseudoElement>, name: String, read: ValueRead },
    /// The side tables of these elements' attributes brought up to the DOM (`Host::sync_unstyled`), which
    /// goes back.
    SyncAttributes { dom: Dom, nodes: Vec<NodeId> },
    /// An SVG element's geometry for script (`svg_geometry`), with the DOM as for ComputedValue.
    SvgGeometry { dom: Dom, node: NodeId, text: Option<(usize, usize)> },
    /// An element's client rectangles right after a flush (`client_rects`), with the DOM as for
    /// ComputedValue.
    ClientRects { dom: Dom, node: NodeId },
    /// A range's client rectangles right after a flush (`range_rects`), with the DOM as for
    /// ComputedValue.
    RangeRects { dom: Dom, range: mrt_layout::driver::RangeBoundaries, union: bool },
    /// A question about view transitions, with the DOM as for ComputedValue.
    ViewTransition { dom: Dom, query: ViewTransitionQuery },
    /// A CSS animation's keyframes (`css_animation_keyframes`), with the DOM as for ComputedValue.
    Keyframes { dom: Dom, node: NodeId, pseudo: Option<mrt_style::style::selector_parser::PseudoElement>, name: String },
    /// A mouse event's offset from its target right after a flush (`offset_coords`), with the DOM as
    /// for ComputedValue.
    OffsetCoords { dom: Dom, node: NodeId, client: (f64, f64) },
    /// An element's offset parent and offset rectangle right after a flush (PresShellFrames::GetOffsetRect),
    /// with the DOM as for ComputedValue.
    OffsetRect { dom: Dom, node: NodeId },
    /// What ResizeObserver reads of each of `nodes` right after a flush
    /// (PresShellFrames::ResizeObserverBoxes), with the DOM as for ComputedValue.
    ResizeObserverBoxes { dom: Dom, nodes: Vec<NodeId> },
    /// What IntersectionObserver asks of the frames right after a flush, with the DOM as for
    /// ComputedValue.
    Intersections { dom: Dom, asks: Vec<IntersectionAsk>, scroll_margin: IntersectionMargin },
    /// The nodes under a point of the viewport, in app units, the topmost first
    /// (PresShellFrames::NodesFromPoint), with the visible area's size and the DOM as for ComputedValue.
    NodesFromPoint { dom: Dom, point: (i32, i32), port: (i32, i32) },
    /// An element's innerText (PresShellFrames::InnerText), with the DOM as for ComputedValue.
    InnerText { dom: Dom, node: NodeId },
    /// The boxes of one element (`read_box`), or of every element with a frame (None), with the DOM
    /// as for ComputedValue.
    Boxes { dom: Dom, node: Option<NodeId> },
    /// The document's CSS animations and transitions (`getAnimations()`), with the DOM as for
    /// ComputedValue.
    Animations { dom: Dom },
    /// Cancel a CSS animation or transition (`StyleDom::cancel_animation`), with the DOM as for
    /// ComputedValue.
    CancelAnimation { dom: Dom, node: NodeId, number: u64 },
    /// A CSS animation's `playState` (`StyleDom::animation_play_state`), with the DOM as for ComputedValue.
    AnimationPlayState { dom: Dom, node: NodeId, number: u64 },
}

/// A question an IntersectionObserver's update asks a document's frames, in app units relative to
/// its viewport. Each answer is a list of numbers, empty for none.
#[derive(Clone, Copy)]
enum IntersectionAsk {
    /// An element root's rectangle (PresShellFrames::IntersectionRootRect): x, y, width, height.
    RootRect(NodeId),
    /// A target against a root element of the document, or NONE for its viewport
    /// (PresShellFrames::IntersectionTarget): the target's rectangle, then the clipped one if any.
    Target(NodeId, NodeId),
    /// A rectangle clipped from a frame element up (PresShellFrames::IntersectionClipFrom).
    ClipFrom(NodeId, [i32; 4]),
    /// Where a frame element's document's viewport is (PresShellFrames::SubdocumentOrigin): x, y.
    Origin(NodeId),
}

/// The page's layout thread: it keeps the style data (StyleDom) and the frame tree's thread-local
/// stores from one flush to the next. A page nests deeply (layoutcount's 2 GB stack).
struct LayoutThread {
    requests: std::sync::mpsc::Sender<LayoutMessage>,
    replies: std::sync::mpsc::Receiver<LayoutReply>,
    /// Ends with the parsed sheets its last dropped style data kept, for the document's next thread.
    thread: std::thread::JoinHandle<Option<SheetCache>>,
}

impl LayoutThread {
    /// Start a document's layout thread, with the parsed sheets its last thread kept (`join`).
    fn start(sheets: Option<SheetCache>) -> LayoutThread {
        let (requests, request_rx) = std::sync::mpsc::channel::<LayoutMessage>();
        let (reply_tx, replies) = std::sync::mpsc::channel::<LayoutReply>();
        let thread = std::thread::Builder::new()
            .name("layout".into())
            .stack_size(2 << 30)
            .spawn(move || {
                let mut state = LayoutState { sheets, ..Default::default() };
                let mut recorder = crate::flushrec::FlushRecorder::from_env();
                for message in request_rx {
                    match message {
                        LayoutMessage::DropStyle(dom) => {
                            let dom = state.clear(dom);
                            let _ = reply_tx.send(LayoutReply { scroll_adjustments: Vec::new(), dom, boxes: None, restyle_state: Default::default(), computed: String::new(), subdocuments: HashMap::new(), offsets: None, resize_boxes: Vec::new(), intersections: Vec::new(), hits: Vec::new(), inner_text: None, animating: false, throttled_until: None });
                        }
                        LayoutMessage::ComputedValue { dom, node, pseudo, name, read } => {
                            let (dom, computed) = computed_value(&mut state, dom, node, pseudo, &name, &read);
                            let _ = reply_tx.send(LayoutReply { scroll_adjustments: Vec::new(), dom, boxes: None, restyle_state: Default::default(), computed, subdocuments: HashMap::new(), offsets: None, resize_boxes: Vec::new(), intersections: Vec::new(), hits: Vec::new(), inner_text: None, animating: false, throttled_until: None });
                        }
                        LayoutMessage::SyncAttributes { dom, nodes } => {
                            let dom = match state.style.as_mut() {
                                Some(sd) => {
                                    sd.attach_dom_unchanged(dom);
                                    sd.tree.sync_attributes_of(&nodes);
                                    sd.detach_dom()
                                }
                                None => dom,
                            };
                            let _ = reply_tx.send(LayoutReply { scroll_adjustments: Vec::new(), dom, boxes: None, restyle_state: Default::default(), computed: String::new(), subdocuments: HashMap::new(), offsets: None, resize_boxes: Vec::new(), intersections: Vec::new(), hits: Vec::new(), inner_text: None, animating: false, throttled_until: None });
                        }
                        LayoutMessage::SvgGeometry { dom, node, text } => {
                            let (dom, computed) = svg_geometry(&mut state, dom, node, text);
                            let _ = reply_tx.send(LayoutReply { scroll_adjustments: Vec::new(), dom, boxes: None, restyle_state: Default::default(), computed, subdocuments: HashMap::new(), offsets: None, resize_boxes: Vec::new(), intersections: Vec::new(), hits: Vec::new(), inner_text: None, animating: false, throttled_until: None });
                        }
                        LayoutMessage::ClientRects { dom, node } => {
                            let (dom, computed) = client_rects(&mut state, dom, node);
                            let _ = reply_tx.send(LayoutReply { scroll_adjustments: Vec::new(), dom, boxes: None, restyle_state: Default::default(), computed, subdocuments: HashMap::new(), offsets: None, resize_boxes: Vec::new(), intersections: Vec::new(), hits: Vec::new(), inner_text: None, animating: false, throttled_until: None });
                        }
                        LayoutMessage::RangeRects { dom, range, union } => {
                            let (dom, computed) = range_rects(&mut state, dom, range, union);
                            let _ = reply_tx.send(LayoutReply { scroll_adjustments: Vec::new(), dom, boxes: None, restyle_state: Default::default(), computed, subdocuments: HashMap::new(), offsets: None, resize_boxes: Vec::new(), intersections: Vec::new(), hits: Vec::new(), inner_text: None, animating: false, throttled_until: None });
                        }
                        LayoutMessage::ViewTransition { dom, query } => {
                            let (dom, computed) = match query {
                                ViewTransitionQuery::Names => view_transition_names(&mut state, dom),
                                ViewTransitionQuery::Animations(root) => view_transition_animations(&mut state, dom, root),
                                ViewTransitionQuery::Rule => view_transition_rule(&mut state, dom),
                            };
                            let _ = reply_tx.send(LayoutReply { scroll_adjustments: Vec::new(), dom, boxes: None, restyle_state: Default::default(), computed, subdocuments: HashMap::new(), offsets: None, resize_boxes: Vec::new(), intersections: Vec::new(), hits: Vec::new(), inner_text: None, animating: false, throttled_until: None });
                        }
                        LayoutMessage::Keyframes { dom, node, pseudo, name } => {
                            let (dom, computed) = css_animation_keyframes(&mut state, dom, node, pseudo, &name);
                            let _ = reply_tx.send(LayoutReply { scroll_adjustments: Vec::new(), dom, boxes: None, restyle_state: Default::default(), computed, subdocuments: HashMap::new(), offsets: None, resize_boxes: Vec::new(), intersections: Vec::new(), hits: Vec::new(), inner_text: None, animating: false, throttled_until: None });
                        }
                        LayoutMessage::OffsetCoords { dom, node, client } => {
                            let (dom, computed) = offset_coords(&mut state, dom, node, client);
                            let _ = reply_tx.send(LayoutReply { scroll_adjustments: Vec::new(), dom, boxes: None, restyle_state: Default::default(), computed, subdocuments: HashMap::new(), offsets: None, resize_boxes: Vec::new(), intersections: Vec::new(), hits: Vec::new(), inner_text: None, animating: false, throttled_until: None });
                        }
                        LayoutMessage::OffsetRect { dom, node } => {
                            let (dom, offsets) = offset_rect(&mut state, dom, node);
                            let _ = reply_tx.send(LayoutReply { scroll_adjustments: Vec::new(), dom, boxes: None, restyle_state: Default::default(), computed: String::new(), subdocuments: HashMap::new(), offsets, resize_boxes: Vec::new(), intersections: Vec::new(), hits: Vec::new(), inner_text: None, animating: false, throttled_until: None });
                        }
                        LayoutMessage::ResizeObserverBoxes { dom, nodes } => {
                            let (dom, resize_boxes) = resize_observer_boxes(&mut state, dom, &nodes);
                            let _ = reply_tx.send(LayoutReply { scroll_adjustments: Vec::new(), dom, boxes: None, restyle_state: Default::default(), computed: String::new(), subdocuments: HashMap::new(), offsets: None, resize_boxes, intersections: Vec::new(), hits: Vec::new(), inner_text: None, animating: false, throttled_until: None });
                        }
                        LayoutMessage::Intersections { dom, asks, scroll_margin } => {
                            let (dom, intersections) = intersection_answers(&mut state, dom, &asks, &scroll_margin);
                            let _ = reply_tx.send(LayoutReply { scroll_adjustments: Vec::new(), dom, boxes: None, restyle_state: Default::default(), computed: String::new(), subdocuments: HashMap::new(), offsets: None, resize_boxes: Vec::new(), intersections, hits: Vec::new(), inner_text: None, animating: false, throttled_until: None });
                        }
                        LayoutMessage::NodesFromPoint { dom, point, port } => {
                            let (dom, hits) = nodes_from_point(&mut state, dom, point, port);
                            let _ = reply_tx.send(LayoutReply { scroll_adjustments: Vec::new(), dom, boxes: None, restyle_state: Default::default(), computed: String::new(), subdocuments: HashMap::new(), offsets: None, resize_boxes: Vec::new(), intersections: Vec::new(), hits, inner_text: None, animating: false, throttled_until: None });
                        }
                        LayoutMessage::InnerText { dom, node } => {
                            let (dom, inner_text) = inner_text(&mut state, dom, node);
                            let _ = reply_tx.send(LayoutReply { scroll_adjustments: Vec::new(), dom, boxes: None, restyle_state: Default::default(), computed: String::new(), subdocuments: HashMap::new(), offsets: None, resize_boxes: Vec::new(), intersections: Vec::new(), hits: Vec::new(), inner_text, animating: false, throttled_until: None });
                        }
                        LayoutMessage::Boxes { dom, node } => {
                            let (dom, boxes) = boxes_of(&mut state, dom, node);
                            let _ = reply_tx.send(LayoutReply { scroll_adjustments: Vec::new(), dom, boxes: Some(boxes), restyle_state: Default::default(), computed: String::new(), subdocuments: HashMap::new(), offsets: None, resize_boxes: Vec::new(), intersections: Vec::new(), hits: Vec::new(), inner_text: None, animating: false, throttled_until: None });
                        }
                        LayoutMessage::Animations { dom } => {
                            let (dom, computed) = animation_list(&mut state, dom);
                            let _ = reply_tx.send(LayoutReply { scroll_adjustments: Vec::new(), dom, boxes: None, restyle_state: Default::default(), computed, subdocuments: HashMap::new(), offsets: None, resize_boxes: Vec::new(), intersections: Vec::new(), hits: Vec::new(), inner_text: None, animating: false, throttled_until: None });
                        }
                        LayoutMessage::AnimationPlayState { dom, node, number } => {
                            let (dom, computed) = animation_play_state(&mut state, dom, node, number);
                            let _ = reply_tx.send(LayoutReply { scroll_adjustments: Vec::new(), dom, boxes: None, restyle_state: Default::default(), computed, subdocuments: HashMap::new(), offsets: None, resize_boxes: Vec::new(), intersections: Vec::new(), hits: Vec::new(), inner_text: None, animating: false, throttled_until: None });
                        }
                        LayoutMessage::CancelAnimation { dom, node, number } => {
                            let dom = cancel_animation(&mut state, dom, node, number);
                            let _ = reply_tx.send(LayoutReply { scroll_adjustments: Vec::new(), dom, boxes: None, restyle_state: Default::default(), computed: String::new(), subdocuments: HashMap::new(), offsets: None, resize_boxes: Vec::new(), intersections: Vec::new(), hits: Vec::new(), inner_text: None, animating: false, throttled_until: None });
                        }
                        LayoutMessage::Flush(request) => {
                            if let Some(recorder) = recorder.as_mut().filter(|_| request.doc == mrt_style::mrt_dom::DOCUMENT) {
                                recorder.record(request.flush, &request.dom, &request.link_sheets, &request.ops, &request.frame_ops);
                            }
                            let (reply, panicked) = layout_flush(&mut state, request);
                            let _ = reply_tx.send(reply);
                            if panicked {
                                // the frame tree's stores may be half built: end the thread with them
                                break;
                            }
                        }
                    }
                }
                state.sheets.take()
            })
            .unwrap();
        LayoutThread { requests, replies, thread }
    }

    fn flush(&self, request: LayoutRequest) -> LayoutReply {
        let t = std::time::Instant::now();
        self.requests.send(LayoutMessage::Flush(request)).expect("the layout thread ended");
        let reply = self.replies.recv().expect("the layout thread ended without giving the DOM back");
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        add_task_times(|tt| {
            tt.flushes += 1;
            tt.flush_ms += ms;
        });
        reply
    }

    /// Any other request, and its reply (counted in `TaskTimes::reads`).
    fn ask(&self, message: LayoutMessage) -> LayoutReply {
        let t = std::time::Instant::now();
        self.requests.send(message).expect("the layout thread ended");
        let reply = self.replies.recv().expect("the layout thread ended without giving the DOM back");
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        add_task_times(|tt| {
            tt.reads += 1;
            tt.read_ms += ms;
        });
        reply
    }

    fn computed_value(&self, dom: Dom, node: NodeId, pseudo: Option<mrt_style::style::selector_parser::PseudoElement>, name: &str, read: ValueRead) -> (Dom, String) {
        let reply = self.ask(LayoutMessage::ComputedValue { dom, node, pseudo, name: name.to_string(), read });
        (reply.dom, reply.computed)
    }

    fn sync_attributes(&self, dom: Dom, nodes: Vec<NodeId>) -> Dom {
        self.ask(LayoutMessage::SyncAttributes { dom, nodes }).dom
    }

    fn svg_geometry(&self, dom: Dom, node: NodeId, text: Option<(usize, usize)>) -> (Dom, String) {
        let reply = self.ask(LayoutMessage::SvgGeometry { dom, node, text });
        (reply.dom, reply.computed)
    }

    fn client_rects(&self, dom: Dom, node: NodeId) -> (Dom, String) {
        let reply = self.ask(LayoutMessage::ClientRects { dom, node });
        (reply.dom, reply.computed)
    }

    fn range_rects(&self, dom: Dom, range: mrt_layout::driver::RangeBoundaries, union: bool) -> (Dom, String) {
        let reply = self.ask(LayoutMessage::RangeRects { dom, range, union });
        (reply.dom, reply.computed)
    }

    fn view_transition(&self, dom: Dom, query: ViewTransitionQuery) -> (Dom, String) {
        let reply = self.ask(LayoutMessage::ViewTransition { dom, query });
        (reply.dom, reply.computed)
    }

    fn css_animation_keyframes(&self, dom: Dom, node: NodeId, pseudo: Option<mrt_style::style::selector_parser::PseudoElement>, name: &str) -> (Dom, String) {
        let reply = self.ask(LayoutMessage::Keyframes { dom, node, pseudo, name: name.to_string() });
        (reply.dom, reply.computed)
    }

    fn offset_coords(&self, dom: Dom, node: NodeId, client: (f64, f64)) -> (Dom, String) {
        let reply = self.ask(LayoutMessage::OffsetCoords { dom, node, client });
        (reply.dom, reply.computed)
    }

    fn offset_rect(&self, dom: Dom, node: NodeId) -> (Dom, Option<(NodeId, [i32; 4])>) {
        let reply = self.ask(LayoutMessage::OffsetRect { dom, node });
        (reply.dom, reply.offsets)
    }

    fn resize_observer_boxes(&self, dom: Dom, nodes: Vec<NodeId>) -> (Dom, Vec<[f64; 11]>) {
        let reply = self.ask(LayoutMessage::ResizeObserverBoxes { dom, nodes });
        (reply.dom, reply.resize_boxes)
    }

    fn intersections(&self, dom: Dom, asks: Vec<IntersectionAsk>, scroll_margin: IntersectionMargin) -> (Dom, Vec<Vec<i32>>) {
        let reply = self.ask(LayoutMessage::Intersections { dom, asks, scroll_margin });
        (reply.dom, reply.intersections)
    }

    fn nodes_from_point(&self, dom: Dom, point: (i32, i32), port: (i32, i32)) -> (Dom, Vec<NodeId>) {
        let reply = self.ask(LayoutMessage::NodesFromPoint { dom, point, port });
        (reply.dom, reply.hits)
    }

    fn inner_text(&self, dom: Dom, node: NodeId) -> (Dom, Option<String>) {
        let reply = self.ask(LayoutMessage::InnerText { dom, node });
        (reply.dom, reply.inner_text)
    }

    fn boxes(&self, dom: Dom, node: Option<NodeId>) -> (Dom, HashMap<NodeId, [f64; 8]>) {
        let reply = self.ask(LayoutMessage::Boxes { dom, node });
        (reply.dom, reply.boxes.unwrap_or_default())
    }

    fn animations(&self, dom: Dom) -> (Dom, String) {
        let reply = self.ask(LayoutMessage::Animations { dom });
        (reply.dom, reply.computed)
    }

    fn animation_play_state(&self, dom: Dom, node: NodeId, number: u64) -> (Dom, String) {
        let reply = self.ask(LayoutMessage::AnimationPlayState { dom, node, number });
        (reply.dom, reply.computed)
    }

    fn cancel_animation(&self, dom: Dom, node: NodeId, number: u64) -> Dom {
        self.ask(LayoutMessage::CancelAnimation { dom, node, number }).dom
    }

    fn drop_style(&self, dom: Dom) -> Dom {
        self.requests.send(LayoutMessage::DropStyle(dom)).expect("the layout thread ended");
        self.replies.recv().expect("the layout thread ended without giving the DOM back").dom
    }

    /// End the thread; the parsed sheets it kept come back (None if it kept none, or panicked).
    fn join(self) -> Option<SheetCache> {
        drop(self.requests);
        self.thread.join().ok().flatten()
    }
}

/// The boxes of a styled page: frames built and reflowed, every element's box read, the frames
/// destroyed (frame construction is not incremental yet). Also the time of each phase in ms:
/// frame construction, reflow, reading the boxes, destroying the frames.
fn lay_out(sd: &StyleDom) -> (HashMap<NodeId, [f64; 8]>, [f64; 4]) {
    let t0 = std::time::Instant::now();
    let mut layout = ConstructFramesTrackingMode(sd, crate::viewport().0, crate::viewport().1, false, true);
    let t1 = std::time::Instant::now();
    ReflowFrames(&mut layout);
    let t2 = std::time::Instant::now();
    let boxes = layout
        .mFramesOfElementsWithId
        .iter()
        .map(|&(node, frame)| {
            let (x, y, w, h) = BoundingClientRectInCSSPixels(frame);
            let (cw, ch, sw, sh) = ClientAreaAndScrollSize(frame);
            (node, [x, y, w, h, cw, ch, sw, sh])
        })
        .collect::<HashMap<_, _>>();
    let t3 = std::time::Instant::now();
    DestroyFrameTree(layout);
    let t4 = std::time::Instant::now();
    let ms = |a: std::time::Instant, b: std::time::Instant| (b - a).as_secs_f64() * 1000.0;
    (boxes, [ms(t0, t1), ms(t1, t2), ms(t2, t3), ms(t3, t4)])
}

/// What the layout thread keeps from one flush to the next: the page's style data, and the frames
/// made from it (dropped first: they read the StyleDom).
#[derive(Default)]
struct LayoutState {
    frames: Option<PresShellFrames>,
    style: Option<Box<StyleDom>>,
    /// The parsed sheets kept when the style data was dropped (SPEC decision 22), for the next style
    /// build.
    sheets: Option<SheetCache>,
}

/// What dropping a document's style data keeps (under pressure and at hibernation). By default the
/// parsed sheets, so a wake does not parse them again (SPEC decision 22, GAPS A13). MRT_KEEP_STYLE
/// changes it, to measure the trade: `none` keeps nothing, as before decision 22; `rules` keeps the
/// stylist too (the rule tables), with every element unstyled, and the layout thread is then not
/// ended at hibernation (decision 22 did not choose it: about 58 ms on Gmail for 12.8 MB more).
#[derive(Clone, Copy, PartialEq)]
enum KeepStyle {
    Nothing,
    Sheets,
    Rules,
}

fn keep_style() -> KeepStyle {
    match std::env::var("MRT_KEEP_STYLE").as_deref() {
        Ok("none") => KeepStyle::Nothing,
        Ok("rules") => KeepStyle::Rules,
        _ => KeepStyle::Sheets,
    }
}

impl LayoutState {
    /// Drop the frames and the style data (computed results: the next flush makes them again), keeping
    /// what `keep_style` says. The frames read `dom`, the page's DOM, while they are destroyed; it is
    /// given back.
    fn clear(&mut self, dom: Dom) -> Dom {
        let Some(sd) = self.style.as_mut() else {
            return dom;
        };
        let links = sd.link_sheets.clone();
        sd.attach_dom_only(dom, links);
        if let Some(frames) = self.frames.take() {
            frames.Destroy();
        }
        let sd = self.style.as_mut().unwrap();
        let dom = sd.detach_dom();
        match keep_style() {
            KeepStyle::Nothing => self.style = None,
            KeepStyle::Sheets => self.sheets = self.style.take().map(|mut sd| sd.take_sheet_cache()),
            KeepStyle::Rules => sd.clear_all_style_data(),
        }
        dom
    }
}

/// The attributes whose change the frames read directly, not through the style (Gecko: the frame
/// classes' AttributeChanged): the element is reframed. A <select>'s or <textarea>'s frame copies
/// what is inside it (FormControlData), so any change inside one reframes the control.
fn attribute_reframes(dom: &Dom, node: NodeId, name: &str) -> Option<NodeId> {
    let tag = dom.tag(node);
    let reframe = match name {
        "colspan" | "rowspan" | "nowrap" => matches!(tag, "td" | "th"),
        "span" => matches!(tag, "col" | "colgroup"),
        "alt" | "src" | "width" | "height" => matches!(tag, "img" | "video" | "audio" | "iframe" | "canvas" | "embed" | "object" | "svg" | "input"),
        "viewBox" | "viewbox" => tag == "svg",
        "type" | "value" | "size" | "placeholder" | "checked" => matches!(tag, "input" | "button"),
        // (a frameset's: nsFrameSetFrame.rs keeps what it read of them; Gecko reframes for a new count
        // of rows or columns and reflows otherwise. Its border and frameborder ask for neither in
        // Gecko, which uses the new values only at a later reflow: the frames stay as they are here.)
        "cols" | "rows" => matches!(tag, "textarea" | "frameset"),
        "multiple" => tag == "select",
        "open" => tag == "details",
        "lang" => true,
        _ => false,
    };
    if reframe {
        return Some(node);
    }
    // slot assignment: the host's flattened children change
    if name == "slot" {
        let parent = dom.node(node).parent;
        if parent != NONE && dom.shadow_root(parent) != NONE {
            return Some(parent);
        }
    }
    if name == "name" && dom.is_slot(node) {
        let root = dom.containing_shadow(node);
        if root != NONE {
            return Some(dom.host(root));
        }
    }
    None
}

/// The nearest <select> or <textarea> that has `node` inside (or is it), see attribute_reframes.
fn form_control_ancestor(dom: &Dom, node: NodeId) -> Option<NodeId> {
    let mut n = node;
    while n != NONE {
        if dom.node(n).kind == Kind::Element && matches!(dom.tag(n), "select" | "textarea") {
            return Some(n);
        }
        n = dom.node(n).parent;
    }
    None
}

/// The changes of a flush applied to the kept frames, after the restyle: what RestyleManager::
/// ProcessPostTraversal gives Gecko's frame constructor, in tree order, the descendants of a node that
/// is reframed left out (its reframe rebuilds them). `doc`: the document being flushed, whose tree the
/// changed nodes must be in (a frame document's nodes are not connected to the page's; B231).
/// `damaged`: the elements whose style changed.
fn apply_frame_changes(frames: &mut PresShellFrames, dom: &Dom, doc: NodeId, frame_ops: &[FrameOp], damaged: &[(NodeId, u16)]) {
    let connected = |n: NodeId| dom.is_connected_to(n, doc);
    // Damage of the repaint or stacking-context bits only (ServoRestyleDamage REPAINT,
    // REBUILD_STACKING_CONTEXT) needs no layout: such an element keeps its frames and gets its new style
    // on them, as Gecko's change hints without reflow or reconstruct do (task 8facd). Anything else
    // reframes the element.
    const NO_LAYOUT: u16 = 0b0011;
    let (restyled, damaged): (Vec<_>, Vec<_>) = damaged.iter().copied().partition(|d| d.1 & !NO_LAYOUT == 0);
    let mut reframe: std::collections::HashSet<NodeId> = damaged.iter().map(|d| d.0).collect();
    // (a ::backdrop's rules can change without the style of its element)
    reframe.extend(dom.shown_elements.iter().copied().filter(|&n| connected(n) && !frames.IsBackdropUpToDate(n)));
    let mut text_changed: Vec<NodeId> = Vec::new();
    for op in frame_ops {
        match op {
            FrameOp::Inserted(n) | FrameOp::Reframe(n) => {
                reframe.insert(*n);
                if let Some(c) = form_control_ancestor(dom, dom.node(*n).parent) {
                    reframe.insert(c);
                }
            }
            FrameOp::TextChanged(n) => {
                text_changed.push(*n);
                if let Some(c) = form_control_ancestor(dom, *n) {
                    reframe.insert(c);
                }
            }
            FrameOp::AttrChanged(n, name) => {
                if let Some(target) = attribute_reframes(dom, *n, name) {
                    reframe.insert(target);
                }
                if let Some(c) = form_control_ancestor(dom, dom.node(*n).parent) {
                    reframe.insert(c);
                }
            }
            FrameOp::Removed(r) => {
                if r.mContainer != NONE && connected(r.mContainer) {
                    if let Some(c) = form_control_ancestor(dom, r.mContainer) {
                        reframe.insert(c);
                    }
                }
            }
        }
    }
    let covered = |reframe: &std::collections::HashSet<NodeId>, n: NodeId| {
        let mut p = dom.flattened_parent(n);
        while p != NONE {
            if reframe.contains(&p) {
                return true;
            }
            p = dom.flattened_parent(p);
        }
        false
    };
    // Order does not matter: each element's frames get styles derived from its own old and new style.
    let mut in_place = 0;
    for &(n, _) in &restyled {
        if reframe.contains(&n) || !connected(n) || covered(&reframe, n) {
            continue;
        }
        if frames.RestyleFramesInPlace(n) {
            in_place += 1;
        } else {
            reframe.insert(n);
        }
    }
    if std::env::var_os("MRT_FLUSH_TIMES").is_some() && !restyled.is_empty() {
        eprintln!("FLUSHRESTYLE in place {in_place} of {} without layout damage", restyled.len());
    }
    let covered = |n: NodeId| covered(&reframe, n);
    let mut work: Vec<(NodeId, bool)> = reframe.iter().filter(|&&n| connected(n) && !covered(n)).map(|&n| (n, true)).collect();
    text_changed.sort();
    text_changed.dedup();
    work.extend(text_changed.into_iter().filter(|&n| connected(n) && !reframe.contains(&n) && !covered(n)).map(|n| (n, false)));
    if work.is_empty() {
        frames.ProcessPendingReconstructs();
        return;
    }
    // tree order of the document (a shadow tree before the light children, as the flattened tree has them)
    let mut order: HashMap<NodeId, usize> = HashMap::with_capacity(dom.nodes.len());
    let mut stack = vec![doc];
    while let Some(n) = stack.pop() {
        order.insert(n, order.len());
        let kids: Vec<NodeId> = dom.children(n).collect();
        stack.extend(kids.into_iter().rev());
        let root = dom.shadow_root(n);
        if root != NONE {
            stack.push(root);
        }
    }
    work.sort_by_key(|w| order.get(&w.0).copied().unwrap_or(usize::MAX));
    for (n, is_reframe) in work {
        if is_reframe {
            frames.RecreateFramesForContent(n);
        } else {
            frames.CharacterDataChanged(n);
        }
    }
    frames.ProcessPendingReconstructs();
}

/// The boxes of every element with a frame, from the kept frames: what getBoundingClientRect gives
/// (GetBoundingClientRect: continuations and transforms included), then the client and scroll sizes.
fn read_boxes(frames: &PresShellFrames) -> HashMap<NodeId, [f64; 8]> {
    frames.ElementFrames().into_iter().map(|(node, frame)| (node, read_box(frames, node, frame))).collect()
}

/// The boxes of element `node`, whose primary frame is `frame` (see `PresShell::boxes`).
fn read_box(frames: &PresShellFrames, node: NodeId, frame: mrt_layout::nsIFrame) -> [f64; 8] {
    let (x, y, w, h) = BoundingClientRectInCSSPixels(frame);
    // (a scrolled container's, from before its children moved)
    let (cw, ch, sw, sh) = frames.mElementScrollSizes.get(&node).copied().unwrap_or_else(|| ClientAreaAndScrollSize(frame));
    [x, y, w, h, cw, ch, sw, sh]
}

/// The Boxes query on the layout thread, from the frames of the last flush: element `node`'s boxes,
/// or every element's (None); none for an element without a frame, or after a panic.
fn boxes_of(state: &mut LayoutState, dom: Dom, node: Option<NodeId>) -> (Dom, HashMap<NodeId, [f64; 8]>) {
    let (Some(sd), Some(frames)) = (state.style.as_mut(), state.frames.as_ref()) else {
        return (dom, HashMap::new());
    };
    sd.attach_dom_unchanged(dom);
    let boxes = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match node {
        Some(node) => mrt_layout::nsIContent::FromNodeId(node).GetPrimaryFrame().map(|frame| (node, read_box(frames, node, frame))).into_iter().collect(),
        None => read_boxes(frames),
    }))
    .unwrap_or_default();
    (state.style.as_mut().unwrap().detach_dom(), boxes)
}

/// One flush on the layout thread: the frames' removals applied to the kept frames, the page restyled
/// where its changes invalidated it, the frames rebuilt where the changes say (from scratch the first
/// time, or when everything was restyled), the dirty frames reflowed, and the DOM given back. A panic
/// in style or layout is caught so that the DOM comes back (they only read it); the style data and the
/// frames are dropped then.
fn layout_flush(state: &mut LayoutState, request: LayoutRequest) -> (LayoutReply, bool) {
    // MRT_FLUSH_TIMES=1: each flush's phases on stderr, in ms (attaching the DOM and its sheets, the
    // removals, rule tables, style resolution, frame changes, reflow, reading the boxes), the ops it was
    // given and what the frame constructor did.
    // MRT_VERIFY_INCREMENTAL=1: each flush also styles and lays out a copy of the DOM from scratch and
    // reports the boxes that differ.
    // MRT_FULL_REFLOW=1: the kept frames are all reflowed at each flush (to check frame construction
    // alone).
    let times = std::env::var_os("MRT_FLUSH_TIMES").is_some();
    let verify = std::env::var_os("MRT_VERIFY_INCREMENTAL").is_some();
    let full_reflow = std::env::var_os("MRT_FULL_REFLOW").is_some();
    let ops = request.ops.len();
    let fops = request.frame_ops.len();
    let copy = verify.then(|| (request.dom.clone(), request.link_sheets.clone()));
    let t0 = std::time::Instant::now();
    let first = state.style.is_none();
    let (doc, (width, height)) = (request.doc, request.viewport);
    match &mut state.style {
        Some(sd) => {
            sd.attach_dom_only(request.dom, request.link_sheets);
            // a frame resized: its media queries again, and everything restyled and reframed
            sd.set_viewport((width as f32, height as f32));
            sd.set_preferred_color_scheme(request.color_scheme);
        }
        None => {
            let sheets = state.sheets.take().unwrap_or_default();
            state.style = Some(Box::new(StyleDom::for_document(doc, request.dom, (width as f32, height as f32), request.color_scheme, request.link_sheets, sheets)))
        }
    }
    let LayoutState { frames, style, .. } = state;
    let sd = style.as_mut().unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let ms = |a: std::time::Instant, b: std::time::Instant| (b - a).as_secs_f64() * 1000.0;
        let t1 = std::time::Instant::now();
        // the removals, with the styles and frames as they were (Gecko destroys frames at the removal)
        if let Some(f) = frames.as_mut() {
            // (the scrolled children back in place while their frames are still those it moved)
            f.UndoElementScroll();
            f.BeginChanges();
            for op in &request.frame_ops {
                if let FrameOp::Removed(r) = op {
                    f.ContentRemoved(*r);
                }
            }
        }
        let everything = if first { true } else { sd.apply_restyle_ops(&request.ops) };
        // the refresh tick's time: the animating elements restyled at it (mrt_style::animations)
        if let Some(time) = request.animation_time {
            sd.set_animation_time(time);
        }
        let t2 = std::time::Instant::now();
        sd.flush_stylist();
        let t3 = std::time::Instant::now();
        sd.resolve();
        sd.finish_animations();
        let transition_data = sd.take_animation_events().iter().map(|e|
            format!("[{}, {}, {}, {}, {}]", e.node, crate::js_string(e.pseudo), crate::js_string(e.kind), crate::js_string(&e.name), e.elapsed)).collect::<Vec<_>>().join(",");
        let damaged = sd.take_damage();
        let t4 = std::time::Instant::now();
        let rebuilt = everything || frames.is_none();
        if rebuilt {
            if let Some(f) = frames.take() {
                f.Destroy();
            }
            *frames = Some(PresShellFrames::new(sd, width, height));
        } else {
            // the scroll anchoring suppression triggers, with each restyled element's old style still
            // on its frame (GAPS B429: nsIFrame::DidSetComputedStyle, RestyleManager's
            // AddPendingScrollAnchorSuppression)
            let f = frames.as_mut().unwrap();
            let suppress_after = f.NoteStyleChanges(damaged.iter().map(|&(node, _)| (node, sd.computed(node))));
            apply_frame_changes(f, &sd.tree.dom, doc, &request.frame_ops, &damaged);
            f.AfterFrameChanges(&suppress_after);
        }
        let f = frames.as_mut().unwrap();
        f.mScrollPortSize = mrt_layout::nsSize::new(width * 60, height * 60);
        // (applied by ReflowDirty, after the reflow)
        f.mLayout.mRootScrollPosition = nsPoint::new(request.scroll.0, request.scroll.1);
        f.mElementScrollPositions = request.element_scroll.iter().map(|&(n, (x, y))| (n, nsPoint::new(x, y))).collect();
        let counts = f.TakeDynamicChangeCounts();
        let t5 = std::time::Instant::now();
        f.ReflowDirty(full_reflow && !rebuilt);
        let scroll_adjustments: Vec<(NodeId, (i32, i32), i32)> = std::mem::take(&mut f.mScrollAdjustments)
            .into_iter()
            .map(|a| {
                let node = match a.mScroller { mrt_layout::ScrollAnchorScroller::Root => doc, mrt_layout::ScrollAnchorScroller::Element(n) => n };
                (node, (a.mPosition.x, a.mPosition.y), a.mClampedX as i32 | (a.mClampedY as i32) << 1)
            })
            .collect();
        let t6 = std::time::Instant::now();
        // (the boxes are read as they are asked for, Boxes; all of them only to check the flush)
        let boxes = if verify { read_boxes(f) } else { HashMap::new() };
        let subdocuments = f
            .SubdocumentSizes()
            .into_iter()
            .map(|(node, size)| (node, Subdocument { size, color_scheme: sd.embedded_color_scheme(node) }))
            .collect::<HashMap<_, _>>();
        let t7 = std::time::Instant::now();
        add_task_times(|tt| {
            tt.attach_ms += ms(t0, t1);
            tt.style_ms += ms(t1, t4);
            tt.construct_ms += ms(t4, t5);
            tt.reflow_ms += ms(t5, t6);
            tt.boxes_ms += ms(t6, t7);
        });
        if times {
            eprintln!(
                "FLUSHTIME sheets {:.1} removals {:.1} stylist {:.1} resolve {:.1} construct {:.1} reflow {:.1} read {:.1} layout {:.1} ops {ops} frameops {fops} damaged {} rebuilt {} removed {} reconstructs {} inserted {} containers {}",
                ms(t0, t1),
                ms(t1, t2),
                ms(t2, t3),
                ms(t3, t4),
                ms(t4, t5),
                ms(t5, t6),
                ms(t6, t7),
                ms(t4, t7),
                damaged.len(),
                rebuilt as u8,
                counts.mRemovals,
                counts.mReconstructs,
                counts.mInsertions,
                counts.mContainerReframes,
            );
        }
        (boxes, subdocuments, transition_data, scroll_adjustments)
    }));
    match result {
        Ok((boxes, subdocuments, transition_data, scroll_adjustments)) => {
            if let Some((dom, link_sheets)) = copy {
                let depth: usize = std::env::var("MRT_VERIFY_DUMP").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
                let frames = state.frames.as_ref();
                let dump = |n: NodeId| {
                    frames.and_then(|f| f.ElementFrames().into_iter().find(|e| e.0 == n)).map(|e| mrt_layout::driver::DumpFrameTree(e.1, depth)).unwrap_or_default()
                };
                verify_flush(request.flush, doc, (width, height), request.color_scheme, &boxes, dom, link_sheets, &dump);
            }
            let t8 = std::time::Instant::now();
            let sd = state.style.as_mut().unwrap();
            let animating = sd.needs_animation_ticks();
            let throttled_until = if animating { sd.throttled_animations_until() } else { None };
            let restyle_state = sd.restyle_state();
            let dom = sd.detach_dom();
            add_task_times(|tt| tt.state_ms += t8.elapsed().as_secs_f64() * 1000.0);
            (LayoutReply { scroll_adjustments, dom, boxes: Some(boxes), restyle_state, computed: transition_data, subdocuments, offsets: None, resize_boxes: Vec::new(), intersections: Vec::new(), hits: Vec::new(), inner_text: None, animating, throttled_until }, false)
        }
        Err(_) => {
            // (the frames are left to the thread's end: their stores may be half built)
            std::mem::forget(state.frames.take());
            let dom = state.style.take().unwrap().detach_dom();
            (LayoutReply { scroll_adjustments: Vec::new(), dom, boxes: None, restyle_state: Default::default(), computed: String::new(), subdocuments: HashMap::new(), offsets: None, resize_boxes: Vec::new(), intersections: Vec::new(), hits: Vec::new(), inner_text: None, animating: false, throttled_until: None }, true)
        }
    }
}

/// The document's animations and transitions as JSON rows `[node, pseudo, isCSSAnimation, name,
/// startTime, currentTime, playState, [properties], [from, to], number]` (mrt_style::animations::AnimationInfo;
/// the values are a transition's, null for an animation).
fn animation_list(state: &mut LayoutState, dom: Dom) -> (Dom, String) {
    let Some(sd) = state.style.as_mut() else {
        return (dom, "[]".to_string());
    };
    sd.attach_dom_unchanged(dom);
    let rows = sd.animation_list().iter().map(|a| format!("[{}, {}, {}, {}, {}, {}, {}, [{}], {}, {}]", a.node, crate::js_string(a.pseudo), a.css_animation,
        crate::js_string(&a.name), a.start_time, a.current_time, crate::js_string(a.play_state),
        a.properties.iter().map(|p| crate::js_string(p)).collect::<Vec<_>>().join(","),
        a.transition_values.as_ref().map_or("null".to_string(), |[from, to]| format!("[{}, {}]", crate::js_string(from), crate::js_string(to))), a.number)).collect::<Vec<_>>().join(",");
    (state.style.as_mut().unwrap().detach_dom(), format!("[{rows}]"))
}

/// Cancels a CSS animation or transition, on the layout thread (`StyleDom::cancel_animation`); the next
/// flush restyles its element and reports the cancel event.
fn cancel_animation(state: &mut LayoutState, dom: Dom, node: NodeId, number: u64) -> Dom {
    let Some(sd) = state.style.as_mut() else { return dom };
    sd.attach_dom_unchanged(dom);
    sd.cancel_animation(node, number);
    sd.detach_dom()
}

/// A CSS animation's `playState`, on the layout thread (`StyleDom::animation_play_state`).
fn animation_play_state(state: &mut LayoutState, dom: Dom, node: NodeId, number: u64) -> (Dom, String) {
    let Some(sd) = state.style.as_mut() else { return (dom, "idle".to_string()) };
    sd.attach_dom_unchanged(dom);
    let play_state = sd.animation_play_state(node, number).to_string();
    (sd.detach_dom(), play_state)
}

/// A computed value on the layout thread, from the style data and frames of the last flush (which the
/// DOM has not changed since). A panic (a feature that is not ported) answers "".
fn computed_value(state: &mut LayoutState, dom: Dom, node: NodeId, pseudo: Option<mrt_style::style::selector_parser::PseudoElement>, name: &str, read: &ValueRead) -> (Dom, String) {
    let Some(sd) = state.style.as_mut() else {
        return (dom, String::new());
    };
    sd.attach_dom_unchanged(dom);
    let sd = &**sd;
    let value = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match read {
        ValueRead::Resolved => mrt_layout::GetComputedPropertyValue(sd, node, pseudo, name),
        ValueRead::Animated(animations) => mrt_layout::GetAnimatedPropertyValue(sd, node, pseudo, name, animations),
        ValueRead::Committed => sd.committed_value(node, name),
        ValueRead::Inert => if sd.is_inert(node) { "1".into() } else { String::new() },
    })).unwrap_or_default();
    (state.style.as_mut().unwrap().detach_dom(), value)
}

/// An SVG element's geometry on the layout thread, as numbers separated by spaces: its getBBox
/// (mrt_layout::GetSVGBBox), or with `text` its number of characters and the length of `text.1` of
/// them from `text.0` (mrt_layout::GetSVGTextLength). A panic answers "".
fn svg_geometry(state: &mut LayoutState, dom: Dom, node: NodeId, text: Option<(usize, usize)>) -> (Dom, String) {
    let Some(sd) = state.style.as_mut() else {
        return (dom, String::new());
    };
    sd.attach_dom_unchanged(dom);
    let sd = &**sd;
    let value = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match text {
        None => mrt_layout::GetSVGBBox(sd, node).map(|v| v.to_string()).join(" "),
        Some((start, count)) => {
            let (chars, length) = mrt_layout::GetSVGTextLength(sd, node, start, count);
            format!("{chars} {length}")
        }
    }))
    .unwrap_or_default();
    (state.style.as_mut().unwrap().detach_dom(), value)
}

/// The numbers of client rectangles, four each, all separated by spaces.
fn rect_numbers(rects: Vec<(f64, f64, f64, f64)>) -> String {
    rects.into_iter().flat_map(|(x, y, w, h)| [x, y, w, h]).map(|v| v.to_string()).collect::<Vec<_>>().join(" ")
}

/// A range's client rectangles on the layout thread (mrt_layout::GetRangeClientRects), or with `union`
/// the one around them, as `rect_numbers`; "" after a panic.
fn range_rects(state: &mut LayoutState, dom: Dom, range: mrt_layout::driver::RangeBoundaries, union: bool) -> (Dom, String) {
    let Some(sd) = state.style.as_mut() else {
        return (dom, String::new());
    };
    sd.attach_dom_unchanged(dom);
    let sd = &**sd;
    let rects = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        rect_numbers(if union { vec![mrt_layout::driver::GetRangeBoundingClientRect(sd, range)] } else { mrt_layout::driver::GetRangeClientRects(sd, range) })
    }))
    .unwrap_or_default();
    (state.style.as_mut().unwrap().detach_dom(), rects)
}

/// An element's client rectangles on the layout thread (mrt_layout::GetClientRects), four numbers each,
/// all separated by spaces: "" for an empty list, "none" for an element without a box and after a panic.
fn client_rects(state: &mut LayoutState, dom: Dom, node: NodeId) -> (Dom, String) {
    let Some(sd) = state.style.as_mut() else {
        return (dom, "none".to_string());
    };
    sd.attach_dom_unchanged(dom);
    let sd = &**sd;
    let rects = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        mrt_layout::driver::GetClientRects(sd, node).map(rect_numbers)
    }))
    .unwrap_or_default()
    .unwrap_or_else(|| "none".to_string());
    (state.style.as_mut().unwrap().detach_dom(), rects)
}

/// The elements a view transition captures now, on the layout thread
/// (`StyleDom::view_transition_names`): rows `[node, name, group style, class...]`; none after a panic.
fn view_transition_names(state: &mut LayoutState, dom: Dom) -> (Dom, String) {
    let Some(sd) = state.style.as_mut() else {
        return (dom, "[]".to_string());
    };
    sd.attach_dom_unchanged(dom);
    let sd = &**sd;
    let names = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sd.view_transition_names(|node| mrt_layout::driver::GetCapturedBox(sd, node)))).unwrap_or_default();
    let rows = names.iter().map(|named| {
        let texts = [&named.name, &named.group_style].into_iter().chain(&named.classes).map(|s| crate::js_string(s)).collect::<Vec<_>>().join(",");
        format!("[{},{texts}]", named.id)
    });
    let rows = format!("[{}]", rows.collect::<Vec<_>>().join(","));
    (state.style.as_mut().unwrap().detach_dom(), rows)
}

/// The CSS animations of a view transition's pseudo-elements, on the layout thread
/// (`StyleDom::view_transition_animations`): rows `[pseudo, name, duration, delay, iterations,
/// direction, fill, paused]`, with -1 for infinite iterations; none after a panic.
fn view_transition_animations(state: &mut LayoutState, dom: Dom, root: NodeId) -> (Dom, String) {
    let Some(sd) = state.style.as_mut() else {
        return (dom, "[]".to_string());
    };
    sd.attach_dom_unchanged(dom);
    let sd = &**sd;
    let animations = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sd.view_transition_animations(root))).unwrap_or_default();
    let rows = animations.iter().map(|a| {
        let iterations = if a.iterations.is_finite() { a.iterations } else { -1.0 };
        format!("[{},{},{},{},{iterations},\"{}\",\"{}\",{}]", crate::js_string(&a.pseudo), crate::js_string(&a.name), a.duration, a.delay, a.direction, a.fill, a.paused)
    });
    let rows = format!("[{}]", rows.collect::<Vec<_>>().join(","));
    (state.style.as_mut().unwrap().detach_dom(), rows)
}

/// The keyframes of a CSS animation, on the layout thread (`StyleDom::css_animation_keyframes`): rows
/// `[offset, easing, composite, [property, value]...]`; "" for none and after a panic.
fn css_animation_keyframes(state: &mut LayoutState, dom: Dom, node: NodeId, pseudo: Option<mrt_style::style::selector_parser::PseudoElement>, name: &str) -> (Dom, String) {
    let Some(sd) = state.style.as_mut() else {
        return (dom, String::new());
    };
    sd.attach_dom_unchanged(dom);
    let sd = &**sd;
    let keyframes = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sd.css_animation_keyframes(node, pseudo, name))).unwrap_or_default();
    let rows = keyframes.map(|keyframes| {
        let rows = keyframes.iter().map(|k| {
            let values: String = k.values.iter().map(|(property, value)| format!(",[{},{}]", crate::js_string(property), crate::js_string(value))).collect();
            format!("[{},{},\"{}\"{values}]", k.offset, crate::js_string(&k.easing), k.composite)
        });
        format!("[{}]", rows.collect::<Vec<_>>().join(","))
    });
    (state.style.as_mut().unwrap().detach_dom(), rows.unwrap_or_default())
}

/// The types of the document's `@view-transition` rule, on the layout thread
/// (`StyleDom::view_transition_rule`), each with a NUL after it; "none" when the document makes no view
/// transition with another one, and after a panic.
fn view_transition_rule(state: &mut LayoutState, dom: Dom) -> (Dom, String) {
    let Some(sd) = state.style.as_mut() else {
        return (dom, "none".to_string());
    };
    sd.attach_dom_unchanged(dom);
    let sd = &**sd;
    let types = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sd.view_transition_rule())).unwrap_or_default();
    let types = types.map_or("none".to_string(), |types| types.iter().map(|t| format!("{t}\0")).collect());
    (state.style.as_mut().unwrap().detach_dom(), types)
}

/// A mouse event's offset from its target on the layout thread (mrt_layout::GetOffsetCoords): "x y",
/// "none" for a target without a box, and "" where layout cannot tell and after a panic.
fn offset_coords(state: &mut LayoutState, dom: Dom, node: NodeId, client: (f64, f64)) -> (Dom, String) {
    use mrt_layout::driver::OffsetCoords;
    let Some(sd) = state.style.as_mut() else {
        return (dom, String::new());
    };
    sd.attach_dom_unchanged(dom);
    let sd = &**sd;
    let offset = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| mrt_layout::driver::GetOffsetCoords(sd, node, client.0, client.1)));
    let value = match offset {
        Ok(OffsetCoords::At(x, y)) => format!("{x} {y}"),
        Ok(OffsetCoords::NoFrame) => "none".to_string(),
        Ok(OffsetCoords::Unknown) | Err(_) => String::new(),
    };
    (state.style.as_mut().unwrap().detach_dom(), value)
}

/// An element's offset parent and rectangle on the layout thread, from the frames of the last flush
/// (which the DOM has not changed since). None without a frame, or after a panic.
fn offset_rect(state: &mut LayoutState, dom: Dom, node: NodeId) -> (Dom, Option<(NodeId, [i32; 4])>) {
    let (Some(sd), Some(frames)) = (state.style.as_mut(), state.frames.as_ref()) else {
        return (dom, None);
    };
    sd.attach_dom_unchanged(dom);
    let offsets = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| frames.GetOffsetRect(node))).unwrap_or_default();
    (state.style.as_mut().unwrap().detach_dom(), offsets)
}

/// What ResizeObserver reads of each of `nodes` on the layout thread, from the frames of the last
/// flush: PresShellFrames::ResizeObserverBoxes, zeros (no frame) after a panic.
fn resize_observer_boxes(state: &mut LayoutState, dom: Dom, nodes: &[NodeId]) -> (Dom, Vec<[f64; 11]>) {
    let (Some(sd), Some(frames)) = (state.style.as_mut(), state.frames.as_ref()) else {
        return (dom, vec![[0.0; 11]; nodes.len()]);
    };
    sd.attach_dom_unchanged(dom);
    let boxes = nodes
        .iter()
        .map(|&node| std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| frames.ResizeObserverBoxes(node))).unwrap_or([0.0; 11]))
        .collect();
    (state.style.as_mut().unwrap().detach_dom(), boxes)
}

fn intersection_answers(state: &mut LayoutState, dom: Dom, asks: &[IntersectionAsk], scroll_margin: &IntersectionMargin) -> (Dom, Vec<Vec<i32>>) {
    let (Some(sd), Some(frames)) = (state.style.as_mut(), state.frames.as_ref()) else {
        return (dom, vec![Vec::new(); asks.len()]);
    };
    sd.attach_dom_unchanged(dom);
    let rect = |r: nsRect| vec![r.x, r.y, r.width, r.height];
    let answers = asks
        .iter()
        .map(|&ask| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match ask {
                IntersectionAsk::RootRect(root) => frames.IntersectionRootRect(root).map_or(Vec::new(), rect),
                IntersectionAsk::Target(target, root) => match frames.IntersectionTarget(target, root, scroll_margin) {
                    None => Vec::new(),
                    Some((target_rect, clipped)) => {
                        let mut out = rect(target_rect);
                        if let Some(c) = clipped {
                            out.extend(rect(c));
                        }
                        out
                    }
                },
                IntersectionAsk::ClipFrom(element, [x, y, w, h]) => {
                    frames.IntersectionClipFrom(element, nsRect::new(x, y, w, h), scroll_margin).map_or(Vec::new(), rect)
                }
                IntersectionAsk::Origin(element) => frames.SubdocumentOrigin(element).map_or(Vec::new(), |p| vec![p.x, p.y]),
            }))
            .unwrap_or_default()
        })
        .collect();
    (state.style.as_mut().unwrap().detach_dom(), answers)
}

/// The nodes under a point on the layout thread, from the frames of the last flush:
/// PresShellFrames::NodesFromPoint, none after a panic.
fn nodes_from_point(state: &mut LayoutState, dom: Dom, point: (i32, i32), port: (i32, i32)) -> (Dom, Vec<NodeId>) {
    let (Some(sd), Some(frames)) = (state.style.as_mut(), state.frames.as_ref()) else {
        return (dom, Vec::new());
    };
    sd.attach_dom_unchanged(dom);
    let hits = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        frames.NodesFromPoint(nsPoint::new(point.0, point.1), nsRect::new(0, 0, port.0, port.1))
    }))
    .unwrap_or_default();
    (state.style.as_mut().unwrap().detach_dom(), hits)
}

/// An element's innerText on the layout thread, from the frames of the last flush:
/// PresShellFrames::InnerText, None (not rendered) after a panic.
fn inner_text(state: &mut LayoutState, dom: Dom, node: NodeId) -> (Dom, Option<String>) {
    let (Some(sd), Some(frames)) = (state.style.as_mut(), state.frames.as_ref()) else {
        return (dom, None);
    };
    sd.attach_dom_unchanged(dom);
    let text = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| frames.InnerText(node))).unwrap_or_default();
    (state.style.as_mut().unwrap().detach_dom(), text.map(|t| String::from_utf16_lossy(&t)))
}

/// `flushreplay`: runs the flushes recorded in `dir` (MRT_RECORD_FLUSHES, see flushrec.rs) whose
/// numbers are in `range`, in order, as the page's layout thread ran them: one thread that keeps the
/// style data, ended by a flush whose layout panicked (the next flush starts another).
/// MRT_FLUSH_TIMES and MRT_VERIFY_INCREMENTAL apply as in `realsite`. Returns the panicked flushes.
pub fn replay_flushes(dir: &std::path::Path, range: std::ops::RangeInclusive<usize>) -> Vec<usize> {
    let flushes: Vec<usize> = crate::flushrec::recorded_flushes(dir).into_iter().filter(|n| range.contains(n)).collect();
    let mut panicked = Vec::new();
    let mut next = 0;
    while next < flushes.len() {
        let dir = dir.to_path_buf();
        let list = flushes[next..].to_vec();
        // (how many flushes ran, and whether the last one panicked)
        let (ran, last_panicked) = std::thread::Builder::new()
            .name("layout".into())
            .stack_size(2 << 30)
            .spawn(move || {
                let mut state = LayoutState::default();
                for (i, &flush) in list.iter().enumerate() {
                    let r = crate::flushrec::read_flush(&dir, flush);
                    let request = LayoutRequest { animation_time: None, doc: mrt_style::mrt_dom::DOCUMENT, viewport: crate::viewport(), color_scheme: PrefersColorScheme::Light, dom: r.dom, link_sheets: r.sheets, ops: r.ops, frame_ops: r.frame_ops, flush, scroll: (0, 0), element_scroll: Vec::new() };
                    let (_, panicked) = layout_flush(&mut state, request);
                    if panicked {
                        return (i + 1, true);
                    }
                }
                // (as `realsite` drops the kept style data and frames before its report)
                if let Some(&last) = list.last() {
                    state.clear(crate::flushrec::read_flush(&dir, last).dom);
                }
                (list.len(), false)
            })
            .unwrap()
            .join()
            .unwrap();
        if last_panicked {
            panicked.push(flushes[next + ran - 1]);
        }
        next += ran;
    }
    panicked
}

/// MRT_VERIFY_INCREMENTAL: the boxes of `dom` styled and laid out from scratch, against the flush's.
/// The layout from scratch runs on a thread of its own: the frame tree is per thread, and this one keeps
/// the page's.
fn verify_flush(flush: usize, doc: NodeId, viewport: (i32, i32), color_scheme: PrefersColorScheme, boxes: &HashMap<NodeId, [f64; 8]>, dom: Dom, link_sheets: HashMap<NodeId, Arc<str>>, dump_incremental: &dyn Fn(NodeId) -> String) {
    // MRT_VERIFY_DUMP=N: the frames under the first element that differs, N levels deep, both ways
    let dump_depth: Option<usize> = std::env::var("MRT_VERIFY_DUMP").ok().and_then(|v| v.parse().ok());
    let boxes_for_thread = boxes.clone();
    let (expected, tags, scratch_dump) = std::thread::Builder::new()
        .name("verify".into())
        .stack_size(2 << 30)
        .spawn(move || {
            let mut fresh = StyleDom::for_document(doc, dom, (viewport.0 as f32, viewport.1 as f32), color_scheme, link_sheets, SheetCache::default());
            fresh.resolve();
            let mut layout = ConstructFramesTrackingMode(&fresh, viewport.0, viewport.1, false, true);
            ReflowFrames(&mut layout);
            let expected: HashMap<NodeId, [f64; 8]> = layout
                .mFramesOfElementsWithId
                .iter()
                .map(|&(node, frame)| {
                    let (x, y, w, h) = BoundingClientRectInCSSPixels(frame);
                    let (cw, ch, sw, sh) = ClientAreaAndScrollSize(frame);
                    (node, [x, y, w, h, cw, ch, sw, sh])
                })
                .collect();
            let mut differ: Vec<NodeId> = expected.keys().chain(boxes_for_thread.keys()).copied().filter(|n| expected.get(n) != boxes_for_thread.get(n)).collect();
            differ.sort();
            // (MRT_VERIFY_NODE=N: dump that element instead of the first that differs)
            let pick: Option<NodeId> = std::env::var("MRT_VERIFY_NODE").ok().and_then(|v| v.parse().ok());
            let scratch_dump = match (dump_depth, pick.as_ref().or(differ.first())) {
                (Some(depth), Some(&n)) => layout.mFramesOfElementsWithId.iter().find(|e| e.0 == n).map(|e| mrt_layout::driver::DumpFrameTree(e.1, depth)).unwrap_or_default(),
                _ => String::new(),
            };
            let mut tags: HashMap<NodeId, String> = expected.keys().map(|&n| (n, fresh.tree.dom.tag(n).to_string())).collect();
            if let (Some(_), Some(&n)) = (dump_depth, pick.as_ref().filter(|&&p| (p as usize) < fresh.tree.dom.nodes.len()).or(differ.first())) {
                // the element's ancestors, for choosing what to dump next
                let dom = &fresh.tree.dom;
                let mut chain = Vec::new();
                let mut a = dom.flattened_parent(n);
                while a != NONE && chain.len() < 8 {
                    chain.push(format!("{}#{a}", if dom.node(a).kind == Kind::Element { dom.tag(a) } else { "?" }));
                    a = dom.flattened_parent(a);
                }
                tags.insert(u32::MAX, chain.join(" < "));
            }
            DestroyFrameTree(layout);
            (expected, tags, scratch_dump)
        })
        .unwrap()
        .join()
        .unwrap();
    let mut differ: Vec<NodeId> = expected.keys().chain(boxes.keys()).copied().filter(|n| expected.get(n) != boxes.get(n)).collect();
    differ.sort();
    differ.dedup();
    if differ.is_empty() {
        eprintln!("VERIFY flush {flush}: {} boxes, the same", expected.len());
    } else {
        eprintln!("VERIFY flush {flush}: {} of {} boxes differ", differ.len(), expected.len());
        for n in differ.iter().take(5) {
            eprintln!("VERIFY   <{}> #{n}: incremental {:?}, from scratch {:?}", tags.get(n).map_or("?", |t| t.as_str()), boxes.get(n), expected.get(n));
        }
        if dump_depth.is_some() {
            let pick: NodeId = std::env::var("MRT_VERIFY_NODE").ok().and_then(|v| v.parse().ok()).unwrap_or(differ[0]);
            eprintln!("VERIFY ancestors of #{pick}: {}", tags.get(&u32::MAX).map_or("", |s| s.as_str()));
            eprintln!("VERIFY frames of #{pick} incremental:\n{}VERIFY from scratch:\n{}", dump_incremental(pick), scratch_dump);
        }
    }
}

unsafe fn host<'a>(p: *mut c_void) -> &'a mut Host {
    unsafe { &mut *(p as *mut Host) }
}

unsafe fn text<'a>(p: *const c_char, len: usize) -> &'a str {
    if len == 0 {
        return "";
    }
    // the C++ layer passes UTF-8 made by SpiderMonkey (lone surrogates become U+FFFD)
    std::str::from_utf8(unsafe { std::slice::from_raw_parts(p as *const u8, len) }).unwrap_or("\u{FFFD}")
}

fn valid(h: &Host, id: NodeId) -> bool {
    id != NONE && (id as usize) < h.dom.nodes.len()
}

#[unsafe(no_mangle)]
extern "C" fn mrt_dom_kind(h: *mut c_void, id: u32) -> i32 {
    let h = unsafe { host(h) };
    if valid(h, id) { h.dom.node(id).kind as i32 } else { -1 }
}

#[unsafe(no_mangle)]
extern "C" fn mrt_dom_link(h: *mut c_void, id: u32, which: i32) -> u32 {
    let h = unsafe { host(h) };
    if !valid(h, id) {
        return NONE;
    }
    let n = h.dom.node(id);
    match which {
        0 => n.parent,
        1 => n.first_child,
        2 => n.last_child,
        3 => n.next_sibling,
        4 => n.prev_sibling,
        5 => h.dom.host(id),
        6 => h.dom.shadow_root(id),
        // the parent in the shadow-including tree, then the assigned slot
        7 => h.dom.shadow_including_parent(id),
        8 => h.dom.assigned_slot(id),
        _ => h.dom.flattened_parent(id),
    }
}

#[unsafe(no_mangle)]
extern "C" fn mrt_dom_name(h: *mut c_void, id: u32, out: *mut *const c_char, len: *mut usize) -> i32 {
    let h = unsafe { host(h) };
    let ns = h.dom.node(id).ns as i32;
    let name = h.dom.tag(id).to_string();
    h.give(name, out, len);
    ns
}

#[unsafe(no_mangle)]
extern "C" fn mrt_dom_quirks_mode(h: *mut c_void) -> i32 {
    unsafe { host(h) }.dom.mode
}

#[unsafe(no_mangle)]
extern "C" fn mrt_dom_text_content(h: *mut c_void, id: u32, out: *mut *const c_char, len: *mut usize) {
    let h = unsafe { host(h) };
    let s = h.dom.text_content(id);
    h.give(s, out, len);
}

#[unsafe(no_mangle)]
extern "C" fn mrt_dom_set_text_content(h: *mut c_void, id: u32, s: *const c_char, len: usize) {
    let h = unsafe { host(h) };
    let is_element = h.dom.node(id).kind != Kind::Text && h.dom.node(id).kind != Kind::Comment;
    // a <style>'s text: a new sheet
    let style = if is_element { id } else { h.dom.node(id).parent };
    if style != NONE && h.dom.node(style).kind == Kind::Element && h.dom.tag(style) == "style" {
        h.sheet_replaced(style);
    }
    // (an element's children replaced, or a text's or comment's data)
    h.mirror_touch(id);
    form_state_will_change(h, id, h.dom.node(id).parent, None);
    if is_element {
        // (nsContentUtils::SetNodeTextContent: the children removed, then a text appended)
        // (they all go at once, so none of them is seen as the last node of its slot)
        if h.dom.children_replace_fallback_content(id) {
            h.fallback_content_changes(id);
        }
        let children: Vec<NodeId> = h.dom.children(id).collect();
        for c in children {
            h.restyle(c, |r, d| r.content_will_be_removed(d, c));
            h.frame_will_be_removed(c);
        }
    }
    h.dom.set_text_content(id, unsafe { text(s, len) });
    if is_element {
        let children: Vec<NodeId> = h.dom.children(id).collect();
        for c in children {
            h.restyle(c, |r, d| r.content_inserted(d, c));
            h.frame_op(c, FrameOp::Inserted(c));
            h.slots_inserted(c);
        }
    } else {
        h.restyle(id, |r, d| r.character_data_changed(d, id));
        h.frame_op(id, FrameOp::TextChanged(id));
    }
    h.changed();
}

#[unsafe(no_mangle)]
extern "C" fn mrt_dom_create_element(h: *mut c_void, tag: *const c_char, len: usize) -> u32 {
    let h = unsafe { host(h) };
    h.dom.create_element(unsafe { text(tag, len) })
}

/// An element in namespace `ns` (the parser's numbers), for `createElementNS`.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_create_element_ns(h: *mut c_void, ns: i32, tag: *const c_char, len: usize) -> u32 {
    let h = unsafe { host(h) };
    h.dom.create_element_ns(ns as u8, unsafe { text(tag, len) })
}

/// `createElementNS` once its name is validated and split (DOM #validate-and-extract): an element in
/// namespace `ns` ("" for none), with prefix `prefix` (none when `prefix_len` is `usize::MAX`) and
/// local name `local`.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_create_element_qualified(
    h: *mut c_void,
    ns: *const c_char,
    ns_len: usize,
    prefix: *const c_char,
    prefix_len: usize,
    local: *const c_char,
    local_len: usize,
) -> u32 {
    let h = unsafe { host(h) };
    let prefix = (prefix_len != usize::MAX).then(|| unsafe { text(prefix, prefix_len) });
    h.dom.create_element_qualified(unsafe { text(ns, ns_len) }, prefix, unsafe { text(local, local_len) })
}

/// Give element `id` the prefix `prefix` (`createElementNS` of an HTML element, made by the custom
/// element steps first).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_set_element_prefix(h: *mut c_void, id: u32, prefix: *const c_char, len: usize) {
    let h = unsafe { host(h) };
    if valid(h, id) && h.dom.node(id).kind == Kind::Element {
        h.dom.set_element_prefix(id, Some(unsafe { text(prefix, len) }));
    }
}

/// A name of element `id`: `part` 0 its namespace URI, 1 its prefix, 2 its qualified name. 1 and
/// the string, or 0 when the part is null (no namespace, no prefix) or `id` is not an element.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_element_part(h: *mut c_void, id: u32, part: i32, out: *mut *const c_char, len: *mut usize) -> i32 {
    let h = unsafe { host(h) };
    if !valid(h, id) || h.dom.node(id).kind != Kind::Element {
        return 0;
    }
    let s = match part {
        0 => h.dom.namespace_uri(h.dom.node(id).ns).to_string(),
        1 => match h.dom.element_prefix(id) {
            Some(p) => p.to_string(),
            None => return 0,
        },
        2 => h.dom.qualified_name(id).into_owned(),
        _ => return 0,
    };
    if part == 0 && s.is_empty() {
        return 0;
    }
    h.give(s, out, len);
    1
}

#[unsafe(no_mangle)]
extern "C" fn mrt_dom_create_text(h: *mut c_void, s: *const c_char, len: usize) -> u32 {
    let h = unsafe { host(h) };
    h.dom.create_text(unsafe { text(s, len) })
}

/// The checks of `mrt_dom_insert` alone: 0, or the error it would return (nsINode::EnsurePreInsertionValidity,
/// which runs before a node is taken out of its old parent).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_check_insert(h: *mut c_void, parent: u32, child: u32, before: u32) -> i32 {
    let h = unsafe { host(h) };
    match h.dom.check_insert(parent, child, before) {
        Ok(()) => 0,
        Err("NotFoundError") => 2,
        Err(_) => 1,
    }
}

/// `mrt_dom_check_insert` for `parent.replaceChild(node, child)`.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_check_replace(h: *mut c_void, parent: u32, node: u32, child: u32) -> i32 {
    let h = unsafe { host(h) };
    match h.dom.check_replace(parent, node, child) {
        Ok(()) => 0,
        Err("NotFoundError") => 2,
        Err(_) => 1,
    }
}

/// The checks of `parent.moveBefore(node, child)` (DOM #concept-node-move, steps 1 to 6): 0, or
/// the error code as `mrt_dom_check_insert` gives it.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_check_move(h: *mut c_void, parent: u32, node: u32, child: u32) -> i32 {
    let h = unsafe { host(h) };
    match h.dom.check_move(parent, node, child) {
        Ok(()) => 0,
        Err("NotFoundError") => 2,
        Err(_) => 1,
    }
}

#[unsafe(no_mangle)]
extern "C" fn mrt_dom_insert(h: *mut c_void, parent: u32, child: u32, before: u32) -> i32 {
    let h = unsafe { host(h) };
    match h.dom.check_insert(parent, child, before) {
        Ok(()) => {
            // (a node that has a parent is removed from it first: nsINode::InsertChildBefore)
            let old_parent = h.dom.node(child).parent;
            if old_parent != NONE {
                form_state_will_change(h, child, old_parent, None);
                h.restyle(child, |r, d| r.content_will_be_removed(d, child));
                h.frame_will_be_removed(child);
                h.sheets_moved(old_parent, child);
                h.mirror_touch(old_parent);
            }
            form_state_will_change(h, child, parent, None);
            h.dom.keep_style_bases(child, h.dom.node_document(parent));
            h.dom.insert_child(parent, child, before);
            h.mirror_touch(parent);
            h.sheets_moved(parent, child);
            h.base_element_changed(child);
            h.restyle(child, |r, d| r.content_inserted(d, child));
            // (a fragment's children were inserted one by one: each is its own op)
            if h.dom.node(child).kind != Kind::Fragment {
                h.frame_op(child, FrameOp::Inserted(child));
                h.slots_inserted(child);
            }
            h.changed();
            0
        }
        Err("NotFoundError") => 2,
        Err(_) => 1,
    }
}

/// Whether the next `mrt_dom_remove` is the first half of a `moveBefore` (the C++ layer's
/// MoveInternal sets it around the removal): the element keeps its style data, so its
/// transitions see its style before the move (B81, ca52c).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_set_moving(h: *mut c_void, moving: bool) {
    unsafe { host(h) }.moving = moving;
}

#[unsafe(no_mangle)]
extern "C" fn mrt_dom_remove(h: *mut c_void, parent: u32, child: u32) -> i32 {
    let h = unsafe { host(h) };
    if h.dom.node(child).parent == parent && parent != NONE {
        form_state_will_change(h, child, parent, None);
        if h.moving {
            h.restyle(child, |r, d| r.content_will_be_moved(d, child));
        } else {
            h.restyle(child, |r, d| r.content_will_be_removed(d, child));
        }
        h.frame_will_be_removed(child);
        h.sheets_moved(parent, child);
    }
    let removed = h.dom.remove_child(parent, child);
    h.base_element_changed(child);
    h.mirror_touch(parent);
    h.changed();
    removed as i32
}

#[unsafe(no_mangle)]
extern "C" fn mrt_dom_get_attr(h: *mut c_void, id: u32, name: *const c_char, name_len: usize, out: *mut *const c_char, len: *mut usize) -> i32 {
    let h = unsafe { host(h) };
    if h.dom.node(id).kind != Kind::Element {
        return 0;
    }
    match h.dom.get_attribute(id, unsafe { text(name, name_len) }).map(str::to_string) {
        Some(v) => {
            h.give(v, out, len);
            1
        }
        None => 0,
    }
}

#[unsafe(no_mangle)]
extern "C" fn mrt_dom_set_attr(h: *mut c_void, id: u32, name: *const c_char, name_len: usize, value: *const c_char, value_len: usize) {
    let h = unsafe { host(h) };
    if h.dom.node(id).kind == Kind::Element {
        let name = unsafe { text(name, name_len) };
        let value = unsafe { text(value, value_len) };
        disabled_will_change(h, id, name);
        form_state_will_change(h, id, h.dom.node(id).parent, Some((name, Some(value))));
        h.restyle(id, |r, d| r.attribute_will_change(d, id, name));
        let slotted = h.slotted_by_attribute(id, name);
        h.dom.set_attribute(id, name, value);
        h.sheet_attribute_changed(id, name);
        h.restyle(id, |r, dom| r.attribute_changed(dom, id, name));
        h.slots_changed(id, name, slotted);
        h.frame_op(id, FrameOp::AttrChanged(id, name.to_string()));
        h.mirror_touch(id);
        h.attribute_written(name);
    }
}

#[unsafe(no_mangle)]
extern "C" fn mrt_dom_remove_attr(h: *mut c_void, id: u32, name: *const c_char, name_len: usize) {
    let h = unsafe { host(h) };
    if h.dom.node(id).kind == Kind::Element {
        let name = unsafe { text(name, name_len) };
        disabled_will_change(h, id, name);
        form_state_will_change(h, id, h.dom.node(id).parent, Some((name, None)));
        h.restyle(id, |r, d| r.attribute_will_change(d, id, name));
        let slotted = h.slotted_by_attribute(id, name);
        h.dom.remove_attribute(id, name);
        h.sheet_attribute_changed(id, name);
        h.restyle(id, |r, dom| r.attribute_changed(dom, id, name));
        h.slots_changed(id, name, slotted);
        h.frame_op(id, FrameOp::AttrChanged(id, name.to_string()));
        h.mirror_touch(id);
        h.attribute_written(name);
    }
}

/// Before the `disabled` attribute of `id` changes: the old state bits of the elements whose
/// `:enabled`/`:disabled` follow it (the element, and for a fieldset or optgroup the elements below),
/// so the restyle compares states as Gecko's ElementStateChanged does.
fn disabled_will_change(h: &mut Host, id: NodeId, local: &str) {
    if local != "disabled" || h.dom.node(id).ns != mrt_style::mrt_dom::NS_HTML {
        return;
    }
    let mut affected = vec![id];
    if matches!(h.dom.tag(id), "fieldset" | "optgroup") {
        // (a shadow tree's elements are not in the fieldset's tree: shadow_including_descendants
        // gives them too, and their state does not change, which the comparison finds)
        affected.extend(h.dom.shadow_including_descendants(id).into_iter().skip(1).filter(|&d| h.dom.disabled_state(d).is_some()));
    }
    for e in affected {
        // (an option's state can cost a walk of its select, and is often recorded already)
        if !h.restyle_log(e).is_some_and(|r| r.wants_state(e)) {
            continue;
        }
        let bits = element_state_bits(&h.dom, e);
        h.restyle(e, |r, _| r.state_will_change(e, bits));
    }
}

/// Before a change that can alter form controls' selector states (`Dom::form_state_dependents`:
/// `node` inserted under or removed from `parent`, its text or, with `attr`, an attribute of it):
/// the old state bits of the elements whose states may follow it, so the restyle compares states as
/// Gecko's ElementStateChanged does.
fn form_state_will_change(h: &mut Host, node: NodeId, parent: NodeId, attr: Option<(&str, Option<&str>)>) {
    if valid(h, node) {
        record_form_states(h, node, parent, attr, NONE, 0);
    }
}

/// Gives the restyle log the state bits, with those of `flip` flipped, of the elements but `except`
/// whose form states follow a change (`Dom::form_state_dependents`).
///
/// Only the first state since the last flush counts, so the others are not worked out: that walks a
/// select's options, or all of a form, and a script that fills a select changes it once per option.
/// For the same reason a select's options, and the radio buttons of a name, are listed only once.
fn record_form_states(h: &mut Host, node: NodeId, parent: NodeId, attr: Option<(&str, Option<&str>)>, except: NodeId, flip: u64) {
    let wants_options = |select: NodeId| h.restyle_log(select).is_some_and(|r| r.wants_select_options(select));
    // (the log of the tree the change is in: an inserted node is not in it yet)
    let place = if parent != NONE { parent } else { node };
    let radios = std::cell::RefCell::new(Vec::new());
    let wants_radios = |root: NodeId, name: &str| {
        let wants = h.restyle_log(place).is_some_and(|r| r.wants_radios(root, name));
        if wants {
            radios.borrow_mut().push((root, name.to_string()));
        }
        wants
    };
    let dependents = h.dom.form_state_dependents(node, parent, attr, wants_options, wants_radios);
    let selects: Vec<NodeId> = dependents.iter().copied().filter(|&e| wants_options(e) && h.dom.tag(e) == "select").collect();
    for e in dependents {
        if e != except && h.restyle_log(e).is_some_and(|r| r.wants_state(e)) {
            let bits = element_state_bits(&h.dom, e) ^ flip;
            h.restyle(e, |r, _| r.state_will_change(e, bits));
        }
    }
    for select in selects {
        h.restyle(select, |r, _| r.select_options_recorded(select));
    }
    for (root, name) in radios.into_inner() {
        h.restyle(place, |r, _| r.radios_recorded(root, name));
    }
}

/// After such a change, for the parser's insertions and text, which are told once made: the old
/// states are not known, so each dependent's snapshot has every form state bit flipped, and the
/// restyle invalidates for all of them (more than Gecko, never less).
fn form_state_changed(h: &mut Host, node: NodeId, parent: NodeId) {
    record_form_states(h, node, parent, None, node, mrt_style::FORM_ELEMENT_STATE_BITS);
}

/// Sets the bits of `mask` in element `id`'s form state (`FORM_*` in mrt-dom's forms.rs) to those
/// of `bits`: bridge.js tells the arena what selectors need of a control's value, checkedness,
/// custom error or option selectedness when it changes them. The elements whose selector states
/// follow restyle.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_set_form_state(h: *mut c_void, id: u32, mask: u32, bits: u32) {
    let h = unsafe { host(h) };
    if !valid(h, id) || h.dom.node(id).kind != Kind::Element {
        return;
    }
    // (the viewer's copy is given a custom error's message, which can change while the bits do not)
    if (h.dom.form_state(id) | bits) & mask & mrt_style::mrt_dom::FORM_CUSTOM_ERROR != 0 {
        h.mirror_touch(id);
    }
    if h.dom.form_state(id) & mask == bits & mask {
        return;
    }
    // (a dialog that bridge.js lists as open: no selector follows it)
    if mask == FORM_OPEN_DIALOG {
        h.dom.set_form_state(id, mask, bits);
        return;
    }
    // (a popover or dialog shown or hidden, which the viewer shows too. With a modal dialog follow the
    // inertness of the root and which of the document's modal dialogs is the topmost)
    if mask & !(FORM_POPOVER_OPEN | FORM_MODAL | FORM_SHOWN) == 0 {
        let mut affected = vec![id];
        if (h.dom.form_state(id) ^ bits) & mask & FORM_MODAL != 0 {
            let doc = h.dom.node_document(id);
            affected.extend(h.dom.children(doc).filter(|&n| h.dom.node(n).kind == Kind::Element));
            affected.extend(h.dom.shown_elements.iter().copied().filter(|&e| e != id && h.dom.form_state(e) & FORM_MODAL != 0 && h.dom.node_document(e) == doc));
        }
        for e in affected {
            let old = element_state_bits(&h.dom, e);
            h.restyle(e, |r, _| r.state_will_change(e, old));
        }
        h.dom.set_form_state(id, mask, bits);
        h.changed();
        h.form_state_changes += 1;
        h.mirror_touch(id);
        return;
    }
    form_state_will_change(h, id, h.dom.node(id).parent, Some(("", None)));
    let was_control = h.dom.is_custom_control(id);
    h.dom.set_form_state(id, mask, bits);
    h.changed();
    // (an element that becomes a custom control joins its form's elements, as if it were inserted)
    if h.dom.is_custom_control(id) == was_control {
        h.form_state_changes += 1;
    }
    // (the viewer's copy is told a custom control's validity)
    if h.dom.is_custom_control(id) {
        h.mirror_touch(id);
    }
}

/// An event is about to be dispatched along the `n` nodes of `ids`: a displayed text control among them
/// has an editor from now on (`FORM_TEXT_EDITOR`), as Gecko's `GetEventTargetParent` makes one. The
/// caller leaves out the mouse events that make none. No selector or layout follows the bit.
///
/// Layout is brought up to date only for a control that has no frame in the last one: Firefox lays out
/// at each refresh, the runtime when something asks, so a control shown long ago may have no frame yet.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_event_reaches(h: *mut c_void, ids: *const u32, n: usize) {
    let h = unsafe { host(h) };
    for &id in unsafe { std::slice::from_raw_parts(ids, n) } {
        if !valid(h, id) || !h.dom.is_text_control(id) || h.dom.form_state(id) & FORM_TEXT_EDITOR != 0 {
            continue;
        }
        if h.has_frame_unflushed(id) == Some(true) || h.layout_box(id).is_some() {
            h.dom.set_form_state(id, FORM_TEXT_EDITOR, FORM_TEXT_EDITOR);
        }
    }
}

/// Whether text control `id` has an editor in use: it was given one, and is displayed (Gecko drops the
/// editor with the frame and takes it back with the next one). Without a layout to ask it counts as
/// displayed, as it was when it got the editor.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_has_text_editor(h: *mut c_void, id: u32) -> i32 {
    let h = unsafe { host(h) };
    (valid(h, id) && h.dom.form_state(id) & FORM_TEXT_EDITOR != 0 && h.has_frame_unflushed(id) != Some(false)) as i32
}

/// Gives element `id`, an input or textarea, the dirty value `value`, whose `FORM_VALUE_*` bits are `bits`.
/// The elements whose selector states follow it restyle.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_set_dirty_value(h: *mut c_void, id: u32, bits: u32, value: *const c_char, len: usize) {
    use mrt_style::mrt_dom::{FORM_VALUE_DIRTY, FORM_VALUE_EMPTY, FORM_VALUE_TYPED};
    let h = unsafe { host(h) };
    let value = unsafe { text(value, len) };
    if !valid(h, id) || h.dom.node(id).kind != Kind::Element {
        return;
    }
    let mask = FORM_VALUE_DIRTY | FORM_VALUE_EMPTY | FORM_VALUE_TYPED;
    let changed = (h.dom.form_state(id) ^ bits) & mask;
    if changed == 0 && h.dom.dirty_value(id) == Some(value) {
        return;
    }
    // Selectors see of a value only whether it is empty and whether it is a right one. Most values change
    // neither, and then nothing restyles: whether it is right is known once the control has the value.
    let same_bits = changed & !FORM_VALUE_TYPED == 0;
    let (old_bits, old_value) = (h.dom.form_state(id), h.dom.dirty_value(id).map(str::to_string));
    let was_wrong = same_bits && h.dom.value_errors(id) != 0;
    h.dom.set_form_state(id, mask, bits);
    h.dom.set_dirty_value(id, value);
    if same_bits && was_wrong == (h.dom.value_errors(id) != 0) {
        return;
    }
    // (the old states are taken from the old value)
    h.dom.set_form_state(id, mask, old_bits);
    if let Some(old) = old_value {
        h.dom.set_dirty_value(id, &old);
    }
    form_state_will_change(h, id, h.dom.node(id).parent, Some(("", None)));
    h.dom.set_form_state(id, mask, bits);
    h.dom.set_dirty_value(id, value);
    h.changed();
    h.form_state_changes += 1;
}

/// What is wrong with element `id` for its ValidityState: its `FORM_*` bits, 1 << 17 when its value is
/// missing and `Dom::value_errors`. 0 for a node that is not an element.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_validity(h: *mut c_void, id: u32) -> i32 {
    let h = unsafe { host(h) };
    if !valid(h, id) || h.dom.node(id).kind != Kind::Element {
        return 0;
    }
    (h.dom.form_state(id) | h.dom.value_errors(id)) as i32 | (h.dom.value_missing(id) as i32) << 17
}

/// The numbers of input `id`'s validation messages (`Dom::value_limits`). `out` stays valid until the
/// next call.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_value_limits(h: *mut c_void, id: u32, out: *mut *const c_char, len: *mut usize) {
    let h = unsafe { host(h) };
    let limits = if valid(h, id) { h.dom.value_limits(id) } else { String::new() };
    h.give(limits, out, len);
}

/// The `index`th dialog of document `doc` that is open but not listed (`Dom::unlisted_open_dialogs`),
/// or 0. Index 0 looks for them; the others are of that search.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_unlisted_open_dialog(h: *mut c_void, doc: u32, index: u32) -> u32 {
    let h = unsafe { host(h) };
    if index == 0 {
        h.results = if (doc as usize) < h.dom.nodes.len() { h.dom.unlisted_open_dialogs(doc) } else { Vec::new() };
    }
    h.results.get(index as usize).copied().unwrap_or(0)
}

/// Whether an open popover or an open dialog is node `root` or below it (`Dom::shown_within`).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_shown_within(h: *mut c_void, root: u32) -> i32 {
    let h = unsafe { host(h) };
    h.dom.shown_within(root) as i32
}

/// Adds `name` to the custom states of element `id` (`ElementInternals.states`, which `:state()`
/// matches), or removes it.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_set_custom_state(h: *mut c_void, id: u32, name: *const c_char, len: usize, on: i32) {
    let h = unsafe { host(h) };
    let name = unsafe { text(name, len) };
    if !valid(h, id) || h.dom.node(id).kind != Kind::Element || h.dom.custom_states(id).iter().any(|s| **s == *name) == (on != 0) {
        return;
    }
    h.restyle(id, |r, dom| r.custom_states_will_change(dom, id));
    h.dom.set_custom_state(id, name, on != 0);
    h.changed();
    h.mirror_touch(id);
    // (no list of nodes follows it)
    h.form_state_changes += 1;
}

/// The custom state at `index` of element `id`, in the order they were added; 0 past the last.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_custom_state_at(h: *mut c_void, id: u32, index: u32, out: *mut *const c_char, len: *mut usize) -> i32 {
    let h = unsafe { host(h) };
    if !valid(h, id) {
        return 0;
    }
    match h.dom.custom_states(id).get(index as usize).map(|s| s.to_string()) {
        Some(name) => {
            h.give(name, out, len);
            1
        }
        None => 0,
    }
}

/// An `<img>`'s or image input's image state for layout (mrt-dom's images.rs): `status` 0 no request, 1 loading, 2 loaded
/// with its natural size, 3 broken. bridge.js calls it whenever the element's current request changes;
/// the element is reframed, as its frame's class and size follow (nsImageFrame's NotifyNewCurrentRequest
/// and OnSizeAvailable, and the BROKEN state's reframe).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_set_image_state(h: *mut c_void, id: u32, status: u32, width: u32, height: u32) {
    let h = unsafe { host(h) };
    if !valid(h, id) || h.dom.node(id).kind != Kind::Element {
        return;
    }
    if h.dom.set_image_state(id, mrt_style::mrt_dom::ImageState::from_parts(status, width, height)) {
        h.frame_op(id, FrameOp::Reframe(id));
        h.changed();
    }
}

/// Element `id`'s form state (`FORM_*`), its constraint validation as bits for bridge.js: the
/// `FORM_*` bits, then 1 << 16 when it is a candidate for constraint validation (`willValidate`)
/// and 1 << 17 when its value is missing (`validity.valueMissing`). -1 for a node that is not an
/// element.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_form_state(h: *mut c_void, id: u32) -> i32 {
    let h = unsafe { host(h) };
    if !valid(h, id) || h.dom.node(id).kind != Kind::Element {
        return -1;
    }
    let mut out = h.dom.form_state(id) as i32;
    if h.dom.will_validate(id) {
        out |= 1 << 16;
    }
    if h.dom.value_missing(id) {
        out |= 1 << 17;
    }
    out
}

/// A form control's form owner (`Dom::form_owner`), 0 for none.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_form_owner(h: *mut c_void, id: u32) -> u32 {
    let h = unsafe { host(h) };
    if !valid(h, id) || h.dom.node(id).kind != Kind::Element {
        return 0;
    }
    match h.dom.form_owner(id) {
        mrt_style::mrt_dom::NONE => 0,
        form => form,
    }
}

/// Whether a control's form owner is not what its `form` attribute and ancestors say
/// (`Dom::has_hidden_form_owner`), or for id 0 whether that is so of any control: 1 or 0.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_has_hidden_form_owner(h: *mut c_void, id: u32) -> i32 {
    let dom = &unsafe { host(h) }.dom;
    (if id == 0 { dom.has_hidden_form_owners() } else { dom.has_hidden_form_owner(id) }) as i32
}

/// Whether a form control is disabled (`Dom::disabled_state`): 1 or 0.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_control_disabled(h: *mut c_void, id: u32) -> i32 {
    let h = unsafe { host(h) };
    (valid(h, id) && h.dom.disabled_state(id) == Some(true)) as i32
}

/// `getAttributeNS`: 1 and the value when element `id` has the attribute in namespace `ns` ("" for
/// none) with local name `local`.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_get_attr_ns(h: *mut c_void, id: u32, ns: *const c_char, ns_len: usize, local: *const c_char, local_len: usize, out: *mut *const c_char, len: *mut usize) -> i32 {
    let h = unsafe { host(h) };
    if !valid(h, id) || h.dom.node(id).kind != Kind::Element {
        return 0;
    }
    match h.dom.get_attribute_ns(id, unsafe { text(ns, ns_len) }, unsafe { text(local, local_len) }).map(str::to_string) {
        Some(v) => {
            h.give(v, out, len);
            1
        }
        None => 0,
    }
}

/// `setAttributeNS` with validated names (`has_prefix` 0 for no prefix). 0 when the arena cannot
/// number another namespace (Dom::namespace_number), and nothing changed.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_set_attr_ns(
    h: *mut c_void,
    id: u32,
    ns: *const c_char,
    ns_len: usize,
    has_prefix: i32,
    prefix: *const c_char,
    prefix_len: usize,
    local: *const c_char,
    local_len: usize,
    value: *const c_char,
    value_len: usize,
) -> i32 {
    let h = unsafe { host(h) };
    if !valid(h, id) || h.dom.node(id).kind != Kind::Element {
        return 1;
    }
    let (ns, local) = unsafe { (text(ns, ns_len), text(local, local_len)) };
    let prefix = (has_prefix != 0).then(|| unsafe { text(prefix, prefix_len) });
    let value = unsafe { text(value, value_len) };
    if ns.is_empty() {
        disabled_will_change(h, id, local);
        form_state_will_change(h, id, h.dom.node(id).parent, Some((local, Some(value))));
    }
    h.restyle(id, |r, d| r.attribute_will_change(d, id, local));
    let slotted = h.slotted_by_attribute(id, local);
    if !h.dom.set_attribute_ns(id, ns, prefix, local, value) {
        return 0;
    }
    if ns.is_empty() {
        h.sheet_attribute_changed(id, local);
        h.frame_op(id, FrameOp::AttrChanged(id, local.to_string()));
    }
    h.restyle(id, |r, dom| r.attribute_changed(dom, id, local));
    h.slots_changed(id, local, slotted);
    h.mirror_touch(id);
    h.attribute_written(local);
    1
}

/// `removeAttributeNS`: 1 when there was such an attribute.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_remove_attr_ns(h: *mut c_void, id: u32, ns: *const c_char, ns_len: usize, local: *const c_char, local_len: usize) -> i32 {
    let h = unsafe { host(h) };
    if !valid(h, id) || h.dom.node(id).kind != Kind::Element {
        return 0;
    }
    let (ns, local) = unsafe { (text(ns, ns_len), text(local, local_len)) };
    if h.dom.get_attribute_ns(id, ns, local).is_none() {
        return 0;
    }
    if ns.is_empty() {
        disabled_will_change(h, id, local);
        form_state_will_change(h, id, h.dom.node(id).parent, Some((local, None)));
    }
    h.restyle(id, |r, d| r.attribute_will_change(d, id, local));
    let slotted = h.slotted_by_attribute(id, local);
    h.dom.remove_attribute_ns(id, ns, local);
    if ns.is_empty() {
        h.sheet_attribute_changed(id, local);
        h.frame_op(id, FrameOp::AttrChanged(id, local.to_string()));
    }
    h.restyle(id, |r, dom| r.attribute_changed(dom, id, local));
    h.slots_changed(id, local, slotted);
    h.mirror_touch(id);
    h.attribute_written(local);
    1
}

/// A part of the attribute at `index` of element `id`'s list: `part` 0 its namespace, 1 its prefix,
/// 2 its local name, 3 its value. 1 and the string, or 0 when the part is null (no namespace, no
/// prefix) or there is no such attribute (then `mrt_dom_attr_count` is the length).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_attr_part(h: *mut c_void, id: u32, index: u32, part: i32, out: *mut *const c_char, len: *mut usize) -> i32 {
    let h = unsafe { host(h) };
    if !valid(h, id) {
        return 0;
    }
    let Some((ns, prefix, local, value)) = h.dom.attribute_at(id, index as usize) else { return 0 };
    let s = match part {
        0 if !ns.is_empty() => ns,
        1 => match prefix {
            Some(p) => p,
            None => return 0,
        },
        2 => local,
        3 => value,
        _ => return 0,
    }
    .to_string();
    h.give(s, out, len);
    1
}

/// The index in element `id`'s list of its first attribute whose qualified name is `name`, or -1.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_attr_index(h: *mut c_void, id: u32, name: *const c_char, name_len: usize) -> i32 {
    let h = unsafe { host(h) };
    if !valid(h, id) || h.dom.node(id).kind != Kind::Element {
        return -1;
    }
    let name = unsafe { text(name, name_len) };
    h.dom.attribute_names(id).iter().position(|n| n == name).map_or(-1, |i| i as i32)
}

/// Sets document `doc`'s target element (`element` 0 for none), which `:target` matches; the old
/// and new targets restyle.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_set_target(h: *mut c_void, doc: u32, element: u32) {
    let h = unsafe { host(h) };
    if !valid(h, doc) || h.dom.node(doc).kind != Kind::Document || (element != NONE && !valid(h, element)) {
        return;
    }
    let old = h.dom.target_element(doc);
    if old == element {
        return;
    }
    for e in [old, element] {
        if e != NONE {
            let bits = element_state_bits(&h.dom, e);
            h.restyle(e, |r, _| r.state_will_change(e, bits));
        }
    }
    h.dom.set_target_element(doc, element);
    h.changed();
}

/// The first element in tree order whose `id` is `s` (a walk: Firefox keeps an id table).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_get_element_by_id(h: *mut c_void, root: u32, s: *const c_char, len: usize) -> u32 {
    let h = unsafe { host(h) };
    let want = unsafe { text(s, len) };
    if want.is_empty() || !valid(h, root) {
        return NONE;
    }
    let dom = &h.dom;
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if dom.node(id).kind == Kind::Element && dom.get_attribute_ns(id, "", "id") == Some(want) {
            return id;
        }
        let first = stack.len();
        stack.extend(dom.children(id));
        stack[first..].reverse();
    }
    NONE
}

#[unsafe(no_mangle)]
extern "C" fn mrt_dom_query(h: *mut c_void, root: u32, sel: *const c_char, len: usize, max: u32) -> i32 {
    let h = unsafe { host(h) };
    let dom = std::mem::take(&mut h.dom);
    let (dom, result) = query_selector(dom, root, unsafe { text(sel, len) }, max as usize);
    h.dom = dom;
    match result {
        Some(ids) => {
            h.results = ids;
            h.results.len() as i32
        }
        None => -1,
    }
}

/// The options of select `id`: with `index` -1 all of them into the result list, read with
/// `mrt_dom_result`, and their number; with -2 only their number; else the id of the option at
/// `index`, 0 for none. (An element that is not a select has none.)
///
/// With `index` -3 or -4 `id` is an option: its index in its select, 0 without one; or 1 when it is
/// selected (`Dom::option_selectedness`), else 0.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_select_options(h: *mut c_void, id: u32, index: i32) -> u32 {
    let h = unsafe { host(h) };
    if !valid(h, id) {
        return 0;
    }
    match index {
        -1 => {
            h.results = h.dom.select_options(id);
            h.results.len() as u32
        }
        -2 => h.dom.options_from(id, id).count() as u32,
        -3 => h.dom.option_index(id) as u32,
        -4 => h.dom.option_selectedness(id) as u32,
        _ => usize::try_from(index).ok().and_then(|i| h.dom.options_from(id, id).nth(i)).unwrap_or(NONE),
    }
}

/// Whether an element's directionality is right to left (`Dom::is_rtl`); `value` is that of a control
/// whose value gives its automatic direction.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_is_rtl(h: *mut c_void, id: u32, value: *const c_char, len: usize) -> i32 {
    let h = unsafe { host(h) };
    (valid(h, id) && h.dom.is_rtl(id, Some(unsafe { text(value, len) }), &mrt_layout::FirstStrongIsRTL)) as i32
}

/// The text a textarea with wrap=hard submits for its value `s` when its cols is `cols`
/// (`HardWrapString`). `out` stays valid until the next call.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_hard_wrap(s: *const c_char, s_len: usize, cols: u32, out: *mut *const c_char, len: *mut usize) {
    thread_local!(static WRAPPED: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) });
    let wrapped = mrt_layout::HardWrapString(unsafe { text(s, s_len) }, cols);
    WRAPPED.with_borrow_mut(|kept| {
        *kept = wrapped;
        unsafe {
            *out = kept.as_ptr() as *const c_char;
            *len = kept.len();
        }
    });
}

/// Whether `v` is a valid value of an input of type `t` (mrt_dom's `input_value_is_valid`).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_input_value_is_valid(t: *const c_char, t_len: usize, v: *const c_char, v_len: usize) -> i32 {
    unsafe { mrt_style::mrt_dom::input_value_is_valid(text(t, t_len), text(v, v_len)) as i32 }
}

/// The value of a decimal digit of any script: the digits of each are ten characters in a row.
fn digit_value(c: char) -> Option<u32> {
    use mrt_layout::{GeneralCategory, UnicodeProperties};
    let is_digit = |c: u32| UnicodeProperties::CharType(c) == GeneralCategory::Decimal_Number;
    let mut first = c as u32;
    if !is_digit(first) {
        return None;
    }
    while is_digit(first - 1) {
        first -= 1;
    }
    Some((c as u32 - first) % 10)
}

/// The value input `id` has from its value attribute (`Dom::default_input_value`; a color's here). 0 for a
/// number that only its language can read: then the caller asks again with `sample`, 1.5 as a language
/// writes it (`local_number`), and 0 says that this language cannot either. `sample` is null at first.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_default_input_value(h: *mut c_void, id: u32, sample: *const c_char, sample_len: usize, out: *mut *const c_char, len: *mut usize) -> i32 {
    let h = unsafe { host(h) };
    if !valid(h, id) || h.dom.node(id).kind != Kind::Element {
        return 0;
    }
    let viewport = color_viewport(h, id, true);
    let attribute = |name| h.dom.get_attribute(id, name);
    let value = if !sample.is_null() {
        mrt_style::mrt_dom::local_number(attribute("value").unwrap_or(""), unsafe { text(sample, sample_len) }, &digit_value)
    } else if attribute("type").is_some_and(|t| t.eq_ignore_ascii_case("color")) {
        let display_p3 = attribute("colorspace").is_some_and(|c| c.eq_ignore_ascii_case("display-p3"));
        Some(color_value(h, id, attribute("alpha").is_some(), display_p3, true, viewport, attribute("value").unwrap_or("")))
    } else {
        h.dom.default_input_value(id)
    };
    let Some(value) = value else { return 0 };
    h.give(value, out, len);
    1
}

/// The language `nth` of those a number input reads numbers in (`Dom::number_languages`; it writes them in
/// the first): 0 when there are no more. `out` stays valid until the next call.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_number_language(h: *mut c_void, id: u32, nth: u32, out: *mut *const c_char, len: *mut usize) -> i32 {
    let h = unsafe { host(h) };
    let language = valid(h, id).then(|| h.dom.number_languages(id).nth(nth as usize)).flatten();
    let Some(language) = language.map(|l| l.into_owned()) else { return 0 };
    h.give(language, out, len);
    1
}

/// The viewport that `color_value` takes for input `id`: its node document's, (0, 0) for one without a
/// window or a hidden frame's. For the `default` value, the one that was computed with, if it matters. A
/// document whose first size is not known yet is flushed: Gecko has done that when it loaded the document.
fn color_viewport(h: &mut Host, id: NodeId, default: bool) -> (i32, i32) {
    let kept = h.dom.color_viewport(id);
    if default && kept != Some(None) {
        return kept.flatten().unwrap_or((0, 0));
    }
    let doc = h.dom.node_document(id);
    if h.dom.document_viewport(doc).is_none() {
        h.viewport_of(doc);
    }
    h.dom.document_viewport(doc).unwrap_or((0, 0))
}

/// The value of the `<input type=color>` `id` for the string `value` (`cssom::color_well_value`), with
/// `viewport` from `color_viewport`. The colors are those of its node document: as it is now, or, for the
/// input's `default` value, as it was when that was computed (`Dom::keep_color_scheme`).
fn color_value(h: &Host, id: NodeId, alpha: bool, display_p3: bool, default: bool, (width, height): (i32, i32), value: &str) -> String {
    let doc = h.dom.node_document(id);
    let scheme = match default {
        true if h.dom.form_state(id) & mrt_style::mrt_dom::FORM_COLOR_DARK != 0 => PrefersColorScheme::Dark,
        true => PrefersColorScheme::Light,
        false => mrt_style::document_color_scheme(&h.dom, doc, h.preferred_color_scheme(doc)),
    };
    mrt_style::cssom::color_well_value(value, alpha, display_p3, (width as f32, height as f32), scheme)
}

/// `color_value` for bridge.js: `flags` 1 for an `alpha` attribute, 2 for colorspace=display-p3, 4 for the
/// default value.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_color_value(h: *mut c_void, id: u32, flags: i32, value: *const c_char, value_len: usize, out: *mut *const c_char, out_len: *mut usize) {
    let h = unsafe { host(h) };
    let viewport = color_viewport(h, id, flags & 4 != 0);
    let color = color_value(h, id, flags & 1 != 0, flags & 2 != 0, flags & 4 != 0, viewport, unsafe { text(value, value_len) });
    h.give(color, out, out_len);
}

/// The default value of the input `id` is computed again, for a form reset (`Dom::keep_color_scheme`).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_keep_color_scheme(h: *mut c_void, id: u32) {
    let h = unsafe { host(h) };
    if valid(h, id) {
        h.dom.keep_color_scheme(id);
    }
}

/// `matches` (closest 0: `id` or 0) and `closest` (1: the nearest inclusive ancestor matching, or 0);
/// -1 for a selector that does not parse.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_match(h: *mut c_void, id: u32, sel: *const c_char, len: usize, closest: i32) -> i64 {
    let h = unsafe { host(h) };
    let dom = std::mem::take(&mut h.dom);
    let (dom, result) = match_selector(dom, id, unsafe { text(sel, len) }, closest != 0);
    h.dom = dom;
    result.map_or(-1, |n| n as i64)
}

/// The viewer copy's marks (Host::take_mirror_dirty) into the result list, read with `mrt_dom_result`:
/// how many, or -1 after an overflow (the copy is walked whole).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_mirror_take(h: *mut c_void) -> i32 {
    let h = unsafe { host(h) };
    match h.take_mirror_dirty() {
        Some(ids) => {
            h.results = ids;
            h.results.len() as i32
        }
        None => -1,
    }
}

#[unsafe(no_mangle)]
extern "C" fn mrt_dom_result(h: *mut c_void, i: u32) -> u32 {
    let h = unsafe { host(h) };
    h.results.get(i as usize).copied().unwrap_or(NONE)
}

#[unsafe(no_mangle)]
extern "C" fn mrt_dom_box(h: *mut c_void, id: u32, out: *mut f64) -> i32 {
    let h = unsafe { host(h) };
    match h.layout_box(id) {
        Some(b) => {
            unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), out, 4) };
            1
        }
        None => 0,
    }
}

/// An element's offset parent (the return value, 0 for none) and its offsetLeft, offsetTop,
/// offsetWidth and offsetHeight in `out` (zeros without a frame): Element::GetOffsetRect.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_offset_rect(h: *mut c_void, id: u32, out: *mut i32) -> u32 {
    let h = unsafe { host(h) };
    let (parent, rect) = h.offset_rect(id).unwrap_or((NONE, [0; 4]));
    unsafe { std::ptr::copy_nonoverlapping(rect.as_ptr(), out, 4) };
    if parent == NONE { 0 } else { parent }
}

/// What a ResizeObserver reads of each of the `n` elements in `ids` (Host::resize_observer_boxes): 11
/// numbers each into `out`.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_resize_boxes(h: *mut c_void, ids: *const u32, n: usize, flush: bool, out: *mut f64) {
    let h = unsafe { host(h) };
    let nodes = unsafe { std::slice::from_raw_parts(ids, n) };
    for (i, b) in h.resize_observer_boxes(nodes, flush).iter().enumerate() {
        unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), out.add(i * 11), 11) };
    }
}

/// IntersectionObserver's geometry (see Host::intersections): `margins` holds the rootMargin and
/// then the scrollMargin, each side as a value and 1 for a percentage (16 numbers); 14 numbers out per
/// target.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_intersections(h: *mut c_void, owner: u32, root: u32, margins: *const f64, ids: *const u32, n: usize, out: *mut f64) {
    let h = unsafe { host(h) };
    let m = unsafe { std::slice::from_raw_parts(margins, 16) };
    let margin = |at: usize| -> IntersectionMargin { std::array::from_fn(|k| (m[at + 2 * k] as f32, m[at + 2 * k + 1] != 0.0)) };
    let nodes = unsafe { std::slice::from_raw_parts(ids, n) };
    for (i, b) in h.intersections(owner, root, &margin(0), &margin(8), nodes).iter().enumerate() {
        unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), out.add(i * 14), 14) };
    }
}

/// `elementFromPoint` and `elementsFromPoint` of `root` (Host::nodes_from_point): the number of
/// elements, the first `cap` of them written to `out`.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_nodes_from_point(h: *mut c_void, root: u32, x: f32, y: f32, multiple: i32, out: *mut u32, cap: usize) -> usize {
    let h = unsafe { host(h) };
    let nodes = h.nodes_from_point(root, x, y, multiple != 0);
    let n = nodes.len().min(cap);
    unsafe { std::ptr::copy_nonoverlapping(nodes.as_ptr(), out, n) };
    nodes.len()
}

/// `innerText` of element `id` (Host::inner_text).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_inner_text(h: *mut c_void, id: u32, out: *mut *const c_char, len: *mut usize) {
    let h = unsafe { host(h) };
    let s = if valid(h, id) { h.inner_text(id) } else { String::new() };
    h.give(s, out, len);
}

/// An element's client area and scroll size (see `boxes`): 0 when it has no frame.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_client_scroll(h: *mut c_void, id: u32, out: *mut f64) -> i32 {
    let h = unsafe { host(h) };
    match h.layout_box(id) {
        Some(b) => {
            unsafe { std::ptr::copy_nonoverlapping(b[4..].as_ptr(), out, 4) };
            1
        }
        None => 0,
    }
}

/// The text of every stylesheet a page linked, by URL, shared by the pages of the process, as
/// Gecko's SharedStyleSheetCache shares complete sheets. Not page state (SPEC decision 13): it can be
/// fetched again; it is outside the arena and counted apart (`linked_sheets_bytes`).
static LINKED_SHEETS: LazyLock<Mutex<HashMap<String, Arc<str>>>> = LazyLock::new(Default::default);

/// What the page's thread spent waiting on its layout threads and on the bridge since the last
/// `take_task_times`: realsite's MRT_LOOP_TRACE prints it for each long task (task 9caa0). The flush
/// phases are measured on the layout thread, the rest on the page's.
#[derive(Default, Clone, Copy)]
pub struct TaskTimes {
    /// layout flushes and their round trips
    pub flushes: usize,
    pub flush_ms: f64,
    /// of those, restyling (removals, rule tables, style resolution), frame changes and reflow
    pub style_ms: f64,
    pub construct_ms: f64,
    pub reflow_ms: f64,
    /// and around them: attaching the DOM, reading every box, and the restyle state given back
    pub attach_ms: f64,
    pub boxes_ms: f64,
    pub state_ms: f64,
    /// the other layout-thread requests (computed values, offsets, observers, hit tests, innerText)
    pub reads: usize,
    pub read_ms: f64,
    /// bridge requests and their round trips
    pub bridge: usize,
    pub bridge_ms: f64,
}

/// Marks kept for the viewer's copy before one whole walk is cheaper (see `Host::mirror_dirty`).
const MIRROR_DIRTY_MAX: usize = 50_000;

static TASK_TIMES: Mutex<TaskTimes> = Mutex::new(TaskTimes { flushes: 0, flush_ms: 0.0, style_ms: 0.0, construct_ms: 0.0, reflow_ms: 0.0, attach_ms: 0.0, boxes_ms: 0.0, state_ms: 0.0, reads: 0, read_ms: 0.0, bridge: 0, bridge_ms: 0.0 });

/// The `TaskTimes` summed since the last call, which starts them again.
pub fn take_task_times() -> TaskTimes {
    std::mem::take(&mut *TASK_TIMES.lock().unwrap())
}

fn add_task_times(f: impl FnOnce(&mut TaskTimes)) {
    f(&mut TASK_TIMES.lock().unwrap());
}

/// The bytes of text in the linked-sheet cache, and the number of sheets.
pub fn linked_sheets_bytes() -> (usize, usize) {
    let cache = LINKED_SHEETS.lock().unwrap();
    (cache.values().map(|s| s.len()).sum(), cache.len())
}

/// A stylesheet `<link>`'s load ended: with the sheet's URL and text, its sheet (from the cache, the
/// same text shared), or with no text if the load failed; without, it has none.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_link_sheet(h: *mut c_void, id: u32, url: *const c_char, url_len: usize, css: *const c_char, css_len: usize, loaded: i32) {
    let h = unsafe { host(h) };
    if loaded != 0 {
        let (url, css) = (unsafe { text(url, url_len) }, unsafe { text(css, css_len) });
        let mut cache = LINKED_SHEETS.lock().unwrap();
        let sheet = match cache.get(url) {
            // (a failed load: the text another page has for the URL stays)
            _ if css.is_empty() => Arc::from(""),
            Some(s) if &**s == css => s.clone(),
            _ => {
                let s: Arc<str> = Arc::from(css);
                cache.insert(url.to_string(), s.clone());
                s
            }
        };
        h.link_sheets.insert(id, sheet);
        h.dom.bases.links.insert(id, url.into());
    } else {
        h.link_sheets.remove(&id);
        h.dom.bases.links.remove(&id);
    }
    // (a load makes a new sheet; what script did to the old one goes)
    h.sheet_replaced(id);
    // (the next style build sees that its sheets changed: StyleDom::attach_dom)
    h.changed();
}

#[unsafe(no_mangle)]
extern "C" fn mrt_console(h: *mut c_void, s: *const c_char, len: usize) {
    let h = unsafe { host(h) };
    let line = unsafe { text(s, len) }.to_string();
    if h.echo_console {
        eprintln!("console: {line}");
    }
    h.console.push(line);
}

#[unsafe(no_mangle)]
extern "C" fn mrt_bridge(h: *mut c_void, req: *const c_char, len: usize, checkpoint: bool, out: *mut *const c_char, out_len: *mut usize) -> i32 {
    let h = unsafe { host(h) };
    if !h.bridge {
        return 0;
    }
    let req = unsafe { text(req, len) };
    // The ordinary bridge remains separate from the checkpoint capability, even while a
    // checkpoint is in progress. The driver reads a single JSON request per line.
    let key_op = (req.contains("checkpointKeys") || req.contains('\\')) &&
        req.find('{').and_then(|start| serde_json::from_str::<serde_json::Value>(&req[start..]).ok())
            .is_some_and(|value| value["op"] == "checkpointKeys");
    if req.contains(['\r', '\n']) || key_op != checkpoint || (checkpoint && !h.checkpoint_services) {
        h.give(r#"{"err":"invalid bridge request or insufficient access"}"#.to_owned(), out, out_len);
        return 1;
    }
    let reply = h.bridge_request(req);
    h.give(reply, out, out_len);
    1
}

#[unsafe(no_mangle)]
extern "C" fn mrt_checkpoint_services_allowed(h: *mut c_void) -> i32 {
    i32::from(unsafe { host(h) }.checkpoint_services)
}

/// (task c9ec5) The debugger global's checkpointGraphOut: keep the `len` bytes at `data`, the graph
/// section capture.js encoded, for the save to take.
#[unsafe(no_mangle)]
extern "C" fn mrt_checkpoint_graph_out(h: *mut c_void, data: *const u8, len: usize) {
    let bytes = if len == 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(data, len) }.to_vec() };
    unsafe { host(h) }.checkpoint_graph = Some(bytes);
}

/// (task ecc1f) The debugger global's checkpointHeapImage: keep the `len` bytes at `data`, the heap
/// image the engine wrote, for the save to take.
#[unsafe(no_mangle)]
extern "C" fn mrt_checkpoint_heap_out(h: *mut c_void, data: *const u8, len: usize) {
    let bytes = if len == 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(data, len) }.to_vec() };
    unsafe { host(h) }.checkpoint_heap = Some(bytes);
}

/// What this thread waited for the bridge lately, for the `bridge-slow` line (BridgeWaits::add).
struct BridgeWaits {
    since: std::time::Instant,
    total_ms: f64,
    /// by kind ("fetch", "idb-result"): the requests and their time, ms
    kinds: std::collections::BTreeMap<String, (u32, f64)>,
    /// the longest one: its time, kind and URL (without its query)
    longest: (f64, String, String),
}

/// The waits that make a `bridge-slow` line, ms, when they come within BRIDGE_SLOW_SPAN
const BRIDGE_SLOW_MS: f64 = 1000.0;
const BRIDGE_SLOW_SPAN: std::time::Duration = std::time::Duration::from_secs(5);
/// A `wait` is the idle page's sleep, at most this long; only what is over it held the page up
const IDLE_WAIT_MS: f64 = 250.0;

impl BridgeWaits {
    fn new(since: std::time::Instant) -> Self {
        Self { since, total_ms: 0.0, kinds: Default::default(), longest: (0.0, String::new(), String::new()) }
    }

    /// Counts one request of this thread, sent at `sent` and answered after `ms`; the line to log once
    /// the thread's waits reach BRIDGE_SLOW_MS within BRIDGE_SLOW_SPAN, one long or many short ones
    /// (task e680d). Timers, input and IndexedDB events stand still during them, and the page clock
    /// leaves them out, so the page itself cannot tell what held it up. `job`: the request's marker.
    fn add(&mut self, job: Option<&str>, req: &str, sent: std::time::Instant, ms: f64) -> Option<String> {
        let kind = job.unwrap_or_else(|| req.strip_prefix(r#"{"op":""#).and_then(|r| r.split('"').next()).unwrap_or("other"));
        // (a `step` waits for the other runtimes' turns, on the merged clock)
        let ms = match kind { "step" => return None, "wait" => ms - IDLE_WAIT_MS, _ => ms };
        if sent.duration_since(self.since) > BRIDGE_SLOW_SPAN {
            *self = Self::new(sent);
        }
        if ms <= 0.0 {
            return None;
        }
        self.total_ms += ms;
        // (a live job's calls are marked by the call alone)
        let kind = if matches!(kind, "start" | "body" | "poll" | "cancel") { format!("fetch-{kind}") } else { kind.to_string() };
        let of_kind = self.kinds.entry(kind.clone()).or_default();
        *of_kind = (of_kind.0 + 1, of_kind.1 + ms);
        if ms > self.longest.0 {
            // (parsed only for a wait worth naming: most requests take under a millisecond)
            let url = if ms < 100.0 { String::new() } else {
                serde_json::from_str::<serde_json::Value>(req).ok()
                    .and_then(|r| ::url::Url::parse(r["url"].as_str()?).ok())
                    .filter(|u| u.has_host())
                    .map(|u| format!(" {}{}", u.origin().ascii_serialization(), u.path()).chars().take(200).collect())
                    .unwrap_or_default()
            };
            self.longest = (ms, kind, url);
        }
        if self.total_ms < BRIDGE_SLOW_MS {
            return None;
        }
        let mut kinds: Vec<_> = self.kinds.iter().collect();
        kinds.sort_by(|a, b| b.1.1.total_cmp(&a.1.1));
        let kinds = kinds.iter().take(5).map(|(k, (n, ms))| format!("{k} {ms:.0} ms in {n}")).collect::<Vec<_>>().join(", ");
        let line = format!("waited {:.0} ms of {:.0} ms: {kinds}; longest {} {:.0} ms{}", self.total_ms,
            sent.duration_since(self.since).as_secs_f64() * 1000.0 + ms, self.longest.1, self.longest.0, self.longest.2);
        *self = Self::new(std::time::Instant::now());
        Some(line)
    }
}

thread_local! {
    static BRIDGE_WAITS: std::cell::RefCell<BridgeWaits> = std::cell::RefCell::new(BridgeWaits::new(std::time::Instant::now()));
}

/// The connection `env` is asked on (MRT_DIRECT_ENV, task 3ff29), one for the runtime's windows and
/// workers (each worker has a host of its own).
struct EnvChannel {
    /// whether the launcher's one-time startup grant MRT_ENV_GRANT was tried
    tried: bool,
    /// the connection it made, closed when the bridge drops its API processes
    connection: Option<crate::direct_fetch::FetchChannel>,
    /// the replies' reports for the launcher, sent with the runtime's next request to it from any
    /// host (the host that asked may make no other)
    reports: Vec<String>,
}

static ENV_CHANNEL: std::sync::Mutex<EnvChannel> =
    std::sync::Mutex::new(EnvChannel { tried: false, connection: None, reports: Vec::new() });

/// The largest WebGL batch the direct channel takes, as JSON text: below the viewer's 8 MiB limit
/// on the batch it journals (Python's JSON of it is a little longer)
const GL_DIRECT_LIMIT: usize = 7 << 20;
/// Queued reports, WebGL batches included, are sent to the launcher before they pass this size
const GL_REPORT_BYTES: usize = 8 << 20;

impl Host {
    /// One request to the driver and its reply (one JSON line each way: the request has no raw
    /// newline, JSON escapes them): the bridge's channel, for bridge.js and for realsite's own requests
    /// (the steps of a merged event loop, DESIGN "Cross-origin frames in runtimes of their own").
    /// The standalone viewer sends marked live fetch and image jobs over a separate private channel,
    /// and a window's document.cookie (MRT_DIRECT_COOKIE, task ba430), Web Crypto operations
    /// (MRT_DIRECT_CRYPTO, task 4ea38), WebSocket calls (MRT_DIRECT_WS, task 8b043), a window's
    /// localStorage (MRT_DIRECT_STORAGE, task fe183), IndexedDB calls (MRT_DIRECT_IDB, task 9a797)
    /// and permissions calls (navigator.permissions, Notification's permission, geolocation's
    /// answer and navigator.storage: MRT_DIRECT_PERMISSIONS, task 6a3e0).
    pub fn bridge_request(&mut self, req: &str) -> String {
        let t = std::time::Instant::now();
        let marker = req.strip_prefix('!').and_then(|req| req.split_once(':'))
            .and_then(|(header, req)| {
                let (operation, document) = header.split_once('/')?;
                Some((operation, document.parse::<u32>().ok()?, req))
            });
        let (job, document, req) = marker.map_or((None, 0, req), |(op, doc, req)| (Some(op), doc, req));
        static DIRECT: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var("MRT_DIRECT_FETCH").as_deref() == Ok("1"));
        static TRACE: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var("MRT_FETCH_TRACE").as_deref() == Ok("1"));
        if job == Some("close") {
            self.fetch_channels.remove(&document);
            return r#"{"ok":null}"#.into();
        }
        self.bridge_calls += 1;
        // A WebGL batch goes direct only in the pilot, and only below the viewer's batch limit
        // (http_viewer.py MAX_GL, 8 MiB of its JSON): a larger one keeps the launcher's route and error.
        static DIRECT_WEBGL: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var("MRT_DIRECT_WEBGL").as_deref() == Ok("1"));
        let webgl = job == Some("webgl");
        let env = job == Some("env");
        static DIRECT_COOKIE: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var("MRT_DIRECT_COOKIE").as_deref() == Ok("1"));
        static DIRECT_CRYPTO: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var("MRT_DIRECT_CRYPTO").as_deref() == Ok("1"));
        static DIRECT_WS: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var("MRT_DIRECT_WS").as_deref() == Ok("1"));
        let cookie = job.is_some_and(|job| job.starts_with("cookie-"));
        let crypto = job.is_some_and(|job| job.starts_with("crypto-"));
        let ws = job.is_some_and(|job| job.starts_with("ws-"));
        static DIRECT_STORAGE: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var("MRT_DIRECT_STORAGE").as_deref() == Ok("1"));
        let storage = job.is_some_and(|job| job.starts_with("storage-"));
        static DIRECT_IDB: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var("MRT_DIRECT_IDB").as_deref() == Ok("1"));
        let idb = job.is_some_and(|job| job.starts_with("idb-"));
        static DIRECT_PERMISSIONS: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var("MRT_DIRECT_PERMISSIONS").as_deref() == Ok("1"));
        let permissions = job.is_some_and(|job| job.starts_with("permissions-"));
        let mut direct = job.is_some() && !env && *DIRECT && (!webgl || (*DIRECT_WEBGL && req.len() <= GL_DIRECT_LIMIT))
            && (!cookie || *DIRECT_COOKIE) && (!crypto || *DIRECT_CRYPTO) && (!ws || *DIRECT_WS) && (!storage || *DIRECT_STORAGE) && (!idb || *DIRECT_IDB)
            && (!permissions || *DIRECT_PERMISSIONS);
        let image_job = job.is_some_and(|job| job.starts_with("image-"));
        let reply = if env {
            self.environment(req)
        } else if direct && webgl {
            self.direct_webgl(document, req)
        } else if direct {
            if self.fetch_reports.len() >= 64 {
                let _ = Self::driver_request(r#"{"op":"directFetchReports"}"#, &mut self.fetch_reports, &mut self.direct_job_calls);
            }
            let result = (|| {
                use std::collections::hash_map::Entry;
                let channel = match self.fetch_channels.entry(document) {
                    Entry::Occupied(channel) => channel.into_mut(),
                    Entry::Vacant(slot) => {
                        let grant = Self::driver_request(r#"{"op":"directFetchConnect"}"#, &mut self.fetch_reports, &mut self.direct_job_calls);
                        slot.insert(crate::direct_fetch::FetchChannel::connect(&grant)?)
                    }
                };
                channel.request(req)
            })();
            match result {
                Ok((report, reply)) => {
                    self.direct_job_calls[if cookie { 2 } else if crypto { 3 } else if ws { 4 } else if storage { 5 } else if idb { 6 } else if permissions { 7 } else { usize::from(image_job) }] += 1;
                    if report.trim_end() != "null" {
                        self.fetch_reports.push(report);
                    }
                    reply
                }
                Err(_) if cookie || crypto || ws || storage || idb || permissions => {
                    // No answer: ask the launcher, whose reply (bridgeNew after a drop, or the
                    // answer) is the reference. A cookie or localStorage write that reached the API
                    // is made again, the same (a setItem of the value the item has answers true and
                    // changes nothing); a key made again replaces the first under the same ids. The API
                    // process closed the WebSockets made on the broken channel (1001); a call that
                    // reached it is made again (an open, a second connection; a send, the message
                    // twice), and so is an IndexedDB call (a request run twice in its transaction,
                    // an open made twice), which only a channel broken with its API process alive
                    // can cause. After a bridge drop the launcher answers bridgeNew, and bridge.js
                    // aborts the live transactions and opens the databases again. A permissions
                    // call only reads, but persist(), whose granted answer stores the same row again.
                    self.fetch_channels.remove(&document);
                    direct = false;
                    Self::driver_request(req, &mut self.fetch_reports, &mut self.direct_job_calls)
                }
                Err(error) => {
                    self.direct_job_calls[usize::from(image_job)] += 1;
                    // A start may already have reached the API. Reconnect for future calls.
                    self.fetch_channels.remove(&document);
                    serde_json::json!({"err": format!("direct fetch: {error}")}).to_string()
                }
            }
        } else {
            if req.starts_with(r#"{"op":"bridgeDrop""#) {
                self.fetch_channels.clear();
                ENV_CHANNEL.lock().unwrap().connection = None;
            }
            Self::driver_request(req, &mut self.fetch_reports, &mut self.direct_job_calls)
        };
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        if let Some(job) = job.filter(|_| *TRACE && !env) {
            let (api, operation) = if webgl { ("webgl", "batch") } else if let Some(call) = job.strip_prefix("cookie-") { ("cookie", call) }
                else if let Some(call) = job.strip_prefix("crypto-") { ("crypto", call) }
                else if let Some(call) = job.strip_prefix("ws-") { ("ws", call) }
                else if let Some(call) = job.strip_prefix("storage-") { ("storage", call) }
                else if let Some(call) = job.strip_prefix("idb-") { ("idb", call) }
                else if let Some(call) = job.strip_prefix("permissions-") { ("permissions", call) } else {
                job.strip_prefix("image-").map_or(("fetch", job), |call| ("image", call))
            };
            eprintln!("mrt-{api}-rtt {} {operation} {ms:.3}", if direct { "direct" } else { "driver" });
        }
        // the HTTP viewer's runtimes only: beside a bridge tab each request is a slow Marionette call
        static VIEWER: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var_os("VIEWER_HTTP").is_some());
        if *VIEWER {
            if let Some(line) = BRIDGE_WAITS.with_borrow_mut(|waits| waits.add(job, req, t, ms)) {
                let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
                eprintln!("bridge-slow {at:.3} {} {line}", std::thread::current().name().unwrap_or("page"));
            }
        }
        add_task_times(|tt| {
            tt.bridge += 1;
            tt.bridge_ms += ms;
        });
        reply.trim_end_matches('\n').to_string()
    }

    /// `env`'s reply (MRT_DIRECT_ENV pilot, task 3ff29): asked of the runtime's API process over the
    /// connection the launcher granted before the runtime started, so the first request needs no
    /// grant from the launcher; the API process puts the launcher's part (the document's CSP,
    /// navigation state, viewer capabilities) over its profile. Any failure (no grant, an expired
    /// one, a closed connection, a profile without the global's kind of context) asks the launcher,
    /// whose reply and errors are the reference. MRT_ENV_TRACE=1 writes each reply with its route and
    /// round trip in ms (a direct one includes connecting with the grant).
    fn environment(&mut self, req: &str) -> String {
        static DIRECT_ENV: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
            std::env::var("MRT_DIRECT_FETCH").as_deref() == Ok("1") && std::env::var("MRT_DIRECT_ENV").as_deref() == Ok("1")
        });
        static TRACE: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var("MRT_ENV_TRACE").as_deref() == Ok("1"));
        let t = std::time::Instant::now();
        let mut shared = ENV_CHANNEL.lock().unwrap();
        if *DIRECT_ENV && !shared.tried {
            shared.tried = true;
            shared.connection = std::env::var("MRT_ENV_GRANT").ok()
                .and_then(|grant| crate::direct_fetch::FetchChannel::connect(&grant).ok());
        }
        if let Some(connection) = shared.connection.as_mut() {
            match connection.request(req) {
                Ok((report, reply)) if reply.starts_with(r#"{"ok":"#) => {
                    if report.trim_end() != "null" {
                        shared.reports.push(report);
                    }
                    if *TRACE {
                        eprintln!("mrt-env direct {:.3} {}", t.elapsed().as_secs_f64() * 1000.0, reply.trim_end());
                    }
                    return reply;
                }
                Ok(_) => {}
                Err(_) => shared.connection = None,
            }
        }
        drop(shared);
        let reply = Self::driver_request(req, &mut self.fetch_reports, &mut self.direct_job_calls);
        if *TRACE {
            eprintln!("mrt-env driver {:.3} {}", t.elapsed().as_secs_f64() * 1000.0, reply.trim_end());
        }
        reply
    }

    /// A WebGL batch run by the document's API process over its direct channel (MRT_DIRECT_WEBGL,
    /// task f6d0a): the native answer is the page's, and the batch itself is queued for the launcher
    /// as a report, so the viewer still draws it. Reports reach the launcher at the head of the next
    /// driver request (the event loop's wait at the latest), so the viewer gets batches in the same
    /// order against the mirror's updates as on the launcher's route. As there, a process that
    /// cannot answer has lost every context of the batch; the channel is made again for the next.
    fn direct_webgl(&mut self, document: u32, req: &str) -> String {
        let pending: usize = self.fetch_reports.iter().map(String::len).sum();
        if self.fetch_reports.len() >= 64 || pending + req.len() > GL_REPORT_BYTES {
            let _ = Self::driver_request(r#"{"op":"directFetchReports"}"#, &mut self.fetch_reports, &mut self.direct_job_calls);
        }
        let result = (|| {
            use std::collections::hash_map::Entry;
            let channel = match self.fetch_channels.entry(document) {
                Entry::Occupied(channel) => channel.into_mut(),
                Entry::Vacant(slot) => {
                    let grant = Self::driver_request(r#"{"op":"directFetchConnect"}"#, &mut self.fetch_reports, &mut self.direct_job_calls);
                    slot.insert(crate::direct_fetch::FetchChannel::connect(&grant)?)
                }
            };
            channel.request(req)
        })();
        self.fetch_reports.push(format!("{{\"webgl\":{req}}}"));
        match result {
            Ok((_, reply)) if reply.starts_with(r#"{"ok":"#) => reply,
            failed => {
                if failed.is_err() {
                    self.fetch_channels.remove(&document);
                }
                let batch: serde_json::Value = serde_json::from_str(req).unwrap_or_default();
                let mut lost: Vec<i64> = batch["cmds"].as_array().into_iter().flatten().filter_map(|c| c[0].as_i64()).collect();
                lost.sort_unstable();
                lost.dedup();
                serde_json::json!({"ok": {"result": null, "outs": [], "throws": [], "lost": lost, "lastThrew": null}}).to_string()
            }
        }
    }

    /// Send the queued direct-channel reports and call counts to the launcher now: a worker's, which
    /// has no wait exchange to carry them (an env reply's report may be all it has, task 3ff29).
    pub(crate) fn flush_direct_fetch_reports(&mut self) {
        if self.direct_job_calls != [0; 8] || !self.fetch_reports.is_empty() || !ENV_CHANNEL.lock().unwrap().reports.is_empty() {
            let _ = Self::driver_request(r#"{"op":"directFetchReports"}"#, &mut self.fetch_reports, &mut self.direct_job_calls);
        }
    }

    fn driver_request(
        req: &str,
        reports: &mut Vec<String>,
        calls: &mut [usize; 8],
    ) -> String {
        use std::io::{BufRead, Write};
        reports.append(&mut ENV_CHANNEL.lock().unwrap().reports);
        let mut stdout = std::io::stdout().lock();
        let write = if *calls == [0; 8] && reports.is_empty() {
            writeln!(stdout, "{req}")
        } else {
            let prefix = req.strip_suffix('}').expect("bridge request must be a JSON object");
            let reports = std::mem::take(reports);
            let [fetch_calls, image_calls, cookie_calls, crypto_calls, ws_calls, storage_calls, idb_calls, permissions_calls] = std::mem::take(calls);
            let reports = reports.iter().map(|r| r.trim_end()).collect::<Vec<_>>().join(",");
            writeln!(stdout, "{prefix},\"directFetchCalls\":{fetch_calls},\"directImageCalls\":{image_calls},\"directCookieCalls\":{cookie_calls},\"directCryptoCalls\":{crypto_calls},\"directWsCalls\":{ws_calls},\"directStorageCalls\":{storage_calls},\"directIdbCalls\":{idb_calls},\"directPermissionsCalls\":{permissions_calls},\"directFetchReports\":[{reports}]}}")
        };
        write.and_then(|_| stdout.flush()).expect("bridge: the driver went away");
        let mut line = String::new();
        if std::io::stdin().lock().read_line(&mut line).expect("bridge: the driver went away") == 0 {
            panic!("bridge: the driver closed the pipe");
        }
        line
    }
}

/// `createHTMLDocument`: a new document; `has_title` 0 for no title element.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_create_html_document(h: *mut c_void, title: *const c_char, len: usize, has_title: i32) -> u32 {
    let h = unsafe { host(h) };
    let title = if has_title != 0 { Some(unsafe { text(title, len) }) } else { None };
    h.dom.create_html_document(title)
}

/// `new CSSStyleSheet()`: a constructed sheet with this text; returns its id.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_new_sheet(h: *mut c_void, s: *const c_char, len: usize) -> u32 {
    let h = unsafe { host(h) };
    h.dom.new_constructed_sheet(unsafe { text(s, len) })
}

/// A constructed sheet's new text (replace, replaceSync, insertRule, deleteRule).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_set_sheet(h: *mut c_void, id: u32, s: *const c_char, len: usize) {
    let h = unsafe { host(h) };
    h.dom.set_constructed_sheet(id, unsafe { text(s, len) });
    if h.dom.adopted_sheets.values().any(|ids| ids.contains(&id)) {
        h.sheets_edited();
    }
}

/// The CSSOM of a style sheet for bridge.js's CSSStyleSheet: the sheet of element `id` when `owner`
/// is 1, else constructed sheet `id`. `op`: 0 the element's sheet generation (`sheet_generations`,
/// from then on counted), 1 the rules as JSON (mrt_style::cssom's `rule_json`), 2 insertRule(`text`,
/// `n`), the new rule's JSON, 3 deleteRule(`n`), "", 4 set `disabled` to `n`, "", 5 `disabled` ("1"
/// or ""), 6 replaceSync(`text`) on a constructed sheet, "", 7 a new constructed sheet
/// with media list `text`, disabled when `n` is 1, its id. 8 reads/edits a rule declaration using
/// a form-encoded path/name/value and `n`'s operation (mrt_dom's DeclarationOp)/importance flags. 9 a link's sheet text as
/// loaded, "" once script changed its rules. 10 a new constructed sheet's base URL, `text`. A refused operation answers
/// "!" and the DOMException's name. The result string goes to `out`.
#[unsafe(no_mangle)]
extern "C" fn mrt_cssom_op(h: *mut c_void, op: i32, owner: i32, id: u32, s: *const c_char, len: usize, n: f64, out: *mut *const c_char, out_len: *mut usize) {
    let h = unsafe { host(h) };
    let text = unsafe { text(s, len) };
    let key = if owner != 0 { SheetKey::Owner(id) } else { SheetKey::Constructed(id) };
    let valid_key = match key {
        SheetKey::Owner(id) => valid(h, id) && (h.dom.node(id).kind == Kind::Element || h.dom.is_xml_stylesheet_pi(id)),
        SheetKey::Constructed(id) => (id as usize) < h.dom.constructed_sheets.len() || op == 7,
    };
    if !valid_key {
        h.give(String::new(), out, out_len);
        return;
    }
    // whether a change to the sheet can change a document's style: an owner's (the style build
    // takes the sheets of connected owners) or an adopted constructed sheet's
    let applies = |h: &Host| match key {
        SheetKey::Owner(_) => true,
        SheetKey::Constructed(id) => h.dom.adopted_sheets.values().any(|ids| ids.contains(&id)),
    };
    let result = match op {
        0 => {
            let SheetKey::Owner(id) = key else { return h.give(String::new(), out, out_len) };
            h.sheet_generations.entry(id).or_insert(0).to_string()
        }
        // (parsed for the answer and not kept unless the sheet is already kept: a page that reads
        // its sheets' rules (Amazon reads 24,109 rules' cssText) would otherwise hold a second copy
        // of every sheet beside the style build's)
        1 => {
            h.read_sheet(key);
            h.cssom_sheet(key).rules_json()
        }
        2 | 3 => {
            let index = if n.is_finite() && n >= 0.0 && n <= u32::MAX as f64 { n as u32 } else { u32::MAX };
            let op = if op == 2 { mrt_style::mrt_dom::RuleOp::Insert(index, text.to_string()) } else { mrt_style::mrt_dom::RuleOp::Delete(index) };
            h.edit_sheet(key);
            match h.cssom_sheet(key).apply(&op) {
                Err(name) => format!("!{name}"),
                Ok(json) => {
                    // the page state: the op, as the script gave it (and a link's text, with the
                    // first change: Gecko's EnsureUniqueInner copy)
                    match key {
                        SheetKey::Owner(id) => {
                            let base = (h.dom.is_linked_sheet_owner(id)).then(|| h.link_sheets.get(&id).map_or("", |s| s).to_string());
                            h.dom.push_owner_sheet_op(id, base.as_deref(), op);
                        }
                        SheetKey::Constructed(id) => h.dom.push_constructed_sheet_op(id, op),
                    }
                    if applies(h) {
                        h.sheets_edited();
                    }
                    json
                }
            }
        }
        4 => {
            let disabled = n != 0.0;
            match key {
                SheetKey::Owner(id) => h.dom.set_owner_sheet_disabled(id, disabled),
                SheetKey::Constructed(id) => h.dom.constructed_sheets[id as usize].disabled = disabled,
            }
            if applies(h) {
                h.sheets_edited();
            }
            String::new()
        }
        5 => {
            let disabled = match key {
                SheetKey::Owner(id) => h.dom.owner_sheet_disabled(id),
                SheetKey::Constructed(id) => h.dom.constructed_sheets[id as usize].disabled,
            };
            if disabled { "1" } else { "" }.to_string()
        }
        6 => {
            let SheetKey::Constructed(id) = key else { return h.give(String::new(), out, out_len) };
            // the text as given is the page state (its rules are parsed when read)
            h.dom.set_constructed_sheet(id, text);
            h.cssom.remove(&key);
            if applies(h) {
                h.sheets_edited();
            }
            String::new()
        }
        8 => {
            let kind = n as u8 & 15;
            if let Some(edit) = mrt_style::cssom::declaration_request(text, n as u8) {
                let changes = mrt_style::mrt_dom::DeclarationOp::changes(kind);
                if changes { h.edit_sheet(key); } else { h.read_sheet(key); }
                let answer = h.cssom_sheet(key).declaration(&edit);
                match answer {
                    Err(name) => format!("!{name}"),
                    Ok(result) => {
                        // (an edit of keyframes that did nothing answers "")
                        if changes && (kind < 8 || !result.is_empty()) {
                            let op = mrt_style::mrt_dom::RuleOp::Declaration(Box::new(edit));
                            match key {
                                SheetKey::Owner(id) => {
                                    let base = (h.dom.is_linked_sheet_owner(id)).then(|| h.link_sheets.get(&id).map_or("", |s| s).to_string());
                                    h.dom.push_owner_sheet_op(id, base.as_deref(), op);
                                }
                                SheetKey::Constructed(id) => h.dom.push_constructed_sheet_op(id, op),
                            }
                            if applies(h) { h.sheets_edited(); }
                        }
                        result
                    }
                }
            } else { "!IndexSizeError".into() }
        }
        7 => h.dom.new_constructed_sheet_with("", text, n != 0.0).to_string(),
        // a <link>'s sheet text as it loaded, while no script has changed its rules (B412: the
        // viewer's copy takes the site's own text, with the declarations Stylo here does not parse)
        9 => {
            let SheetKey::Owner(id) = key else { return h.give(String::new(), out, out_len) };
            let edited = h.dom.owner_sheet(id).is_some_and(|s| !s.ops.is_empty());
            if edited || !h.dom.is_linked_sheet_owner(id) { String::new() } else { h.link_sheets.get(&id).map_or("", |s| s).to_string() }
        }
        10 => {
            let SheetKey::Constructed(id) = key else { return h.give(String::new(), out, out_len) };
            h.dom.bases.constructed.insert(id, text.into());
            String::new()
        }
        _ => String::new(),
    };
    h.give(result, out, out_len);
}

/// `adoptedStyleSheets` set on a document or a shadow root.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_set_adopted(h: *mut c_void, node: u32, ids: *const u32, n: usize) {
    let h = unsafe { host(h) };
    if !valid(h, node) {
        return;
    }
    let ids = if n == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(ids, n) } };
    h.dom.set_adopted_sheets(node, ids);
    h.sheets_edited();
}

/// DOMParser: `html` parsed as a new document; returns the document.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_parse_document(h: *mut c_void, s: *const c_char, len: usize) -> u32 {
    let h = unsafe { host(h) };
    h.dom.parse_document(unsafe { text(s, len) })
}

/// The `<template>` whose contents fragment `id` is (DOM's DocumentFragment host), 0 when it is
/// none's. A linear search of the templates: only adoptNode asks.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_fragment_host(h: *mut c_void, id: u32) -> u32 {
    let h = unsafe { host(h) };
    if !valid(h, id) { return NONE; }
    h.dom.template_contents.iter().find(|&(_, &c)| c == id).map(|(&t, _)| t).unwrap_or(NONE)
}

/// A `<template>`'s contents fragment, 0 for any other node.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_template_contents(h: *mut c_void, id: u32) -> u32 {
    let h = unsafe { host(h) };
    if valid(h, id) { h.dom.template_contents.get(&id).copied().unwrap_or(NONE) } else { NONE }
}

/// A parser-made `<script>`'s line (high 32 bits) and one-based column in its document, taken out
/// as the script runs; 0 for a script the parser did not make, or one already taken.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_take_script_position(h: *mut c_void, id: u32) -> u64 {
    let h = unsafe { host(h) };
    if !valid(h, id) {
        return 0;
    }
    h.dom.take_script_position(id).map_or(0, |(line, column)| (line as u64) << 32 | column as u64)
}

/// `attachShadow`: the shadow root, or -1 for NotSupportedError (`Dom::can_attach_shadow` and
/// `Dom::attach_shadow`). `flags` are mrt_dom's `SR_*`.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_attach_shadow(h: *mut c_void, id: u32, flags: u32) -> i64 {
    let h = unsafe { host(h) };
    if !valid(h, id) || !h.dom.can_attach_shadow(id) {
        return -1;
    }
    let r = h.dom.attach_shadow(id, flags as u8);
    h.restyle(id, |r, _| r.shadow_attached(id));
    h.frame_op(id, FrameOp::Reframe(id));
    h.mirror_touch(id);
    h.changed();
    r.map_or(-1, |root| root as i64)
}

/// A shadow root's `SR_*` flags, -1 for any other node.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_shadow_flags(h: *mut c_void, id: u32) -> i32 {
    let h = unsafe { host(h) };
    if valid(h, id) && h.dom.node(id).kind == Kind::ShadowRoot { h.dom.node(id).flags as i32 } else { -1 }
}

/// The slots of a shadow tree in tree order into the result list (`mrt_dom_result`); returns the count.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_slots(h: *mut c_void, root: u32) -> i32 {
    let h = unsafe { host(h) };
    h.results = if valid(h, root) { h.dom.slots(root) } else { Vec::new() };
    h.results.len() as i32
}

/// A slot's assigned nodes into the result list (`mrt_dom_result`); returns the count.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_assigned_nodes(h: *mut c_void, slot: u32) -> i32 {
    let h = unsafe { host(h) };
    h.results = if valid(h, slot) { h.dom.assigned_nodes(slot) } else { Vec::new() };
    h.results.len() as i32
}

/// `slot.assign(...nodes)` (`Dom::assign_slot`; `nodes` are elements and text): the slots to signal
/// a slot change for go to the result list (`mrt_dom_result`); returns their count. The hosts of
/// those slots' shadow trees are restyled and reframed: their flattened children changed.
///
/// The style data of the nodes that the slot had or gets is cleared too: clearing the host's subtree
/// stops at a slot inserted since the last layout, which has none yet (GAPS B649).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_slot_assign(h: *mut c_void, slot: u32, nodes: *const u32, n: usize) -> i32 {
    let h = unsafe { host(h) };
    let nodes = if n == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(nodes, n) } };
    if !valid(h, slot) || !h.dom.is_slot(slot) || nodes.iter().any(|&c| !valid(h, c)) {
        h.results = Vec::new();
        return 0;
    }
    let mut moved = h.dom.assigned_nodes(slot);
    moved.extend_from_slice(nodes);
    let changed = h.dom.assign_slot(slot, nodes);
    let mut hosts: Vec<NodeId> = Vec::new();
    for &s in &changed {
        let root = h.dom.containing_shadow(s);
        if root != NONE && !hosts.contains(&h.dom.host(root)) {
            hosts.push(h.dom.host(root));
        }
    }
    for &host_el in &hosts {
        let children: Vec<NodeId> = moved.iter().copied().filter(|&n| h.dom.node(n).parent == host_el).collect();
        h.restyle(host_el, |r, _| r.nodes_change_slot(host_el, &children));
        h.frame_op(host_el, FrameOp::Reframe(host_el));
        h.mirror_touch(host_el);
    }
    if !hosts.is_empty() {
        h.changed();
    }
    h.results = changed;
    h.results.len() as i32
}

/// nsUnicharUtils' ToLowerCase of one character: Unicode's simple lowercase mapping (the first
/// character of the full one, which is the simple mapping where they differ), for Gecko's XPath
/// engine (glue/xpath: lang()'s case-insensitive comparison).
#[unsafe(no_mangle)]
extern "C" fn mrt_to_lower_case(c: u32) -> u32 {
    char::from_u32(c).and_then(|ch| ch.to_lowercase().next()).map_or(c, |l| l as u32)
}

/// Whether `name` is a valid custom element name (`nsContentUtils::IsCustomElementName`).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_is_custom_element_name(s: *const c_char, len: usize) -> i32 {
    mrt_style::mrt_dom::is_custom_element_name(unsafe { text(s, len) }) as i32
}

/// An element's custom element state (`CE_*` in mrt-dom), -1 for any other node.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_ce_state(h: *mut c_void, id: u32) -> i32 {
    let h = unsafe { host(h) };
    if valid(h, id) && h.dom.node(id).kind == Kind::Element { h.dom.ce_state(id) as i32 } else { -1 }
}

/// Sets an element's custom element state; `:defined` follows it, so it is a change of the DOM.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_set_ce_state(h: *mut c_void, id: u32, state: i32) {
    let h = unsafe { host(h) };
    if valid(h, id) && h.dom.node(id).kind == Kind::Element {
        let bits = element_state_bits(&h.dom, id);
        h.restyle(id, |r, _| r.state_will_change(id, bits));
        h.dom.set_ce_state(id, state as u8);
        h.changed();
        h.mirror_touch(id);
    }
}

/// `element.style` over Stylo's declaration block (mrt_style::cssom, as Gecko's
/// nsDOMCSSDeclaration): `op` 0 getPropertyValue, 1 getPropertyPriority, 2 setProperty, 3
/// removeProperty, 4 cssText, 5 length, 6 item (`value` is the index), 7 whether `name` is a CSS
/// property ("1" or ""), 8 `CSS.supports(name, value)`, 9 `CSS.supports(css)` as a condition (both
/// "1" or ""), 10 the `@font-face` descriptor `name` parsed from `value` and serialized (a
/// FontFace's, cssom::font_face_descriptor). The result string goes to `out`. For 2 and 3 it is the
/// attribute's new text, and the return is 0 when nothing changed (the caller reads the old value
/// first with 0); for 10 it is 0 when `value` does not parse; every other op returns 1.
#[unsafe(no_mangle)]
extern "C" fn mrt_style_op(
    h: *mut c_void,
    op: i32,
    css: *const c_char,
    css_len: usize,
    name: *const c_char,
    name_len: usize,
    value: *const c_char,
    value_len: usize,
    important: i32,
    out: *mut *const c_char,
    out_len: *mut usize,
) -> i32 {
    use mrt_style::cssom;
    let h = unsafe { host(h) };
    let (css, name, value) = unsafe { (text(css, css_len), text(name, name_len), text(value, value_len)) };
    let mode = h.dom.mode;
    let (result, ret) = match op {
        0 => (cssom::property_value(css, name, mode), 1),
        1 => (cssom::property_priority(css, name, mode).to_string(), 1),
        2 => match cssom::set_property(css, name, value, important != 0, mode) {
            Some(new) => (new, 1),
            None => (String::new(), 0),
        },
        3 => match cssom::remove_property(css, name, mode).1 {
            Some(new) => (new, 1),
            None => (String::new(), 0),
        },
        4 => (cssom::css_text(css, mode), 1),
        5 => (cssom::length(css, mode).to_string(), 1),
        6 => (cssom::item(css, value.parse().unwrap_or(usize::MAX), mode), 1),
        7 => (if cssom::is_property(name) { "1" } else { "" }.to_string(), 1),
        8 => (if cssom::supports_declaration(name, value) { "1" } else { "" }.to_string(), 1),
        9 => (if cssom::supports_condition(css) { "1" } else { "" }.to_string(), 1),
        10 => match cssom::font_face_descriptor(name, value) {
            Some(text) => (text, 1),
            None => (String::new(), 0),
        },
        _ => (String::new(), 0),
    };
    h.give(result, out, out_len);
    ret
}

/// `createComment` (kind 3) and `createDocumentFragment` (kind 5).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_create_node(h: *mut c_void, kind: i32, s: *const c_char, len: usize) -> u32 {
    let h = unsafe { host(h) };
    match kind {
        3 => h.dom.create_comment(unsafe { text(s, len) }),
        // a CDATASection (createCDATASection)
        8 => h.dom.create_cdata_section(unsafe { text(s, len) }),
        _ => h.dom.create_fragment(),
    }
}

/// `createProcessingInstruction(target, data)`: a new ProcessingInstruction node.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_create_pi(h: *mut c_void, t: *const c_char, tl: usize, d: *const c_char, dl: usize) -> u32 {
    let h = unsafe { host(h) };
    h.dom.create_processing_instruction(unsafe { text(t, tl) }, unsafe { text(d, dl) })
}

/// `createDocumentType(name, publicId, systemId)`: a new doctype node.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_create_doctype(h: *mut c_void, n: *const c_char, nl: usize, p: *const c_char, pl: usize, s: *const c_char, sl: usize) -> u32 {
    let h = unsafe { host(h) };
    h.dom.create_doctype(unsafe { text(n, nl) }, unsafe { text(p, pl) }, unsafe { text(s, sl) })
}

/// A new empty document with these `DOC_*` flags (`new Document()`, `createDocument`).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_create_document(h: *mut c_void, flags: i32) -> u32 {
    let h = unsafe { host(h) };
    h.dom.create_document(flags as u8)
}

/// A node's `Node::flags` (a CDATASection's or ProcessingInstruction's mark, a document's type and
/// content type), -1 for no node.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_node_flags(h: *mut c_void, id: u32) -> i32 {
    let h = unsafe { host(h) };
    if valid(h, id) { h.dom.node(id).flags as i32 } else { -1 }
}

/// Whether element `id` is a script that already started (`EL_SCRIPT_STARTED`), setting the flag
/// first when `set`; 0 for any other node.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_script_started(h: *mut c_void, id: u32, set: bool) -> bool {
    let h = unsafe { host(h) };
    if !valid(h, id) || h.dom.node(id).kind != Kind::Element {
        return false;
    }
    if set {
        h.dom.set_script_started(id);
    }
    h.dom.node(id).flags & mrt_style::mrt_dom::EL_SCRIPT_STARTED != 0
}

/// A doctype's public (`which` 0) or system (1) id.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_doctype_id(h: *mut c_void, id: u32, which: i32, out: *mut *const c_char, len: *mut usize) {
    let h = unsafe { host(h) };
    let s = if valid(h, id) {
        let (p, sys) = h.dom.doctype_ids(id);
        if which == 0 { p.to_string() } else { sys.to_string() }
    } else {
        String::new()
    };
    h.give(s, out, len);
}

#[unsafe(no_mangle)]
extern "C" fn mrt_dom_clone(h: *mut c_void, id: u32, deep: i32, nvalues: *mut usize) -> u32 {
    let h = unsafe { host(h) };
    let (copy, values) = if valid(h, id) { h.dom.clone_node_with_values(id, deep != 0) } else { (NONE, Vec::new()) };
    unsafe { *nvalues = values.len() };
    if !values.is_empty() {
        h.results = values.into_iter().flat_map(|(original, copy)| [original, copy]).collect();
    }
    copy
}

/// Markup parsed into a new fragment in the context of element `context` (0: a `<body>`). With
/// `for_contents`, the nodes are made in the document of the contents of the `<template>` `context`.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_parse_fragment(h: *mut c_void, s: *const c_char, len: usize, context: u32, for_contents: i32) -> u32 {
    let h = unsafe { host(h) };
    let context = if valid(h, context) { context } else { NONE };
    let html = unsafe { text(s, len) };
    match h.dom.template_contents.get(&context) {
        Some(&contents) if for_contents != 0 => h.dom.parse_fragment_in(html, context, h.dom.node_document(contents)),
        _ => h.dom.parse_fragment(html, context),
    }
}

/// The attribute names of an element, one per line (names have no whitespace).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_attr_names(h: *mut c_void, id: u32, out: *mut *const c_char, len: *mut usize) {
    let h = unsafe { host(h) };
    let names = if valid(h, id) { h.dom.attribute_names(id).join("\n") } else { String::new() };
    h.give(names, out, len);
}

/// The pseudo-element `getComputedStyle`'s second argument names: `None` for the element itself, which
/// an argument that does not start with a colon gives too, and an error for a name that has no style
/// at all.
///
/// Gecko: layout/style/nsComputedDOMStyle.cpp NS_NewComputedDOMStyle.
fn computed_style_pseudo(argument: &str) -> Result<Option<mrt_style::style::selector_parser::PseudoElement>, ()> {
    match mrt_style::style::selector_parser::PseudoElement::parse_for_computed_style(argument) {
        Some(pseudo) => Ok(Some(pseudo)),
        None if argument.starts_with(':') => Err(()),
        None => Ok(None),
    }
}

/// The animations that prelude.js's `animationProgress` wrote: for each a pseudo-element, a CSS
/// animation's name or "" for a script's, the progress, the composite, a number of keyframes and an
/// offset, an easing, a composite and declarations for each, all with a NUL after them.
fn animations_from(text: &str) -> Vec<mrt_style::mrt_dom::PseudoAnimation> {
    let mut fields = text.split_terminator('\0');
    let mut animations = Vec::new();
    while let (Some(pseudo), Some(name), Some(progress), Some(composite), Some(count)) = (fields.next(), fields.next(), fields.next(), fields.next(), fields.next()) {
        let mut keyframes = Vec::new();
        for _ in 0..count.parse().unwrap_or(0) {
            let (Some(offset), Some(easing), Some(composite), Some(css)) = (fields.next(), fields.next(), fields.next(), fields.next()) else { break };
            keyframes.push(mrt_style::mrt_dom::ScriptKeyframe { offset: offset.parse().unwrap_or(0.0), easing: easing.into(), composite: composite.into(), css: css.into() });
        }
        animations.push(mrt_style::mrt_dom::PseudoAnimation { pseudo: pseudo.into(), name: (!name.is_empty()).then(|| name.into()), progress: progress.parse().unwrap_or(0.0), composite: composite.into(), keyframes });
    }
    animations
}

/// The client rectangles of the range from (`start`, `start_offset`) to (`end`, `end_offset`), four
/// numbers each, or with `union` the one around them; "" for none.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_range_rects(h: *mut c_void, start: u32, start_offset: u32, end: u32, end_offset: u32, union: bool, out: *mut *const c_char, out_len: *mut usize) {
    let h = unsafe { host(h) };
    let rects = if valid(h, start) && valid(h, end) {
        h.range_rects(mrt_layout::driver::RangeBoundaries { mStart: (start, start_offset), mEnd: (end, end_offset) }, union)
    } else {
        String::new()
    };
    h.give(rects, out, out_len);
}

/// `getComputedStyle`'s declaration (prelude.js): op 0 the value of the property `name` of element
/// `id` with pseudo-element argument `pseudo` (`computed_style_pseudo`); op 1 `length`; op 2 the name
/// at index `name` (`item`); op 10 "1" when element `id` has a style to read (`has_computed_style`);
/// op 11 its client rectangles (`client_rects`); op 12 the offset from node `id` of a mouse event at the
/// client point `name`, "x y" (`offset_coords`), op 13 the same with no flush for the DOM's changes.
/// Returns 1.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_computed_style(
    h: *mut c_void,
    id: u32,
    op: i32,
    pseudo: *const c_char,
    pseudo_len: usize,
    name: *const c_char,
    name_len: usize,
    out: *mut *const c_char,
    out_len: *mut usize,
) -> i32 {
    let h = unsafe { host(h) };
    let (pseudo, name) = unsafe { (text(pseudo, pseudo_len), text(name, name_len)) };
    let names = mrt_layout::ComputedPropertyNames();
    let result = match op {
        0 => {
            match computed_style_pseudo(pseudo) {
                Ok(pseudo) if valid(h, id) => h.computed_value(id, pseudo, name, ValueRead::Resolved),
                _ => String::new(),
            }
        }
        // an SVG element's geometry: `name` "" for its bounding box, or "start,count" for its text
        9 if valid(h, id) => {
            let text = name.split_once(',').and_then(|(s, n)| Some((s.parse().ok()?, n.parse().ok()?)));
            h.svg_geometry(id, text)
        }
        // an element's client rectangles, four numbers each; "none" when it has no box
        11 if valid(h, id) => h.client_rects(id),
        // a mouse event's offset from its target; "none" when it has no box, "" when layout cannot tell
        12 | 13 if valid(h, id) => match name.split_once(' ').and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?))) {
            Some(client) => h.offset_coords(id, client, op == 12),
            None => String::new(),
        },
        // the active view transition of the document whose root element is `id`: `pseudo` has its types,
        // `name` what it captured, a name, "1" (old), "2" (new) or "3" (both), the group's style from the
        // old and from the new one, a number of classes and the classes for each, all with a NUL after
        // them (no CSS name has one); op 15 ends it
        14 | 15 if valid(h, id) && h.dom.node(id).kind == Kind::Element => {
            let transition = (op == 14).then(|| {
                let mut transition = mrt_style::mrt_dom::ActiveViewTransition { types: pseudo.split_terminator('\0').map(|s| s.into()).collect(), ..Default::default() };
                let mut fields = name.split_terminator('\0');
                while let (Some(name), Some(sides), Some(old_style), Some(new_style), Some(count)) = (fields.next(), fields.next(), fields.next(), fields.next(), fields.next()) {
                    let classes = fields.by_ref().take(count.parse().unwrap_or(0)).map(|s| s.into()).collect();
                    transition.captured.push(mrt_style::mrt_dom::CapturedElement { name: name.into(), classes, old: sides != "2", new: sides != "1", old_style: old_style.into(), new_style: new_style.into() });
                }
                transition
            });
            h.set_view_transition(id, transition);
            String::new()
        }
        // what a view transition captures in the document of element `id`
        16 => if valid(h, id) { h.view_transition(id, ViewTransitionQuery::Names, "[]") } else { "[]".to_string() },
        // the animations of the active view transition of the document whose root element is `id`
        17 => if valid(h, id) { h.view_transition(id, ViewTransitionQuery::Animations(id), "[]") } else { "[]".to_string() },
        // the keyframes of the CSS animation `name` on element `id` or its pseudo-element, "" for none
        18 => match computed_style_pseudo(pseudo) {
            Ok(pseudo) if valid(h, id) => h.css_animation_keyframes(id, pseudo, name),
            _ => String::new(),
        },
        // the animations on the active view transition's pseudo-elements that have a value now, in
        // `name` (`animations_from`)
        19 => {
            if valid(h, id) { h.set_view_transition_animations(id, animations_from(name)); }
            String::new()
        }
        // op 0 for an element or pseudo-element with a script's animations in effect: `name` has the
        // property, a NUL and the animations (`animations_from`)
        23 => match (computed_style_pseudo(pseudo), name.split_once('\0')) {
            (Ok(pseudo), Some((name, animations))) if valid(h, id) => h.computed_value(id, pseudo, name, ValueRead::Animated(animations_from(animations))),
            _ => String::new(),
        },
        // the value of the property `name` that `commitStyles()` puts in the style attribute of `id`
        24 => if valid(h, id) { h.computed_value(id, None, name, ValueRead::Committed) } else { String::new() },
        // whether a navigation from or to the document of element `id` makes a view transition
        20 => if valid(h, id) { h.view_transition(id, ViewTransitionQuery::Rule, "none") } else { "none".to_string() },
        // cancels the CSS animation or transition with the number `name` (op 8's rows) of element `id`
        // or its pseudo-elements
        21 => {
            if let Some(number) = name.parse().ok().filter(|_| valid(h, id)) { h.cancel_animation(id, number); }
            String::new()
        }
        // the playState of the CSS animation with the number `name`, "idle" when it is gone
        22 => match name.parse() {
            Ok(number) if valid(h, id) => h.animation_play_state(id, number),
            _ => "idle".into(),
        },
        // "1" when element `id` is inert
        26 => if valid(h, id) { h.computed_value(id, None, "", ValueRead::Inert) } else { String::new() },
        // "1" when element `id` has a frame, is visible and not inert for sure, with no flush (`is_surely_visible`)
        25 => if valid(h, id) && h.is_surely_visible(id) { "1".into() } else { String::new() },
        // the animation events the flushes reported since the last call
        3 => {
            let changes = std::mem::take(&mut h.animation_events);
            format!("[{}]", changes.join(","))
        }
        // a refresh tick at `name` ms: the timeline moves, and the documents with animations are
        // restyled and laid out at it (and report their events)
        6 => {
            let time = name.parse::<f64>().unwrap_or(0.0) / 1000.0;
            let mut throttled = false;
            if time != h.animation_time {
                h.animation_time = time;
                // A tick that crosses no event of animations that are all compositor-animatable
                // moves the timeline only (Gecko's throttled animations, task 10302): restyling
                // and laying out the whole page 60 times a second for an animation the viewer
                // draws itself kept a core busy on an idle page (en.wikipedia.org's pulsating
                // dot: 13-15% of a core).
                let animating = || h.shells.values().filter(|s| s.animating);
                throttled = animating().all(|s| s.throttled_until.is_some_and(|until| time < until));
                if animating().next().is_some() && !throttled { h.changed(); }
            }
            // (the documents the DOM changed since are still flushed, at the tick's time; the
            // tick's observers then read them, `throttled_flush`)
            h.throttled_tick = throttled;
            h.throttled_flush = throttled;
            let docs: Vec<NodeId> = h.shells.keys().copied().collect();
            for doc in docs { h.flush_document(doc); }
            h.throttled_flush = false;
            String::new()
        }
        // whether a document has an animation or transition pending or running
        7 => if h.shells.values().any(|s| s.animating && s.layout_thread.is_some()) { "1".into() } else { String::new() },
        // getAnimations(): `[doc, rows]` for each document that has animations, after a flush
        8 => {
            let docs: Vec<NodeId> = h.shells.keys().copied().collect();
            let mut out = Vec::new();
            for doc in docs {
                if !h.flush_document(doc) { continue; }
                let Some(thread) = &h.shells[&doc].layout_thread else { continue };
                let (dom, rows) = thread.animations(std::mem::take(&mut h.dom));
                h.dom = dom;
                if rows != "[]" { out.push(format!("[{doc}, {rows}]")); }
            }
            format!("[{}]", out.join(","))
        }
        5 => {
            let docs: Vec<NodeId> = h.shells.keys().copied().collect();
            for doc in docs { h.flush_document(doc); }
            String::new()
        }
        // (Gecko's nsComputedDOMStyle::Length: 0 without a style. The names stay: IndexedGetter)
        1 => if computed_style_pseudo(pseudo).is_ok() && h.has_computed_style(id) { names.len().to_string() } else { "0".into() },
        10 => if h.has_computed_style(id) { "1".into() } else { String::new() },
        2 => name.parse::<usize>().ok().and_then(|i| names.get(i)).map(|n| n.to_string()).unwrap_or_default(),
        _ => String::new(),
    };
    h.give(result, out, out_len);
    1
}

/// A node's document (Gecko's `nsINode::OwnerDoc`), 0 for a node id out of range.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_node_document(h: *mut c_void, id: u32) -> u32 {
    let h = unsafe { host(h) };
    if !valid(h, id) { return 0; }
    h.dom.node_document(id)
}

/// A node just made by document `doc` belongs to it (a template's contents to its contents owner).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_set_node_document(h: *mut c_void, id: u32, doc: u32) {
    let h = unsafe { host(h) };
    if valid(h, id) && valid(h, doc) {
        h.dom.set_new_node_document(id, doc);
    }
}

/// `importNode`'s copy, with its subtree, made for document `doc` (its templates' contents in
/// `doc`'s template contents owner).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_place_in(h: *mut c_void, id: u32, doc: u32) {
    let h = unsafe { host(h) };
    if valid(h, id) && valid(h, doc) && h.dom.node(doc).kind == Kind::Document {
        h.dom.place_in(id, doc);
    }
}

/// The document whose template contents owner `doc` is, or 0 when `doc` is not one.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_template_owner_host(h: *mut c_void, doc: u32) -> u32 {
    let h = unsafe { host(h) };
    if !valid(h, doc) { return 0; }
    h.dom.template_owner_host(doc).unwrap_or(0)
}

/// `importNode`'s copy and `adoptNode`'s node, with their subtrees, into document `doc`.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_adopt(h: *mut c_void, id: u32, doc: u32) {
    let h = unsafe { host(h) };
    if valid(h, id) && valid(h, doc) {
        h.dom.keep_style_bases(id, doc);
        h.dom.adopt(id, doc);
    }
}

/// A document's compatibility mode (0 no quirks, 1 limited quirks, 2 quirks).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_document_mode(h: *mut c_void, doc: u32) -> i32 {
    let h = unsafe { host(h) };
    if !valid(h, doc) { return 0; }
    h.dom.document_mode(doc)
}

/// A frame's initial about:blank document (mrt_dom::Dom::create_blank_document).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_create_blank_document(h: *mut c_void) -> u32 {
    let h = unsafe { host(h) };
    h.dom.create_blank_document()
}

/// A document parsed from a response or string of MIME type `type` (its whole Content-Type) at `url`:
/// an XML document (mrt_dom::XmlParser, `XMLDocument` as Gecko's loaded and DOMParser documents are)
/// when `type` is an XML MIME type, else an HTML one, as a frame's (`scripting`, whose scripts run
/// once it is parsed) or DOMParser's. With `null_on_error`, 0 for XML that is not well-formed
/// (XMLHttpRequest's responseXML), else Gecko's error document.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_parse_typed_document(h: *mut c_void, src: *const c_char, len: usize, ty: *const c_char, ty_len: usize, url: *const c_char, url_len: usize, scripting: bool, null_on_error: bool) -> u32 {
    let h = unsafe { host(h) };
    let (src, ty, url) = unsafe { (text(src, len), text(ty, ty_len), text(url, url_len)) };
    match mrt_style::mrt_dom::xml_document_flags(ty) {
        Some(flags) => {
            let (doc, ok) = h.dom.parse_xml_document(src, flags | mrt_style::mrt_dom::DOC_XML_INTERFACE, url);
            if ok || !null_on_error { doc } else { NONE }
        }
        None if scripting => h.dom.parse_frame_document(src),
        None => h.dom.parse_document(src),
    }
}

/// A frame's document loaded from its response's bytes, of the kind its Content-Type makes, decoded
/// (mrt_dom::Dom::load_document, B282). `parent`: the frame's parent document when it is
/// same-origin with the response (its encoding is the fallback), else 0.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_load_document(h: *mut c_void, bytes: *const u8, len: usize, ty: *const c_char, ty_len: usize, url: *const c_char, url_len: usize, parent: u32) -> u32 {
    let h = unsafe { host(h) };
    let bytes = if len == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(bytes, len) } };
    let (ty, url) = unsafe { (text(ty, ty_len), text(url, url_len)) };
    let parent = (parent != 0 && valid(h, parent)).then(|| h.dom.encoding(parent));
    h.dom.load_document(bytes, ty, url, parent).0
}

/// The `Content-Language` header of the response that document `doc` was loaded from
/// (mrt_dom::Dom::set_language_from_header).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_set_language_from_header(h: *mut c_void, doc: u32, value: *const c_char, len: usize) {
    let h = unsafe { host(h) };
    if valid(h, doc) {
        h.dom.set_language_from_header(doc, unsafe { text(value, len) });
    }
}

/// The content language of document `doc` (mrt_dom::Dom::content_language), "" for none.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_content_language(h: *mut c_void, doc: u32, out: *mut *const c_char, len: *mut usize) {
    let h = unsafe { host(h) };
    let language = h.dom.content_language(doc);
    unsafe {
        *out = language.as_ptr() as *const c_char;
        *len = language.len();
    }
}

/// An `XMLHttpRequest` response's document from its bytes (mrt_dom::Dom::load_response_document):
/// HTML when `html`, else XML of type `ty`; 0 for an XML one that is not well-formed when
/// `null_on_error`.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_load_response_document(h: *mut c_void, bytes: *const u8, len: usize, ty: *const c_char, ty_len: usize, url: *const c_char, url_len: usize, html: bool, null_on_error: bool) -> u32 {
    let h = unsafe { host(h) };
    let bytes = if len == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(bytes, len) } };
    let (ty, url) = unsafe { (text(ty, ty_len), text(url, url_len)) };
    let (doc, ok) = h.dom.load_response_document(bytes, ty, url, html);
    if ok || !null_on_error { doc } else { NONE }
}

/// A document's encoding name (`Document.characterSet`).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_document_charset(h: *mut c_void, doc: u32, out: *mut *const c_char, len: *mut usize) {
    let h = unsafe { host(h) };
    let s = if valid(h, doc) { h.dom.encoding(doc).name() } else { "UTF-8" };
    h.give(s.to_string(), out, len);
}

/// [`crate::integrity::matches`] for `__mrtIntegrity`.
#[unsafe(no_mangle)]
extern "C" fn mrt_integrity_matches(integrity: *const c_char, integrity_len: usize, body: *const u8, body_len: usize) -> bool {
    // (an empty array's pointer may be null)
    let body = if body_len == 0 { &[] } else { unsafe { std::slice::from_raw_parts(body, body_len) } };
    crate::integrity::matches(unsafe { text(integrity, integrity_len) }, body)
}

/// A string encoded as a form's submission sends it (mrt_dom::encoding), for __mrtEncode. `op` 0: the
/// name of the encoding `label` gives a submission, "" for none; 1: `s` in that encoding, one
/// character per byte; 2: `s`, a URL's query, percent-encoded in it. Needs no host: a worker's
/// multipart bodies use it.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_encode_text(op: u32, label: *const c_char, label_len: usize, s: *const c_char, s_len: usize, out: *mut *const c_char, len: *mut usize) {
    use mrt_style::mrt_dom::encoding::{encode_form_text, encode_query, submit_encoding, UTF_8};
    thread_local!(static ENCODED: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) });
    let (encoding, s) = unsafe { (submit_encoding(text(label, label_len)), text(s, s_len)) };
    let encoded = match (op, encoding) {
        (0, e) => e.map_or(String::new(), |e| e.name().to_string()),
        (1, e) => encode_form_text(s, e.unwrap_or(UTF_8)).into_iter().map(char::from).collect(),
        (_, e) => encode_query(s, e.unwrap_or(UTF_8)),
    };
    ENCODED.with_borrow_mut(|kept| {
        *kept = encoded;
        unsafe {
            *out = kept.as_ptr() as *const c_char;
            *len = kept.len();
        }
    });
}

/// A document's content type and character encoding as XSLT's result document gets them
/// (txMozillaXMLOutput::createResultDocument): the type unless `ct` is null (an empty one is
/// kept: the text output's document has none), the encoding of label `charset` when it names one.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_set_document_info(h: *mut c_void, doc: u32, ct: *const c_char, ct_len: usize, charset: *const c_char, charset_len: usize) {
    let h = unsafe { host(h) };
    if !valid(h, doc) {
        return;
    }
    if !ct.is_null() {
        h.dom.set_content_type(doc, unsafe { text(ct, ct_len) });
    }
    h.dom.set_encoding_label(doc, unsafe { text(charset, charset_len) });
}

/// A document's content type (`Document.contentType`).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_document_content_type(h: *mut c_void, doc: u32, out: *mut *const c_char, len: *mut usize) {
    let h = unsafe { host(h) };
    let s = if valid(h, doc) { h.dom.content_type(doc).to_string() } else { "text/html".to_string() };
    h.give(s, out, len);
}

/// A frame's document parsed from its HTML, scripting on (mrt_dom::Dom::parse_frame_document).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_parse_frame_document(h: *mut c_void, html: *const c_char, len: usize) -> u32 {
    let h = unsafe { host(h) };
    let html = unsafe { text(html, len) };
    h.dom.parse_frame_document(html)
}

/// What `document.write` wrote to document `doc`, parsed with scripting on into a new document,
/// with declarative shadow roots when `doc` allows them (mrt_dom::Dom::parse_scripted_document).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_parse_written_document(h: *mut c_void, doc: u32, html: *const c_char, len: usize) -> u32 {
    let h = unsafe { host(h) };
    let html = unsafe { text(html, len) };
    let allow = !valid(h, doc) || h.dom.node(doc).kind != Kind::Document || h.dom.allows_declarative_shadow_roots(doc);
    h.dom.parse_scripted_document(html, allow)
}

/// Document `doc`'s active parser (document.open, write and close; HTML #dynamic-markup-insertion):
/// `op` 0, what it has: 0 none, 1 the load's parser, 2 a script-created one; 1, a new script-created
/// parser (the caller removed the children), replacing the one it has; 2, `html` inserted at the
/// insertion point (`limit` u32::MAX) or before the last `limit` pieces of the input, returning the
/// limit to resume with (-1 with no parser); 3, parse on to `limit`
/// (`DocumentParser::resume_to`), returning the `<script>` it popped or 0, and dropping the parser
/// once the document is parsed; 4, the input is complete (document.close); 5, the parser is dropped
/// (stopped, Gecko's Terminate); 6, how many pieces of input it has left.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_write_parser(h: *mut c_void, op: i32, doc: u32, html: *const c_char, len: usize, limit: u32) -> i64 {
    let h = unsafe { host(h) };
    if !valid(h, doc) || h.dom.node(doc).kind != Kind::Document {
        return -1;
    }
    match op {
        0 => h.parsers.get(&doc).map_or(0, |(_, created)| if *created { 2 } else { 1 }),
        1 => {
            let allow = h.dom.allows_declarative_shadow_roots(doc);
            // (document.open step 18: no-quirks mode, which the parser keeps)
            if doc == mrt_style::mrt_dom::DOCUMENT { h.dom.mode = 0; } else { h.dom.document_modes.insert(doc, 0); }
            h.parsers.insert(doc, (mrt_style::mrt_dom::DocumentParser::new_script_created(doc, allow), true));
            0
        }
        2 => {
            let html = unsafe { text(html, len) };
            match h.parsers.get_mut(&doc).and_then(|(p, _)| p.insert(html, (limit != u32::MAX).then_some(limit))) {
                Some(limit) => limit as i64,
                None => -1,
            }
        }
        3 => {
            // (out of the map while it parses: the observer reaches the host, not the parser)
            let Some((mut parser, created)) = h.parsers.remove(&doc) else { return 0 };
            let mut notifier = ParserNotifier { host: h as *mut Host };
            let dom: *mut Dom = &mut h.dom;
            let script = parser.resume_to(unsafe { &mut *dom }, Some(&mut notifier), limit);
            if !parser.is_done() {
                h.parsers.insert(doc, (parser, created));
            }
            script.unwrap_or(0) as i64
        }
        4 => {
            if let Some((p, _)) = h.parsers.get_mut(&doc) {
                p.end();
            }
            0
        }
        5 => {
            h.parsers.remove(&doc);
            0
        }
        6 => h.parsers.get(&doc).map_or(0, |(p, _)| p.pieces() as i64),
        _ => -1,
    }
}

/// What the preload scan finds in the text that document `doc`'s parser has not parsed yet, but for its last
/// `limit` pieces (`DocumentParser::insert`): JSON for bridge.js's `writtenAhead`, or nothing when no
/// `blob:` URL can be in it.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_scan_pending(h: *mut c_void, doc: u32, limit: u32, out: *mut *const c_char, len: *mut usize) {
    let h = unsafe { host(h) };
    let html = h.parsers.get(&doc).map_or_else(String::new, |(p, _)| p.pending(limit));
    let found = if html.as_bytes().windows(4).any(|w| w.eq_ignore_ascii_case(b"blob")) { crate::preload_scan::scan(&html) } else { Vec::new() };
    let json = if found.is_empty() { String::new() } else { serde_json::Value::Array(found).to_string() };
    h.give(json, out, len);
}

/// Set a document's compatibility mode (document.write's doctype).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_set_document_mode(h: *mut c_void, doc: u32, mode: i32) {
    let h = unsafe { host(h) };
    if !valid(h, doc) { return; }
    if doc == mrt_style::mrt_dom::DOCUMENT { h.dom.mode = mode; } else { h.dom.document_modes.insert(doc, mode); }
}

/// A frame window's document was made (`frame` its frame element, or 0 for a root window laid out at
/// `width` by `height`): it gets its layout (DESIGN, "The frames' layout (S5)").
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_window_opened(h: *mut c_void, doc: u32, frame: u32, width: i32, height: i32) {
    let h = unsafe { host(h) };
    h.window_opened(doc, if frame == 0 { NONE } else { frame }, (width, height));
}

/// A frame window got a new document (Host::window_document_changed).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_window_document_changed(h: *mut c_void, old_doc: u32, doc: u32) {
    let h = unsafe { host(h) };
    h.window_document_changed(old_doc, doc);
}

/// The URLs of document `doc` are these from now on (`DocumentUrls`, `Host::document_urls`): the sheets
/// and the style and background attributes from before keep the old base URL.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_document_url(h: *mut c_void, doc: u32, url: *const c_char, url_len: usize, inherited: *const c_char, inherited_len: usize, follows_parent: bool) {
    let h = unsafe { host(h) };
    if !valid(h, doc) || h.dom.node(doc).kind != Kind::Document {
        return;
    }
    let urls = unsafe { DocumentUrls { url: text(url, url_len).to_string(), inherited: text(inherited, inherited_len).to_string(), follows_parent } };
    if h.document_urls.get(&doc) == Some(&urls) {
        return;
    }
    // (with the old one first: a <base href> set since the last flush keeps the URL it resolves to)
    h.update_base(doc);
    h.document_urls.insert(doc, urls);
    h.update_base(doc);
}

/// A frame window closed: its document's layout goes.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_window_closed(h: *mut c_void, doc: u32) {
    let h = unsafe { host(h) };
    h.window_closed(doc);
}

/// An element scroll container's offset in CSS px (Host::set_element_scroll).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_set_element_scroll(h: *mut c_void, id: u32, x: f64, y: f64) {
    let h = unsafe { host(h) };
    if valid(h, id) {
        h.set_element_scroll(id, x, y);
    }
}

/// The offsets scroll anchoring moved (Host::take_scroll_adjustments, flushing the page's layout first
/// with `flush`): up to `max` of them into `ids` (0 for the root) and `xy` (CSS px, two each); returns
/// how many. Those past `max` stay for the next call.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_scroll_adjustments(h: *mut c_void, flush: i32, ids: *mut u32, xy: *mut f64, clamped: *mut i32, max: usize) -> usize {
    let h = unsafe { host(h) };
    let mut all = h.take_scroll_adjustments(flush != 0);
    let rest = if all.len() > max { all.split_off(max) } else { Vec::new() };
    h.scroll_adjustments.splice(0..0, rest);
    for (i, &(node, (x, y), axes)) in all.iter().enumerate() {
        unsafe {
            *clamped.add(i) = axes;
            *ids.add(i) = if node == mrt_style::mrt_dom::DOCUMENT { 0 } else { node };
            *xy.add(2 * i) = x as f64 / 60.0;
            *xy.add(2 * i + 1) = y as f64 / 60.0;
        }
    }
    all.len()
}

/// The page's root scroll offset in CSS px (Host::set_root_scroll).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_set_root_scroll(h: *mut c_void, x: f64, y: f64) {
    let h = unsafe { host(h) };
    h.set_root_scroll(x, y);
}

/// The viewport of document `doc` (Host::viewport_of) in `out`: 1, or 0 when it has none.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_viewport(h: *mut c_void, doc: u32, out: *mut i32) -> i32 {
    let h = unsafe { host(h) };
    match h.viewport_of(doc) {
        Some((width, height)) => {
            unsafe {
                *out = width;
                *out.add(1) = height;
            }
            1
        }
        None => 0,
    }
}

/// Whether document or frame element `node` prefers, or gives, a dark scheme (Host::prefers_dark): 1 or
/// 0, or -1 for a frame element without a frame.
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_prefers_dark(h: *mut c_void, node: u32) -> i32 {
    let h = unsafe { host(h) };
    h.prefers_dark(node).map_or(-1, i32::from)
}

/// Whether the media query list `query` matches in document `doc` (Host::media_matches).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_media_matches(h: *mut c_void, doc: u32, query: *const c_char, query_len: usize) -> bool {
    let h = unsafe { host(h) };
    h.media_matches(doc, unsafe { text(query, query_len) })
}

/// The media query list `query` as `MediaQueryList.media` gives it, in `out` until the next call.
#[unsafe(no_mangle)]
extern "C" fn mrt_media_text(query: *const c_char, query_len: usize, out: *mut *const c_char, out_len: *mut usize) {
    thread_local!(static SERIALIZED: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) });
    SERIALIZED.with_borrow_mut(|kept| {
        *kept = mrt_style::cssom::media_text(unsafe { text(query, query_len) });
        unsafe {
            *out = kept.as_ptr() as *const c_char;
            *out_len = kept.len();
        }
    });
}

/// The size of the screen in CSS px (mrt_style::set_screen_size).
#[unsafe(no_mangle)]
extern "C" fn mrt_set_screen_size(width: i32, height: i32) {
    mrt_style::set_screen_size(width, height);
}

/// The refresh tick's state for the frames: `op` 0 whether a resize or a media change is pending, 1 the DOM's generation,
/// 2 flush the documents that have frames (Host::flush_frame_parents), 3 take the documents whose size
/// changed into `out` (at most `max`; returns how many), 4 give the new frame documents their first
/// size (Host::settle_first_sizes), 5 the generation of the tree and its attributes
/// (Host::members_generation), 6 that of the tree alone (Host::tree_generation), 7 as 3 for the
/// documents whose media queries may have changed (Host::take_media_changes), 64 plus a set of
/// attributes that of the tree and those attributes (Host::named_generation).
#[unsafe(no_mangle)]
extern "C" fn mrt_dom_refresh(h: *mut c_void, op: i32, out: *mut u32, max: usize) -> f64 {
    let h = unsafe { host(h) };
    match op {
        0 => (h.resizes_pending() || h.media_changes_pending()) as i32 as f64,
        1 => h.generation() as f64,
        2 => {
            h.flush_frame_parents();
            0.0
        }
        3 | 7 => {
            let docs = if op == 3 { h.take_resizes() } else { h.take_media_changes() };
            let n = docs.len().min(max);
            unsafe { std::ptr::copy_nonoverlapping(docs.as_ptr(), out, n) };
            n as f64
        }
        4 => {
            h.settle_first_sizes();
            0.0
        }
        5 => h.members_generation() as f64,
        6 => h.tree_generation() as f64,
        64..128 => h.named_generation(op as u32 - 64) as f64,
        _ => 0.0,
    }
}

#[cfg(test)]
mod bridge_wait_tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn many_short_waits_make_a_line() {
        let start = Instant::now();
        let mut waits = BridgeWaits::new(start);
        let lines: Vec<_> = (0..500).filter_map(|i| waits.add(Some("idb-result"), "{}", start + Duration::from_millis(i * 2), 2.0)).collect();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("idb-result 1000 ms in 500"), "{}", lines[0]);
    }

    #[test]
    fn spread_out_and_idle_waits_make_none() {
        let start = Instant::now();
        let mut waits = BridgeWaits::new(start);
        for i in 0..20 {
            let at = start + Duration::from_secs(i * 6);
            assert_eq!(waits.add(Some("cookie-get"), "{}", at, 300.0), None);
            assert_eq!(waits.add(None, r#"{"op":"wait","until":null}"#, at, 250.0), None);
        }
    }

    #[test]
    fn a_long_wait_names_its_address_without_the_query() {
        let start = Instant::now();
        let mut waits = BridgeWaits::new(start);
        let line = waits.add(None, r#"{"op":"fetch","url":"https://u:p@a.test/doc?token=1#x"}"#, start, 8000.0).unwrap();
        assert!(line.ends_with("longest fetch 8000 ms https://a.test/doc"), "{line}");
    }
}
