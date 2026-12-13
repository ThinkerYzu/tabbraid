// The handlers fixture's page script (task 994bc): ordinary page code that leaves event handlers for
// the checkpoint to save, on a page with the bridge (`handlers.bridged`) and on one without it, which
// has no event handler IDL attributes and so only content attribute handlers. The document is
// HANDLERS_HTML in tests/checkpoint_restore.rs.
//
// Content attributes: one compiled by a dispatch (the page keeps the function, with an expando), one
// a listener placed first and that stays uncompiled, one set by setAttribute after a listener (its
// place is after it). With the bridge also: IDL handlers on an element and the window among
// listeners, one cleared with null and set again (it moves to the end), one set again without null
// (it keeps its place), a passive window handler, a compiled handler whose scope has a form, and a
// null handler that hides its element's content attribute.
var handlers = { log: [], bridged: "onclick" in document.documentElement };
handlers.listener = function (event) { handlers.log.push("listener:" + event.type); };
{
  const get = (el, name) => handlers.bridged ? el[name] : __mrt.handlerGet(el, name);
  const compiled = document.getElementById("compiled");
  compiled.dispatchEvent(new Event("click"));
  handlers.compiledFn = get(compiled, "onclick");
  handlers.compiledFn.note = "compiled expando";
  document.getElementById("raw").addEventListener("mouseover", handlers.listener);
  const late = document.getElementById("late");
  late.addEventListener("focus", handlers.listener);
  late.setAttribute("onfocus", "handlers.log.push('late:' + event.type)");

  if (handlers.bridged) {
    const idl = document.getElementById("idl");
    handlers.onIdl = function (event) { handlers.log.push("idl:" + event.type); };
    handlers.after = function (event) { handlers.log.push("after:" + event.type); };
    idl.addEventListener("click", handlers.listener);
    idl.onclick = handlers.onIdl;
    idl.addEventListener("click", handlers.after);
    // cleared and set again: after the listener added meanwhile
    idl.onkeydown = handlers.onIdl;
    idl.addEventListener("keydown", handlers.listener);
    idl.onkeydown = null;
    idl.onkeydown = handlers.after;
    // set again without null: it keeps its place, before the listener
    idl.onkeyup = handlers.onIdl;
    idl.addEventListener("keyup", handlers.listener);
    idl.onkeyup = handlers.after;
    // the window's, and a passive one (a wheel handler on the window is passive by default)
    window.onclick = function (event) { handlers.log.push("window:" + event.type); };
    addEventListener("click", handlers.listener);
    window.onwheel = function (event) {
      event.preventDefault();
      handlers.log.push("wheel:" + event.defaultPrevented);
    };
    // a compiled handler whose scope is the input, its form and the document
    const scoped = document.getElementById("scoped");
    scoped.dispatchEvent(new Event("change"));
    handlers.scopedFn = scoped.onchange;
    // a null handler: the attribute is not looked up again (the expando preserves the reflector,
    // which the table is keyed by: gap B398)
    document.getElementById("hidden").onmouseout = null;
    document.getElementById("hidden").note = "keeps the null handler";
  }
}
handlers.expected = handlers.log.join();
