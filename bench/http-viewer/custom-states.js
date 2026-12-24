// What each element with an id matches and how the stylesheets draw it, through open shadow roots and
// same-origin frames (custom-states.html)
function matched(root) {
  const out = {}, classes = [":defined", ":state(on)", ":state(on2)", ":state(off)", ":valid", ":invalid", ":disabled", ":enabled"];
  const visit = node => {
    for (const el of node.querySelectorAll("*")) {
      if (el.shadowRoot) visit(el.shadowRoot);
      if (el.localName === "iframe") visit(el.contentDocument);
      if (!el.id || el.id.startsWith("__mrt") || !(el.localName.includes("-") || el.hasAttribute("is") || el.localName === "form" || el.localName === "fieldset")) continue;
      const s = el.ownerDocument.defaultView.getComputedStyle(el);
      out[el.id] = classes.filter(c => el.matches(c)).join("") + " " +
        [s.color, s.backgroundColor, s.borderLeftWidth, s.opacity, s.outlineStyle, s.fontStyle, s.fontWeight].join("|");
    }
  };
  visit(root);
  return out;
}
