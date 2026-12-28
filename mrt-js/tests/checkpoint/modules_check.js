// The modules fixture's check (task 1db3e), on the source and on each restored page. Each run moves
// the modules' state on (a.js's hits and mutable by 2, b.js's counter by 1) and checks it against
// what it read first: live imports both ways through the cycle, the namespace, the JSON module,
// import.meta, the const export, the inline module. Then it imports d.js, b.js and c.js again,
// which must give the same modules without fetching or running them (modA.again, once its task ran).
(() => {
  const fail = what => { throw Error("modules fixture: " + what); };
  const m = modA;
  const [counter, hits, mutable, later, alias] = m.read();
  if (later !== 5 || alias !== 5 || m.cfg !== 10) fail("c.js " + [later, alias, m.cfg]);
  const r = m.hit();
  if (r.join() !== [hits + 1, counter, mutable + 1, 1].join()) fail("hit " + r + " after " + [counter, hits, mutable]);
  if (m.bump() !== counter + 1 + hits + 1) fail("bump");
  if (m.b.counter !== counter + 1 || m.b.Shape !== m.Shape || m.b.bump !== m.bump) fail("namespace");
  if (m.b.callA()[0] !== hits + 2) fail("cycle");
  if (Object.keys(m.b).join() !== "Shape,bump,callA,counter") fail("namespace keys " + Object.keys(m.b));
  if (new m.Shape(3).area() !== 6) fail("class");
  if (m.data.list[1] !== 2 || m.data.name !== "data") fail("JSON module");
  if (m.meta !== m.metaFn() || m.meta.url !== "http://localhost:8000/modules/a.js" || m.meta.expando !== 7) fail("import.meta " + [m.meta === m.metaFn(), m.meta.url, m.meta.expando, Object.keys(m.meta), Object.keys(m.metaFn())]);
  if (m.resolve("./x.js") !== "http://localhost:8000/modules/x.js") fail("import.meta.resolve");
  if (m.named() !== "default-a") fail("default export");
  if (m.dyn.value.deep !== true || m.dyn.n !== 3 || m.dyn[Symbol.toStringTag] !== "Module") fail("dynamic import");
  let threw = false;
  try {
    m.assignTag();
  } catch (e) {
    threw = e instanceof TypeError;
  }
  if (!threw) fail("const export");
  const own = inlineFn();
  if (own[0] !== counter + 1) fail("inline module " + own);
  m.again = null;
  // (the same text in both scripts: against the document's URL it names b.js, against classic.js's nothing)
  const classic = Promise.all([...classicImports.map(load => load()), inlineTwin(), classicTwin().then(() => "loaded", e => e.name)]);
  Promise.all([m.importAgain(), classic]).then(([list, made]) => {
    m.again = list[0] === m.dyn && list[1] === m.b && list[2].default === 10 &&
      made.slice(0, 5).every(module => module === m.dyn) && made[5] === m.b && made[6] === "TypeError";
  },
    e => { m.again = String(e); });
})();
