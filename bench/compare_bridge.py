"""Pages that need the bridge (stage 6's realsite, bridge.js), against release Firefox: each case in
bench/bridge-cases/ runs in Firefox (firefox_probe.py) and in the mini runtime (mini_realsites.py),
from a local server, and the two logs it writes to `window.__log` are diffed. The binding cases
(tests/bindings.rs) cover what runs without the bridge.

  idb           IndexedDB forwarded to Firefox (SPEC decision 12): an upgrade, values of each
                structured-clone type, cursors, aborts, an explicit commit, key ranges, a versionchange
  scroll-size   clientWidth/Height and scrollWidth/Height of elements other than the scrolling element
  root-scroll-size  the scrolling element's scroll size and the page's scroll range (GAPS B215, task 9a0d7):
                content overflowing the root, absolutely positioned and fixed boxes, a scroll container's
                content, the root's and the body's overflow
  abspos        absolutely and fixed positioned boxes: offsets, static positions, sizes, containing blocks
  storage       sessionStorage (the runtime's, SPEC decision 14) and localStorage (forwarded): methods,
                named properties, the quota
  storage-edges localStorage and document.cookie edges (GAPS B161): lone surrogates, and storage events
                between the page and a same-origin frame (none to another origin of the site)
  ancestor-frame  a frame of the page's site inside another site's frame: a third party with the
                partition key's foreign-ancestor bit (API_PROCESS=all; the bridge tab has no such frame)
  cookie        document.cookie (the tab's, or the API process's with API_PROCESS=cookie): attributes,
                paths, expiry, domains, Secure and the prefixes, HttpOnly, SameSite, Partitioned, limits,
                a response's cookies (ws_echo.py), eviction, a cross-site frame's partitioned cookies
  fetch         fetch and XHR (the tab's, or the API process's with API_PROCESS=all), against ws_echo.py's /h:
                modes, credentials, CORS and preflights, exposed headers, redirects, no-cors, CORP, referrer
                policies, the request headers the server saw, cookies from responses, bodies, a cross-site script
  document-input  Document event-handler exposure, setter behavior and delegated textarea editing
  fetch-bytes   original response bytes under text MIME types, byte readers/clones/streams, UTF-8 and BOM
  websocket     WebSocket forwarded to Firefox (GAPS B70), or the API process's with API_PROCESS=all, against
                ws_echo.py: states, events, checks, a refused handshake
  websocket-policy  WebSocket beyond the protocol (GAPS B163): the document's connect-src, permessage-deflate
                both ways and its parameters, one handshake at a time per host, delayed reconnects after a refusal
  crypto        Web Crypto forwarded to Firefox, keys kept in the runtime (SPEC decision 21): the bindings,
                the sites' algorithms, keys' attributes, export, wrap, and keys used after the bridge tab
                forgot them
  blob          Blob and File from Gecko's dom/file (GAPS D84): conversions, slices, reads, and the Blobs
                Response, Request, XHR, FormData, structuredClone, postMessage and IndexedDB carry
  frame-layout  the frames' layout (DESIGN "The frames' layout (S5)"): each frame's document at its frame
                element's content box, innerWidth, client sizes, boxes, matchMedia inside it, resize
                events, a cross-origin frame's size
  frame-self-navigation  the layout of a frame's new document when the frame navigates itself and the page
                around it does not change (task ad430): location, a link, nested, another origin, hidden, resized
  frame-changes  a frame document's layout after script changes it (GAPS B231): style, class, insertions,
                text and removals in a src frame and a written frame, read at once and from the parent
  message-ports MessagePorts from Gecko's dom/messagechannel (GAPS D97): holding, the clone, transfers and
                their errors, close(), and ports to, from and between workers and a shared worker
  frame-transfers  cross-window MessagePort and ArrayBuffer transfer, queue/reply delivery and invalid transfers
  frame-names   browsing-context names: a frame's window.name from its name attribute, renames, navigation,
                and window[name] / frames[name] lookup, including reCAPTCHA's sibling lookup through its parent
  blob-workers  blob: URLs (Gecko's BlobURLProtocolHandler, GAPS D98): fetch and XHR of them, and classic,
                module and shared workers from blob: and data: URLs
  character-sets  documents' characterSet and contentType (GAPS B282): frames of legacy-encoded, BOM,
                UTF-16 and unlabelled responses, an inherited encoding, text, CSS, JSON, script, image
                and XML responses, another origin's and data: frames, and the documents script makes
  character-sets-page  a page's own document in windows-1252, decoded from its bytes (realsite --bytes)
  plugins       navigator.plugins and navigator.mimeTypes (Gecko's nsPluginArray, GAPS D99)
  worker-apis   the bridge's APIs inside a worker (W2): fetch, XHR, Blob, FileReader, FileReaderSync,
                crypto, IndexedDB, WebSocket, nested workers
  web-locks     Web Locks from Gecko's dom/locks: grants, shared and exclusive, ifAvailable, steal, signal,
                the errors, query(), a worker's lock dropped when it is terminated, a data: worker
  compression   CompressionStream and DecompressionStream (Gecko's dom/compression): each format's bytes
                and chunks, the errors, a Response over a stream (the sites' log pings), a worker
  form-owner    the form property of the form controls, legends and labels, and form-associated custom elements
                (GAPS B291, task fddfa): ElementInternals' form, callbacks, validity, labels, states and
                errors, the value submitted, reset, disabled
  form-in-table  a form misplaced in a table (GAPS B461, task 035a0): the parser makes it the owner of the
                controls in the rows; submission, validity, radio groups, and the owner after the form, a
                control or the table moves, a form attribute, cloning, DOMParser and document.write; the images
                it has by name (B466, task f1cb1)
  input-type-change  an input's value, value attribute, dirty flag, validity and selection when its type changes
                (GAPS B467, task 55d61), by each way to change the attribute, and what observers are told
  foreign-attributes  attributes in another namespace named as an element's own (GAPS B479, task 74ab0): what the
                reflecting properties, forms, slots, styles, links and scripts read, and what setting one writes
  clone-controls  the value, checkedness and dirty flags of a copied input or textarea (GAPS B478, task 4fa14), by each
                way to copy it, between windows, and in radio groups
  legacy-factories  new Image(), new Audio() and new Option() with the page's createElement, createTextNode,
                setAttribute, appendChild and media src setter replaced (GAPS B447, task 4ff7c: Fidelity's
                Ensighten watched the runtime's beacon images): none is called, and the elements' state
  dom-helpers   the runtime's table, select, cue, setHTML and title helpers with the page's createElement,
                createTextNode, createDocumentFragment, querySelector, setAttribute, appendChild, insertBefore,
                innerHTML, textContent and head replaced (GAPS B449, task c0249): none is called
  reflected-setters  the reflected-attribute setters written in JS (tabIndex, input and option defaults,
                URL parts, canvas and img sizes, contentEditable, SVG animated strings) and the dialog, details
                and setHTML attribute changes, with the page's setAttribute, setAttributeNS and removeAttribute
                replaced (GAPS B452, task d9c55): none is called
  mutation-observer-attr  MutationObserver.observe() with an Attr target (GAPS B378): XPath, owned and detached
                Attrs, the option errors, no records, and an element observer beside it
  window-event  window.event (Gecko's nsPIDOMWindowInner::SetEvent around each listener, GAPS D108): the
                listener's window, nested dispatch, shadow trees, frames, [Replaceable]
  offsets       offsetParent and offsetLeft/Top/Width/Height (Gecko's Element::GetOffsetRect, GAPS D109):
                positioned ancestors, tables, transforms, wrapped inlines, shadow trees
  trusted-types Trusted Types without a CSP (Gecko's dom/security/trusted-types, GAPS D110): the API,
                policies, the type tables, the sinks taking Trusted objects, eval, a worker
  window-external window.external (Gecko's dom/base/External.cpp): the interface-less object, its two
                methods, brand checks, a frame's object, [Replaceable]
  window-screen-xy window.screenX, screenY, screenLeft, screenTop (Gecko's GetScreenXY): values,
                aliases, getters and setters, a frame's (its top's), [Replaceable]
  trusted-types-enforced  with require-trusted-types-for and trusted-types in a <meta> CSP: every
                sink, eval and Function, the default policy, violations, a frame made by script
  style-elements  <style> elements filled by script (innerHTML, textContent, text nodes), long sheets
  fragment-context  innerHTML, outerHTML and insertAdjacentHTML parsed in their context element
                (GAPS D112): table modes, RCDATA, raw text, SVG, templates
  permissions-profile  navigator.permissions from a profile's permission manager (GAPS B166), from
                b.a.localhost with PERMISSIONS_PROFILE: the parent domain's entries, ports and schemes,
                expiry, "Always Ask" camera and microphone, permissions.default.* preferences, a worker
  idb-profile   IndexedDB databases already in the profile (GAPS B168): idb-profile-seed.html writes them in
                Firefox first; then their schemas, every stored clone type and key type, a value over the data
                threshold, Blobs and Files, index order, the key generators continued, an upgrade
                (API_PROCESS=all: with a bridge tab the page runs in that tab first and changes the databases)
  permissions-storage  navigator.permissions and navigator.storage answered by Firefox (GAPS D114): every
                PermissionName, the descriptor's conversion, brand checks, when answers resolve,
                estimate, persisted, persist, a worker
  document-all  document.all (Gecko's HTMLAllCollection, GAPS B92): emulating undefined, also in hot
                loops, the sites' tests, indexed and named lookup, item(), the legacy caller, own keys
  notification  Notification (Gecko's dom/notification): the interface, the permission and
                requestPermission answered by Firefox, the constructor's options, the `error` event, a worker
  resize-observer  ResizeObserver (Gecko's dom/base/ResizeObserver.cpp, GAPS B15): the first observation,
                the three boxes and contentRect, changes, observing again, the depth loop and its error
  hit-test      elementFromPoint and elementsFromPoint (Gecko's QueryNodesFromPoint over a display list
                built for event delivery, GAPS B15): painting order, clips, visibility, pointer-events,
                tables, generated content, frames, shadow trees
  inner-text    innerText and outerText (Gecko's GetInnerText over the frames, GAPS B15): whitespace,
                visibility, blocks and <p>, <br>, tables, form controls, not rendered, the setters
  rule-style    live CSSStyleRule declarations, nested and adopted sheets, identity and invalid setters
  secondary-sheets  CSS parsing in a createHTMLDocument document, sheet lifetime and retained rules
  insert-rule   style sheets' CSSOM (Stylo's rules, GAPS B15): a sheet's own rules, insertRule and its
                errors, deleteRule, addRule, disabled, a new sheet when the owner changes, a link's
                and a constructed sheet, the computed style after each change
  parser-position  scripts run where the parser is (GAPS B8): what each sees of the document, in the
                head, the body, a table and SVG; microtasks between scripts; a linked sheet; the parser's
                mutation records; a custom element; deferred and external scripts
  bridge-recovery  the bridge tab dropped and made again (SPEC decision 14): fetch and XHR with the
                profile's cookies, both storages, an IndexedDB database reopened, a Web Crypto key
                re-imported, an open WebSocket closed as by a network loss, against ws_echo.py
  webgl-native  WebGL run in the API process (API_PROCESS=all, GAPS B169): limits, extensions, drawing,
                framebuffers, textures from arrays, ImageData, a WebGL canvas and images (a cross-origin
                one tainted), WebGL 2's vertex arrays, instancing, uniform blocks, transform feedback,
                integer targets, samplers, queries and syncs
  canvas2d      the 2d context's API without pixels (GAPS B242: drawn by the HTTP viewer): interfaces,
                attribute defaults and ignored values, save/restore, the transform, the line dash,
                ImageData, Path2D, gradients, patterns, drawImage's and the other argument errors
  dom-parser-xml  DOMParser's XML types (GAPS B27): a DASH manifest as Facebook's video player reads
                it, entities, CDATA, SVG's namespace, the error document of XML that is not well-formed
  is-equal-node  Node.isEqualNode (GAPS B112): attributes in another order, values, children,
                text, comments, fragments, doctypes, documents, the errors, react-helmet-async's test
  touch-events  touch support as the bridge's Firefox has it: TouchEvent and the ontouch* handlers
                (none without a touchscreen), X's isTouchSupported, the pointer and hover queries
  input-events  the owner's input (Phase 5.3): clicks, typing, a checkbox, a wheel turn and a link
                done with WebDriver actions (input-events.actions.json), in Firefox's tab and in the
                bridge tab, from which the runtime gets them (realsite --interactive): each event's
                order, interface, phase, target, fields, isTrusted, the focused element, values
  click-activation  a script's click at a checkbox, a radio or a label (GAPS B251): click() and
                dispatchEvent, the toggle before listeners, its undoing when cancelled, input and change,
                indeterminate, disabled boxes, radio groups, a label's click and focus of its control
  click-targets  which element a click activates when several on its path have activation behavior
                (GAPS B290): every pair of WPT Event-dispatch-single-activation-behavior.html's
                elements, links in and around buttons and labels, a shadow tree in a submit button
  passive-listeners  addEventListener's passive option (GAPS B145): the options' reads, primitives as
                capture, preventDefault in a passive listener, the default on the window, the document,
                the root element and the body
  listener-signal  addEventListener's signal option (GAPS B109): its read, bad signals' errors, an
                aborted signal, an abort removing only its own listener, once, capture, an abort and a
                removal during a dispatch, AbortSignal.any, Reddit's pagehide/visibilitychange
  event-dispatch  dispatch as Gecko's EventDispatcher (DOM/Web IDL stage 6, task 8e05e): the dispatch and
                initialized flags, stop flags cleared after dispatch, relatedTarget retargeting and
                clearing across shadow trees, window.event for a node moved out of a shadow tree, the
                legacy webkit event types, initKeyboardEvent, a disconnected form, onbeforeunload's result
  compare-position  Node.compareDocumentPosition (task 9caa0): siblings, ancestors, text and comment nodes,
                a shadow tree, nodes of another tree
  xpath         XPath (GAPS B129, task 59913): Google Maps' preload lookup, every result type, attributes
                and an Attr context, iterator invalidation, a reused result, the core functions and
                number formatting, an XML document with a resolver, the errors, the interfaces' shape
  xslt          XSLTProcessor (task ab4dc): each output method into a fragment and a document, the
                tbody, meta and wrapper fixups, parameters of every type, sorting, numbering, keys,
                EXSLT, xsl:import, document() disabled, a recompile after the stylesheet changes, a
                fragment's script, the errors, the interface's shape
  create-event  document.createEvent over Gecko's table, initEvent, initCustomEvent, initUIEvent,
                initMouseEvent, the events' hierarchy, a UIEvent's view, defaultView, and the image's
                reflected attributes (longDesc and the others; GAPS B38, task 135a)
  botguard-reads  what YouTube's BotGuard reads, in its order, with the shape behind each read: a
                checklist that differs from Firefox until GAPS B141 to B148 are closed (task 135a)
  media-types   MIME/codec capability answers from the real Firefox bridge backend; standalone
                returns an empty support set because its HTTP viewer has no media transport
  media         media in the bridge tab (Phase 5.7, task 753cc): a plain src video and a MediaSource with
                two SourceBuffers, their metadata, appends, ranges, durations; after a click, play,
                pause, a seek, muting, a remove, endOfStream, playing to the end, replay, loop, a move
                into a new container while playing, and taking it out of the document
  mse-src-attribute  a MediaSource URL given by the src property, setAttribute and a <source> child with
                load(), then the attribute removed and load() (GAPS B428, task 44b3a: Facebook's Reels):
                sourceopen, the source's readyState and networkState, sourceclose
  scroll        scrolling (Phase 5.4, task 846d): the owner's wheel turns in the tab (scroll.actions.json)
                and the page's scrollTo, scrollBy, scrollTop, scrollIntoView: the scroll and scrollend
                events, the offsets, client rectangles of a static and a fixed box, elementFromPoint,
                IntersectionObserver entries
  scroll-anchoring  CSS scroll anchoring (GAPS B429, task f8bfa; Facebook's feed trims, task 247ec): removals,
                growth and insertions above the viewport of the document and of an element scroll
                container, overflow-anchor: none, an absolutely positioned anchor, a suppression
                trigger, a sticky box, scrollY and scrollTop right after a change, the scroll events
  select-options  <select> and <option> (Gecko's HTMLSelectElement and HTMLOptionsCollection, GAPS B211): the
                options list, each option's text, value, label and selectedness, selectedIndex and value set
                by script, add, remove, length, the Option factory, valueMissing, React-DOM's updateOptions
  focus-method  the page's focus() and blur() (GAPS B153, task 0f376): focus, blur, focusin and focusout
                with their related targets, the active element, which elements are focusable, focus()
                scrolling an element out of view to the center unless preventScroll
  html-or-foreign  HTML's HTMLOrSVGElement mixin (task ff330, Outlook's Keyborg and boot): focus, blur,
                dataset, tabIndex, autofocus and nonce owned by HTMLElement and SVGElement, not Element;
                dataset on SVG and MathML elements, focus() of SVG elements, wrong-interface calls
  element-type  the `type` attribute (task ff330): enumerated on input ("text") and button ("submit"),
                fixed on textarea, output and fieldset, strings elsewhere; React's text-input test
  text-selection  a text control's selection (GAPS B214, task 36009): selectionStart, selectionEnd and
                selectionDirection, setSelectionRange, select() and its focus, the caret after a value is
                set, the types with no text selection, the select and selectionchange events
  dom-exception DOMException and QuotaExceededError, native since task 8cf71: receivers and exceptions of a
                frame's realm, what each window throws, a deleted or redefined window.DOMException,
                the constructors' errors, the structured clone and postMessage
  class-strings Object.prototype.toString of the window, documents and nodes (GAPS B141, task e57cb): each
                interface prototype's @@toStringTag, the window's chain to Object.prototype, HTMLDocument
  tag-names     getElementsByTagName by qualified name (GAPS B233, task 90edc): names that are not CSS type
                selectors ('yt:player', YouTube's iframe API) never throw, HTML names lowercased, others exact
  node-namespaces  Node.lookupNamespaceURI, lookupPrefix and isDefaultNamespace, Node's constants on its
                prototype and Node.baseURI (B237, task 35b90: BotGuard keys on typeof img.lookupNamespaceURI)
  named-node-map  Element.attributes as a live NamedNodeMap (B237, task 35b90: BotGuard types it; it was a new
                Array): indexed and named access, visibility, own keys, iteration, methods and errors
  event-members  Event, UIEvent, MouseEvent and KeyboardEvent members beyond the basics (B237, task 35b90:
                BotGuard types createEvent's MouseEvent.pageY): legacy flags, constants, page/offset/layer points
  element-members  HTMLElement and Element members (B237, task 35b90: BotGuard samples an element's members): type
                and value of each on six elements, the reflections' parsing and setters, ARIA, popover and fullscreen
  node-lists    NodeList, HTMLCollection and the other lists as interface objects, not arrays (B237, task 35b90:
                BotGuard types childNodes): members, indexed access, iteration, form.elements, labels, anchors
  frame-root-close  a navigated frame that the runtime runs as a root window of its site's runtime
                (GAPS B254, DESIGN G3): its timers stop with its document, as Firefox discards it
  frame-first-close  a navigated frame whose runtime also runs other frames of its site as root windows
                (GAPS B257): its timers stop with its document, the other frames keep running
  frame-blank   a frame navigated to about:blank (GAPS B258): a cross-origin, a same-origin and an initial
                about:blank one get a new about:blank document of the page's origin and a load event
  frame-fallback-base  an about:blank or srcdoc frame's base URL (GAPS B383, B439): its parent's, for
                baseURI, links and URL attributes, written, with its own <base>, nested, and in another site's frame
  base-href-loads  where a document with a <base href> to another directory fetches from (GAPS B440, task
                c6e96, Fidelity's empty portfolio page): scripts before and after the <base>, modules,
                import(), stylesheets, a preload, images, script-inserted ones, fetch() and a changed <base>
  image-layout  the size of images in layout (GAPS B459, task af346, Fidelity's misplaced cards): while loading, loaded
                and broken, in blocks, flex, grid, tables, floats, with ratios and limits; img.width and height;
                ResizeObserver; src, alt and attribute changes; shadow trees and frames
  image-input   image buttons (GAPS B486): their size while loading, loaded, broken and without a src, with sizes and
                attributes; width and height; when a load starts and which event ends it, for src, type and
                insertion; a copy, a shadow tree, a frame, a click's coordinates
  svg-geometry  SVG geometry for script (GAPS B456, task 12c1f, Fidelity's empty Balance chart): getBBox of every
                shape, of text, groups, transforms, <use> and nested <svg>; the text lengths; font sizes and heights
  frame-loading  when frames load (task 9bf5c, the lazy-loading baseline): parser-created frames of this origin,
                the site and another site, srcdoc, about:blank, a hidden frame the page calls, loading=lazy near
                and far; script-inserted frames; src and srcdoc changes; WindowProxy identity; frame and page load order
  frame-form    a frame's window navigating itself to another document (GAPS B427): a form submitted in it
                (submit(), a submit button, requestSubmit, Facebook's 1 x 1 inner frame whose onload submits
                to another site), a link clicked in it, its own location to this origin, another site and
                about:blank: the frame element's load and the frame's new document
  face-features  form-associated custom elements (GAPS B464): :state() and what it restyles, a label's click,
                focus(), blur() and activeElement with a shadow root that delegates focus, ElementInternals.shadowRoot
  part-rules    ::part() rules (GAPS B476): names, states and pseudo-elements, :host::part(), exportparts through
                nested trees, the cascade's order, and restyles when a part, an export, a host or a sheet changes
  lang-restyle  :lang() rules when lang or xml:lang changes (GAPS B501): what is under the element, at any depth
                and in shadow trees, up to a nearer language, and the siblings a rule reaches from it
  pseudo-computed-style  getComputedStyle of pseudo-elements (GAPS B502): each name Firefox knows, with and without
                rules and a box, the browser's own rules for those of controls, how the argument may be
                written, changes, parts and shadow trees, and which names a style rule may use
  style-out-of-flat-tree  getComputedStyle outside the flat tree (GAPS B499): a host's child in no slot, a slot's
                unused fallback content, what is in them, as slots come and go, animated, and the children of
                elements Firefox gives a shadow tree of its own (video, textarea, text and date inputs)
  scroll-into-view-slotted  scrollIntoView of slotted elements (GAPS B500): the scroll containers around the slot, in open and
                closed shadow roots, named, manual and nested slots, fallback content, and an element in no slot
  reaction-order  custom element reactions when innerHTML and its neighbours (outerHTML, insertAdjacentHTML,
                setHTMLUnsafe, replaceChildren, textContent) replace custom elements (GAPS B465): the callbacks'
                order, the tree each one sees, and the mutation records
  text-reuse    the setters that keep an element's text node and change its data, and those that replace it (GAPS
                B477): of <style>, <script>, <title>, <textarea> and <output>, over several kinds of children;
                the mutation records, ranges, the style sheet, a script that gets its text late
                (GAPS B503): the getters over the same children, and document.title in HTML, SVG and XML documents
  form-data     a form's data (GAPS B463): fieldset.elements, new FormData(form) and the formdata event, the bytes
                the server gets of a binary File from a form, fetch and XMLHttpRequest, an <output> and its form's reset
  form-target   links and forms whose target names a frame (GAPS B462): GET and POST and its encodings, a submit
                button's formtarget, <base target>, renamed, nested, sibling and still loading frames, frames
                of the site and of another site, redirects, referrers, and a frame's own POST
  form-encoding  the encoding a form is submitted in (GAPS B469): accept-charset, the document's, _charset_, characters
                outside it, file names, the action's query
  url-encoding  the encoding of a URL's query (GAPS B482): what links, reflected attributes, location, history and new URL
                give, and what the server gets of loads, requests, workers and navigations, in documents of five encodings
  form-values   the values of a form's entry list with rules of their own (GAPS B471): dirname and an element's
                direction, an image button's click point, range and color inputs' values
  body-used     a body is read once (GAPS B483), in the page and in a worker: bodyUsed, a second read, clone(),
                new Request and fetch with a used Request, Response.body, Cache Storage, compileStreaming
  body-blob-type  the type of a body's blob() and of XMLHttpRequest's blobs (GAPS B484), in the page and in a worker:
                parameters, quotes and lists of types, the charset of a list, blob: and data: URLs, overrideMimeType
  url-search-params  the strings URLSearchParams parses (GAPS B485), in the page and in a worker: malformed escapes,
                bytes that are not UTF-8, a BOM, lone surrogates, a URL's searchParams
  body-form-data  Response.formData() and Request.formData() (GAPS B470), in the page and in a worker: content types,
                the headers, boundaries and line breaks of multipart parts, URL-encoded bodies, streams
  beacon-body   navigator.sendBeacon's data (GAPS B472): the content type and bytes the server gets of strings, buffers,
                Blobs, URLSearchParams and FormData, the preflight a Blob's type needs at another origin, and the errors
  form-double-submit  form.submit() in a listener of a click that submits the form too (GAPS B468): one submission
                is made, the click's, or the listener's last one when the click or its submit event is canceled;
                which controls' clicks do this, clicks in clicks, and forms and buttons that move
  textarea-wrap  the text a textarea with wrap=hard submits (GAPS B489): which wrap and cols values count, and where
                its lines break in spaces, long words, wide and combining characters, emoji and other scripts
  input-members  the members of the form controls' interfaces (GAPS B488, B277): an input's list, files, valueAsDate,
                valueAsNumber, stepUp and stepDown, and the properties that reflect attributes
  input-sanitize  what is kept of a value given to a number, date, time, datetime-local, email or color input (GAPS
                B490): from script, the attribute, a reset and a change of type, by the page's language, and what is missing
  click-position  the coordinates of the event of element.click(), all 0 (GAPS B487), beside those of a label's
                click and of events the page makes;
  submit-event  a submit event the page dispatches at a form (GAPS B480): it submits the form unless it is canceled;
                which events do, the submitter, form.submit() in its listeners, and submit events and clicks
                in one another
  form-resubmit  a form submitted again (GAPS B481): the last submission of a task wins, one made while the last
                one loads in its target is dropped; what makes the form forget it, and other navigations
                of the target
  frame-identity  a frame's WindowProxy across navigations (GAPS B260): a contentWindow saved before a frame
                moves between a same-origin document and a cross-origin one (its own runtime) is still its
                contentWindow and frames[i], reaches its current document and has that origin's access rules
  frame-top-walk  parent walks from a frame of another origin and from an about:blank and a srcdoc frame in it up
                to top (GAPS B376, task ff3fd: Open Measurement's walkUpWindows), the frame of the page's site
                and of another site: the top a window sees and its parent's parent are one object
  rejection-frames  unhandledrejection and rejectionhandled at the promise's own window (GAPS B335): a
                same-origin frame, another origin of the site, another site (with FRAMES_IN_PAGE=1, in
                the page's runtime)
  window-named  named access on Window (GAPS B66): elements by id and name as window properties, frames
                first, shadow trees left out, and the WindowProperties object's internal methods
  svelte-apis   what Yahoo Finance's Svelte updates needed (task 2b4ea, B362): SVGAElement with href and target,
                performance.mark and measure with their entries and errors, HTMLDialogElement's show, showModal,
                close, requestClose and returnValue
  webkit-line-clamp  -webkit-line-clamp and the legacy -webkit-box (task 1e33a, B356): clamped blocks and an
                inline clamp (heights, scroll heights, baselines), fixed and max heights, a nested block, and
                a -webkit-box's orient, flex, pack, direction, ordinal group and inline children

Each case has its own servers, ports, profile copies and logs, so --jobs cases run at once, and so can two
runs of this script. A case file NAME.in is served as NAME with the ports filled in: @PAGE_PORT@,
@OTHER_PORT@, @WS_PORT@ and @WS2_PORT@ (Ports).

usage (from a Firefox source tree):
  FIREFOX_BIN=.../firefox xvfb-run -a ./mach python /path/to/bench/compare_bridge.py [--jobs N] [--logs DIR] [CASE ...]
Prints each case's diff (a line count when the logs agree) and exits 1 if any differs; with API_PROCESS, a case the
runtime ran without a bridge tab says so, and one that made a tab names the request that needed it.
"""
import argparse, collections, concurrent.futures, difflib, json, os, re, shutil, socket, subprocess, sys, tempfile, time

