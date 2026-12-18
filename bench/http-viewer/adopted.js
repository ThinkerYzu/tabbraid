// Shared by the HTTP viewer and the privileged mirror sandbox. Construct in the
// destination document's realm: adopting sheets from the outer viewer is refused.
//
// The viewer builds a frame's document in a windowless holder until its frame is
// in the copy (viewer.js frameDocument), and Gecko clears a shadow root's adopted
// sheets when the root moves to another document (ShadowRoot::NodeInfoChanged).
// So each root's wanted sheets are kept, built only once its document has a window,
// and built again after a move (remirrorAdoptedSheets).
const adoptedWanted = new WeakMap(), adoptedBuiltIn = new WeakMap();
function mirrorAdoptedSheets(root, descriptors) {
  if (!descriptors) return;
  adoptedWanted.set(root, descriptors);
  const doc = root.ownerDocument, win = doc.defaultView;
  if (!win) { adoptedBuiltIn.delete(root); return; }
  const Sheet = win.CSSStyleSheet;
  root.adoptedStyleSheets = descriptors.map(({text, media, disabled}) => {
    const sheet = new Sheet({media, disabled});
    sheet.replaceSync(text);
    return sheet;
  });
  adoptedBuiltIn.set(root, doc);
}
// Builds the wanted sheets of every shadow root in `container` (nested roots too)
// whose sheets are missing or were built in another document. Call after moving
// nodes into a document that has a window.
function remirrorAdoptedSheets(container) {
  const doc = container.ownerDocument || container;
  if (!doc.defaultView) return;
  const walker = doc.createTreeWalker(container, 1);
  for (let el = walker.currentNode; el; el = walker.nextNode()) {
    const root = el.shadowRoot;
    if (!root) continue;
    if (adoptedWanted.has(root) && adoptedBuiltIn.get(root) !== root.ownerDocument) mirrorAdoptedSheets(root, adoptedWanted.get(root));
    remirrorAdoptedSheets(root);
  }
}
