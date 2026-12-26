// The clicks fixture's page script (task 7d843): clicks whose events the page keeps, on an image
// button that submits its form into a frame, on a label (which clicks its checkbox) and on nothing
// that is activated.
var clicksFixture = { events: {}, submits: 0, sent: 0 };
{
  const fx = clicksFixture, $ = id => document.getElementById(id);
  const frame = document.createElement("iframe");
  frame.id = "frame";
  frame.name = "answer";
  document.body.append(frame);
  // whether the frame has the answer of the last submission, whose URL says what was sent
  fx.answered = () => $("frame").contentWindow.location.search === `?at.x=7&at.y=9&item=${fx.sent}` && $("frame").contentDocument.body?.textContent === "answer" &&
    $("frame").contentDocument.readyState === "complete" &&
    $("frame").contentDocument.referrer === "http://localhost:8000/";
  // (task d9459) Three more frames, each with the answer to a form's POST at one URL. A reload of
  // #redirected and #rewritten asks for the answer with GET: it came after a redirect, or script
  // changed its history entry. #stale's entry was changed by its earlier document only, so its reload
  // would send the form again. `load(names)` submits their forms; `loaded()`: each has a new document.
  const names = ["redirected", "rewritten", "stale"], old = new Set();
  const forms = {}, doc = name => $(name).contentDocument;
  for (const name of names) {
    const el = document.createElement("iframe"), form = forms[name] = document.createElement("form");
    el.id = el.name = form.target = name;
    form.method = "post";
    form.action = "/answer.html?" + name;
    document.body.append(el, form);
  }
  fx.renew = (list, start) => {
    old.clear();
    for (const name of list) { old.add(name); doc(name).documentElement.className = "old"; start(name); }
  };
  fx.load = list => fx.renew(list, name => forms[name].submit());
  fx.loaded = () => [...old].every(name => doc(name).documentElement?.className === "" && doc(name).readyState === "complete" &&
    doc(name).body?.textContent === "answer");
  fx.replaceState = (name, state) => $(name).contentWindow.history.replaceState(state, "");
  // what a reload of each does (`__mrt.sendFormAgain`, the user's yes, does nothing when none is asked)
  fx.reload = () => fx.renew(names, name => name === "stale" ? $(name).contentWindow.__mrt.sendFormAgain(1) : $(name).contentWindow.location.reload());
  $("order").addEventListener("submit", () => { fx.submits++; });
  const keep = (id, name = id) => $(id).addEventListener("click", e => { fx.events[name] = e; }, { once: true });
  keep("buy");
  keep("label");
  keep("box");
  keep("item");
  const at = $("buy").getBoundingClientRect();
  $("buy").dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, clientX: at.x + 7, clientY: at.y + 9 }));
  $("label").click();
  $("item").dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
}
