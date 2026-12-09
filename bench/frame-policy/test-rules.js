// (task dd9cd) The test rules of bench/test_http_viewer.py's ad pilot tests written as a policy
// script: the *_equiv tests run with this script alone (no --frame-ad-rules) and expect the same
// behavior as the rules alone. 127.0.0.1's /ads/ is another site than the fixture page's, held as
// "test-ads"; localhost's /ads/ is the page's own site, which the rules never hold ("same-site").
const RULES = [["test-ads", "127.0.0.1", "/ads/"], ["local-ads", "localhost", "/ads/"]];

function decide(facts) {
  if (facts.phase !== "navigate") return "pass";
  const host = facts.host.toLowerCase();
  for (const [id, ruleHost, path] of RULES) {
    if ((host === ruleHost || host.endsWith("." + ruleHost)) && facts.path.startsWith(path))
      // a rule of the page's own site loads, as the built-in rules do, named as they name it
      return facts.crossSite ? { decision: "defer", label: id } : { decision: "load", label: "same-site" };
  }
  return "pass";
}
