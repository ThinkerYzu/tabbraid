// The C interface between the Rust side of mrt-js and the C++ layer over SpiderMonkey.
//
// Rust calls the mrt_js_* functions. The native functions of the DOM bindings call back into Rust
// through the mrt_dom_* functions, which Rust defines; `host` is the Rust side's page state,
// passed through untouched.
#pragma once
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct MrtJs MrtJs;

// Bytes of one realm or zone, as JS::ServoSizes groups them.
typedef struct MrtJsSizes {
  size_t gc_used, gc_unused, gc_admin, malloc_heap, non_heap;
} MrtJsSizes;

typedef struct MrtJsMemory {
  MrtJsSizes realm;  // Firefox reports this under the window: js-realm(...)
  MrtJsSizes zone;   // and this under its top-level entry: js-zone(...)
  // Free and admin bytes of the zone's GC buffer allocator, which Firefox does not report under the
  // window (and which `zone` leaves out to match).
  size_t zone_buffer_slack;
  // The wrapper cache of the C++ layer: 8 bytes per node id up to the highest one wrapped.
  size_t wrapper_cache;
  size_t reflectors, preserved;
} MrtJsMemory;

// The page's global as Gecko makes a content window's: its document's origin ("null" for an
// opaque one), whether it is a secure context, and whether it is cross-origin isolated (which
// decides the SharedArrayBuffer constructor). Firefox's answers for the page when it has a bridge.
typedef struct MrtGlobalOptions {
  const char* origin;
  size_t origin_len;
  int secure_context, cross_origin_isolated;
} MrtGlobalOptions;

