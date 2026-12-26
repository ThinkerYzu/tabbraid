// The history fixture's check (task 0f663), on the source page and on each restored one: the
// document's URL, the session history's length, current state and its identity, the held Location
// and History, and scrollRestoration, as the fixture left them, and the Navigation API's entries.
{
  const fx = historyFixture;
  const fail = what => { throw Error("history fixture: " + what); };
  const url = "http://localhost:8000/pushed?x=1#fourth";
  if (location.href !== url || document.URL !== url || fx.href !== url) fail("URL " + location.href);
  // the relative <base href> stays where it was resolved, before the URL moved (task 7e23e)
  if (document.baseURI !== "http://localhost:8000/natives.html?base") fail("base URL " + document.baseURI);
  if (location.hash !== "#fourth" || location.pathname !== "/pushed" || location.search !== "?x=1") fail("location parts");
  if (fx.loc !== location || fx.hist !== history || document.location !== location) fail("Location or History identity");
  if (history.length !== 5) fail("length " + history.length);
  if (fx.held !== history.state || JSON.stringify(history.state) !== '{"n":5}' || history.state.added() !== "kept") fail("state " + JSON.stringify(history.state));
  if (history.scrollRestoration !== "manual") fail("scrollRestoration");
  const { nav } = fx, now = navigation.entries();
  if (nav.navigation !== navigation || now.length !== 4 || now.some((e, i) => e !== nav.entries[i])) fail("navigation's entries " + now.length);
  if (now.some((e, i) => e.index !== i || [e.key, e.id, e.url].join() !== nav.keys[i].join())) fail("keys, ids and URLs");
  if (navigation.currentEntry !== now[3] || JSON.stringify(now[3].getState()) !== '{"nav":1}' || now[2].getState() !== undefined) fail("navigation state");
  if (navigation.activation !== nav.activation || !navigation.canGoBack || navigation.canGoForward || navigation.transition !== null) fail("navigation");
  if (nav.log.length) fail("navigation events before any traversal: " + nav.log.join());
  if (fx.log.length) fail("events before any traversal: " + fx.log.join());
}
