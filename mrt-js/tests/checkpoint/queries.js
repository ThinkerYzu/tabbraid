// The queries fixture's page script (task 67c73): ordinary page code that holds ranges, traversal
// objects and XML queries for the checkpoint to save, on a page with the bridge (`queries.bridged`)
// and on one without it. The document is QUERIES_HTML in tests/checkpoint_restore.rs.
//
// A live Range across three text nodes, one whose boundaries are in a detached text node no
// reflector keeps, one at an Attr, and a StaticRange. A NodeIterator moved past a skipped node, and
// TreeWalkers with no filter and with a function filter. XPath: an expression compiled with a
// resolver (the restore must not call it again), one of a constructed XPathEvaluator, an iterator
// result part way through, one already invalidated by a DOM change, a snapshot of elements and one of
// Attrs, and number, string and boolean results. With the bridge also the window's Selection and its
// range, and an XSLTProcessor with its stylesheet and parameters (a string, a node sequence and an
// XPathResult).
//
// A page without the bridge lacks some members (bridge.js puts them on the prototypes): it takes them
// from the test aid checkpointFixtureMember and names the interfaces by script.
var queries = { bridged: typeof checkpointFixtureMember !== "function", asked: [] };
// (the page functions the checkpoint saves, made outside the block below, whose scope holds the aid)
queries.resolver = prefix => { queries.asked.push(prefix); return prefix === "h" ? "http://www.w3.org/1999/xhtml" : null; };
queries.filter = { acceptNode: node => node.id === "b" ? 3 : 1 };
queries.textFilter = node => node.nodeType === 3 ? 1 : 3;
{
  const aid = queries.bridged ? null : checkpointFixtureMember;
  const member = (object, iface, name) => aid && !(name in object) ? aid(iface, name)[0] : null;
  const call = (object, iface, name, ...args) => { const f = member(object, iface, name); return f ? f.apply(object, args) : object[name](...args); };
  const iface = name => queries.bridged ? globalThis[name] : __mrt.nativeInterface(name);
  const [a, b, c] = ["a", "b", "c"].map(id => document.getElementById(id));
  const list = document.getElementById("list");

  // Ranges
  queries.range = call(document, "Document", "createRange");
  queries.range.setStart(a.firstChild, 2);
  queries.range.setEnd(c.firstChild, 3);
  queries.range.note = "range expando";
  {
    // boundaries in a detached text node: after the save's GC no reflector keeps it
    const p = document.createElement("p");
    p.textContent = "detached text";
    queries.detached = call(document, "Document", "createRange");
    queries.detached.setStart(p.firstChild, 1);
    queries.detached.setEnd(p.firstChild, 8);
  }
  queries.attr = call(list, "Element", "getAttributeNode", "title");
  queries.attrRange = call(document, "Document", "createRange");
  queries.attrRange.setStart(queries.attr, 0);
  queries.staticRange = new (iface("StaticRange"))({ startContainer: b.firstChild, startOffset: 1, endContainer: list, endOffset: 3 });
  queries.staticRange.note = "static expando";

  // Traversal: an iterator over elements that skips b, moved to c; walkers
  queries.iterator = call(document, "Document", "createNodeIterator", list, 1, queries.filter);
  for (let i = 0; i < 3; i++) queries.iterator.nextNode();
  queries.walker = call(document, "Document", "createTreeWalker", list, 1, null);
  queries.walker.firstChild();
  queries.walker.nextSibling();
  queries.walker.note = "walker expando";
  queries.textWalker = call(document, "Document", "createTreeWalker", list, 0xFFFFFFFF, queries.textFilter);
  queries.textWalker.nextNode();

  // XPath
  queries.expression = call(document, "Document", "createExpression", "count(//h:li) + count(//h:ul)", queries.resolver);
  queries.evaluator = new (iface("XPathEvaluator"))();
  queries.evaluator.note = "evaluator expando";
  queries.evaluatorExpression = queries.evaluator.createExpression("string(//li[@id='a'])");
  const evaluate = (expression, type) => call(document, "Document", "evaluate", expression, document, null, type, null);
  queries.invalidated = evaluate("//li", 5);
  list.setAttribute("data-changed", "1");
  list.removeAttribute("data-changed");
  // (after the change, which invalidates every iterator result of the document)
  queries.iterating = evaluate("//li", 5);
  queries.iterating.iterateNext();
  queries.iterating.note = "result expando";
  queries.snapshot = evaluate("//li", 7);
  queries.attrSnapshot = evaluate("//li/@id", 7);
  queries.number = evaluate("count(//li)", 1);
  queries.string = evaluate("string(//li[@id='c'])", 2);
  queries.boolean = evaluate("boolean(//li[@id='b'])", 3);
  queries.askedBefore = queries.asked.length;

  if (queries.bridged) {
    // the window's Selection and its range
    getSelection().setBaseAndExtent(a.firstChild, 1, c.firstChild, 2);
    queries.selection = getSelection();
    queries.selectionRange = queries.selection.getRangeAt(0);
    // XSLT
    queries.stylesheet = new DOMParser().parseFromString(
      "<xsl:stylesheet version='1.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>" +
      "<xsl:param name='greeting' select=\"'none'\"/><xsl:param name='items'/><xsl:param name='snap'/>" +
      "<xsl:template match='/'><out><xsl:value-of select='$greeting'/>:<xsl:value-of select='count($items)'/>:" +
      "<xsl:value-of select='count($snap)'/></out></xsl:template></xsl:stylesheet>", "application/xml");
    queries.processor = new XSLTProcessor();
    queries.processor.importStylesheet(queries.stylesheet);
    queries.processor.setParameter(null, "greeting", "hello");
    queries.processor.setParameter("", "items", [a, b]);
    queries.processor.setParameter("", "snap", evaluate("//li", 7));
    queries.processor.note = "processor expando";
    queries.transformed = queries.processor.transformToDocument(queries.stylesheet).documentElement.textContent;
  }
  // (a test aid is no page state)
  delete globalThis.checkpointFixtureMember;
}