// One context and one global per thread; the first call also initializes SpiderMonkey.
MrtJs* mrt_js_new(void* host, const MrtGlobalOptions* page);
// A frame's global, in the zone and compartment Gecko's SelectZone gives an in-process frame of
// the page: the page's zone, and a same-origin compartment of it when there is one. Frames are not
// run yet (stage 6 phase 3); this is the rule and its test. Returns the frame's index, -1 on failure.
int32_t mrt_js_new_frame_global(MrtJs* js, const MrtGlobalOptions* frame);
// For frame `i`: 1 in the page's zone, 2 in the page's compartment, 4 a secure context, 8 in the
// compartment of an earlier frame. -1 for a bad index.
int32_t mrt_js_frame_global_relation(MrtJs* js, int32_t i);
void mrt_js_free(MrtJs* js);
// After every context is freed, before the process exits (SpiderMonkey's helper threads hold locks
// that its static destructors would otherwise destroy).
void mrt_js_shutdown(void);
// A JavaScript context for the pattern attribute's regular expressions, on the thread that makes it
// (pattern.rs). It must be freed there, before mrt_js_shutdown.
void* mrt_regexp_context_new(void);
void mrt_regexp_context_free(void* context);
// Whether all of `value` matches `pattern`, or `pattern` is not valid: 1 or 0, -1 for no answer.
int32_t mrt_regexp_matches(void* context, const char16_t* pattern, size_t pattern_len, const char16_t* value, size_t value_len);
// Ends the match that runs, from any thread.
void mrt_regexp_interrupt(void* context);
// Run a script; false if it threw (the exception is reported to stderr and counted).
int mrt_js_eval(MrtJs* js, const char* src, size_t len, const char* filename);
// Like mrt_js_eval, and the script's value as a number in *out (NaN when it is not a number).
int mrt_js_eval_number(MrtJs* js, const char* src, size_t len, const char* filename, double* out);
// A driver script's value as UTF-8 text, valid until the next call.
const char* mrt_js_eval_string(MrtJs* js, const char* src, size_t len, const char* filename, size_t* out_len);
size_t mrt_js_errors(MrtJs* js);
// Checkpoint admission (src/checkpoint): a census of the page compartment's reachable objects by
// class on success, or the first eligibility reason. Valid until the next call on the same thread.
int mrt_js_checkpoint_fixture_census(MrtJs* js, const char** out);
int mrt_js_checkpoint_census(MrtJs* js, int timers, const char** out);
// Test fixture only. Record the root, closure, buffer cell and buffer storage addresses.
int mrt_js_checkpoint_fixture_addresses(MrtJs* js, uintptr_t out[4]);
typedef struct MrtCheckpointFixtureListener {
  uint32_t node, flags, id, next_id;
} MrtCheckpointFixtureListener;
// A test aid: the DOM fixture's one native click listener, read from the preserved reflector that
// holds it; its callback staged as checkpointListener.
int mrt_js_checkpoint_listener(MrtJs* js, MrtCheckpointFixtureListener* record);
// Checkpoint writer only. Preserved reflectors' node IDs: writes up to cap, returns the total.
size_t mrt_js_checkpoint_preserved_nodes(MrtJs* js, uint32_t* out, size_t cap);
// Checkpoint writer only. Define checkpointReflectors ([node ID, reflector] for each live cached one)
// and checkpointAttrs (the preserved attached Attrs).
int mrt_js_checkpoint_stage_reflectors(MrtJs* js);
// Checkpoint loader only. Define checkpointNatives, the loader's makers of native objects.
int mrt_js_checkpoint_stage_natives(MrtJs* js);
int mrt_js_checkpoint_parse_graph(MrtJs* js, const char* text, size_t len);
// (task 6284c) Checkpoint loader only: the value builder that makes a binary image's graph in the
// page realm without JSON (mrt_js.cpp), and checkpointNatives.fill's way back (native_checkpoint.h).
enum {
  MRT_GRAPH_UNDEFINED = 0,
  MRT_GRAPH_NULL = 1,
  MRT_GRAPH_FALSE = 2,
  MRT_GRAPH_TRUE = 3,
  MRT_GRAPH_NUMBER = 4,
  MRT_GRAPH_STRING = 5,
  MRT_GRAPH_ATOM = 6,
  MRT_GRAPH_UTF16 = 7,
  // mrt_js_fill_put only: record `number`'s cell; the value on top of the builder's stack, a tagged
  // value, decoded by restore.js's `value`
  MRT_GRAPH_REF = 8,
  MRT_GRAPH_TAGGED = 9,
};
int mrt_js_graph_begin(MrtJs* js);
void mrt_js_graph_push(MrtJs* js, int kind, double number, const char* text, size_t len);
void mrt_js_graph_array(MrtJs* js, size_t n);
void mrt_js_graph_object(MrtJs* js, size_t n);
int mrt_js_graph_finish(MrtJs* js);
void mrt_js_graph_end(MrtJs* js);
int mrt_js_fill_put(MrtJs* js, uint32_t index, int kind, double number, const char* text, size_t len);
// Implemented by the Rust loader: define record `id`'s held values on the cell checkpointNatives.fill
// was given, through mrt_js_fill_put; `data` 1 for a shaped object's values, 0 for an array's elements.
int mrt_checkpoint_fill(MrtJs* js, uint32_t id, int data);
// Frame windows in persistent checkpoints (task 5da5c)
void mrt_js_checkpoint_set_window_script(MrtJs* js, const char* src, size_t len);
size_t mrt_js_checkpoint_window_count(MrtJs* js);
struct MrtCheckpointWindow;
int mrt_js_checkpoint_window(MrtJs* js, size_t i, struct MrtCheckpointWindow* out);
const char* mrt_js_checkpoint_window_eval(MrtJs* js, size_t realm, const char* src, size_t len, size_t* out_len);
int mrt_js_checkpoint_open_window(MrtJs* js, uint32_t doc, uint32_t initial_doc, uint32_t frame, const char* origin, size_t origin_len,
                                  int secure, int isolated, int proxy, uint64_t creation, int32_t width, int32_t height);
int mrt_js_checkpoint_close_window(MrtJs* js, size_t i);
// A test aid: define checkpointFixtureMember(interface, name), a node member's unattached functions.
int mrt_js_checkpoint_fixture_members(MrtJs* js);
void mrt_js_gc(MrtJs* js);
// The page going idle: Firefox's shrinking GC when the user is inactive (the nursery shrunk, script
// sources compressed). Returns the milliseconds spent waiting for the compressions.
size_t mrt_js_idle_gc(MrtJs* js);
// One shrinking GC, without the wait (an interactive page idle a while).
// The cached window stencils dropped (memory pressure); see mrt_js.cpp.
void mrt_js_drop_window_stencils(MrtJs* js);
void mrt_js_shrink_gc(MrtJs* js);
void mrt_js_memory(MrtJs* js, MrtJsMemory* out);
// The whole runtime's memory as one JSON object (bytes) in `out`, up to `cap` bytes with the NUL;
// returns the length the whole object needs (realsite's report, GAPS A16).
size_t mrt_js_memory_detail(MrtJs* js, char* out, size_t cap);
// Heap bytes of the page's sessionStorage (all origins), which is page state.
size_t mrt_js_session_storage_bytes(MrtJs* js);

