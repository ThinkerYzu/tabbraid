// (task dd9cd) A measuring script: bench/frame-policy/reviewed-rules.js's decisions, checked against
// the built-in policy's for the same navigation (facts.builtin). Launch it together with
// --frame-ad-rules bench/frame-ad-rules/reviewed.json (bench/frame_ad_measure.py's mode "check").
// Its answers keep the rules' behaviour; each label says whether the two agreed:
//   agree.<rule>             both hold it, the script by <rule>
//   differ.script.<rule>     the script holds it, the rules load it (the rules' load then applies)
//   differ.rules.<reason>    the rules hold it, the script would load it (the rules' hold applies)
// and an agreed load is a "pass" (the rules' line, script=pass). Geometry calls pass.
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

function reviewed(facts) {
  if (facts.phase !== "navigate" || !facts.crossSite) return null;
  const host = facts.host.toLowerCase();
  for (const [id, ruleHost, path] of RULES)
    if ((host === ruleHost || host.endsWith("." + ruleHost)) && (!path || facts.path.startsWith(path))) return id;
  return null;
}

function decide(facts) {
  if (facts.phase !== "navigate") return "pass";
  const mine = reviewed(facts), theirs = facts.builtin.decision === "defer";
  if (mine && theirs) return { decision: "defer", label: "agree." + mine };
  if (mine) return { decision: "load", label: "differ.script." + mine };
  if (theirs) return { decision: "defer", label: "differ.rules." + facts.builtin.reason };
  return "pass";
}
