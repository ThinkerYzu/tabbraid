// The collections fixture's page script (task 0f662): ordinary page code that holds the list,
// element map and declaration objects the checkpoint saves. Live lists the runtime keeps for a node
// and key (childNodes, children, getElementsBy*, document.forms, classList, dataset, attributes,
// document.all, element.style), a static querySelectorAll snapshot, a computed declaration, an
// Attr's childNodes, expandos on lists, and a list only its expando keeps (no page reference). On
// a page with the bridge it also holds the bridge's query lists (form.elements, select.options, an
// input's labels, document.styleSheets) and sets the state that lives outside the DOM: form control
// values, checkedness and selectedness, the root and element scroll offsets and sessionStorage.
//
// A page without the bridge lacks some of these members (bridge.js puts them on the prototypes): it
// takes them from the test aid checkpointFixtureMember and names the list interfaces by script, as
// natives.js does.
var lists = { bridged: typeof checkpointFixtureMember !== "function" };
if (!lists.bridged) for (const name of ["NodeList", "HTMLCollection"]) __mrt.nativeInterface(name);
{
  const aid = lists.bridged ? null : checkpointFixtureMember;
  const member = (object, iface, name) => aid && !(name in object) ? aid(iface, name)[0] : null;
  const get = (object, iface, name) => { const f = member(object, iface, name); return f ? f.call(object) : object[name]; };
  const call = (object, iface, name, ...args) => { const f = member(object, iface, name); return f ? f.apply(object, args) : object[name](...args); };
  const list = document.getElementById("list");
  lists.childNodes = list.childNodes;
  lists.childNodes.note = "childNodes expando";
  lists.children = list.children;
  lists.byTag = document.getElementsByTagName("li");
  lists.byTagNS = call(document, "Document", "getElementsByTagNameNS", "http://www.w3.org/1999/xhtml", "li");
  lists.byClass = document.getElementsByClassName("item");
  lists.byName = call(document, "Document", "getElementsByName", "field");
  lists.forms = get(document, "Document", "forms");
  lists.snapshot = document.querySelectorAll("li");
  lists.snapshot.note = "snapshot expando";
  lists.classList = list.classList;
  lists.dataset = get(list, "HTMLElement", "dataset");
  lists.dataset.saved = "yes";
  lists.dataset.note = "dataset expando";
  // an SVG element's (task ff330: HTMLOrForeignElement's dataset is SVGElement's too)
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.id = "svg-dataset";
  document.body.appendChild(svg);
  lists.svgDataset = get(svg, "SVGElement", "dataset");
  lists.svgDataset.appSection = "mail";
  lists.svgDataset.note = "svg dataset expando";
  lists.attributes = get(list, "Element", "attributes");
  lists.all = get(document, "Document", "all");
  lists.style = list.style;
  list.style.color = "rgb(255, 0, 0)";
  lists.computed = getComputedStyle(list);
  lists.named = lists.all.namedItem("twin");
  // kept only by its expando: the runtime's list table preserves it
  document.body.children.note = "kept by expando";
  lists.expected = { items: lists.childNodes.length, li: lists.byTag.length, snapshot: lists.snapshot.length, all: lists.all.length };
}
delete globalThis.checkpointFixtureMember;
// a list with a page prototype (its method closes over no test aid)
lists.proto = Object.create(Object.getPrototypeOf(lists.children));
lists.proto.custom = function () { return "custom " + this.length; };
Object.setPrototypeOf(lists.byClass, lists.proto);
if (lists.bridged) {
  const form = document.querySelector("form");
  const select = document.querySelector("select");
  lists.elements = form.elements;
  lists.elements.note = "elements expando";
  lists.options = select.options;
  lists.labels = document.getElementById("text").labels;
  lists.sheets = document.styleSheets;
  lists.attr = document.createAttribute("data-made");
  lists.attrChildren = lists.attr.childNodes;
  // state outside the DOM: form controls (value, selection, checkedness, selectedness, a custom
  // error), a sheet object and a rule script added to it, the scroll offsets, sessionStorage
  const text = document.getElementById("text");
  text.value = "typed value";
  text.setSelectionRange(2, 5);
  text.setCustomValidity("custom error");
  document.getElementById("check").checked = true;
  document.getElementById("area").value = "typed\ntext";
  document.getElementById("out").value = "now";
  // (a range's own value, moved by a min that is gone, and where an image button was clicked)
  const range = document.getElementById("range"), image = document.getElementById("image");
  range.min = 60;
  range.min = 0;
  image.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, clientX: image.getBoundingClientRect().x + 7, clientY: image.getBoundingClientRect().y + 9 }));
  // (a file input's lists: the same objects after the restore)
  const file = document.getElementById("file");
  lists.files = file.files;
  lists.entries = file.webkitEntries;
  // (the elements set for a button's popover and command, and an open popover)
  const button = document.getElementById("button"), pop = document.getElementById("pop");
  button.popoverTargetElement = pop;
  button.commandForElement = document.getElementById("out");
  pop.showPopover();
  // (task 56a13: a modal dialog with an open popover in it, whose button opened another one)
  const dialog = document.getElementById("dialog"), [outer, inner] = dialog.children;
  // (task 35e9f: which gives the focus back to the button, and a CloseWatcher with a signal)
  button.focus();
  dialog.showModal();
  lists.watcher = new CloseWatcher({ signal: (lists.watcherEnd = new AbortController()).signal });
  outer.showPopover();
  inner.showPopover({ source: outer.firstChild });
  lists.shown = { dialog, outer, inner };
  // (task 7b792: an input with files from a DataTransfer, whose items then change; and one that is
  // only the page's)
  const picked = document.createElement("input"), transfer = new DataTransfer();
  picked.type = "file";
  picked.name = "picked";
  picked.required = true;
  transfer.setData("text", "carried");
  transfer.items.add(new File(["one"], "one.txt", { type: "text/plain", lastModified: 5 }));
  picked.files = transfer.files;
  transfer.items.add(new File(["two"], "two.txt"));
  lists.picked = picked;
  lists.transfer = transfer;
  lists.transferItem = transfer.items[1];
  lists.transferTypes = transfer.types;
  // (task 7e1656e7: a file a person chose with its folder)
  lists.folderFile = __mrt.makeBlob(Uint8Array.of(1, 2), "a/b", "deep.bin", 5, "docs/deep.bin");
  // (task ef9bb084: entries, one read; and an input as a drop of a folder leaves it, whose entries are one table's)
  lists.entry = transfer.items[1].webkitGetAsEntry();
  lists.entryReader = lists.entry.filesystem.root.createReader();
  lists.entryReader.readEntries(() => {});
  const dropped = lists.dropped = document.createElement("input");
  dropped.type = "file";
  __mrt.filePiece(1, "ZGVlcA==");
  __mrt.filesChosen(dropped, [{ name: "docs", type: "", lastModified: 0, path: "docs", size: 0, folder: true },
    { name: "deep.txt", type: "text/plain", lastModified: 5, path: "docs/deep.txt", size: 4 }], 1, true);
  lists.droppedEntry = dropped.webkitEntries[0];
  // (task 9d122: events with a DataTransfer, one made with the event)
  if (isSecureContext) {
    lists.clip = new ClipboardItem({ "text/plain": "clip", "image/png": new Blob(["png"], { type: "image/png" }) }, { presentationStyle: "inline" });
    lists.clipboard = navigator.clipboard;
  }
  lists.pasted = new ClipboardEvent("paste", { dataType: "text", data: "pasted" });
  lists.typed = new InputEvent("input", { dataTransfer: transfer });
  select.selectedIndex = 2;
  lists.sheet = document.querySelector("style").sheet;
  lists.sheet.note = "sheet expando";
  lists.sheet.insertRule("li { margin-left: 7px }", 0);
  scrollTo(0, 120);
  document.getElementById("box").scrollTop = 30;
  sessionStorage.setItem("saved", "session value");
  sessionStorage.setItem("unicode", "\u00e9\u4e2d\ud83d\ude00");
  const box = document.getElementById("box");
  lists.expected.boxChildTop = box.firstElementChild.getBoundingClientRect().top - box.getBoundingClientRect().top;
  lists.expected.listTop = document.getElementById("list").getBoundingClientRect().top;
}