// Defined in Rust (src/host.rs). Strings passed out are UTF-8 and stay valid until the next call.
int32_t mrt_dom_kind(void* host, uint32_t id);
// 0 parent 1 first 2 last 3 next 4 prev; 5 a shadow root's host, 6 an element's shadow root (any
// mode), 7 the shadow-including parent (a shadow root's host), 8 the assigned slot (any mode),
// 9 the parent in the flat tree
uint32_t mrt_dom_link(void* host, uint32_t id, int32_t which);
int32_t mrt_dom_name(void* host, uint32_t id, const char** out, size_t* len);
// The source of bridge.js's piece `name` (task 4c904), as lib.rs builds it: a script whose value is the
// piece's function, whose first line is line `*line` of bridge.js. Null for a name the build lacks.
const char* mrt_js_piece_source(const char* name, size_t name_len, size_t* len, uint32_t* line, int32_t* in_prelude);
// The document's mode: 0 no quirks, 1 limited quirks, 2 quirks.
int32_t mrt_dom_quirks_mode(void* host);
void mrt_dom_text_content(void* host, uint32_t id, const char** out, size_t* len);
void mrt_dom_set_text_content(void* host, uint32_t id, const char* s, size_t len);
uint32_t mrt_dom_create_element(void* host, const char* tag, size_t len);
uint32_t mrt_dom_create_element_ns(void* host, int32_t ns, const char* tag, size_t len);
uint32_t mrt_dom_create_element_qualified(void* host, const char* ns, size_t ns_len, const char* prefix, size_t prefix_len,
                                          const char* local, size_t local_len);
