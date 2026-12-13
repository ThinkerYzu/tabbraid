// The natives fixture's page script (tasks 4d3d8 and c280b): ordinary page code that leaves native
// state for the checkpoint to save. Attrs detached and attached, ordinary and legacy reflectors with
// expandos and a changed prototype, the factories, events, exceptions, and listener lists on a node, a
// legacy reflector, the window and an EventTarget. natives.expected holds what the page saw, so the
// restored page can compare.
//
// It runs on a page with the bridge, which has the Attr factories, XMLSerializer and the event
// interfaces, and on a page without it, which does not. There it names the interfaces by script, as
// bridge.js does (__mrt.nativeInterface: RealmBindings' interfaces made by script, which the loader
// makes again), and the Attr factories come from a test aid, checkpointFixtureMember
// (Page::checkpoint_fixture_members), which returns the native members bridge.js would put on the
// prototypes without changing them.
var natives = { log: [], expected: {} };
var host = document.getElementById("host");
var bridged = typeof checkpointFixtureMember !== "function";
if (!bridged) {
  for (const name of ["Attr", "XMLSerializer", "ValidityState", "MouseEvent", "DeviceMotionEvent"]) __mrt.nativeInterface(name);
}
var detached, removed;
{
  const member = (iface, name) => bridged ? globalThis[iface].prototype[name] : checkpointFixtureMember(iface, name)[0];
  const createAttribute = member("Document", "createAttribute");
  const getAttributeNode = member("Element", "getAttributeNode");
  const removeAttributeNode = member("Element", "removeAttributeNode");
  const compare = member("Node", "compareDocumentPosition");
  // A detached Attr made by createAttribute, and one removed from its element.
  detached = createAttribute.call(document, "data-detached");
  detached.value = "kept while detached";
  detached.note = "detached expando";
  removed = getAttributeNode.call(host, "data-removed");
  removeAttributeNode.call(host, removed);
  natives.expected.order = compare.call(detached, removed);
  // Attached Attrs: one reached from the graph, one only the Attr cache keeps (its expando preserves it).
  natives.lang = getAttributeNode.call(host, "lang");
  getAttributeNode.call(host, "title").note = "attached expando";
}
delete globalThis.checkpointFixtureMember;

// Legacy reflectors (proxies) with expandos, and an ordinary one with a page prototype.
var select = document.querySelector("select");
select.note = "select expando";
document.querySelector("form").note = "form expando";
natives.paraProto = Object.create(HTMLParagraphElement.prototype);
natives.paraProto.custom = function () { return "custom " + this.id; };
Object.setPrototypeOf(document.getElementById("para"), natives.paraProto);
// (a prototype alone does not preserve a reflector; its expando does)
document.getElementById("para").note = "para expando";
// Reached from the graph only: the wrapper cache does not preserve it.
natives.plain = document.getElementById("plain");

// The factories and a ValidityState.
natives.implementation = document.implementation;
natives.implementation.note = "implementation expando";
natives.parser = new DOMParser();
natives.parser.note = "parser expando";
natives.serializer = new XMLSerializer();
natives.validity = bridged ? document.querySelector("input").validity : __mrtValidity(document.querySelector("input"));

// Listener lists: an EventTarget made with a page prototype, a node, a legacy reflector, the window.
function Channel() {}
Channel.prototype = Object.create(EventTarget.prototype);
Channel.prototype.kind = "channel";
natives.target = Reflect.construct(EventTarget, [], Channel);
natives.target.label = "target";
natives.onPing = function (event) { natives.log.push("ping:" + event.detail); };
natives.target.addEventListener("ping", natives.onPing);
natives.target.addEventListener("ping", { handleEvent: function (event) { natives.log.push("object:" + event.type); } }, { once: true });
natives.target.addEventListener("pong", natives.onPing, { capture: true, passive: true });
natives.target.addEventListener("gone", natives.onPing);
natives.target.removeEventListener("gone", natives.onPing);
natives.onNode = function (event) { natives.log.push("node:" + event.type + ":" + event.eventPhase); };
host.addEventListener("poke", natives.onNode, true);
host.addEventListener("poke", natives.onNode);
select.addEventListener("change", natives.onNode);
natives.onWindow = function (event) { natives.log.push("window:" + event.type); };
addEventListener("checkpoint-window", natives.onWindow);
addEventListener("checkpoint-window", natives.onPing, { once: true });

// Events: a dispatched CustomEvent, a mouse event, and a DeviceMotionEvent with its parts.
natives.event = new CustomEvent("saved", { detail: { n: 1 }, bubbles: true, cancelable: true });
document.body.dispatchEvent(natives.event);
natives.mouse = new MouseEvent("click", { clientX: 5, button: 1 });
natives.mouse.note = "event expando";
natives.motion = new DeviceMotionEvent("devicemotion", { acceleration: { x: 1, y: 2, z: 3 }, rotationRate: { alpha: 4 }, interval: 16 });
natives.acceleration = natives.motion.acceleration;

// Exceptions: made by the constructor, and thrown by the DOM.
natives.exception = new DOMException("saved message", "NotFoundError");
natives.quota = new QuotaExceededError("over quota", { quota: 10, requested: 20 });
try {
  document.createElement("1");
} catch (error) {
  natives.thrown = error;
}

// (the page's clock: a restored bridge page's never goes back)
natives.savedNow = performance.now();
natives.log.push("setup");
