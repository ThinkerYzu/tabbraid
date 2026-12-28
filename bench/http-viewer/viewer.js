"use strict";
// Only this service's code runs in the outer page. The mirrored document lives
// in a frame with scripts, forms, popups and navigation privileges disabled. In WebKit its scripts are
// stopped by the CSP of /frame alone (allowListeners).
const token = new URL(location.href).searchParams.get("token") || "";
const frame = document.getElementById("page"), status = document.getElementById("status");
const select = document.getElementById("runtime"), connect = document.getElementById("attach"), disconnect = document.getElementById("detach");
const back = document.getElementById("back"), forward = document.getElementById("forward"), reload = document.getElementById("reload");
const openWindowButton = document.getElementById("open-window");
const stopScript = document.getElementById("stop-script");
let historyState = null, historyPending = null;
// A page script past the runtime's limit (GAPS B448): what the last poll said of it, {id, seconds}.
// The page answers nothing until it ends, so the user is offered to stop it, as Firefox offers.
let slowScript = null;
function showSlowScript(slow) {
  if (slowScript && !slow) status.title = status.textContent = "Synchronizing…";  // (connectedStatus follows once ready)
  if (!slow || slow.id !== slowScript?.id) stopScript.disabled = false;
  slowScript = slow || null;
  stopScript.hidden = !slow;
  if (slow) status.title = status.textContent = stopScript.disabled ? "Stopping the script…"
    : `A script on this page has been running for ${slow.seconds} s`;
}
stopScript.onclick = () => {
  if (!session || !slowScript) return;
  stopScript.disabled = true;
  showSlowScript(slowScript);
  api("stop-script", {session, id: slowScript.id}).catch(() => { stopScript.disabled = false; });
};
// Whether to send a form again, to reload the page or frame that is its answer: {id, url}, as the last
// poll said, until the user answers. The page goes on meanwhile. The bar lies over it, so that it
// keeps its size, and takes no focus from it: a key typed for the page must not answer.
const questionBar = document.getElementById("question");
let question = null;
function showQuestion(asked) {
  if (asked?.id === question?.id) return;
  question = asked || null;
  questionBar.hidden = !question;
  if (question) document.getElementById("question-text").textContent =
    `To show ${question.url} again, the form must be sent again. That repeats what it did, such as a search or an order.`;
}
function answerQuestion(agree) {
  if (!session || !question) return;
  const {id} = question, current = session;
  // (the notice says that the reload was not made)
  notice = "";
  questionBar.hidden = true;
  connectedStatus();
  api("answer", {session, id, agree}).catch(e => failed(e, current));
}
document.getElementById("send-again").onclick = () => answerQuestion(true);
document.getElementById("cancel-question").onclick = () => answerQuestion(false);
function connectedStatus() {
  if (slowScript) return;
  if (session && inputPending && !restoring && !navigating)
    status.title = status.textContent = "Processing input…";
  else if (session && ready && !navigating)
    status.title = status.textContent = "Connected · " + pageURL + (failures ? " · some CSS rules unavailable" : "") + (notice ? " · " + notice : "") +
      (soundHeld ? " · sound off until you click the page" : "");
}
function historyControls() {
  const enabled = !!session && ready && !navigating && historyPending === null && historyState !== null;
  back.disabled = !enabled || historyState.index <= 0;
  forward.disabled = !enabled || historyState.index + 1 >= historyState.count;
  reload.disabled = !enabled;
}
// Drop the input captured in the old geometry (a resize, the page's scroll, a navigation starting).
//
// A toolbar Back, Forward or Reload is not such input: it stays queued and goes with the next batch, and the
// buttons stay disabled until the runtime acknowledges it. Pressed while an input call was in flight,
// it waits here, and dropping it left the button enabled with nothing done (Yahoo, task 1a148).
function discardInput() {
  // (an image's or stylesheet's failure is no input captured in the old geometry: it is sent once the
  // copy is ready)
  for (const e of events) if (e.type === "viewer-image" || e.type === "viewer-style") imageFailures.push({type: e.type, target: e.target, url: e.url});
  events = events.filter(e => ["viewer-history", "viewer-files", "viewer-clipboard"].includes(e.type) || e.waiting || e.choice !== undefined); hover = {};
}
// The files a person gives the page (GAPS B576). The copy opens no picker of its own: the page may
// cancel the click, or click an input the copy does not have. The runtime asks for one with a "pick"
// op, and a file input of this page opens it; the button does when the browser wants a new click first,
// as after a reconnect, or when a folder was not confirmed. `picker`: {id, input} until it is answered.
const chooseFiles = document.getElementById("choose-files");
const MAX_CHOICE_BYTES = 64 * 1024 * 1024, MAX_CHOICE_FILES = 4096, FILE_CHUNK = 512 * 1024;
let picker = null, choices = 0, sendingFiles = Promise.resolve(), chosenFiles = [];
function closePicker() { picker = null; chooseFiles.hidden = true; }
function openPicker(id, accept, multiple, folder, now) {
  if (picker?.id === id) return;
  const input = document.createElement("input");
  input.type = "file"; input.accept = accept; input.multiple = multiple; input.webkitdirectory = folder;
  picker = {id, input};
  input.onchange = () => { if (picker?.input === input) { closePicker(); giveFiles(id, [...input.files]); } };
  input.oncancel = () => { if (picker?.input === input) { closePicker(); giveFiles(id, null); } };
  chooseFiles.hidden = false;
  if (now) showPicker();
}
function showPicker() { try { picker.input.showPicker(); } catch (e) {} }
chooseFiles.onclick = () => { if (picker) showPicker(); };
// Send files to the runtime for `target`, a "pick" op's id or an input of the copy: their bytes in
// pieces, each within the service's request limit, then the event that names them. null: none chosen.
// `entries`: the FileSystemEntry objects of what was dropped, [] when the browser has none; null for a choice
function giveFiles(target, files, entries = null) {
  const current = session;
  sendingFiles = sendingFiles.then(() => sendFiles(current, target, files, entries)).catch(e => failed(e, current));
}
// The files and folders in dropped `entries`, each folder before what is in it, as [{file or null, name,
// path}]; `path` is "" for a dropped file. Stops once there are more than a choice may have.
async function readDropped(entries, out = []) {
  for (const entry of entries) {
    if (out.length > MAX_CHOICE_FILES) break;
    const path = entry.fullPath.slice(1);
    if (entry.isFile) {
      out.push({file: await new Promise((resolve, reject) => entry.file(resolve, reject)), name: entry.name, path: path.includes("/") ? path : ""});
      continue;
    }
    out.push({file: null, name: entry.name, path});
    const reader = entry.createReader();
    // (some browsers give a part at a time, and end with none)
    for (let more; (more = await new Promise((resolve, reject) => reader.readEntries(resolve, reject))).length;) await readDropped(more, out);
  }
  return out;
}
async function sendFiles(current, target, files, entries) {
  if (!current || session !== current) return;
  const say = text => { notice = text; connectedStatus(); };
  const choice = ++choices;
  let list = files && files.map(f => ({name: f.name, type: f.type, lastModified: f.lastModified, path: f.webkitRelativePath, size: f.size}));
  if (entries?.length) {
    try {
      const items = await readDropped(entries);
      list = items.map(({file: f, name, path}) => f ? {name, type: f.type, lastModified: f.lastModified, path, size: f.size}
        : {name, type: "", lastModified: 0, path, size: 0, folder: true});
      files = items.map(item => item.file ?? new File([], item.name));
    } catch (e) { files = list = null; }
    if (session !== current) return;
    if (!files) say("a file could not be read, so none was given to the page");
  }
  const total = files ? files.reduce((n, f) => n + f.size, 0) : 0;
  if (files && (total > MAX_CHOICE_BYTES || files.length > MAX_CHOICE_FILES || JSON.stringify(list).length > FILE_CHUNK)) {
    say(`the files were not given to the page: the limit is ${MAX_CHOICE_BYTES / 1048576} MB and ${MAX_CHOICE_FILES} files at a time`);
    list = null;
  } else if (files) {
    say("sending files…");
    // (small files go together: a folder of a thousand is not a thousand calls)
    if (!await sendBytes(current, choice, target, new Blob(files))) list = null;
    if (session !== current) return;
    say(list ? "" : "a file could not be read, so none was given to the page");
  }
  chosenFiles.push({type: "viewer-files", target, choice, files: list, ...(entries && list ? {dropped: true} : {}), task: ++task});
  sendChosenFiles();
}
// The bytes `all` of a choice in pieces; false if they could not be read
async function sendBytes(current, choice, target, all) {
  for (let at = 0; at < all.size; at += FILE_CHUNK) {
    let data;
    try { data = await base64Of(all.slice(at, at + FILE_CHUNK)); }
    catch (e) { return false; }
    if (session !== current) return true;
    await api("file-data", {session: current, choice, target, data});
    if (session !== current) return true;
  }
  return true;
}
const base64Of = blob => new Promise((resolve, reject) => {
  const reader = new FileReader();
  reader.onload = () => resolve(reader.result.slice(reader.result.indexOf(",") + 1));
  reader.onerror = () => reject(reader.error);
  reader.readAsDataURL(blob);
});
function sendChosenFiles() {
  if (!session || !ready || navigating || !chosenFiles.length) return;
  events.push(...chosenFiles.splice(0));
  urgent = true; sendSoon();
}
// The clipboard of this browser for the page (GAPS B598). A person's copy, cut or paste in the copy goes to
// the page as an event (capture). This browser does its own part of a paste here at once, and of a copy or cut
// once the page let it through (holdCopy). What the page asks comes as a "clip" op: "copy", the data it set for a
// copy or cut; "held", whether it let one through; "write" and "read", navigator.clipboard's,
// which are answered. This browser allows the writes only shortly after the person's last input. A read is
// also asked about in a bar of this page: every page shown here has this service's origin, so the browser
// itself would not tell a page's own data from another page's, or would remember one permission for all.
const TEXT_IN_EVENT = 128 * 1024;
const clipboardBar = document.getElementById("clipboard-question");
let clipboardReads = [], clipboardSeen = new Set(), copying = null;
// Give `ev`, a paste or an answer that is in the queue already, its data: [{type, text} or {type, blob}, and
// for a file {name, lastModified}]. Files and long texts go before it in pieces, and the queue waits.
function giveClipboard(ev, entries) {
  if (entries.every(e => e.text !== undefined) && entries.reduce((n, e) => n + e.text.length, 0) <= TEXT_IN_EVENT) {
    ev.clipboard = entries;
    return;
  }
  const blobs = entries.map(e => e.blob ?? new Blob([e.text])), all = new Blob(blobs), current = session;
  ev.clipboard = [];
  if (all.size > MAX_CHOICE_BYTES || entries.length > MAX_CHOICE_FILES) {
    notice = `the clipboard was not given to the page: the limit is ${MAX_CHOICE_BYTES / 1048576} MB`;
    connectedStatus();
    return;
  }
  const choice = ++choices;
  ev.waiting = true;
  sendingFiles = sendingFiles.then(async () => {
    if (!current || session !== current) return;
    const sent = await sendBytes(current, choice, ev.target, all);
    if (session !== current) return;
    if (sent) {
      ev.clipboard = entries.map(({type, name, lastModified}, i) => ({type, size: blobs[i].size, ...(name === undefined ? {} : {name, lastModified})}));
      ev.choice = choice;
    }
    delete ev.waiting;
    urgent = true; sendSoon();
  }).catch(e => failed(e, current));
}
// The data of a paste: its strings and files in their order, a file's type as Firefox and Chrome give it
const pasteEntries = transfer => [...transfer.items].map(item => {
  if (item.kind === "string") return {type: item.type, text: transfer.getData(item.type)};
  const file = item.getAsFile();
  return file && {type: file.type, blob: file, name: file.name, lastModified: file.lastModified};
}).filter(Boolean);
function answerClipboard(target, failure, entries = []) {
  const ev = {type: "viewer-clipboard", target, task: ++task, clipboard: []};
  if (failure) ev.failure = [failure.name, failure.message]; else giveClipboard(ev, entries);
  events.push(ev);
  urgent = true; sendSoon();
}
const refused = message => new DOMException(message, "NotAllowedError");
function clipboardOp(id, what, arg, origin) {
  if (clipboardSeen.has(id)) return;
  clipboardSeen.add(id);
  const current = session, answer = (...rest) => { if (session === current) answerClipboard(id, ...rest); };
  if (what === "copy") putCopy(arg);
  else if (what === "held") heldAnswer(arg, origin);
  else if (what === "write") {
    (async () => {
      if (!navigator.clipboard) throw refused("Clipboard write is not allowed.");
      const bytes = b64 => Uint8Array.from(atob(b64), c => c.charCodeAt(0));
      await navigator.clipboard.write([new ClipboardItem(Object.fromEntries(arg.map(([type, text, b64]) =>
        [type, new Blob([text ?? bytes(b64)], {type})])))]);
    })().then(() => answer(null), e => answer(e));
  } else if (what === "read") {
    clipboardReads.push({text: arg, origin, answer});
    if (clipboardReads.length === 1) showClipboardRead();
  }
}
// Put the page's data for a copy on the clipboard. Only a copy event takes every type, so one is made: it is
// fired at the document with the focus, and takeCopy gives it the data.
function putCopy(strings) {
  copying = {strings, done: false};
  try { document.execCommand("copy"); } catch (e) {}
  const {done} = copying;
  copying = null;
  if (done) return;
  const kept = strings.filter(([type]) => ["text/plain", "text/html"].includes(type));
  const failedCopy = () => { notice = "the page's copy did not reach the clipboard: click the page and copy again"; connectedStatus(); };
  if (!kept.length || !navigator.clipboard) failedCopy();
  else navigator.clipboard.write([new ClipboardItem(Object.fromEntries(kept.map(([type, text]) => [type, new Blob([text], {type})])))]).catch(failedCopy);
}
function takeCopy(e) {
  if (!copying || !e.isTrusted) return false;
  for (const [type, text] of copying.strings) e.clipboardData.setData(type, text);
  copying.done = true;
  e.preventDefault(); e.stopImmediatePropagation();
  return true;
}
window.addEventListener("copy", takeCopy, true);
// A person's copy or cut that waits for the page, which may cancel it (task 9f1f66cc, GAPS B654). `held` is
// { type, task, doc, target, focus, control, start, end, value, range, text, timer }, or null.
//
// The page's scripts run in the runtime, so its answer comes later (heldAnswer). Until then nothing is copied or
// deleted; then this browser's own command does it (settleHeld), with its formats and its undo. A page whose
// scripts are busy must not keep the person's copy from them: it is made without the answer at the person's next
// key or press, which may be the paste, when the focus leaves, and after HOLD_MS. The page can then only drop
// a cut's edit, as before.
//
// The command needs this browser's user activation, 5 s from the last key or press. A copy from a menu that was
// open for longer has none, and is not held.
const HOLD_MS = 1000, ACTIVATION_LEFT = 3000;
let held = null, settling = false, lastPress = -Infinity;
// Holds the copy or cut `e` of the input record `ev` if it can be made later, and marks the record.
function holdCopy(e, ev, doc) {
  const target = e.composedPath()[0], control = ["input", "textarea"].includes(target.localName) ? target : null;
  if (!navigator.userActivation?.isActive || performance.now() - lastPress > ACTIVATION_LEFT) return;
  if (control ? control.type === "password" || ev.range?.[0] === ev.range?.[1] && ev.range : e.type === "cut" && !target.isContentEditable) return;
  const selection = doc.getSelection();
  if (!control && (!selection.rangeCount || selection.isCollapsed)) return;
  e.preventDefault();
  ev.held = true;
  held = {type: e.type, task: ev.task, doc, target, focus: focusedDeep(), control, start: ev.range?.[0], end: ev.range?.[1], value: control?.value,
    range: control ? null : selection.getRangeAt(0).cloneRange(), text: control ? "" : selection.toString(), timer: setTimeout(() => settleHeld(), HOLD_MS)};
  if (control && ev.range) held.text = control.value.slice(held.start, held.end);
}
// The page's answer for the copy or cut of input task `task`. (A cut edits the copy: not while a batch is applied)
function heldAnswer(task, allowed) {
  if (held?.task !== task) return;
  clearTimeout(held.timer);
  if (!allowed) { held = null; return; }
  const answered = held;
  held.timer = setTimeout(() => { if (held === answered) settleHeld(); }, 0);
}
// Makes the held copy or cut. `copyOnly`: a cut deletes nothing, since its edit could not be sent.
function settleHeld(copyOnly = !ready || !session) {
  const {type, doc, target, focus, control, start, end, value, range, text, timer} = held;
  clearTimeout(timer);
  held = null;
  // (the page may have moved the focus or changed the text meanwhile: then the text of that moment is copied)
  const now = !control && doc.getSelection(), current = now?.rangeCount ? now.getRangeAt(0) : null;
  let same = target.isConnected && doc.defaultView && focusedDeep() === focus;
  if (control) {
    let at = [];
    try { at = [control.selectionStart ?? undefined, control.selectionEnd ?? undefined]; } catch (e) {}
    same &&= at[0] === start && at[1] === end && control.value === value;
  } else same &&= !!current && ["startContainer", "startOffset", "endContainer", "endOffset"].every(k => current[k] === range[k]);
  let done = false;
  if (same) {
    const cut = type === "cut" && !copyOnly;
    if (cut && !control?.readOnly) cutBeforeInput(control ?? editableSelection(doc)?.host ?? target, range);
    settling = true;
    try { done = doc.execCommand(cut ? "cut" : "copy"); } catch (e) {} finally { settling = false; }
  }
  if (done || !text) return;
  const strings = [["text/plain", text]];
  if (!control) {
    const holder = doc.createElement("div");
    holder.append(range.cloneContents());
    strings.unshift(["text/html", holder.innerHTML]);
  }
  putCopy(strings);
}
// Gives the page the beforeinput of a held cut: this browser fires none for a command, but one for a person's cut.
function cutBeforeInput(target, range) {
  const path = [];
  for (let n = target; n; n = n.parentNode ?? n.host) path.push(n);
  capture({type: "beforeinput", isTrusted: true, bubbles: true, cancelable: true, composed: true, detail: 0, which: 0, data: null, inputType: "deleteByCut", isComposing: false,
    dataTransfer: null, composedPath: () => path, getTargetRanges: () => range ? [range] : [], preventDefault() {}, [Symbol.toStringTag]: "InputEvent"});
}
// (Allow works only after a second: the page decides when the bar comes, and must not get it under a click
// that was meant for the page)
let allowTimer = 0;
function showClipboardRead() {
  const allow = document.getElementById("clipboard-allow");
  clipboardBar.hidden = !clipboardReads.length;
  allow.disabled = true;
  clearTimeout(allowTimer);
  if (clipboardReads.length) allowTimer = setTimeout(() => { allow.disabled = false; }, 1000);
  if (clipboardReads.length) document.getElementById("clipboard-text").textContent = `${clipboardReads[0].origin} wants to read what you last copied.`;
}
async function readClipboard({text, answer}) {
  try {
    if (text) { answer(null, [{type: "text/plain", text: await navigator.clipboard.readText()}]); return; }
    const entries = [];
    for (const item of await navigator.clipboard.read()) for (const type of item.types) {
      const blob = await item.getType(type);
      entries.push(type.startsWith("text/") ? {type, text: await blob.text()} : {type, blob, name: "", lastModified: 0});
    }
    answer(null, entries);
  } catch (e) { answer(refused("Clipboard read operation is not allowed.")); }
}
document.getElementById("clipboard-allow").onclick = () => { const read = clipboardReads.shift(); showClipboardRead(); if (read) readClipboard(read); };
document.getElementById("clipboard-refuse").onclick = () => { clipboardReads.shift()?.answer(refused("Clipboard read operation is not allowed.")); showClipboardRead(); };
// (the page keeps the focus)
clipboardBar.onmousedown = e => e.preventDefault();
function forgetClipboard() { if (held) settleHeld(true); clipboardReads = []; clipboardSeen = new Set(); showClipboardRead(); }
// The names of the files a file input has in the page, shown by the copy's: empty files of those names
function showFileNames(input, names) {
  if (input.files.length === names.length && names.every((name, i) => input.files[i].name === name)) return;
  const transfer = new DataTransfer();
  for (const name of names) transfer.items.add(new File([], name));
  input.files = transfer.files;
}
// Images of the copy that its browser could not load (GAPS B229): it loads them as documents of this
// service's origin, and a Cross-Origin-Resource-Policy of the image's site refuses that where it
// lets the page's own origin have them. The runtime is told which URL failed (a "viewer-image"
// event, not the owner's input) and gives the copy that image as a URL of this service, loaded
// through the API process as the page's. Once per element and URL; never for this service's URLs.
// A stylesheet <link> fails the same way when its site refuses a request from another site (B410:
// Discord answers 403 to Sec-Fetch-Site: cross-site); a "viewer-style" event gives the copy the
// rules the runtime loaded for it, as a data: URL. Once per element and URL; never for data: URLs.
let imageFailures = [];
const imageTried = new WeakMap();
function imageError(e) {
  const el = e.target;
  if (!el || el.namespaceURI !== XHTML) return;
  let url, type;
  if (el.localName === "img") { url = el.currentSrc || el.src; type = "viewer-image"; }
  else if (el.localName === "link" && el.relList.contains("stylesheet")) { url = el.href; type = "viewer-style"; }
  else return;
  const target = ids.get(el);
  if (!url || target === undefined || url.startsWith(location.origin + "/") || url.startsWith("data:") || imageTried.get(el) === url) return;
  imageTried.set(el, url);
  imageFailures.push({type, target, url});
  sendImageFailures();
}
function sendImageFailures() {
  if (!session || !ready || navigating || !imageFailures.length) return;
  for (const f of imageFailures.splice(0)) events.push({type: f.type, target: f.target, url: f.url, task: ++task});
  urgent = true; sendSoon();
}
// The hover state the runtime has been told, per kind ("pointer", "mouse"): the nodes entered and
// the last over target (task 52da0). A pause turns off the frame's hit testing, and its leave and
// out records are not captured; on resume Firefox sends over and enter again for the whole path
// under the resting pointer. Those only restate this state, and over deep nesting they would fill
// the batch and pause again, so they are dropped.
let hover = {};
function restatesHover(type, node) {
  const kind = /^(pointer|mouse)(over|enter|out|leave)$/.exec(type);
  if (!kind) return false;
  const state = hover[kind[1]] ??= {entered: new Set(), over: null};
  switch (kind[2]) {
  case "enter": if (state.entered.has(node)) return true; state.entered.add(node); break;
  case "leave": state.entered.delete(node); break;
  case "over": if (state.over === node) return true; state.over = node; break;
  case "out": if (state.over === node) state.over = null; break;
  }
  return false;
}
// Send the toolbar's Back (-1), Forward (1) or Reload (0, as in history.go) with the owner's input.
function historyCommand(delta) {
  if ({"-1": back, 0: reload, 1: forward}[delta].disabled) return;
  historyPending = ++task;
  events.push({type: "viewer-history", delta, task: historyPending});
  historyControls();
  send();
}
back.onclick = () => historyCommand(-1);
forward.onclick = () => historyCommand(1);
reload.onclick = () => historyCommand(0);
let session = null, after = 0, ready = false, events = [], posting = false, task = 0;
const INPUT_BATCH = 256;
let syncedViewport = null, inputPending = false;
let nodes = new Map(), ids = new WeakMap(), rules = new Map(), watched = new WeakSet();
let scrollSeq = 0, scrollEcho = null, pageURL = "", pageBase = "", failures = 0;
let restoring = null, restoreFrame = false;
// Element scroll containers the page scrolled (task 0bec4, the "escroll" op): per element of the copy,
// the page's last scroll number (sent back with the owner's scroll of it), the offset applied whose
// scroll event is the echo, and an offset not reached yet (the content not laid out), tried again
// after each batch until it is or the owner scrolls the element.
let elementSeqs = new WeakMap(), elementEchoes = new WeakMap(), elementWanted = new Map();
// The element the page focused (the "focus" op): its number, sent back with the owner's input, and
// the element while it cannot take the focus yet (not laid out), tried again after each batch until
// it has it or the owner moves the focus. Its focus and blur events here are not the owner's.
let focusSeq = 0, focusWanted = null, pageFocusing = false;
// The owner's presses of the last PRESS_KEPT ms and what had the focus in the copy before each
// (capture): {task, at, type, moving, focus, caret, kept}, `kept` what was selected (keptSelections). The page may cancel one in the runtime, after this
// Firefox moved the focus and the caret (task e747c): the runtime says so with a "pc" op naming the task
// of the pointerdown or mousedown (or of the keydown of a key that moves the focus, movesFocus: task
// ff245), and they are put back (undoPress), unless the focus moved again
// since. After another press (a double click) they are what that one goes back to. `moving` while the
// focus events of the press itself come. pressUndone is the last such task taken, sent with each
// event: from then on the copy's focus is the page's again.
const PRESS_KEPT = 5000;
let presses = [], pressUndone = 0;
// What a press can select, as it was before (task 0b2cd): by document, its selection's [anchor node, offset,
// focus node, offset], or null for none; by text field, its [start, end, direction]
function keptSelections(target, focus) {
  const kept = new Map();
  for (const doc of new Set([target, focus].map(n => n?.ownerDocument ?? (n?.nodeType === 9 ? n : null)))) {
    const sel = doc?.defaultView?.getSelection();
    if (sel) kept.set(doc, sel.rangeCount ? [sel.anchorNode, sel.anchorOffset, sel.focusNode, sel.focusOffset] : null);
  }
  if (["input", "textarea"].includes(target.localName) && target.selectionStart !== null) kept.set(target, [target.selectionStart, target.selectionEnd, target.selectionDirection]);
  return kept;
}
// The fields whose selection was put back here, and when: Firefox's select event for it is not the owner's
let selectionsReset = new WeakMap();
// (a selection put in an editing host focuses that here, so the focus is put back after it)
function restoreSelections(kept) {
  const focus = focusedDeep();
  pageFocusing = true;
  try { setSelections(kept); if (focusedDeep() !== focus) focusBack(focus); }
  finally { pageFocusing = false; }
}
function setSelections(kept) {
  for (const [at, was] of kept) {
    if (at.nodeType === 1) {
      if (!at.isConnected || (at.selectionStart === was[0] && at.selectionEnd === was[1])) continue;
      selectionsReset.set(at, performance.now());
      try { at.setSelectionRange(...was); } catch (e) {}
      continue;
    }
    const sel = at.defaultView?.getSelection();
    if (!sel) continue;
    if (!was) { if (sel.rangeCount) sel.removeAllRanges(); continue; }
    const [anchor, a, focus, f] = was;
    // (nodes the page has removed since: what is selected now stays)
    if (![anchor, focus].every(n => n.isConnected && (n.ownerDocument ?? n) === at)) continue;
    if (sel.anchorNode === anchor && sel.anchorOffset === a && sel.focusNode === focus && sel.focusOffset === f) continue;
    try { sel.setBaseAndExtent(anchor, a, focus, f); } catch (e) {}
  }
}
// The selections of an undone press whose button is still down, or null. This Firefox goes on selecting as
// the pointer moves, which a page cannot stop, so they are put back at each change until the button is up.
let buttonDown = false, dragUndone = null;
const undoDrag = () => { if (dragUndone) restoreSelections(dragUndone); };
// A form control's value and selection when a key went down on it (capture), and its value after
// that key's edit (`after`). The page may cancel the key in the runtime, after Firefox made the edit
// here (task 464ad): the runtime says so with a "kc" op naming the keydown's task, and the edit is
// undone (undoKey) unless the control was edited since. A "v" op giving back the value from before
// the key (the runtime's own correction) also puts the caret back where it was, not at the end.
let keyStart = null;
// A key's scrolling of an element scroll container the page cancels (task 7932b). Firefox scrolls
// the copy for a key outside a form control (ArrowDown, Space, PageDown) as its default action,
// before the page's keydown handler runs in the runtime. When that handler cancels the key and
// scrolls the container itself (Instagram's reels: one reel per ArrowDown), Firefox's smooth key
// scroll can start only after the page's offset has reached the copy, and adds a second step that
// would go back to the page as the owner's scroll. So from such a keydown until the owner's next
// keydown, wheel or press, `keyScroll` keeps each container's offset without the key (`from`: its
// offset before the key's first scroll of it, or the page's since, `page`), and once the "kc" op
// says the page cancelled the key, a scroll of the container goes back to it and is not sent (the
// runtime already has the page's offset; any other is sent, as in a scroll the page did not see).
// elementOffsets is each container's last offset in the copy. The document's own scroll is kept the
// same way in `root` (task e8782, B255): its offset at the keydown, or the page's from a "scroll" op
// since (restoreScroll). Once the key is cancelled, the document's scroll events are not sent (the
// page sees none, as in Firefox), but for one at the kept offset when a scroll of the key's reached
// the runtime (`sent`) and the page did not scroll since: it undoes that scroll there.
let keyScroll = null, elementOffsets = new WeakMap();
function keyScrollCanceled(task) {
  if (keyScroll?.task !== task) return;
  keyScroll.canceled = true;
  for (const node of keyScroll.from.keys()) revertKeyScroll(node);
  revertRootKeyScroll();
}
// Put the copy's document back at the offset kept for a cancelled key. While a "scroll" op is being
// restored, restoreScroll puts it at the page's offset itself.
function revertRootKeyScroll() {
  const win = frame.contentWindow, [x, y] = keyScroll.root.offset;
  if (!restoring && (win.scrollX !== x || win.scrollY !== y)) win.scrollTo({left: x, top: y, behavior: "instant"});
}
function revertKeyScroll(node) {
  const {offset: [x, y], page} = keyScroll.from.get(node);
  if (!node.isConnected || (node.scrollLeft === x && node.scrollTop === y)) return;
  node.scrollTo({left: x, top: y, behavior: "instant"});
  if (page) elementEchoes.set(node, [node.scrollLeft, node.scrollTop]);
}
function undoKey(task) {
  const k = keyStart;
  if (!k || k.task !== task || k.after === null || !k.node.isConnected || k.node.value !== k.after) return;
  k.node.value = k.value;
  lastValues.set(k.node, k.value);
  k.after = null;
  if (focusedIn(k.node.ownerDocument) === k.node) {
    try { k.node.setSelectionRange(k.start, k.end, k.direction); } catch (e) {}
  }
}
// Each form control's value as this copy last had it: after its last input or change event, or the
// runtime's last "v" op. An input event carries it as `base`, the value Firefox's editor edited
// here, which the runtime's value may no longer be (task 464ad: a "v" op still on its way).
let lastValues = new WeakMap();
// The focused element of a document of the copy, through its shadow trees
function focusedIn(doc) {
  let el = doc.activeElement;
  while (el?.shadowRoot?.activeElement) el = el.shadowRoot.activeElement;
  return el;
}
// The focused element of the whole copy, inside its frames
function focusedDeep() {
  let el = focusedIn(frame.contentDocument);
  for (;;) {
    const doc = el?.contentDocument, inner = doc && focusedIn(doc);
    if (!inner || inner === doc.body) return el;
    el = inner;
  }
}
// Whether this Firefox moves the focus for the keydown `e` at `el`, unless the page cancels it (the same
// rule as movesFocus in bridge.js)
function movesFocus(e, el) {
  if (e.isComposing || e.keyCode === 229 || e.altKey || e.ctrlKey || e.metaKey) return false;
  return e.key === "Tab" || (/^Arrow/.test(e.key) && el.localName === "input" && el.type === "radio");
}
// Gives the focus in the copy to `focus`, which had it before
function focusBack(focus) {
  const top = frame.contentDocument, now = focusedDeep();
  if (focus && focus !== top.body) { if (focus.isConnected) focus.focus({preventScroll: true}); }
  // (in a frame: its element there, then the frame itself)
  else if (now && now !== top.body) { now.blur(); if (now.ownerDocument !== top) focusedIn(top)?.blur(); }
}
// Undoes the press, or the key's focus move, of the input task `task`. The caret it put back, in an
// editing host, or null.
function undoPress(task) {
  pressUndone = Math.max(pressUndone, task);
  const at = presses.findLastIndex(p => p.task <= task);
  if (at < 0) return null;
  const {focus, caret, kept} = presses[at], next = presses[at + 1];
  presses = presses.slice(at + 1);
  if (next) { next.focus = focus; next.caret = caret; next.kept = new Map([...next.kept, ...kept]); return null; }
  const top = frame.contentDocument;
  pageFocusing = true;
  try {
    // (Tab at the copy's last element moved to #page-end, Shift+Tab at its first one to the viewer's
    // buttons: `focus` is still what has the focus in the copy)
    const left = !top.hasFocus() && document.hasFocus();
    if (left || focusedDeep() !== focus) focusBack(focus);
    if (left && !top.hasFocus()) frame.contentWindow.focus();
  } finally { pageFocusing = false; }
  // (the caret of an editing host by its place in the text, as the page may have changed the nodes)
  if (caret) { restoreEditableSelection(caret.host.ownerDocument, caret); kept.delete(caret.host.ownerDocument); }
  restoreSelections(kept);
  if (buttonDown) {
    dragUndone = new Map(kept);
    if (caret) { const doc = caret.host.ownerDocument, sel = doc.defaultView.getSelection(); if (sel.rangeCount) dragUndone.set(doc, [sel.anchorNode, sel.anchorOffset, sel.focusNode, sel.focusOffset]); }
  }
  return caret;
}
function pageFocus() {
  presses = [];
  const doc = frame.contentDocument, node = focusWanted, active = focusedIn(doc);
  if (node && !node.isConnected) { focusWanted = null; return; }
  pageFocusing = true;
  try {
    if (node) node.focus({preventScroll: true});
    else if (active && active !== doc.body) active.blur();
  } finally { pageFocusing = false; }
  if (!node || focusedIn(doc) === node) focusWanted = null;
}
// The page's open popovers and modal dialogs, node -> [its place in the top layer, the id of the element
// that opened it or 0, whether it is a modal dialog] ("pop" ops). The copy's popovers are "manual" and its
// dialogs closedby=none (attrs), and they open and close only here, so what the owner does closes one only
// when it does in the runtime. A node can come into the document after its op, or move in it, which
// closes it.
let popovers = new Map();
// Does `change`, which can move the focus in the copy. Only a "focus" op says that it moved in the page,
// so without one the focus goes back
function keepingFocus(change) {
  const before = focusedDeep();
  pageFocusing = true;
  try {
    change();
    const now = focusedDeep();
    if (focusWanted || now === before) return;
    if (before && before.isConnected && before !== before.ownerDocument.body) before.focus({preventScroll: true});
    if (focusedDeep() === now) now?.blur();
  } finally { pageFocusing = false; }
}
function showPopovers() {
  const closed = [...popovers].filter(([node, [, , modal]]) => {
    if (!node.isConnected && nodes.get(ids.get(node)) !== node) popovers.delete(node);
    return node.isConnected && !node.matches(modal ? ":modal" : ":popover-open");
  });
  if (closed.length) keepingFocus(() => {
    for (const [node, [, source, modal]] of closed.sort((a, b) => a[1][0] - b[1][0])) {
      try {
        // (showModal() refuses a dialog that has the attribute already)
        if (modal) { node.removeAttribute("open"); node.showModal(); }
        else node.showPopover({source: source ? nodes.get(source) : undefined});
      } catch (e) {}
    }
  });
}
function popoverChanged(node, order, source, modal) {
  if (order) { popovers.set(node, [order, source, !!modal]); return; }
  popovers.delete(node);
  keepingFocus(() => {
    try {
      if (!node.matches(":modal")) { node.hidePopover(); return; }
      // (only close() ends it, and only with the attribute, which is then put back as the page has it)
      const open = node.hasAttribute("open");
      node.setAttribute("open", "");
      node.close();
      if (open) node.setAttribute("open", "");
    } catch (e) {}
  });
}
// Whether the copy's offset is the wanted one, but for a part of a pixel: this browser may keep whole
// pixels only, or have scroll ranges that end at another part of one.
const offsetReached = (offset, x, y) => Math.abs(offset[0] - x) < 1 && Math.abs(offset[1] - y) < 1;
function scrollElement(node, x, y) {
  node.scrollTo({left: x, top: y, behavior: "instant"});
  const reached = offsetReached([node.scrollLeft, node.scrollTop], x, y);
  elementEchoes.set(node, [node.scrollLeft, node.scrollTop]);
  elementOffsets.set(node, [node.scrollLeft, node.scrollTop]);
  keyScroll?.from.set(node, {offset: [node.scrollLeft, node.scrollTop], page: true});
  if (reached) elementWanted.delete(node); else elementWanted.set(node, [x, y]);
}
// a navigation of the runtime's page: the URL loading (no input meanwhile), the last notice (a failed
// or refused navigation) and its number
let navigating = null, notice = "", noticeSeq = 0;
// The page's new top-level windows (DESIGN "Top-level windows in the HTTP viewer", GAPS B188): each
// is another runtime's viewer, shown in a browser tab of its own. The tab is opened empty as soon as
// the service says the window is opening, still inside the click's user activation, and pointed at
// that viewer once it is up; a tab the browser blocked is offered on the "Open window" button.
const windowTabs = new Map();   // the window's number -> {tab, seq}
const unopened = [];            // viewer URLs whose tab was blocked
function offerWindow(url) {
  unopened.push(url);
  openWindowButton.hidden = false;
  openWindowButton.textContent = unopened.length > 1 ? `Open window (${unopened.length})` : "Open window";
}
openWindowButton.onclick = () => {
  const url = unopened.shift();
  if (url) window.open(url, "_blank", "noopener");
  if (unopened.length) openWindowButton.textContent = unopened.length > 1 ? `Open window (${unopened.length})` : "Open window";
  else openWindowButton.hidden = true;
};
function handleWindows(list) {
  for (const w of list) {
    const known = windowTabs.get(w.id) || {tab: null, seq: 0};
    if (w.seq <= known.seq) continue;
    known.seq = w.seq;
    windowTabs.set(w.id, known);
    if (w.state === "opening" && !known.tab) {
      known.tab = window.open("", "_blank");
      if (known.tab) {
        try { known.tab.opener = null; known.tab.document.title = "Loading…"; known.tab.document.body.textContent = "Loading " + w.url + "…"; } catch (e) {}
      }
    } else if (w.state === "ready") {
      if (known.tab && !known.tab.closed) known.tab.location.replace(w.viewer);
      else offerWindow(w.viewer);
    } else if (w.state === "failed") {
      if (known.tab && !known.tab.closed) known.tab.close();
      known.tab = null;
    }
  }
}
const NAVIGATED = /^Document replaced by a navigation/;
const resourceDone = new WeakSet(), resourceWatched = new WeakSet();
const viewport = () => [Math.max(1, frame.clientWidth), Math.max(1, frame.clientHeight)];
// Direct viewers use WebSocket or HTTP. An embedded viewer can send the same
// WebSocket envelopes through a dedicated message port owned by its parent.
const transport = new URL(location.href).searchParams.get("transport") || "auto";
const MAX_CALLS = 16, MAX_UNSENT = 16 * 1024 * 1024;
let polling = transport === "poll", socketOpen = null, calls = new Map(), callId = 0;
let parentRelay = null;
const relayEncoder = new TextEncoder();