HERE = os.path.dirname(os.path.abspath(__file__))
CASES = os.path.join(HERE, "bridge-cases")
sys.path.insert(0, os.path.join(HERE, "..", "tools"))
import run_tests

# The ports of a case's own servers, which the kernel picks: `page` serves the case, `other` the same
# files as another origin of the site (sframes), `ws` is bench/ws_echo.py (websocket, DOC_CASES) and
# `ws2` a second one, another origin of the site that takes POSTs (form-target).
Ports = collections.namedtuple("Ports", "page other ws ws2")


def lines(text, tag):
    for line in reversed(text.splitlines()):
        if tag in line:
            return json.loads(line.split(tag, 1)[1].strip())
    return None


# what some cases are loaded with after their path: a fragment, which the document keeps (location,
# GAPS D71); the ports of the other servers, as {other}, {ws} and {ws2}
URL_SUFFIXES = {"form-target": "?ws2={ws2}", "character-sets": "?other={other}", "location": "#inbox", "sframes": "?other={other}", "frame-self-navigation": "?other={other}", "xsite": "?other={other}", "rejection-frames": "?other={other}", "frame-top-walk": "?other={other}", "websocket": "?ws={ws}", "worker-apis": "?ws={ws}", "bridge-recovery": "?ws={ws}", "cookie": "?ws={ws}", "fetch": "?ws={ws}", "body-blob-type": "?ws={ws}", "fetch-bytes": "?ws={ws}", "images-api": "?ws={ws}", "images-formats": "?ws={ws}", "storage-edges": "?other={other}", "fetch-xframe": "?ws={ws}", "webgl-native": "?other={other}", "cross-compartment-events": "?other={other}"}