void mrt_dom_set_element_prefix(void* host, uint32_t id, const char* prefix, size_t len);
int32_t mrt_dom_element_part(void* host, uint32_t id, int32_t part, const char** out, size_t* len);
uint32_t mrt_dom_create_text(void* host, const char* s, size_t len);
// 0 ok, 1 HierarchyRequestError, 2 NotFoundError
int32_t mrt_dom_insert(void* host, uint32_t parent, uint32_t child, uint32_t before);
// mrt_dom_insert's checks alone: 0, 1 (HierarchyRequestError) or 2 (NotFoundError).
int32_t mrt_dom_check_insert(void* host, uint32_t parent, uint32_t child, uint32_t before);
int32_t mrt_dom_check_replace(void* host, uint32_t parent, uint32_t node, uint32_t child);
int32_t mrt_dom_check_move(void* host, uint32_t parent, uint32_t node, uint32_t child);
int32_t mrt_dom_remove(void* host, uint32_t parent, uint32_t child);
// Whether the next mrt_dom_remove is moveBefore's (the element keeps its style data).
void mrt_dom_set_moving(void* host, bool moving);
int32_t mrt_dom_get_attr(void* host, uint32_t id, const char* name, size_t name_len, const char** out, size_t* len);
void mrt_dom_set_attr(void* host, uint32_t id, const char* name, size_t name_len, const char* value, size_t value_len);
void mrt_dom_remove_attr(void* host, uint32_t id, const char* name, size_t name_len);
// The first element in tree order below `root` (a document or a shadow root) with this id.
uint32_t mrt_dom_get_element_by_id(void* host, uint32_t root, const char* s, size_t len);
// attachShadow with the SR_* flags below: the shadow root, or -1 for NotSupportedError.
int64_t mrt_dom_attach_shadow(void* host, uint32_t id, uint32_t flags);
// A shadow root's SR_* flags, -1 for another node.
int32_t mrt_dom_shadow_flags(void* host, uint32_t id);
// The slots of a shadow tree in tree order, read with mrt_dom_result; returns the count.
int32_t mrt_dom_slots(void* host, uint32_t root);
// A slot's assigned nodes, read with mrt_dom_result; returns the count.
int32_t mrt_dom_assigned_nodes(void* host, uint32_t slot);
// slot.assign(...nodes): the slots to signal into the result list; returns their count.
int32_t mrt_dom_slot_assign(void* host, uint32_t slot, const uint32_t* nodes, size_t n);
// Nodes matching a selector below `root`, in tree order, at most `max` (0: all). Ids go to a list the
// caller reads with mrt_dom_result. Returns the count, or -1 for a selector that does not parse.
int32_t mrt_dom_query(void* host, uint32_t root, const char* sel, size_t len, uint32_t max);
int32_t mrt_dom_mirror_take(void* host);
uint32_t mrt_dom_result(void* host, uint32_t i);
// element.matches (closest 0: the element's id or 0) and element.closest (1: the nearest inclusive
// ancestor matching, or 0); -1 for a selector that does not parse.
int64_t mrt_dom_match(void* host, uint32_t id, const char* sel, size_t len, int32_t closest);
// The border box of an element in CSS px relative to the document (flushes style and layout);
// false when it has no frame.
int32_t mrt_dom_box(void* host, uint32_t id, double out[4]);
int32_t mrt_dom_client_scroll(void* host, uint32_t id, double out[4]);
// offsetParent (0: none) and offsetLeft, offsetTop, offsetWidth, offsetHeight (Element::GetOffsetRect)
uint32_t mrt_dom_offset_rect(void* host, uint32_t id, int32_t out[4]);
// What a ResizeObserver reads of each of n elements (ResizeObserver::CalculateBoxSize's three boxes and
// the contentRect): 11 numbers each into out, flushing their documents first if flush (src/host.rs
// mrt_dom_resize_boxes)
void mrt_dom_resize_boxes(void* host, const uint32_t* ids, size_t n, bool flush, double* out);
// IntersectionObserver's geometry for n targets of an observer of document owner with root (0: the
// implicit root): margins holds the rootMargin and the scrollMargin, each side a value and 1 for a
// percentage (16 numbers); 14 numbers each into out, in app units (src/host.rs mrt_dom_intersections)
void mrt_dom_intersections(void* host, uint32_t owner, uint32_t root, const double* margins, const uint32_t* ids, size_t n, double* out);
// elementFromPoint (multiple 0) and elementsFromPoint of root (a document or a shadow root) at (x, y) in
// CSS px: the number of elements, the first cap of them into out (src/host.rs mrt_dom_nodes_from_point)
size_t mrt_dom_nodes_from_point(void* host, uint32_t root, float x, float y, int multiple, uint32_t* out, size_t cap);
// The client rectangles of a range, x y width height each, separated by spaces, or with `one` the one
// around them; "" for none (src/host.rs mrt_dom_range_rects)
void mrt_dom_range_rects(void* host, uint32_t start, uint32_t start_offset, uint32_t end, uint32_t end_offset, bool one, const char** out, size_t* out_len);
// innerText of an element: its rendered text, or its textContent when it is not rendered (src/host.rs
// mrt_dom_inner_text)
void mrt_dom_inner_text(void* host, uint32_t id, const char** out, size_t* len);
// The frames' layout (src/host.rs, DESIGN "The frames' layout (S5)"): a frame window's document
// opened (frame 0: a root window, laid out at width by height), changed (a frame's window got a new
// document), closed; a document's viewport (flushes its frame's parent; 0 when it has none); the
// refresh tick's state (op 0 resize pending, 1 the DOM's generation, 2 flush the frames' parents, 3
// take the documents resized into out).
void mrt_dom_window_opened(void* host, uint32_t doc, uint32_t frame, int32_t width, int32_t height);
void mrt_dom_window_document_changed(void* host, uint32_t old_doc, uint32_t doc);
void mrt_dom_document_url(void* host, uint32_t doc, const char* url, size_t url_len, const char* inherited, size_t inherited_len, bool follows_parent);
void mrt_dom_window_closed(void* host, uint32_t doc);
int32_t mrt_dom_viewport(void* host, uint32_t doc, int32_t out[2]);
int32_t mrt_dom_prefers_dark(void* host, uint32_t node);
// Media query lists (src/host.rs): whether one matches in a document (flushes its frame's parent), its
// serialized text, and the screen's size in CSS px for device-width and device-height.
bool mrt_dom_media_matches(void* host, uint32_t doc, const char* query, size_t query_len);
void mrt_media_text(const char* query, size_t query_len, const char** out, size_t* out_len);
void mrt_set_screen_size(int32_t width, int32_t height);
void mrt_dom_set_root_scroll(void* host, double x, double y);
void mrt_dom_set_element_scroll(void* host, uint32_t id, double x, double y);
// The offsets scroll anchoring moved since the last call (flush: the page's layout flushed first): up
// to max into ids (0: the root) and xy (CSS px, two each); returns how many (src/host.rs).
size_t mrt_dom_scroll_adjustments(void* host, int32_t flush, uint32_t* ids, double* xy, int32_t* clamped, size_t max);
double mrt_dom_refresh(void* host, int32_t op, uint32_t* out, size_t max);
// A node's document (nsINode::OwnerDoc), its document set (a node just made), and a subtree adopted
// into a document (src/host.rs; mrt_dom::Dom::node_document, set_node_document, adopt).
uint32_t mrt_dom_node_document(void* host, uint32_t id);
void mrt_dom_set_node_document(void* host, uint32_t id, uint32_t doc);
void mrt_dom_adopt(void* host, uint32_t id, uint32_t doc);
void mrt_dom_place_in(void* host, uint32_t id, uint32_t doc);
uint32_t mrt_dom_template_owner_host(void* host, uint32_t doc);
// A document's compatibility mode (0 no quirks, 1 limited, 2 quirks); a frame's initial
// about:blank; a frame's document parsed from its HTML with scripting on (mrt_dom::Dom).
int32_t mrt_dom_document_mode(void* host, uint32_t doc);
void mrt_dom_set_document_mode(void* host, uint32_t doc, int32_t mode);
uint32_t mrt_dom_create_blank_document(void* host);
uint32_t mrt_dom_parse_frame_document(void* host, const char* html, size_t len);
// What document.write wrote to document `doc`, parsed (scripting on) with doc's "allow declarative
// shadow roots".
uint32_t mrt_dom_parse_written_document(void* host, uint32_t doc, const char* html, size_t len);
void mrt_dom_scan_pending(void* host, uint32_t doc, uint32_t limit, const char** out, size_t* len);
int64_t mrt_dom_write_parser(void* host, int32_t op, uint32_t doc, const char* html, size_t len, uint32_t limit);
uint32_t mrt_dom_parse_typed_document(void* host, const char* src, size_t len, const char* type, size_t type_len, const char* url,
                                      size_t url_len, bool scripting, bool null_on_error);
