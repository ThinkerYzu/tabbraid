// The frames fixture (task 5da5c): a bridge page with two same-origin frames, made by script once the
// page's document loaded. `framesFixture.arm()` runs once the srcdoc frame's document has loaded.
//
// - #inner: a srcdoc frame whose script makes a counter function, a global let, a listener on its
//   paragraph and a long timeout, and renames its window
// - #blank: an about:blank frame the page holds by its WindowProxy, with a function and an array made
//   in its realm and an object of the page's put on its window
// The page adds a listener to the frame's paragraph from its own realm.
globalThis.framesFixture = (() => {
  const log = [];
  const inner = document.createElement("iframe");
  inner.id = "inner";
  inner.srcdoc = "<p id=p>in frame</p><script>var count = 1; function next() { return count++; }" +
    " let state = { seen: [] };" +
    " document.getElementById('p').addEventListener('click', e => state.seen.push('frame:' + e.type));" +
    " setTimeout(() => parent.framesFixture.log.push('frame timer'), 2000); window.name = 'renamed';<\/script>";
  document.body.append(inner);
  const blank = document.createElement("iframe");
  blank.id = "blank";
  document.body.append(blank);
  const fixture = { log, held: blank.contentWindow, expected: 1, data: { fromTop: 1 } };
  fixture.arm = () => {
    const win = inner.contentWindow;
    fixture.next = win.next;
    fixture.made = blank.contentWindow.eval("(function made(n) { return n * 2; })");
    fixture.frameArray = blank.contentWindow.eval("[1, 2, 3]");
    blank.contentWindow.data = fixture.data;
    win.document.getElementById("p").addEventListener("click", () => log.push("top listener"));
  };
  return fixture;
})();
