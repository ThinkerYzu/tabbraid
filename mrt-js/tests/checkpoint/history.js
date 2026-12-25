// The history fixture's page script (task 0f663): ordinary page code on a bridge page whose driver
// gave it an earlier document's entry (env.navigation). It moves the document's URL with pushState,
// a fragment navigation and replaceState, sets scrollRestoration, holds the window's Location and
// History and the current state object, and records the popstate and hashchange events it gets.
var historyFixture = (() => {
  const log = [];
  const tail = url => url.slice(url.lastIndexOf("/") + 1);
  addEventListener("popstate", e => log.push("pop " + JSON.stringify(e.state) + " " + (e.state === history.state) + " " + tail(location.href)));
  addEventListener("hashchange", e => log.push("hash " + tail(e.oldURL) + " > " + tail(e.newURL)));
  history.pushState({ n: 1, list: [1, "two"], nested: { ok: true } }, "", "/pushed?x=1");
  location.hash = "frag";
  history.pushState({ n: 3 }, "", "/pushed?x=1#third");
  history.replaceState({ n: 4 }, "", "/pushed?x=1#fourth");
  history.scrollRestoration = "manual";
  return { log, loc: location, hist: history, held: history.state, href: location.href };
})();