// The JS half of the bindings, to evaluate in every frame's window: 0 prelude.js, 1 bridge.js.
void mrt_js_set_window_script(MrtJs* js, int32_t which, const char* src, size_t len);
// getComputedStyle (src/host.rs mrt_dom_computed_style): op 0 the value of property `name` of element
// `id` with pseudo-element `pseudo` (flushes style and layout), op 1 its length, op 10 whether it has one, op 2 the name at index
// `name`; op 3 drains transition changes, op 4 enables transition observation, op 5 flushes its documents,
// op 12 the offset from element `id` of a mouse event at the client point `name`,
// op 13 the same without flushing the DOM's changes.
int32_t mrt_dom_computed_style(void* host, uint32_t id, int32_t op, const char* pseudo, size_t pseudo_len, const char* name,
                               size_t name_len, const char** out, size_t* out_len);
void mrt_dom_link_sheet(void* host, uint32_t id, const char* url, size_t url_len, const char* css, size_t css_len, int32_t loaded);
void mrt_console(void* host, const char* s, size_t len);
// createComment (kind 3, with its text), createCDATASection (kind 8) and createDocumentFragment (kind 5).
uint32_t mrt_dom_create_node(void* host, int32_t kind, const char* s, size_t len);
// createProcessingInstruction, createDocumentType, new Document()/createDocument (DOC_* flags)
uint32_t mrt_dom_create_pi(void* host, const char* t, size_t tl, const char* d, size_t dl);
uint32_t mrt_dom_create_doctype(void* host, const char* n, size_t nl, const char* p, size_t pl, const char* s, size_t sl);
uint32_t mrt_dom_create_document(void* host, int32_t flags);
// a node's flags (mrt_dom TEXT_CDATA, COMMENT_PI, DOC_*), -1 for no node; a doctype's ids (0 public, 1 system)
int32_t mrt_dom_node_flags(void* host, uint32_t id);
bool mrt_dom_script_started(void* host, uint32_t id, bool set);
void mrt_dom_doctype_id(void* host, uint32_t id, int32_t which, const char** out, size_t* len);
uint32_t mrt_dom_load_document(void* host, const uint8_t* bytes, size_t len, const char* type, size_t type_len, const char* url,
                               size_t url_len, uint32_t parent);