function openParentRelay() {
  if (parentRelay) return parentRelay;
  if (window.parent === window) throw new Error("Parent transport requires an iframe");
  const origin = new URL(location.href).searchParams.get("parentOrigin") ?? location.origin;
  if (!/^https?:\/\//.test(origin) || URL.parse(origin)?.origin !== origin)
    throw new Error("Invalid viewer parent origin");

  const {port1: port, port2} = new MessageChannel();
  const pending = new Map();
  let bytes = 0, ready = false;
  const {promise, resolve, reject} = Promise.withResolvers();
  const handshake = setTimeout(() => close("Viewer parent relay unavailable"), 10000);
  function close(message) {
    if (parentRelay !== relay) return;
    clearTimeout(handshake);
    parentRelay = null;
    port.close();
    const error = new Error(message);
    if (!ready) reject(error);
    for (const call of pending.values()) {
      clearTimeout(call.timer);
      call.reject(error);
    }
    pending.clear();
  }
  port.onmessage = ({data}) => {
    if (data?.type === "closed") {
      close(ready ? "Viewer connection lost" : "Viewer parent relay unavailable");
      return;
    }
    if (!ready && data?.type === "ready") {
      clearTimeout(handshake);
      ready = true;
      resolve();
      return;
    }
    if (!ready || typeof data !== "string") return;
    let answer;
    try { answer = JSON.parse(data); }
    catch (error) { close("Invalid viewer relay reply"); return; }
    const call = pending.get(answer?.id);
    if (!call) return;
    if (!("error" in answer || "ok" in answer)) {
      close("Invalid viewer relay reply");
      return;
    }
    pending.delete(answer.id);
    clearTimeout(call.timer);
    bytes -= call.size;
    if ("error" in answer) call.reject(new Error(answer.error));
    else call.resolve(answer.ok);
  };
  port.onmessageerror = () => close("Invalid viewer relay reply");
  const relay = parentRelay = {port, call: async (op, body = {}) => {
    await promise;
    if (parentRelay !== relay) throw new Error("Viewer connection lost");
    const id = ++callId, text = JSON.stringify({id, op, body});
    const size = relayEncoder.encode(text).length;
    if (pending.size >= MAX_CALLS || bytes + size > MAX_UNSENT)
      throw new Error("Viewer connection congested");
    const {promise: response, resolve, reject} = Promise.withResolvers();
    const timer = setTimeout(() => close("Viewer parent relay timed out"), 30000);
    pending.set(id, {resolve, reject, timer, size});
    bytes += size;
    port.postMessage(text);
    return response;
  }};
  try { window.parent.postMessage({type: "tabbraid-viewer:connect", version: 1}, origin, [port2]); }
  catch (error) { port2.close(); close("Viewer parent relay unavailable"); }
  return relay;
}

function openSocket() {
  if (socketOpen) return socketOpen;
  return socketOpen = new Promise((resolve, reject) => {
    const ws = new WebSocket("ws://" + location.host + "/api/ws?token=" + encodeURIComponent(token));
    let opened = false;
    ws.onopen = () => { opened = true; resolve(ws); };
    ws.onmessage = e => {
      const answer = JSON.parse(e.data), call = calls.get(answer.id);
      if (!call) return;
      calls.delete(answer.id);
      if ("error" in answer) call.reject(new Error(answer.error)); else call.resolve(answer.ok);
    };
    // (an error is always followed by close)
    ws.onclose = () => {
      socketOpen = null;
      const lost = calls; calls = new Map();
      for (const call of lost.values()) call.reject(new Error("Viewer connection lost"));
      if (!opened) reject(new Error("WebSocket unavailable"));
    };
  });
}
async function http(path, body) {
  if (path === "poll") { path = "poll?session=" + encodeURIComponent(body.session) + "&after=" + body.after; body = undefined; }
  const response = await fetch("/api/" + path, { headers: {"X-Viewer-Token": token, "Content-Type": "application/json"},
    ...(body === undefined ? {} : {method: "POST", body: JSON.stringify(body)}) });
  const result = await response.json();
  if (!response.ok) throw new Error(result.error || response.status);
  return result;
}
const api = async (path, body) => {
  if (transport === "parent") return openParentRelay().call(path, body);
  if (polling || path === "runtimes") return http(path, body);
  let ws;
  try { ws = await openSocket(); }
  catch (e) {
    if (transport === "ws") throw e;
    polling = true;
    return http(path, body);
  }
  if (calls.size >= MAX_CALLS || ws.bufferedAmount > MAX_UNSENT) throw new Error("Viewer connection congested");
  return new Promise((resolve, reject) => {
    const id = ++callId;
    calls.set(id, {resolve, reject});
    ws.send(JSON.stringify({id, op: path, body: body === undefined ? {} : body}));
  });
};
// how many videos play muted until the user's first click (media.js `held`, task 3a93c)
let media, mediaEpoch = null, mediaEvents = [], mediaPosting = false, soundHeld = 0;
function newMedia(epoch) {
  media?.dispose(); mediaEvents = []; mediaEpoch = epoch; soundHeld = 0;
  media = createMrtMedia(frame.contentWindow, () => nodes, () => ids, event => {
    if (event.k === "el" && ["timeupdate", "progress"].includes(event.ev)) {
      const at = mediaEvents.findIndex(e => e.k === "el" && e.el === event.el && e.d === event.d && e.ev === event.ev);
      if (at >= 0) { mediaEvents[at] = event; return; }
    }
    if (mediaEvents.length >= 1024) { disconnected("Playback event queue full. Click Connect to reattach."); return; }
    mediaEvents.push(event);
  }, true, count => { soundHeld = count; connectedStatus(); });
}
async function sendMedia() {
  if (!session || mediaPosting || !mediaEvents.length) return;
  const current = session, epoch = mediaEpoch;
  mediaPosting = true;
  try { await api("media-events", {session: current, epoch, events: mediaEvents.splice(0, 128)}); }
  catch (e) { failed(e, current); }
  finally { mediaPosting = false; }
}
let gpu, c2d;
// The runtime's 2d canvases (canvas2d.js, B242): a new viewer or snapshot gets every canvas again
function newCanvas2D() {
  c2d?.dispose();
  // (a <canvas> is shown as one only where the copy may run script: allowListeners)
  c2d = createMrtCanvas2D(frame.contentWindow, id => nodes.get(id), frame.sandbox.contains("allow-scripts"));
}
// (for drivers and tests: what the viewer's 2d executor has run)
window.mrtCanvas2DStats = () => c2d ? Object.assign({canvases: c2d.canvases.size}, c2d.stats) : null;
function newGPU() {
  newCanvas2D();
  gpu?.dispose();
  gpu = createMrtWebGL(frame.contentWindow, (id, canvas) => {
    const old = nodes.get(id);
    if (!old) return;
    for (const name of old.getAttributeNames()) canvas.setAttribute(name, old.getAttribute(name));
    old.replaceWith(canvas); nodes.set(id, canvas); ids.set(canvas, id);
  });
}
// A request failed: after a navigation the session is the old document's, so attach again at once
// (the runtime has the new one); any other failure disconnects
function failed(e, current) {
  if (session !== current) return;
  if (NAVIGATED.test(e.message)) { session = null; ready = false; events = []; attach(); return; }
  disconnected(e.message + ". Click Connect to reattach.");
}
function disconnected(message) {
  gpu?.dispose(); c2d?.dispose(); media?.dispose(); mediaEvents = [];
  chosenFiles = []; closePicker(); forgetClipboard();
  session = null; ready = false; inputPending = false; events = []; hover = {}; restoring = null; scrollEcho = null;
  disconnect.disabled = true; connect.disabled = false; frame.style.pointerEvents = "none";
  historyState = null; historyPending = null; historyControls();
  showSlowScript(null); showQuestion(null);
  status.textContent = message;
}
// Discrete input (keys, buttons, clicks, focus, form changes) is sent as soon as the task that
// captured it ends, and again as soon as the call in flight is answered (task 61692): waiting for the
// 30 ms timer or the next poll answer was most of a keydown's latency. Pointer movement, crossing,
// wheel and scroll records wait for those, so a stream of moves does not become a call per event.
const LAZY = new Set("pointermove pointerover pointerenter pointerout pointerleave gotpointercapture lostpointercapture mousemove mouseover mouseenter mouseout mouseleave wheel scroll scrollend".split(" "));
let urgent = false, soon = false;
function sendSoon() {
  if (soon) return;
  soon = true;
  setTimeout(() => { soon = false; send(); }, 0);
}
async function send() {
  if (!session || posting) return;
  posting = true;
  const current = session, size = viewport();
  const changed = !syncedViewport || size[0] !== syncedViewport[0] || size[1] !== syncedViewport[1];
  // Input captured in the old geometry must not be sent with a new viewport.
  // (a paste whose data is still on its way holds what comes after it: giveClipboard)
  const waiting = events.findIndex(e => e.waiting);
  const batch = changed || navigating ? [] : events.splice(0, waiting < 0 ? INPUT_BATCH : Math.min(waiting, INPUT_BATCH));
  if (!events.length) urgent = false;
  if (changed) { discardInput(); ready = false; historyControls(); frame.style.pointerEvents = "none"; }
  try {
    const result = await api("input", {session: current, ack: restoring?.snapshot ? restoring.before : after, events: batch,
      viewport: size, visible: !document.hidden});
    if (session === current) {
      const now = viewport();
      inputPending = !!result.inputPending || events.length >= INPUT_BATCH;
      ready = result.ready && !inputPending && !restoring && now[0] === size[0] && now[1] === size[1];
      if (ready) { syncedViewport = size; sendImageFailures(); sendChosenFiles(); }
      frame.style.pointerEvents = ready ? "auto" : "none";
      connectedStatus();
      historyControls();
    }
  } catch (e) { failed(e, current); }
  finally {
    posting = false;
    // (while the service's queue is full, the timers retry instead)
    if (urgent && events.length && !events[0].waiting && session && !inputPending) sendSoon();
  }
}
const XHTML = "http://www.w3.org/1999/xhtml";
const childrenOf = n => n.namespaceURI === XHTML && n.localName === "template" ? n.content : n;
// (a frame document's own base URL, from its spec; the page's is the "base" op's)
const docBases = new WeakMap();
const documentBase = doc => docBases.get(doc) ?? (pageBase || pageURL);
function resourceBase(head) {
  let base = Array.from(head.children).find(n => n.localName === "base" && n.id === "__mrt_base");
  if (!base) { base = head.ownerDocument.createElement("base"); base.id = "__mrt_base"; head.prepend(base); }
  base.href = documentBase(head.ownerDocument);
  return base;
}
// The language of each document of the copy that was given one (task 6ab882f4): what :lang() matches
// by where no lang attribute is around. Set by putting in a <meta>: the document keeps the language when
// the element leaves, as Gecko reads it only then (Document::ProcessMETATag). A <meta> cannot take a
// language away, but a list without a tag in it (",") is the same as none, for :lang() and for the style.
const docLanguages = new WeakMap();
function documentLanguage(doc, language) {
  if ((docLanguages.get(doc) ?? "") === language) return;
  docLanguages.set(doc, language);
  const meta = doc.createElementNS(XHTML, "meta");
  meta.httpEquiv = "content-language";
  meta.content = language || ",";
  (doc.documentElement || doc).append(meta);
  meta.remove();
}
function adoptedStyle(doc, text) {
  let el = doc.getElementById("__mrt_adopted");
  if (!el && doc.head) { el = doc.createElement("style"); el.id = "__mrt_adopted"; doc.head.append(el); }
  if (el) el.textContent = text;
}
// Frames (DESIGN "Frame documents in the HTTP viewer"): a frame element of the copy is a real
// <iframe> or <frame> with no src. Its document inherits the copy's sandbox and CSP (no scripts, no
// navigation) and the service's origin, so this page builds it. A frame document's spec is built in
// a document of its own until its element is in the copy (attachFrames), then its nodes move into the
// frame's document; if the browser replaces that document, they move again.
// The frame's document has the mode of the runtime's (spec.q, 2 quirks, task 32304): a standards one
// is an empty srcdoc document (about:srcdoc is never in quirks mode, whatever its doctype), a quirks
// one the frame's about:blank. Until the frame has a document of that mode (frameReady) the nodes
// wait in their own; its load moves them. A <frame> has no srcdoc and is always in quirks mode.
let frameStates = new WeakMap(), docStates = new Map(), pendingFrames = new Set();
// Frames whose document is in another runtime (B201, task d0ea9): the page's frame element names the
// frame id (spec.rf, "rfe" op) and the frame runtime sends its document under that id ("rf" op), in
// either order. Until both are here the document waits in its own, on a stand-in element.
let remoteEls = new Map(), remoteDocs = new Map();
function bindRemoteFrame(fid) {
  const el = remoteEls.get(fid), id = remoteDocs.get(fid);
  if (!el || id === undefined || !docStates.has(id)) return;
  if (frameStates.get(el) !== docStates.get(id)) frameDocument(el, id);
}
function remoteFrameDocument(fid, spec) {
  if (typeof spec === "number") {
    if (!docStates.has(spec)) throw new Error("Missing remote frame document " + spec);
  } else frameDocument(remoteEls.get(fid) || frame.contentDocument.createElement("iframe"), spec);
  remoteDocs.set(fid, typeof spec === "number" ? spec : spec.i);
  bindRemoteFrame(fid);
}
function frameDocument(el, spec) {
  const old = frameStates.get(el);
  if (old) { pendingFrames.delete(old); frameStates.delete(el); }
  if (spec === null) { el.contentDocument?.replaceChildren(); return; }
  let state;
  if (typeof spec === "number") {
    state = docStates.get(spec);
    if (!state) throw new Error("Missing mirror document " + spec);
    if (frameStates.get(state.el) === state) frameStates.delete(state.el);
    state.el = el;
  } else {
    const holder = frame.contentDocument.implementation.createHTMLDocument("");
    holder.replaceChildren();
    docBases.set(holder, spec.u);
    nodes.set(spec.i, holder); ids.set(holder, spec.i);
    state = {el, id: spec.i, doc: holder, url: spec.u, adopted: spec.adopted || "", q: spec.q === 2 ? 2 : 0, language: spec.l || ""};
    docStates.set(spec.i, state);
    holder.append(...spec.c.map(c => build(c, holder)));
  }
  frameStates.set(el, state);
  pendingFrames.add(state);
  if (el.localName === "iframe") {
    if (state.q === 2) el.removeAttribute("srcdoc");
    else if (!el.hasAttribute("srcdoc")) el.setAttribute("srcdoc", "");
  }
  watchFrameLoad(el);
}
const frameReady = (state, doc) => !!doc && (state.el.localName !== "iframe" || doc.compatMode === (state.q === 2 ? "BackCompat" : "CSS1Compat"));
// Moving a stylesheet reparses it; restore script-inserted rules after moves.
function restoreRules() {
  for (const [id, list] of rules) if (nodes.get(id)?.isConnected) setRules(nodes.get(id), list);
}
function moveFrameDocument(state, doc) {
  // The state is the new document's first: inserting a frame element loads its about:blank at once,
  // and that load (watchFrameLoad) attaches pending frames meanwhile.
  const moved = Array.from(state.doc.childNodes);
  pendingFrames.delete(state);
  docBases.set(doc, state.url);
  nodes.set(state.id, doc); ids.set(doc, state.id);
  state.doc = doc;
  // (a document's replaceChildren() refuses a second root element before it removes the first)
  doc.replaceChildren();
  documentLanguage(doc, state.language);
  doc.append(...moved);
  for (const {node, data} of customs.values()) if (node.ownerDocument === doc) defineCustom(doc.defaultView, node.localName, data);
  // (shadow roots built in the windowless holder, or in the frame's previous document, get their
  // adopted sheets here: adopted.js)
  remirrorAdoptedSheets(doc);
  if (doc.head) resourceBase(doc.head);
  adoptedStyle(doc, state.adopted);
  if (doc.defaultView) listen(doc.defaultView);
}
// (again after a move: a frame inside a moved document has its own document only once that one is
// in its frame)
function attachFrames() {
  for (let moved = true; moved; ) {
    moved = false;
    for (const state of pendingFrames) {
      const doc = state.el.isConnected ? state.el.contentDocument : null;
      if (!frameReady(state, doc)) continue;
      if (doc !== state.doc) moveFrameDocument(state, doc);
      else pendingFrames.delete(state);
      moved = true;
    }
  }
  // (every node is in its tree now, and a shadow root's own sheets are set)
  c2d?.place();
}
const frameLoads = new WeakSet();
function watchFrameLoad(el) {
  if (frameLoads.has(el)) return;
  frameLoads.add(el);
  el.addEventListener("load", () => {
    const current = frameStates.get(el), doc = el.contentDocument;
    if (!current || !frameReady(current, doc)) return;
    if (doc !== current.doc) moveFrameDocument(current, doc);
    else pendingFrames.delete(current);
    attachFrames();
    restoreRules();
    showHighlights();
  });
}
// Stylesheets are inserted by the mirror after the frame's own load event.
// Track their load/error explicitly; sheet presence alone misses @import loads.
function watchResource(node) {
  if (node.localName !== "link" || resourceWatched.has(node)) return;
  resourceWatched.add(node);
  for (const type of ["load", "error"]) node.addEventListener(type, () => resourceDone.add(node));
}
function pendingStyles(doc, win) {
  for (const link of doc.querySelectorAll('link[rel~="stylesheet"]')) {
    if (!link.disabled && (!link.media || win.matchMedia(link.media).matches) &&
        link.hasAttribute("href") && !resourceDone.has(link)) return true;
  }
  return false;
}
// The next restoration step: at the next animation frame, or after 100 ms when no frame comes (a
// requested frame was seen not to run in Firefox after the frame's document was replaced)
function nextRestoreStep() {
  restoreFrame = true;
  let done = false;
  const step = () => { if (!done) { done = true; restoreScroll(); } };
  requestAnimationFrame(step);
  setTimeout(step, 100);
}
// Where a "scroll" or "escroll" op that carries scroll anchoring's adjustment (`delta`, GAPS B433,
// task bc1ac) puts the copy: the copy's offset before the batch with the adjustment added. The owner
// may have scrolled the copy after the runtime's last offset, and that scroll may still be on its
// way: the adjustment is relative, as in Firefox, and the runtime adds it to that scroll too.
// `delta` is [dx, dy], or [dx, dy, mx, my] when content got shorter: then at most (mx, my), the end of
// the scroll range (null: no limit; GAPS B532).
const scrollAdjusted = (before, delta) => [0, 1].map(i => Math.min(before[i] + delta[i], delta[i + 2] ?? Infinity));
// Hold input until the copy is at the page's offset (x, y). `snapshot`: a new copy is being restored;
// its snapshot is acknowledged (and the service ready) only when the hold ends. A live scroll of the
// page's acknowledges the batches applied meanwhile: holding them back while the copy waited for its
// images let the frames' updates fill the service's journal, a resynchronization of the whole copy
// (Yahoo, B368, task d8d08). `page`: the runtime's own offset, when (x, y) is not it (an adjustment
// added to the copy's offset, scrollAdjusted): the runtime is told where the copy ended.
function holdScroll(x, y, snapshot = false, page = null) {
  const before = restoring ? restoring.before : after;
  const report = !!page && (page[0] !== x || page[1] !== y);
  restoring = {x, y, before, snapshot: snapshot || !!restoring?.snapshot, stable: 0, last: null, report};
  ready = false; discardInput(); historyControls(); frame.style.pointerEvents = "none";
  status.textContent = "Synchronizing…";
  if (!restoreFrame) nextRestoreStep();
}
function restoreScroll() {
  restoreFrame = false;
  const state = restoring;
  if (!state || !session) return;
  const doc = frame.contentDocument, win = frame.contentWindow;
  // Layout must include every DOM/CSSOM operation, before applying the offset.
  win.scrollTo({left: state.x, top: state.y, behavior: "instant"});
  const current = [win.scrollX, win.scrollY];
  // (where it ended: scrollTo keeps it in the scroll range)
  scrollEcho = current;
  if (keyScroll) keyScroll.root = {offset: current, page: true, sent: false};
  const reached = offsetReached(current, state.x, state.y);
  const stylesPending = pendingStyles(doc, win);
  const settled = !stylesPending && !Array.from(doc.images).some(img => !img.complete) && doc.fonts?.status !== "loading";
  // Images/fonts can make an initially unreachable offset reachable. Two
  // stable frames drain native scroll events before accepting user input.
  state.stable = !stylesPending && (reached || settled) && state.last &&
    current[0] === state.last[0] && current[1] === state.last[1] ? state.stable + 1 : 0;
  state.last = current;
  if (state.stable >= 2) {
    restoring = null;
    // (the owner's offset with the page's adjustment: the runtime may not have had the owner's, whose
    // scroll event the hold discarded, GAPS B433)
    if (state.report) events.push({type: "viewer-scroll", target: 0, task: ++task, scroll: current, scrollSeq, focusSeq, at: Date.now()});
    send();
  } else nextRestoreStep();
}
const attrKey = (ns, name) => (ns || "") + " " + name;
// (only a prefixed name or xmlns comes from the mirror with a namespace)
const mayHaveNamespace = name => name === "xmlns" || name.includes(":");
function attrs(node, list) {
  watchResource(node);
  if (node.localName === "link" && list.some(([name, value]) =>
      (name.toLowerCase() === "href" || (name.toLowerCase() === "rel" && !node.sheet)) && node.getAttribute(name) !== value)) resourceDone.delete(node);
  // (a frame's src would load the page's URL in the copy: its document comes from the runtime)
  const frameEl = ["iframe", "frame"].includes(node.localName);
  const isDialog = node.localName === "dialog" && node.namespaceURI === XHTML;
  const allowed = list.filter(([name]) => !name.toLowerCase().startsWith("on") && !["srcdoc", "sandbox", "http-equiv"].includes(name.toLowerCase()) &&
    !(frameEl && name.toLowerCase() === "src"));
  // An attribute is its namespace and qualified name: the mirror sends the namespace third for one
  // that has one (bridge.js attrList, B426), as SVG's xlink:href, which loads nothing without it.
  const want = new Set(allowed.map(([name, , ns]) => attrKey(ns, name)));
  // (a frame's srcdoc is the viewer's, frameDocument)
  // (a canvas's data-mrt-c2d is the viewer's, canvas2d.js show)
  for (const name of node.getAttributeNames()) {
    if ((frameEl && name === "srcdoc") || name === "data-mrt-c2d" || (isDialog && name === "closedby")) continue;
    if (!mayHaveNamespace(name)) { if (!want.has(attrKey(null, name))) node.removeAttribute(name); continue; }
    // (the name can be on attributes of several namespaces: an older copy's no-namespace one too)
    for (const attr of Array.from(node.attributes)) if (attr.name === name && !want.has(attrKey(attr.namespaceURI, name))) node.removeAttributeNode(attr);
  }
  for (const [name, raw, ns] of allowed) {
    let value = raw;
    if (name === "src" && node.namespaceURI === XHTML && node.localName === "img" && raw.trim()) {
      // Firefox can start an adopted image's request before the new frame's
      // base element is active. Use the mirrored document's base at assignment.
      const base = documentBase(node.ownerDocument);
      try { value = new URL(raw, base).href; } catch (_) {}
    }
    if (name === "popover") value = "manual";
    if (name === "closedby" && isDialog) continue;
    if (name === "src" && value.startsWith("blob:") && ["video", "audio"].includes(node.localName)) continue;
    if (["href", "src", "action", "formaction", "xlink:href"].includes(name.toLowerCase()) && /^\s*(javascript|vbscript):/i.test(value)) continue;
    try {
      if (!ns) { if (node.getAttribute(name) !== value) node.setAttribute(name, value); }
      else if (node.getAttributeNS(ns, name.slice(name.indexOf(":") + 1)) !== value) node.setAttributeNS(ns, name, value);
    } catch (_) {}
  }
  if (node.localName === "script") node.setAttribute("type", "application/x-mrt-inert");
  // (a dialog is the runtime's to close: showPopovers)
  if (isDialog && node.getAttribute("closedby") !== "none") node.setAttribute("closedby", "none");
}
// The page's custom elements in the copy (GAPS B474, task 825be). No page script runs here, so no
// name would ever be defined and :defined, :state(), :valid, :invalid, :disabled and :enabled would
// not match as in the runtime. When the first element that is custom there arrives, its name is
// defined in the window of its document, with a class of this page that only takes over the
// element's state. An entry is an element's {node, data, internals}; `data` is bridge.js's
// mirrorCustom: [state, is a form control, setValidity gave an error, is value, custom states...].
const CE_FAILED = 2, CE_CUSTOM = 4;
let customs = new Map(), customOf = new WeakMap();
// the entry of the element that build is creating, whose constructor may run at once
let making = null;
// whether the copy's own window has definitions, which only a new document is without
let copyDefines = false;
// Define the name of a custom element in its document's window, if the document has one yet
// (moveFrameDocument defines the names of a frame document built before that).
function defineCustom(win, name, data) {
  const is = data[3];
  if (!win || data[0] !== CE_CUSTOM || win.customElements.get(is || name)) return;
  const Base = is ? win.document.createElement(name).constructor : win.HTMLElement;
  try {
    win.customElements.define(is || name, class extends Base {
      static formAssociated = !!data[1];
      constructor() {
        super();
        const entry = customOf.get(this) || making;
        // (its constructor threw in the runtime: so it does here, and :defined does not match it)
        if (entry?.data[0] === CE_FAILED) throw new Error("The page's constructor of " + (is || name) + " failed");
        if (entry) takeCustomState(this, entry);
      }
    }, is ? {extends: name} : undefined);
    if (win === frame.contentWindow) copyDefines = true;
  } catch (_) { failures++; }
}
// Give the copy's element its states and validity, once it is custom here.
function takeCustomState(node, entry) {
  const [state, control, error, is, ...states] = entry.data;
  if (state !== CE_CUSTOM || is) return;
  try { entry.internals ??= node.attachInternals(); }
  catch (_) { return; }   // (not custom here yet: its constructor comes back)
  const has = entry.internals.states, want = new Set(states);
  for (const name of [...has]) if (!want.has(name)) has.delete(name);
  for (const name of want) has.add(name);
  // (a message is required with an error; nothing shows it)
  if (control) entry.internals.setValidity(error ? {customError: true} : {}, error ? "Invalid value" : "");
}
function customChanged(id, node, data) {
  let entry = customOf.get(node);
  if (!entry) { entry = {node, data, internals: null}; customOf.set(node, entry); customs.set(id, entry); }
  entry.data = data;
  defineCustom(node.ownerDocument.defaultView, node.localName, data);
  takeCustomState(node, entry);
}
function createCustom(doc, id, name, data) {
  const entry = making = {node: null, data, internals: null};
  try {
    defineCustom(doc.defaultView, name, data);
    entry.node = doc.createElementNS(XHTML, name, data[3] ? {is: data[3]} : undefined);
  } finally { making = null; }
  customOf.set(entry.node, entry); customs.set(id, entry);
  return entry.node;
}
function build(spec, doc = frame.contentDocument) {
  if (typeof spec === "number") {
    if (!nodes.has(spec)) throw new Error("Missing mirror node " + spec);
    return nodes.get(spec);
  }
  let node;
  if (spec.t !== undefined) node = doc.createTextNode(spec.t);
  else if (spec.m !== undefined) node = doc.createComment(spec.m);
  else {
    // Plugins cannot become another bridge here; frames show their runtime documents (frameDocument).
    const name = ["object", "embed", "base"].includes(spec.n) ? "mrt-placeholder" : spec.n;
    node = (name === "canvas" && gpu?.canvases.get(spec.i)) ||
      (["video", "audio"].includes(name) && media?.elements.get(spec.i)) ||
      (spec.ce ? createCustom(doc, spec.i, name, spec.ce) : doc.createElementNS(spec.s || XHTML, name));
    attrs(node, spec.a);
    if (name === "head" && node.namespaceURI === XHTML) resourceBase(node);
    childrenOf(node).append(...spec.c.map(c => build(c, doc)));
    if (spec.r) shadow(node, spec.r);
    if (spec.f !== undefined && ["iframe", "frame"].includes(name) && node.namespaceURI === XHTML) frameDocument(node, spec.f);
    if (spec.rf !== undefined && ["iframe", "frame"].includes(name) && node.namespaceURI === XHTML) { remoteEls.set(spec.rf, node); bindRemoteFrame(spec.rf); }
  }
  nodes.set(spec.i, node); ids.set(node, spec.i);
  if (node.localName === "video" || node.localName === "audio") media?.track(spec.i, node);
  if (node.localName === "canvas" && node.namespaceURI === XHTML && !gpu?.canvases.get(spec.i)) c2d?.show(spec.i, node);
  return node;
}
function shadow(host, spec) {
  const root = host.shadowRoot || host.attachShadow({mode: "open", delegatesFocus: !!spec.f});
  nodes.set(spec.i, root); ids.set(root, spec.i);
  root.replaceChildren(...spec.c.map(c => build(c, host.ownerDocument)));
  mirrorAdoptedSheets(root, spec.adopted);
  watch(root); media?.watchRoot(root);
}
function setRules(node, list) {
  if (!node.sheet) return;
  try {
    while (node.sheet.cssRules.length) node.sheet.deleteRule(node.sheet.cssRules.length - 1);
    for (const rule of list) node.sheet.insertRule(rule, node.sheet.cssRules.length);
  } catch (_) { failures++; }
}
function syncChildren(node, wanted) {
  if (node.localName === "head" && node.namespaceURI === XHTML) wanted = [resourceBase(node), ...wanted];
  const parent = childrenOf(node), keep = new Set(wanted);
  for (const child of Array.from(parent.childNodes)) if (!keep.has(child)) child.remove();
  let cursor = parent.firstChild;
  for (const child of wanted) {
    if (child === cursor) cursor = cursor.nextSibling;
    else parent.insertBefore(child, cursor);
  }
}
// Mirrored rich-text renders can replace the native editor's text nodes. Preserve
// logical anchor/focus positions within its editing host, including direction.
// A point in editing host `host` as the runtime finds it again: the length of the host's text
// before it, and the child-index path and offset (bridge.js hostPoint)
function hostOffset(host, node, at) {
  const range = host.ownerDocument.createRange();
  range.setStart(host, 0); range.setEnd(node, at);
  return range.toString().length;
}
function hostEndpoint(host, node, at) {
  const path = [];
  for (let n = node; n !== host; n = n.parentNode) path.unshift(Array.prototype.indexOf.call(n.parentNode.childNodes, n));
  return {path, offset: at};
}
function editableSelection(doc) {
  const host = doc.activeElement;
  const sel = doc.defaultView.getSelection();
  if (!host?.isContentEditable || !sel?.anchorNode || !host.contains(sel.anchorNode) || !host.contains(sel.focusNode)) return null;
  return {host, anchor: hostOffset(host, sel.anchorNode, sel.anchorOffset), focus: hostOffset(host, sel.focusNode, sel.focusOffset),
    a: hostEndpoint(host, sel.anchorNode, sel.anchorOffset), f: hostEndpoint(host, sel.focusNode, sel.focusOffset)};
}
function restoreEditableSelection(doc, saved) {
  if (!saved || !saved.host.isConnected || doc.activeElement !== saved.host) return;
  const point = (offset, endpoint) => {
    let candidate = saved.host;
    for (const index of endpoint.path) candidate = candidate?.childNodes[index];
    if (candidate && endpoint.offset <= (candidate.nodeType === 3 ? candidate.length : candidate.childNodes.length)) {
      const range = doc.createRange();range.setStart(saved.host, 0);range.setEnd(candidate, endpoint.offset);
      if (range.toString().length === offset) return [candidate, endpoint.offset];
    }
    const walker = doc.createTreeWalker(saved.host, 4);
    let node, last;
    while ((node = walker.nextNode())) {
      if (offset <= node.length) return [node, offset];
      offset -= node.length; last = node;
    }
    return last ? [last, last.length] : [saved.host, 0];
  };
  const a = point(saved.anchor, saved.a), f = point(saved.focus, saved.f), sel = doc.defaultView.getSelection();
  if (sel.anchorNode !== a[0] || sel.anchorOffset !== a[1] || sel.focusNode !== f[0] || sel.focusOffset !== f[1])
    sel.setBaseAndExtent(...a, ...f);
}
// The CSS highlights of the page's documents ("hl" ops, bridge.js mirrorHighlights), registered in the
// window of each document's copy, so that this browser draws them with the ::highlight() rules there
// (B604). By document id: the list the page has, the window it is registered in, and its ranges here.
let highlights = new Map();
function clearHighlights(state) {
  // (its window may be gone, with its frame)
  try { state.win?.CSS.highlights.clear(); } catch (_) {}
  state.win = null;
}
// Makes the copy's registries match the lists. Call it after changes to the copy's nodes: giving a text
// node its data, or moving a node, also moves the ends of the ranges in it, and a frame's document
// can move to another window. A registry whose ranges are all still in place is left alone.
function showHighlights() {
  for (const [id, state] of highlights) {
    const doc = nodes.get(id), win = doc?.defaultView;
    // (the frame's window shows another document now, or the page has no highlights left)
    if (!doc || ids.get(doc) !== id || !state.list.length) { clearHighlights(state); highlights.delete(id); continue; }
    // (a frame's document that waits for its window: attachFrames)
    if (!win?.Highlight) continue;
    // (the copy's own first child, a doctype or the head's <base>, is not counted there)
    const end = (id, index, offset) => {
      const node = nodes.get(id), own = node?.firstChild && !ids.has(node.firstChild) ? 1 : 0;
      return index < 0 ? [node, offset + own] : [node?.childNodes[index + own], offset];
    };
    const inPlace = ([range, place]) => {
      const [start, at] = end(...place.slice(0, 3)), [stop, to] = end(...place.slice(3));
      return range.startContainer === start && range.startOffset === at && range.endContainer === stop && range.endOffset === to;
    };
    if (state.win === win && state.ranges.every(inPlace)) continue;
    clearHighlights(state);
    state.win = win; state.ranges = [];
    for (const [name, priority, type, places] of state.list) {
      const highlight = new win.Highlight();
      highlight.priority = priority; highlight.type = type;
      for (const place of places) {
        const range = doc.createRange();
        // (an end that is not here, as text this browser's editor changed: the next change tries again)
        try { range.setStart(...end(...place.slice(0, 3))); range.setEnd(...end(...place.slice(3))); highlight.add(range); } catch (_) {}
        state.ranges.push([range, place]);
      }
      win.CSS.highlights.set(name, highlight);
    }
  }
}
// Images the page loads outside its document (["img", url, crossorigin, referrerpolicy], B222):
// loaded and decoded here too, so that the element shows at once when the page inserts it, from
// this browser's image cache, as it does in Firefox. The last 32 are kept.
const preloads = new Map();
function preload(doc, url, crossOrigin, referrerPolicy) {
  if (preloads.has(url) || !doc.defaultView) return;
  const img = new doc.defaultView.Image();
  if (crossOrigin !== null && crossOrigin !== undefined) img.crossOrigin = crossOrigin;
  if (referrerPolicy) img.referrerPolicy = referrerPolicy;
  img.src = url;
  img.decode().catch(() => {});
  preloads.set(url, img);
  if (preloads.size > 32) preloads.delete(preloads.keys().next().value);
}
function apply(batch) {
  const doc = frame.contentDocument, win = frame.contentWindow;
  let caret = batch.snapshot ? null : editableSelection(doc);
  for (const op of batch.ops) if (op[0] === "u") pageURL = op[1]; else if (op[0] === "base") pageBase = op[1];
  for (const op of batch.ops) if (op[0] === "lang") documentLanguage(doc, op[1]);
  if (doc.head) resourceBase(doc.head);
  if (batch.snapshot) {
    historyState = null;
    holdScroll(0, 0, true);
    nodes = new Map([[0, doc]]); ids = new WeakMap([[doc, 0]]); rules = new Map();
    elementWanted = new Map();
    popovers = new Map();
    frameStates = new WeakMap(); docStates = new Map(); pendingFrames = new Set();
    remoteEls = new Map(); remoteDocs = new Map();
    customs = new Map();
    for (const state of highlights.values()) clearHighlights(state);
    highlights = new Map();
    newCanvas2D();
  }
  // (the copy's document offset before this batch's changes, for an adjustment: scrollAdjusted)
  const rootBefore = batch.ops.some(op => op[0] === "scroll" && op[4]) ?
    (restoring ? [restoring.x, restoring.y] : [win.scrollX, win.scrollY]) : null;
  for (const [kind, id, arg, fourth, fifth, sixth] of batch.ops) {
    if (kind === "u") { pageURL = id; continue; }
    if (kind === "base" || kind === "lang") continue;
    if (kind === "history") {
      historyState = {index: id, count: arg};
      if (fourth === historyPending) historyPending = null;
      historyControls();
      continue;
    }
    if (kind === "adopted") { adoptedStyle(doc, id); continue; }
    if (kind === "scroll") {
      scrollSeq = id;
      if (fifth) holdScroll(...scrollAdjusted(rootBefore, fifth), false, [arg, fourth]);
      else holdScroll(arg, fourth);
      continue;
    }
    if (kind === "m") { media?.apply(id); continue; }
    if (kind === "img") { preload(doc, id, arg, fourth); continue; }
    if (kind === "c2di") { c2d?.image(id, arg); continue; }
    if (kind === "c2d") { c2d?.apply(id); continue; }
    if (kind === "focus") { focusSeq = arg; focusWanted = id ? nodes.get(id) ?? null : null; pageFocus(); continue; }
    if (kind === "kc") { undoKey(id); keyScrollCanceled(id); continue; }
    if (kind === "pc") {
      const before = undoPress(id);
      if (before?.host.ownerDocument === doc) caret = before;
      continue;
    }
    if (kind === "mode") continue;
    if (kind === "pick") { openPicker(id, arg, fourth, fifth, !batch.snapshot); continue; }
    if (kind === "clip") { clipboardOp(id, arg, fourth, fifth); continue; }
    if (kind === "rf") { remoteFrameDocument(id, arg); continue; }
    if (kind === "hl") { const known = highlights.get(id); if (known) clearHighlights(known); highlights.set(id, {list: arg, win: null, ranges: []}); continue; }
    const node = nodes.get(id);
    if (!node) throw new Error("Unknown mirror node " + id);
    if (kind === "c") {
      const owner = node.nodeType === 9 ? node : node.ownerDocument;
      const wanted = arg.map(c => build(c, owner));
      if (node.nodeType === 9) {
        for (const child of Array.from(node.childNodes)) if (child.nodeType !== 10) child.remove();
        node.append(...wanted);
      } else syncChildren(node, wanted);
    } else if (kind === "f") frameDocument(node, arg);
    else if (kind === "rfe") {
      for (const [fid, el] of remoteEls) if (el === node) remoteEls.delete(fid);
      if (arg === null) frameDocument(node, null);
      else { remoteEls.set(arg, node); bindRemoteFrame(arg); }
    }
    else if (kind === "fu" || kind === "fadopted") {
      const state = docStates.get(id);
      if (!state) throw new Error("Unknown mirror document " + id);
      if (kind === "fu") { state.url = arg; docBases.set(state.doc, arg); if (state.doc.head) resourceBase(state.doc.head); }
      else { state.adopted = arg; adoptedStyle(state.doc, arg); }
    } else if (kind === "flang") {
      const state = docStates.get(id);
      if (!state) throw new Error("Unknown mirror document " + id);
      state.language = arg;
      // (one that waits for its frame's document gets it there: moveFrameDocument)
      if (!pendingFrames.has(state)) documentLanguage(state.doc, arg);
    } else if (kind === "a") {
      attrs(node, arg);
      if (node.localName === "canvas" && node.namespaceURI === XHTML && !gpu?.canvases.get(id)) c2d?.show(id, node);
    }
    else if (kind === "d") { if (node.data !== arg) node.data = arg; }
    else if (kind === "ce") customChanged(id, node, arg);
    // (an <object> is a placeholder here, without the method; it never matches :valid or :invalid)
    else if (kind === "cv") node.setCustomValidity?.(arg);
    else if (kind === "pop") popoverChanged(node, arg, fourth, fifth);
    else if (kind === "r") shadow(node, arg);
    else if (kind === "adopted-root") mirrorAdoptedSheets(node, arg);
    else if (kind === "v" && node.localName === "input" && node.type === "file") showFileNames(node, fifth ?? []);
    else if (kind === "v") {
      if (node.value !== arg) {
        node.value = arg;
        if (keyStart?.node === node && keyStart.value === arg && focusedIn(node.ownerDocument) === node) {
          try { node.setSelectionRange(keyStart.start, keyStart.end, keyStart.direction); } catch (e) {}
        }
      }
      if (node.localName === "input") { node.checked = fourth; node.indeterminate = fifth === true; }
      lastValues.set(node, node.value);
    }
    else if (kind === "s") { rules.set(id, arg); setRules(node, arg); }
    else if (kind === "escroll") {
      elementSeqs.set(node, fifth);
      if (sixth) scrollElement(node, ...scrollAdjusted(elementOffsets.get(node) ?? [arg - sixth[0], fourth - sixth[1]], sixth));
      else scrollElement(node, arg, fourth);
    }
  }
  for (const [node, [x, y]] of elementWanted) {
    if (node.isConnected) scrollElement(node, x, y); else elementWanted.delete(node);
  }
  if (popovers.size) showPopovers();
  if (focusWanted) pageFocus();
  if (doc.head) resourceBase(doc.head);
  attachFrames();
  restoreRules();
  showHighlights();
  restoreEditableSelection(doc, caret);
  after = batch.seq;
}
const OWN = {
  UIEvent: [null, ["detail", "which"]],
  MouseEvent: ["UIEvent", ["screenX", "screenY", "clientX", "clientY", "pageX", "pageY", "button", "buttons", "ctrlKey", "shiftKey", "altKey", "metaKey", "mozPressure", "mozInputSource"]],
  PointerEvent: ["MouseEvent", ["pointerId", "width", "height", "pressure", "pointerType", "isPrimary"]],
  WheelEvent: ["MouseEvent", ["deltaX", "deltaY", "deltaZ", "deltaMode"]],
  KeyboardEvent: ["UIEvent", ["key", "code", "keyCode", "charCode", "location", "repeat", "isComposing", "ctrlKey", "shiftKey", "altKey", "metaKey"]],
  FocusEvent: ["UIEvent", []], InputEvent: ["UIEvent", ["data", "inputType", "isComposing"]], SubmitEvent: [null, []]
};
const TYPES = "pointerover pointerenter pointerdown pointermove pointerup pointercancel pointerout pointerleave gotpointercapture lostpointercapture mouseover mouseenter mousemove mousedown mouseup mouseout mouseleave click auxclick dblclick contextmenu wheel keydown keypress keyup focus blur focusin focusout beforeinput input change copy cut paste submit reset select scroll scrollend".split(" ");
const idOf = n => n && ids.has(n) ? ids.get(n) : null;
// Whether this Firefox would toggle a <details> for a click with this composed path: one at its
// summary, but not at interactive content inside that (HTMLSummaryElement::PostHandleEvent).
const INTERACTIVE = "a[href], button, details, embed, iframe, input:not([type=hidden i]), label, select, textarea, audio[controls], video[controls], img[usemap], object[usemap]";
function togglesDetails(path) {
  const at = path.findIndex(n => n.localName === "summary" && n.parentNode?.localName === "details");
  return at >= 0 && !path.slice(0, at).some(n => n.nodeType === 1 && n.matches(INTERACTIVE));
}
function capture(e) {
  if (e.type === "copy" && takeCopy(e)) return;
  if (settling && ["copy", "cut"].includes(e.type)) return;
  if (e.isTrusted && (["keydown", "pointerdown"].includes(e.type) || (e.type === "blur" && !pageFocusing))) {
    if (held) settleHeld();
    if (e.type !== "blur") lastPress = performance.now();
  }
  const path = e.composedPath(), target = idOf(path[0]);
  if (e.isTrusted) {
    undoDrag();
    if (e.type === "pointerdown") { buttonDown = true; dragUndone = null; }
    // (after the mouseup and the click that follow)
    else if (e.type === "pointerup" || e.type === "pointercancel") { buttonDown = false; setTimeout(() => { undoDrag(); if (!buttonDown) dragUndone = null; }); }
    else if (e.type === "select" && performance.now() - selectionsReset.get(path[0]) < 200) return;
  }
  if (!e.isTrusted || target === null) return;
  if (["keydown", "wheel", "pointerdown", "mousedown"].includes(e.type)) keyScroll = null;
  // Keep the viewer on the service URL. Page scripts make navigation decisions in the runtime.
  // (a checkbox's or radio's click follows no link around it in Firefox, and canceled it would be
  // toggled back here: task 58a97)
  const box = e.type === "click" && path[0].localName === "input" && ["checkbox", "radio"].includes(path[0].type);
  if (e.type === "submit" || (e.type === "click" && !box && path.some(n => ["a", "area"].includes(n.localName) || (n.localName === "button" && n.form)))) e.preventDefault();
  // (a button's popover or command is the runtime's to open: showPopovers)
  if (e.type === "click" && !box && path.some(n => ["button", "input"].includes(n.localName) && (n.hasAttribute("popovertarget") || n.hasAttribute("commandfor")))) e.preventDefault();
  // (a <details> is the runtime's to toggle: the page may cancel the click or its key, task 0e8e9)
  if (e.type === "click" && togglesDetails(path)) e.preventDefault();
  // (GAPS B437) with --proxy-resources a link's href is "about:blank#" and its target (bridge.js
  // proxyAttrs): a middle click must not open about:blank in a new tab of this browser
  if (e.type === "auxclick" && path.some(n => n.nodeType === 1 && (n.getAttribute("href") ?? n.getAttribute("xlink:href"))?.startsWith("about:blank#"))) e.preventDefault();
  // (the runtime asks for a file input's picker; files dropped on the copy's input are its new ones)
  const fileInput = path[0].localName === "input" && path[0].type === "file";
  if (fileInput && e.type === "click") e.preventDefault();
  if (fileInput && ["input", "change"].includes(e.type)) {
    if (e.type === "input") giveFiles(target, [...path[0].files], [...path[0].webkitEntries ?? []]);
    return;
  }
  if (inputPending && ["keydown", "keypress", "beforeinput", "cut", "paste"].includes(e.type)) e.preventDefault();
  if (!ready || !session) return;
  // (an element's scroll goes with its offset, unless it is the echo of the page's: elementScroll)
  const scrolled = e.type === "scroll" || e.type === "scrollend", element = scrolled && path[0].nodeType === 1 ? path[0] : null;
  if (scrolled && target !== 0 && !element) return;
  if (element) {
    const echo = elementEchoes.get(element), offset = [element.scrollLeft, element.scrollTop];
    if (echo && echo[0] === offset[0] && echo[1] === offset[1]) return;
    const before = elementOffsets.get(element) ?? [0, 0];
    elementOffsets.set(element, offset);
    if (keyScroll && !keyScroll.from.has(element)) keyScroll.from.set(element, {offset: before, page: false});
    const kept = keyScroll?.canceled && keyScroll.from.get(element);
    if (kept && (kept.offset[0] !== offset[0] || kept.offset[1] !== offset[1])) { revertKeyScroll(element); return; }
    elementEchoes.delete(element); elementWanted.delete(element);
  }
  if (restatesHover(e.type, path[0])) return;
  if (["focus", "blur", "focusin", "focusout"].includes(e.type)) {
    if (pageFocusing) return;
    focusWanted = null;
    if (!presses.at(-1)?.moving) presses = [];
  } else if (presses.length && e.type !== "change") presses.at(-1).moving = false;
  // (the page's document, or a frame's: its own focus and selection; the page's scroll)
  const top = frame.contentDocument, win = frame.contentWindow;
  const doc = path[0].nodeType === 9 ? path[0] : path[0].ownerDocument, view = doc.defaultView || win;
  const iface = Object.prototype.toString.call(e).slice(8, -1), fields = {};
  for (let i = iface; OWN[i]; i = OWN[i][0]) for (const f of OWN[i][1]) fields[f] = e[f];
  const ev = {type: e.type, iface, target, active: idOf(focusedIn(doc)), task: ++task, bubbles: e.bubbles,
    cancelable: e.cancelable, composed: e.composed, fields, scroll: [win.scrollX, win.scrollY], scrollSeq, focusSeq, pressUndone, at: Date.now()};
  if (doc !== top) ev.outerActive = idOf(focusedIn(top));
  if (element) ev.elementScroll = [element.scrollLeft, element.scrollTop, elementSeqs.get(element) ?? 0];
  else if (scrolled && keyScroll?.canceled) {
    const root = keyScroll.root;
    revertRootKeyScroll();
    if (!root.sent || root.page || win.scrollX !== root.offset[0] || win.scrollY !== root.offset[1]) return;
    root.sent = false;
    ev.scroll = [win.scrollX, win.scrollY];
  } else if (scrolled && scrollEcho) {
    if (scrollEcho[0] === win.scrollX && scrollEcho[1] === win.scrollY) return;
    scrollEcho = null;
  }
  // (any event tells the runtime the document's offset: whether one from the key's scroll went)
  if (keyScroll && !keyScroll.canceled && (ev.scroll[0] !== keyScroll.root.offset[0] || ev.scroll[1] !== keyScroll.root.offset[1])) keyScroll.root.sent = true;
  if ("relatedTarget" in e) ev.related = idOf(e.relatedTarget);
  if (iface === "SubmitEvent") ev.submitter = idOf(e.submitter);
  const sel = view.getSelection();
  if (sel) ev.selection = [sel.type, sel.toString(), idOf(sel.anchorNode), sel.anchorOffset, idOf(sel.focusNode), sel.focusOffset];
  const caret = editableSelection(doc);
  if (e.type === "pointerdown" || e.type === "mousedown" || (e.type === "keydown" && movesFocus(e, path[0]))) {
    // (the mousedown after a pointerdown is the same press)
    const last = presses.at(-1);
    if (e.type === "mousedown" && last?.type === "pointerdown") { last.type = "mousedown"; last.moving = true; }
    else {
      const focus = focusedDeep();
      presses = presses.filter(p => ev.at - p.at < PRESS_KEPT);
      presses.push({task: ev.task, at: ev.at, type: e.type, moving: true, focus, caret: focus?.isContentEditable ? editableSelection(focus.ownerDocument) : null,
        kept: e.type === "keydown" ? new Map() : keptSelections(path[0], focus)});
    }
  }
  if (caret) {
    ev.editSelection = {host: idOf(caret.host), anchor: caret.anchor, focus: caret.focus, a: caret.a, f: caret.f};
    // (the edit's target ranges, which the runtime's beforeinput gets: InputEvent.getTargetRanges, B423)
    if (e.type === "beforeinput" && typeof e.getTargetRanges === "function") {
      const ranges = e.getTargetRanges().filter(r => caret.host.contains(r.startContainer) && caret.host.contains(r.endContainer));
      if (ranges.length <= 16) ev.targetRanges = ranges.map(r => ({start: hostOffset(caret.host, r.startContainer, r.startOffset),
        end: hostOffset(caret.host, r.endContainer, r.endOffset), s: hostEndpoint(caret.host, r.startContainer, r.startOffset),
        e: hostEndpoint(caret.host, r.endContainer, r.endOffset)}));
    }
    if (e.type === "input") {
      let count = 0, size = 0;
      const snapshot = (node, depth = 0) => {
        if (depth > 64) throw new Error("Editable DOM too deep");
        if (++count > 2048) throw new Error("Editable DOM too large");
        if (node.nodeType === 3) { size += node.data.length; if (size > 65536) throw new Error("Editable text too large"); return {t: node.data}; }
        if (node.nodeType !== 1 || !/^(div|p|span|br|b|i|u|s|strong|em|a|code|pre|blockquote|ul|ol|li)$/.test(node.localName)) { const text = node.textContent || ""; size += text.length; if (size > 65536) throw new Error("Editable text too large"); return {t: text}; }
        return {n: node.localName, a: [...node.attributes].filter(a => !/^on/i.test(a.name)).map(a => [a.name, a.value]), c: [...node.childNodes].map(n => snapshot(n, depth + 1))};
      };
      try { ev.editable = [...caret.host.childNodes].map(n => snapshot(n)); }
      catch (err) { disconnected(err.message + ". Click Connect to resynchronize."); return; }
    }
  }
  if (["input", "change"].includes(e.type) && ["input", "textarea"].includes(path[0].localName)) {
    ev.value = [path[0].value, !!path[0].checked];
    // (a number input's text that is no number: its value is "")
    if (path[0].type === "number" && path[0].validity.badInput) ev.badInput = true;
    if (lastValues.has(path[0])) ev.base = lastValues.get(path[0]);
    lastValues.set(path[0], path[0].value);
    if (keyStart?.node === path[0] && e.type === "input") keyStart.after = path[0].value;
  }
  // (what this Firefox toggled the box to, for the runtime to undo here when the page cancels the click)
  if (box) ev.value = [path[0].value, path[0].checked];
  if (["copy", "cut", "paste"].includes(e.type)) {
    if (["input", "textarea"].includes(path[0].localName)) {
      try { if (path[0].selectionStart !== null) ev.range = [path[0].selectionStart, path[0].selectionEnd, path[0].selectionDirection]; } catch (err) {}
    }
    if (e.type === "paste") giveClipboard(ev, pasteEntries(e.clipboardData));
    else holdCopy(e, ev, doc);
  }
  // (a drop or a spelling correction in an editing host; a paste's is the paste event's)
  if (iface === "InputEvent" && e.dataTransfer && e.inputType !== "insertFromPaste") {
    const strings = [...e.dataTransfer.types].filter(t => t !== "Files").map(t => [t, e.dataTransfer.getData(t)]);
    if (strings.reduce((n, [, text]) => n + text.length, 0) <= TEXT_IN_EVENT) ev.transfer = strings;
  }
  if (e.type === "keydown") {
    const el = path[0];
    keyStart = null;
    if (!el.isContentEditable && !["input", "textarea", "select"].includes(el.localName)) keyScroll = {task: ev.task, canceled: false, from: new Map(), root: {offset: [win.scrollX, win.scrollY], page: false, sent: false}};
    if (["input", "textarea"].includes(el.localName)) {
      try { keyStart = {node: el, task: ev.task, value: el.value, start: el.selectionStart, end: el.selectionEnd, direction: el.selectionDirection, after: null}; } catch (err) {}
    }
  }
  events.push(ev);
  if (!LAZY.has(e.type)) { urgent = true; sendSoon(); }
  // Pointer crossing can synchronously enter hundreds of nested nodes before
  // a send timer or HTTP response runs. Pause as soon as this batch is full.
  if (events.length >= INPUT_BATCH) {
    ready = false; inputPending = true;
    if (["keydown", "keypress", "beforeinput"].includes(e.type)) e.preventDefault();
    frame.style.pointerEvents = "none";
    connectedStatus(); historyControls();
  }
}
// a frame document's window: its events are captured as the page's. Listeners belong to the inner
// window, which frame.contentWindow does not tell apart: it stays the same object when the copy is
// reloaded in the other mode (task 32304, a new inner window without them, task 1e823), and Gecko
// keeps the initial about:blank's inner window, listeners and all, for the first load of /frame.
// So the mark is an expando of the inner window, which goes with it.
const LISTENING = Symbol("mrt-listening");
function listen(win) {
  if (win[LISTENING]) return;
  win[LISTENING] = true;
  for (const type of TYPES) win.addEventListener(type, capture, true);
  win.addEventListener("error", imageError, true);
  win.addEventListener("selectionchange", undoDrag, true);
}
function watch(root) {
  if (watched.has(root)) return;
  watched.add(root);
  for (const type of TYPES) root.addEventListener(type, e => { if (!e.composed) capture(e); }, true);
  root.addEventListener("error", imageError, true);
}
async function attach() {
  if (session) await api("detach", {session}).catch(() => {});
  ready = false; inputPending = false; events = []; hover = {}; after = 0; syncedViewport = null; restoring = null; scrollEcho = null;
  imageFailures = []; chosenFiles = []; closePicker(); forgetClipboard();
  focusSeq = 0; focusWanted = null; keyScroll = null; presses = []; dragUndone = null;
  navigating = null; notice = ""; noticeSeq = 0;
  showSlowScript(null); showQuestion(null);
  historyState = null; historyPending = null; historyControls();
  let current = null;
  try {
    connect.disabled = true;
    if (transport === "parent") status.textContent = "Connecting through parent…";
    await waitForRuntime();
    const result = await api("attach", {runtime: select.value, viewport: viewport()});
    newGPU(); newMedia(result.mediaEpoch);
    session = result.session; pageURL = result.url; pageBase = "";
    // (the names the last page defined are not this one's: its first snapshot gets a new document)
    let oldNames = copyDefines;
    // (one tab per window: the tab says whose page it shows)
    try { document.title = new URL(pageURL).host + " · Runtime viewer"; } catch (e) {}
    connect.disabled = true; disconnect.disabled = false; frame.style.pointerEvents = "none";
    status.textContent = "Synchronizing…";
    current = session;
    while (session === current) {
      const reply = await api("poll", {session: current, after});
      if (session !== current) break;
      if (reply.stopped) {
        // (its page closed this window, window.close(): so does its tab, which a viewer opened)
        if (reply.closed) { disconnected("The page closed this window"); window.close(); }
        else disconnected("Runtime stopped");
        break;
      }
      if (reply.mediaEpoch !== mediaEpoch) newMedia(reply.mediaEpoch);
      navigating = reply.navigation ? reply.navigation.url : null;
      if (reply.notice && reply.notice.seq !== noticeSeq) { noticeSeq = reply.notice.seq; notice = reply.notice.text; }
      if (reply.windows) handleWindows(reply.windows);
      if (reply.slowScript || slowScript) showSlowScript(reply.slowScript);
      showQuestion(reply.question);
      if (navigating) { ready = false; discardInput(); historyControls(); frame.style.pointerEvents = "none"; status.textContent = "Loading " + navigating + "…"; }
      if (reply.mediaType) await api("media-type", {session: current, id: reply.mediaType.id, reply: media.capabilities(reply.mediaType.type)});
      for (const batch of reply.batches) {
        const mode = batch.ops.find(op => op[0] === "mode");
        const other = mode && copyMode(mode[1]) !== frame.contentDocument.compatMode;
        if (other || (batch.snapshot && oldNames)) {
          await reloadCopy(mode ? mode[1] : frame.contentDocument.compatMode === "BackCompat" ? 2 : 0);
          oldNames = false;
          if (session !== current) break;
          // (the media and WebGL players are the old window's; a snapshot starts them anew, as attach)
          if (!batch.snapshot) { api("detach", {session: current}).catch(() => {}); session = null; ready = false; events = []; attach(); break; }
          newGPU(); newMedia(mediaEpoch);
        }
        apply(batch);
      }
      if (session !== current) break;
      if (reply.webgl) {
        const executor = gpu;
        const result = await executor.execute(reply.webgl.request);
        if (session !== current) break;
        await api("webgl", {session: current, id: reply.webgl.id, reply: result});
      }
      const lost = gpu.takeLost();
      if (lost.length) await api("webgl-lost", {session: current, ids: lost});
      await send();
      if (session === current) { connectedStatus(); historyControls(); }
    }
  } catch (e) { failed(e, current); }
}
// The copy is served in the page's mode (task 32304): /frame has a doctype, /frame?mode=quirks has
// none ("mode" op, 2 quirks). A page of the other mode loads the other one; the copy's nodes move
// into it, so that they keep their ids.
const copyMode = q => q === 2 ? "BackCompat" : "CSS1Compat";
async function reloadCopy(q) {
  ready = false; discardInput(); historyControls(); frame.style.pointerEvents = "none";
  const old = frame.contentDocument;
  await new Promise(resolve => {
    frame.addEventListener("load", resolve, {once: true});
    frame.src = q === 2 ? "/frame?mode=quirks" : "/frame";
  });
  copyDefines = false;
  const doc = frame.contentDocument;
  for (const child of Array.from(doc.childNodes)) if (child.nodeType !== 10) child.remove();
  doc.append(...Array.from(old.childNodes).filter(n => n.nodeType !== 10));
  nodes.set(0, doc); ids.set(doc, 0);
  listen(frame.contentWindow);
  attachFrames();
  restoreRules();
}
connect.onclick = attach;
disconnect.onclick = () => { const current = session; disconnected("Disconnected; the runtime is still running"); if (current) api("detach", {session: current}).catch(() => {}); };
window.addEventListener("pagehide", () => {
  if (!session) return;
  if (transport === "parent") {
    parentRelay?.port.postMessage(JSON.stringify({id: ++callId, op: "detach", body: {session}}));
    return;
  }
  fetch("/api/detach", {method: "POST", keepalive: true,
    headers: {"X-Viewer-Token": token, "Content-Type": "application/json"}, body: JSON.stringify({session})}).catch(() => {});
});
document.addEventListener("visibilitychange", send);
window.addEventListener("resize", () => { ready = false; discardInput(); historyControls(); frame.style.pointerEvents = "none"; send(); });
setInterval(() => { if (events.length) send(); }, 30);
setInterval(sendMedia, 100);
setInterval(send, 1000); // Keep the lease alive during asynchronous texture loads.
// Wait until the service has a runtime to attach to (B431).
//
// The launcher prints the viewer URL as soon as its listener is up, before the first page's runtime
// is registered (that waits until realsite has taken the held document). A tab opened in that window
// read an empty list, attached to runtime "" and was refused "Unknown runtime"; the page then stopped
// at its first media type query, which waits for an attached viewer. A known runtime is not asked
// for again, except through a parent relay, which always reads the list.
async function waitForRuntime() {
  if (transport !== "parent" && select.options.length) return;
  for (;;) {
    await loadRuntimes();
    if (select.options.length) return;
    status.textContent = "Waiting for the page to start…";
    await new Promise(resolve => setTimeout(resolve, 250));
  }
}
async function loadRuntimes() {
  const runtimes = await api("runtimes");
  const chosen = runtimes.some(rt => rt.id === select.value)
    ? select.value : new URL(location.href).searchParams.get("runtime");
  select.replaceChildren(...runtimes.map(rt => new Option(rt.id, rt.id)));
  if (chosen) select.value = chosen;
}
// Whether this browser calls a listener that this page adds inside a frame with the copy's sandbox.
//
// WebKit does not (https://bugs.webkit.org/show_bug.cgi?id=218086): it takes the listener for a script
// of the frame, which has no allow-scripts. All input would be lost, and the load events of the copy's
// frames, images and media. The behaviour is tried, in an empty frame that loads nothing, as a
// browser's name does not tell: Safari on an iPad says it is a Mac, and Chrome there is WebKit too.
function sandboxedListenersRun() {
  const probe = document.createElement("iframe");
  probe.hidden = true;
  probe.setAttribute("sandbox", "allow-same-origin");
  document.body.append(probe);
  let ran = false;
  probe.contentWindow.addEventListener("click", () => { ran = true; });
  probe.contentWindow.dispatchEvent(new Event("click"));
  probe.remove();
  return ran;
}
// Give the copy a sandbox in which this page's listeners run, and wait for its document.
//
// With allow-scripts only the CSP keeps the page's content from running script in this service's
// origin: /frame has script-src 'none', and the frames inside the copy inherit it.
async function allowListeners() {
  frame.sandbox.add("allow-scripts");
  // A sandbox counts for the documents loaded after it is set. Taking the element out and putting it
  // back drops the first load, so that the next load event is the new document's.
  const loaded = new Promise(resolve => frame.addEventListener("load", resolve, {once: true}));
  frame.replaceWith(frame);
  await loaded;
}
(async () => {
  if (!sandboxedListenersRun()) await allowListeners();
  else if (!frame.contentDocument?.body) await new Promise(resolve => frame.addEventListener("load", resolve, {once: true}));
  listen(frame.contentWindow);
  try {
    await attach();
  } catch (e) { disconnected(e.message); }
})();
