// (task dd9cd) The expanded pilot's two holds (--frame-ad-expanded, task f07c5) written as a policy
// script, for the *_expanded_equiv tests: launched with the host rules and without the expansion, it
// must behave as the rules plus the expansion. The rules still hold rule-matched ads (pass); the
// script adds:
//   ad-runtime  a frame of an ad's runtime (facts.adRuntime, inherited from a rule match), held at
//               insertion until it nears the viewport, labelled "ad-runtime.<rule>"
//   hidden      at the tick that would open another site's runtime, a frame with no box or at most
//               1 x 1 px out of view whose content page script has not read, labelled "hidden"
function decide(facts) {
  if (facts.phase === "navigate")
    return !facts.adRule && facts.adRuntime ? { decision: "defer", label: "ad-runtime." + facts.adRuntime } : "pass";
  const g = facts.geometry;
  if (facts.contentRead) return "pass";
  if (!g.box || (g.width <= 1 && g.height <= 1 && !g.nearViewport)) return { decision: "defer", label: "hidden" };
  return "pass";
}
