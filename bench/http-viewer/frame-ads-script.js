// (task 85de4) the scripted frame policy of test_frame_ad_policy_script*: what it answers depends
// on the frame's query, so one page exercises every outcome (frame-ads-script.html).
function decide(f) {
  const q = f.url.slice(f.url.indexOf("?") + 1);
  switch (q) {
    case "s-defer": case "s-near": return { decision: "defer", label: "test-script" };
    case "s-load": return "load";
    case "s-pass": return "pass";
    case "s-throw": throw new Error("thrown for s-throw");
    case "s-invalid": return "maybe";
    case "s-badlabel": return { decision: "defer", label: "has space" };
    case "s-loop": for (;;) {}
    case "s-eager": case "s-lazy": return { decision: "defer", label: "never-asked" };
    case "s-same": return f.crossSite ? "load" : { decision: "defer", label: "same-site-held" };
    case "s-facts": {
      // the facts of an unmatched cross-site frame at insertion: the first that differs is named
      const expect = {
        version: 1, phase: "navigate", trigger: "insert", host: "127.0.0.1", path: "/widget.html/x/y", element: "iframe",
        loading: "auto", geometry: null, contentRead: false, adRule: null, adRuntime: null, crossSite: true,
        builtin: '{"decision":"load","reason":"unmatched"}', site: s => typeof s === "string" && s.includes("127.0.0.1"),
        embedder: e => /^http:\/\/localhost:\d+$/.test(e.origin) && typeof e.site === "string" && e.site.includes("localhost"),
        url: u => u.startsWith("http://127.0.0.1:") && u.endsWith("/widget.html/x/y?s-facts"),
      };
      for (const k of Object.keys(expect)) {
        const want = expect[k], got = f[k];
        const ok = typeof want === "function" ? want(got) : typeof got === "object" && got !== null ? JSON.stringify(got) === want : got === want;
        if (!ok) return { decision: "load", label: "facts-bad-" + k };
      }
      return Object.keys(f).length === Object.keys(expect).length ? { decision: "load", label: "facts-ok" } : { decision: "load", label: "facts-bad-keys" };
    }
    case "s-probe": {
      const names = ["window", "document", "fetch", "XMLHttpRequest", "URL", "setTimeout", "console", "print", "read", "os",
                     "require", "__mrt", "__mrtBridge", "__mrtFramePolicy", "__mrtWindows", "Debugger", "location"];
      const seen = names.filter(n => typeof globalThis[n] !== "undefined");
      return { decision: "defer", label: seen.length ? "leaky-" + seen.join("_") : "isolated" };
    }
    case "g-hide": case "g-tiny":
      if (f.phase === "navigate") return "pass";
      return f.geometry.box && f.geometry.width > 1 ? "load" : { decision: "defer", label: "geo-" + (f.geometry.box ? "tiny" : "none") };
    case "g-visible":
      if (f.phase === "navigate") return "pass";
      return f.geometry.box && f.geometry.width === 302 && f.geometry.height === 102 && f.geometry.nearViewport ? { decision: "load", label: "geo-visible" } : "pass";
    case "child-near": return { decision: "defer", label: "prov-" + f.adRuntime };
  }
  return "pass";
}