# a case whose document needs response headers: served by ws_echo.py's /doc/ with <case>.html.headers
DOC_CASES = ("beacon-body", "form-target", "form-double-submit", "submit-event", "form-resubmit", "form-data", "form-encoding", "url-encoding", "fetch-policy", "fetch-coep", "fetch-coep-cl", "websocket-policy")


# a case loaded from another host than localhost (permissions-profile: a subdomain of a subdomain,
# so that its parent a.localhost is not the base domain's public suffix)
CASE_HOSTS = {"permissions-profile": "b.a.localhost"}

# permissions-profile's profile, for both sides (REALSITES_PROFILE): moz_perms rows (origin, type,
# action, expireType, expireTime; {page} is the port) and user.js preferences. Firefox's schema 13.
PERMISSIONS_PROFILE = {
    "perms": [
        ("http://b.a.localhost:{page}", "microphone", 3, 0, 0),            # "Always Ask": granted
        ("http://b.a.localhost:{page}", "camera", 2, 1, 1000),             # expired: the parent's
        ("http://a.localhost:{page}", "camera", 3, 0, 0),
        ("http://a.localhost:{page}", "desktop-notification", 1, 0, 0),
        ("http://a.localhost:{page}", "persistent-storage", 1, 0, 0),
        ("http://a.localhost:{page}", "midi", 1, 0, 0),
        ("http://b.a.localhost:{page}", "midi-sysex", 2, 0, 0),
        ("http://a.localhost:1", "loopback-network", 2, 0, 0),   # another port
        ("https://a.localhost:{page}", "local-network", 2, 0, 0),         # another scheme
    ],
    "prefs": {"permissions.default.geo": 2, "permissions.default.screen-wake-lock": 2,
              "permissions.default.microphone": 2, "permissions.default.local-network": 2},
}


