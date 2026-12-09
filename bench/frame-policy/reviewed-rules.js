// An example scripted frame policy (task 85de4, docs/viewer.md "Scripted frame policy"): the
// reviewed host rules of bench/frame-ad-rules/reviewed.json written as a script. Launched alone,
//   python3 tools/view.py --frame-policy-script bench/frame-policy/reviewed-rules.js URL
// it holds the frames those rules hold, with the same rule ids as labels, and passes every other
// navigation to the built-in policy (with no --frame-ad-rules, that loads it at once).
//
// The runtime calls decide(facts) for each HTTP(S) navigation of an iframe or frame that standard
// lazy loading and loading="eager" leave open; it returns "load", "defer" or "pass", or
// { decision, label }. Only the ECMAScript builtins exist here: no DOM, URL, fetch or timers.
const RULES = [
  ["google-doubleclick", "doubleclick.net"],
  ["google-syndication", "googlesyndication.com"],
  ["google-adservices", "googleadservices.com"],
  ["amazon-adsystem", "amazon-adsystem.com"],
  ["xandr", "adnxs.com"],
  ["criteo-com", "criteo.com"],
  ["criteo-net", "criteo.net"],
  ["magnite", "rubiconproject.com"],
  ["pubmatic", "pubmatic.com"],
  ["openx", "openx.net"],
  ["index-exchange", "casalemedia.com"],
  ["triplelift", "3lift.com"],
  ["trade-desk", "adsrvr.org"],
  ["media-net", "media.net"],
  ["smart-adserver", "smartadserver.com"],
  ["teads", "teads.tv"],
  ["yahoo-darla", "s.yimg.com", "/rq/darla/"],
  ["yahoo-ads", "ads.yahoo.com"],
];

function decide(facts) {
  // the rules decide when a frame is inserted or its src changes, and only for another site
  if (facts.phase !== "navigate" || !facts.crossSite) return "pass";
  const host = facts.host.toLowerCase();
  for (const [id, ruleHost, path] of RULES) {
    if ((host === ruleHost || host.endsWith("." + ruleHost)) && (!path || facts.path.startsWith(path)))
      return { decision: "defer", label: id };
  }
  return "pass";
}