void mrt_dom_set_language_from_header(void* host, uint32_t doc, const char* value, size_t len);
void mrt_dom_content_language(void* host, uint32_t doc, const char** out, size_t* len);
uint32_t mrt_dom_load_response_document(void* host, const uint8_t* bytes, size_t len, const char* type, size_t type_len,
                                        const char* url, size_t url_len, bool html, bool nullOnError);
void mrt_dom_document_charset(void* host, uint32_t doc, const char** out, size_t* len);
void mrt_dom_encode_text(uint32_t op, const char* label, size_t label_len, const char* s, size_t s_len, const char** out, size_t* len);
// The URL parser (src/url.rs): false for a string that is no valid URL, or a setter that does nothing.
bool mrt_url_parse(const char* spec, size_t spec_len, const char* base, size_t base_len, const char** out, size_t* len);
bool mrt_url_set(const char* href, size_t href_len, uint32_t part, const char* value, size_t value_len, const char** out, size_t* len);
// src/utf8.rs; no pointer may be null
size_t mrt_utf8_unfinished(const uint8_t* bytes, size_t len);
bool mrt_utf8_is_latin1(const uint8_t* bytes, size_t len);
size_t mrt_utf8_to_latin1(const uint8_t* bytes, size_t len, uint8_t* out);
size_t mrt_utf8_to_utf16(const uint8_t* bytes, size_t len, char16_t* out, bool fatal);
// Whether a body has the hash an `integrity` asks for (src/integrity.rs)
bool mrt_integrity_matches(const char* integrity, size_t integrity_len, const uint8_t* body, size_t body_len);
void mrt_dom_document_content_type(void* host, uint32_t doc, const char** out, size_t* len);
// XSLT's result document: its content type (unless ct is null) and the encoding of a charset label
void mrt_dom_set_document_info(void* host, uint32_t doc, const char* ct, size_t ct_len, const char* charset, size_t charset_len);
uint32_t mrt_dom_clone(void* host, uint32_t id, int32_t deep, size_t* nvalues);
// innerHTML: the markup parsed as body content into a new fragment; returns the fragment.
// markup parsed into a new fragment in the context of element `context` (0: a <body>)
uint32_t mrt_dom_parse_fragment(void* host, const char* s, size_t len, uint32_t context, int32_t for_contents);
// The attribute names of an element, separated by newlines.
void mrt_dom_attr_names(void* host, uint32_t id, const char** out, size_t* len);
int32_t mrt_dom_get_attr_ns(void* host, uint32_t id, const char* ns, size_t ns_len, const char* local, size_t local_len, const char** out, size_t* len);
int32_t mrt_dom_set_attr_ns(void* host, uint32_t id, const char* ns, size_t ns_len, int32_t has_prefix, const char* prefix, size_t prefix_len,
                            const char* local, size_t local_len, const char* value, size_t value_len);