def make_profile(spec, path, ports):
    import sqlite3
    os.makedirs(path)
    db = sqlite3.connect(os.path.join(path, "permissions.sqlite"))
    db.executescript("""CREATE TABLE moz_perms ( id INTEGER PRIMARY KEY,origin TEXT,type TEXT,permission INTEGER,expireType INTEGER,expireTime INTEGER,modificationTime INTEGER);
        CREATE TABLE moz_hosts ( id INTEGER PRIMARY KEY,host TEXT,type TEXT,permission INTEGER,expireType INTEGER,expireTime INTEGER,modificationTime INTEGER,isInBrowserElement INTEGER);
        CREATE TABLE moz_origin_interactions ( origin TEXT PRIMARY KEY,lastInteractionTime INTEGER);
        PRAGMA user_version = 13;""")
    db.executemany("INSERT INTO moz_perms (origin, type, permission, expireType, expireTime, modificationTime) VALUES (?, ?, ?, ?, ?, 0)",
                   [(origin.format(**ports._asdict()), *rest) for origin, *rest in spec["perms"]])
    db.commit()
    db.close()
    with open(os.path.join(path, "user.js"), "w") as f:
        for name, value in spec["prefs"].items():
            f.write(f"user_pref({json.dumps(name)}, {json.dumps(value)});\n")


