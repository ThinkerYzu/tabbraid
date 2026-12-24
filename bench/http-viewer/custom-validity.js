// What each element with an id matches, how the stylesheet draws it and its validation message, through
// open shadow roots and same-origin frames (custom-validity.html)
function matched(root) {
  const out = {}, classes = [":valid", ":invalid", ":disabled"];
  const visit = node => {
    for (const el of node.querySelectorAll("*")) {
      if (el.shadowRoot) visit(el.shadowRoot);
      if (el.localName === "iframe") visit(el.contentDocument);
      if (!el.id || !/^(input|select|textarea|button|fieldset|output|form)$/.test(el.localName)) continue;
      const s = el.ownerDocument.defaultView.getComputedStyle(el);
      out[el.id] = classes.filter(c => el.matches(c)).join("") + " " + s.outlineStyle + "|" + s.color + "|" + (el.validationMessage ?? "");
    }
  };
  visit(root);
  return out;
}