int32_t mrt_dom_remove_attr_ns(void* host, uint32_t id, const char* ns, size_t ns_len, const char* local, size_t local_len);
int32_t mrt_dom_attr_part(void* host, uint32_t id, uint32_t index, int32_t part, const char** out, size_t* len);
int32_t mrt_dom_attr_index(void* host, uint32_t id, const char* name, size_t name_len);
void mrt_dom_set_target(void* host, uint32_t doc, uint32_t element);
// A form control's state bits (FORM_* in mrt-dom's forms.rs): those of `mask` set to `bits`.
void mrt_dom_set_form_state(void* host, uint32_t id, uint32_t mask, uint32_t bits);
// An event is about to be dispatched along these nodes: the displayed text controls get their editor.
void mrt_dom_event_reaches(void* host, const uint32_t* ids, size_t n);
// Whether a text control has an editor in use, so that setting its value queues a selectionchange event.
int32_t mrt_dom_has_text_editor(void* host, uint32_t id);
// Gives an input or textarea its dirty value, with the FORM_VALUE_* bits of it.
void mrt_dom_set_dirty_value(void* host, uint32_t id, uint32_t bits, const char* value, size_t len);
// What is wrong with a control: the FORM_* bits, 1 << 17 for valueMissing, and the other validity flags
// where FORM_SET_OTHER_ERRORS has them.
int32_t mrt_dom_validity(void* host, uint32_t id);
// The numbers of an input's validation messages: least, greatest, and the valid ones below and above its value.
void mrt_dom_value_limits(void* host, uint32_t id, const char** out, size_t* len);
int32_t mrt_dom_shown_within(void* host, uint32_t root);
uint32_t mrt_dom_unlisted_open_dialog(void* host, uint32_t doc, uint32_t index);
// Adds a name to an element's custom states (ElementInternals.states, for :state()), or removes it.
void mrt_dom_set_custom_state(void* host, uint32_t id, const char* name, size_t len, int32_t on);
int32_t mrt_dom_custom_state_at(void* host, uint32_t id, uint32_t index, const char** out, size_t* len);
// An <img>'s image state for layout: status 0 no request, 1 loading, 2 loaded with its size, 3 broken.
void mrt_dom_set_image_state(void* host, uint32_t id, uint32_t status, uint32_t width, uint32_t height);
// The FORM_* bits, 1 << 16 for willValidate and 1 << 17 for valueMissing; -1 for a non-element.
int32_t mrt_dom_form_state(void* host, uint32_t id);
// A form control's form owner (0 for none), and whether it is disabled.
uint32_t mrt_dom_form_owner(void* host, uint32_t id);
// Whether that owner is not what the control's form attribute and ancestors say (the parser set it);
// for id 0, whether that is so of any control.
int32_t mrt_dom_has_hidden_form_owner(void* host, uint32_t id);
int32_t mrt_dom_control_disabled(void* host, uint32_t id);
uint32_t mrt_dom_select_options(void* host, uint32_t id, int32_t index);
int32_t mrt_dom_is_rtl(void* host, uint32_t id, const char* value, size_t len);
// The text a textarea with wrap=hard and `cols` columns submits for its value `s`, valid until the next call.
void mrt_dom_hard_wrap(const char* s, size_t s_len, uint32_t cols, const char** out, size_t* len);
// Whether `v` is a valid value of an input of type `t`: number, date, time or datetime-local.
int32_t mrt_dom_input_value_is_valid(const char* t, size_t t_len, const char* v, size_t v_len);
// The value of a color input for the string `v`, valid until the next call: flags 1 alpha, 2 display-p3, 4 its default value.
void mrt_dom_color_value(void* host, uint32_t id, int32_t flags, const char* v, size_t v_len, const char** out, size_t* len);
// A form reset of the input: the color scheme its default value goes by is its document's now.
void mrt_dom_keep_color_scheme(void* host, uint32_t id);
// The value an input has from its value attribute, valid until the next call; 0 for a number input whose
// attribute is a number at most in its language: ask with `sample`, 1.5 as that language writes it.
int32_t mrt_dom_default_input_value(void* host, uint32_t id, const char* sample, size_t sample_len, const char** out, size_t* len);
// The language `nth` of those a number input reads numbers in (it writes them in the first), valid until
// the next call; 0 when there are no more.
int32_t mrt_dom_number_language(void* host, uint32_t id, uint32_t nth, const char** out, size_t* len);
// createHTMLDocument: a new document (with a title element if has_title).
uint32_t mrt_dom_create_html_document(void* host, const char* title, size_t len, int32_t has_title);
// DOMParser's parseFromString for text/html: a new document (scripting off, no declarative shadow
// roots).
uint32_t mrt_dom_parse_document(void* host, const char* s, size_t len);
// Constructed style sheets: a new one with this text (its id), a new text for one, and the sheets a
// document or shadow root adopted (adoptedStyleSheets).
uint32_t mrt_dom_new_sheet(void* host, const char* s, size_t len);
void mrt_dom_set_sheet(void* host, uint32_t id, const char* s, size_t len);
void mrt_dom_set_adopted(void* host, uint32_t node, const uint32_t* ids, size_t n);
// The CSSOM of a style sheet (src/host.rs mrt_cssom_op): element `id`'s when `owner` is 1, else
// constructed sheet `id`; the result string in *out.
void mrt_cssom_op(void* host, int32_t op, int32_t owner, uint32_t id, const char* s, size_t len, double n,
                  const char** out, size_t* out_len);