CASE_PROFILES = {"permissions-profile": PERMISSIONS_PROFILE}

# environment for the runtime's side of a case (class-strings: no missing-API log, whose proxies sit
# in the prototype chains the case walks; form-target: requests as navigations, which a tab's fetch is not)
CASE_ENVS = {"class-strings": {"MISSING_LOG": "0"}, "form-target": {"API_PROCESS": "all"}, "form-double-submit": {"API_PROCESS": "all"}, "submit-event": {"API_PROCESS": "all"}, "form-resubmit": {"API_PROCESS": "all"}, "form-data": {"API_PROCESS": "all"}, "beacon-body": {"API_PROCESS": "all"}, "form-encoding": {"API_PROCESS": "all"}, "url-encoding": {"API_PROCESS": "all"}, "body-used": {"API_PROCESS": "all"}, "body-blob-type": {"API_PROCESS": "all"}}

# a case whose profile Firefox makes by running a page (<case>-seed.html) on a fresh one: what that page
# stores (idb-profile: IndexedDB databases) is then in each side's copy
CASE_SEEDS = ("idb-profile",)


def seed_profile(case, path, ports, env):
    os.makedirs(path + ".empty")
    probe = path + ".probe.js"
    open(probe, "w").write("return window.wrappedJSObject.__log ? Array.from(window.wrappedJSObject.__log) : null;")
    out = subprocess.run([*run_tests.NO_FSYNC, sys.executable, os.path.join(HERE, "firefox_probe.py"), case + "-seed", f"http://localhost:{ports.page}/{case}-seed.html", probe],
                         cwd=os.path.dirname(path),
                         env=dict(env, STEPS="2", EVERY="4", SAVE_PROFILE=path, REALSITES_PROFILE=path + ".empty"), capture_output=True, text=True)
    if not os.path.isdir(path) or "seeded" not in out.stdout:
        raise RuntimeError(f"the seed page did not finish in Firefox:\n{out.stdout}{out.stderr[-2000:]}")


