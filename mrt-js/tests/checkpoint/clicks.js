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
    $("frame").contentDocument.readyState === "complete";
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