// A <template>'s contents fragment, 0 for any other node.
uint32_t mrt_dom_template_contents(void* host, uint32_t id);
uint32_t mrt_dom_fragment_host(void* host, uint32_t id);
uint64_t mrt_dom_take_script_position(void* host, uint32_t id);
// nsUnicharUtils ToLowerCase of one character (src/host.rs).
uint32_t mrt_to_lower_case(uint32_t c);
// Whether a name is a valid custom element name.
int32_t mrt_dom_is_custom_element_name(const char* s, size_t len);
// An element's custom element state (CE_* below), -1 for a node that is not an element.
int32_t mrt_dom_ce_state(void* host, uint32_t id);
void mrt_dom_set_ce_state(void* host, uint32_t id, int32_t state);
// element.style over Stylo's declaration block (src/host.rs mrt_style_op): op 0 get, 1 priority,
// 2 set (the new attribute text in *out, returns 1 when it changed), 3 remove (the same), 4 cssText,
// 5 length, 6 item (the index in `value`), 7 whether `name` is a CSS property ("1" or "").
int32_t mrt_style_op(void* host, int32_t op, const char* css, size_t css_len, const char* name, size_t name_len,
                     const char* value, size_t value_len, int32_t important, const char** out, size_t* out_len);
// Stage 6's bridge to Firefox: sends one request line (JSON) and blocks for the reply line. Returns
// 0 when the page has no bridge (jscount and the tests).
int32_t mrt_bridge(void* host, const char* req, size_t len, bool checkpoint, const char** out, size_t* out_len);
int32_t mrt_checkpoint_services_allowed(void* host);
// (task c9ec5) the binary graph section the checkpoint writer made (checkpointGraphOut), copied by Rust
void mrt_checkpoint_graph_out(void* host, const uint8_t* data, size_t len);
// (task ecc1f) the heap image the writer made (checkpointHeapImage), copied by Rust
void mrt_checkpoint_heap_out(void* host, const uint8_t* data, size_t len);
int mrt_js_heap_image_supported(void);
int64_t mrt_js_heap_image_read(MrtJs* js, const uint8_t* data, size_t len, int contiguous, double* stats);
// Dedicated and shared workers (DESIGN, "Workers: the build plan"; GAPS B85): a worker's context and
// global, made on its own thread (worker.rs), a SharedWorkerGlobalScope when `shared`; the page's
// requests to its workers (__mrtWorker: JSON in, JSON out); what a worker hands its parent at the end
// of a task (__mrtWorkerOut).
MrtJs* mrt_js_new_worker(void* host, const MrtGlobalOptions* worker, int shared);
int32_t mrt_worker_new(void* host, const char* config, size_t config_len, const char* origin, size_t origin_len,
                       int32_t secure, int32_t isolated, double at, int32_t shared);
void mrt_worker_post(void* host, double id, const char* data, size_t len, double at);
int32_t mrt_worker_next(void* host, double now, double* at);
void mrt_worker_run(void* host, double id, const char** out, size_t* out_len);
void mrt_worker_terminate(void* host, double id);
void mrt_worker_out(void* host, const char* s, size_t len);
int32_t mrt_worker_give_turn(void* host, double ms);

#ifdef __cplusplus
}
#endif