# how long a case with input runs in the runtime (INTERACTIVE_S), when 8 s is not enough
INTERACTIVE_SECONDS = {"scroll": "16", "media": "36"}
# when Firefox's tab is read (firefox_probe.py's EVERY, twice), for a case that runs longer than 12 s
PROBE_EVERY = {"form-resubmit": "16", "media": "16", "websocket-policy": "14", "frame-form": "20", "form-target": "30", "form-data": "20", "beacon-body": "12", "form-encoding": "15", "url-encoding": "20", "form-values": "12", "image-input": "12"}


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def site(tmp):
    """The cases' files, as links; <name>.in is the file <name> with the case's ports to fill in"""
    root = os.path.join(tmp, "site")
    shutil.copytree(CASES, root, copy_function=os.symlink)
    return root


def fill_ports(root, ports):
    for name in os.listdir(root):
        if name.endswith(".in"):
            text = open(os.path.join(root, name)).read()
            for key, port in ports._asdict().items():
                text = text.replace(f"@{key.upper()}_PORT@", str(port))
            open(os.path.join(root, name[:-3]), "w").write(text)


def start_servers(root, servers):
    """Start the case's four servers on `root`, adding each process to `servers`; returns their ports"""
    page = [sys.executable, "-u", "-m", "http.server", "0", "-d", root]
    echo = [sys.executable, "-u", os.path.join(HERE, "ws_echo.py"), "0", root]
    for command in (page, page, echo, echo):
        servers.append(subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True))
    # (each prints a line with its port once it listens)
    return Ports(*(int(re.search(r"port (\d+)", s.stdout.readline())[1]) for s in servers))


def run(case, tmp, ports):
    """The case's log in Firefox and in the mini runtime (None when one wrote none). A case with
    <case>.actions.json gets that input (input_actions.py): in Firefox's tab after load, and in the
    bridge tab of an interactive run (INTERACTIVE_S seconds) for the runtime.

    Everything a side writes is in `tmp`: Firefox's copy of the profile (Marionette makes one for each
    start) through TMPDIR, gecko.log through the current folder, the runtime's logs through MINI_DIR."""
    host = CASE_HOSTS.get(case, "localhost")
    url = (f"http://localhost:{ports.ws}/doc/{case}.html" if case in DOC_CASES else f"http://{host}:{ports.page}/{case}.html") + URL_SUFFIXES.get(case, "").format(**ports._asdict())
    work = os.path.join(tmp, "tmp")
    os.makedirs(work)
    logs = os.path.join(tmp, "logs")
    # Marionette's port: firefox_probe.py and mini_realsites.py run one after the other
    env = dict(os.environ, TMPDIR=work, MARIONETTE_PORT=str(free_port()), **{run_tests.MARK: tmp})
    for key in ("FIREFOX_BIN", "REALSITES_PROFILE", "REALSITE_BIN", "API_BIN"):  # (paths, and the current folder changes)
        if env.get(key):
            env[key] = os.path.abspath(env[key])
    # one copy for each side: Firefox writes to its profile
    profile, mini_profile = {}, {}
    if case in CASE_PROFILES:
        profile = dict(REALSITES_PROFILE=os.path.join(tmp, "profile-firefox"))
        mini_profile = dict(REALSITES_PROFILE=os.path.join(tmp, "profile-mini"))
        for side in (profile, mini_profile):
            make_profile(CASE_PROFILES[case], side["REALSITES_PROFILE"], ports)
    if case in CASE_SEEDS:
        seeded = os.path.join(tmp, "profile-seeded")
        seed_profile(case, seeded, ports, env)
        profile = dict(REALSITES_PROFILE=os.path.join(tmp, "profile-firefox"))
        mini_profile = dict(REALSITES_PROFILE=os.path.join(tmp, "profile-mini"))
        for side in (profile, mini_profile):
            shutil.copytree(seeded, side["REALSITES_PROFILE"])
    actions = os.path.join(CASES, case + ".actions.json")
    with_input = dict(INPUT_ACTIONS=actions) if os.path.exists(actions) else {}
    probe = os.path.join(tmp, "probe.js")
    open(probe, "w").write("const l = window.wrappedJSObject.__log; return l ? 'CASELOG ' + JSON.stringify(Array.from(l)) : null;")
    probe_log = os.path.join(tmp, "firefox.log")
    with open(probe_log, "w") as log:
        subprocess.run([*run_tests.NO_FSYNC, sys.executable, os.path.join(HERE, "firefox_probe.py"), case, url, probe], cwd=tmp,
                       env=dict(env, STEPS="2", EVERY=PROBE_EVERY.get(case, "6"), **with_input, **profile), stdout=log, stderr=log)
    # firefox_probe.py prints "<seconds> <JSON of what the probe returned>"; the last log wins
    firefox = None
    for line in open(probe_log, errors="replace"):
        try:
            value = json.loads(line.split(" ", 1)[1])
        except (IndexError, ValueError):
            continue
        if isinstance(value, str) and value.startswith("CASELOG "):
            firefox = json.loads(value[len("CASELOG "):])
    after = os.path.join(tmp, "after.js")
    open(after, "w").write('(function(){ console.log("CASELOG " + JSON.stringify(window.__log || null)); })();')
    with open(os.path.join(tmp, "mini.log"), "w") as log:
        subprocess.run([*run_tests.NO_FSYNC, sys.executable, os.path.join(HERE, "mini_realsites.py")], cwd=tmp, stdout=log, stderr=log,
                       env=dict(env, **mini_profile, EXTRA_SITES=json.dumps({case: url}), ONLY=case, MINI_OUT=os.path.join(tmp, "mini.json"),
                                MINI_DIR=logs, MRT_CONSOLE_DIR=os.path.join(tmp, "console"), MRT_EVAL_AFTER=after, REALSITE_ARGS="--console", WALL_LIMIT="300", **CASE_ENVS.get(case, {}),
                                **(dict(with_input, INTERACTIVE="1", INTERACTIVE_S=INTERACTIVE_SECONDS.get(case, "8")) if with_input else {})))
    try:
        mini = lines(open(os.path.join(logs, case + ".log"), errors="replace").read(), "CASELOG ")
    except FileNotFoundError:
        mini = None
    # whether the runtime's side had a bridge tab (with API_PROCESS, a run may need none)
    try:
        tab = json.load(open(os.path.join(tmp, "mini.json")))[case].get("bridge_tab")
    except (OSError, ValueError, KeyError):
        tab = None
    return firefox, mini, tab


def compare(case, keep, folders):
    """Run a case with servers and a folder of its own: (whether the sides are the same, what to print).
    The logs of a case that is not the same go to `keep`/<case>."""
    tmp = tempfile.mkdtemp(prefix="cb-")
    folders.add(tmp)
    servers = []
    same = False
    try:
        root = site(tmp)
        ports = start_servers(root, servers)
        fill_ports(root, ports)
        firefox, mini, tab = run(case, tmp, ports)
        if firefox is None or mini is None:
            text = f"{case}: no log from " + " and ".join(name for name, log in (("firefox", firefox), ("the mini runtime", mini)) if log is None)
        else:
            diff = list(difflib.unified_diff(firefox, mini, "firefox", "mini", lineterm=""))
            made = (tab or {}).get("made")
            note = "" if made in (None, "at start") else " (no bridge tab)" if made is False else f" (a bridge tab made for {tab['by'].get('op')})"
            text = f"{case}{note}: " + ("\n".join(diff) if diff else f"{len(firefox)} lines, the same on both sides")
            same = not diff
    except Exception as e:
        text = f"{case}: {type(e).__name__}: {e}"
    finally:
        run_tests.end_processes(tmp, 2)
        for server in servers:
            server.kill()
            server.wait()
            server.stdout.close()
        if keep and not same:
            kept = os.path.join(keep, case)
            os.makedirs(kept, exist_ok=True)
            for name in ("firefox.log", "mini.log", "mini.json", "gecko.log", os.path.join("logs", case + ".log")):
                if os.path.exists(os.path.join(tmp, name)):
                    shutil.copyfile(os.path.join(tmp, name), os.path.join(kept, "runtime.log" if name.startswith("logs") else name))
            text += f"\n(logs: {kept})"
        shutil.rmtree(tmp, ignore_errors=True)
        folders.discard(tmp)
    return same, text


def main():
    p = argparse.ArgumentParser(description="Compare the cases of bench/bridge-cases/ in Firefox and in the mini runtime. Two runs can go on at once.")
    p.add_argument("cases", nargs="*", metavar="CASE")
    p.add_argument("-j", "--jobs", type=int, default=3, help="cases at once, each with one Firefox (%(default)s)")
    p.add_argument("--logs", metavar="DIR", help="keep the logs of a case that differs or gives none, in DIR/CASE")
    args = p.parse_intermixed_args()
    # a page named *-child.html or *-middle.html is loaded by a case (a frame's src), and *-seed.html makes a case's
    # profile (CASE_SEEDS): not cases; controls-restore needs a driver that reloads (test_runtime_control.py)
    names = {f.removesuffix(".in")[:-5] for f in os.listdir(CASES) if f.endswith((".html", ".html.in"))}
    cases = args.cases or sorted(n for n in names if not n.endswith(("-child", "-middle", "-seed")) and not n.startswith("controls-restore"))
    unknown = [c for c in cases if c not in names]
    if unknown:
        p.error("no such case: " + ", ".join(unknown))
    run_tests.stop_on_signals()
    failed = 0
    folders = set()
    with concurrent.futures.ThreadPoolExecutor(max(1, args.jobs)) as pool:
        waiting = [pool.submit(compare, case, args.logs and os.path.abspath(args.logs), folders) for case in cases]
        try:
            for future in waiting:
                same, text = future.result()
                print(text, flush=True)
                failed += not same
        except KeyboardInterrupt:
            print("interrupted: the cases that follow have no result", flush=True)
            for future in waiting:
                future.cancel()
            while not all(future.done() for future in waiting):
                for tmp in list(folders):
                    run_tests.end_processes(tmp, 0)
                time.sleep(0.1)
            return 2
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
