// The clicks fixture's check (task 7d843), on the source page and on each restored one. It leaves the
// page as it was, but for two more submissions into the frame.
{
  const fail = what => { throw Error("clicks fixture: " + what); };
  const fx = clicksFixture, $ = id => document.getElementById(id), submits = fx.submits;
  if (!fx.answered()) fail("the frame's document " + $("frame").contentWindow.location.href);
  if (!$("box").checked || Object.keys(fx.events).sort().join() !== "box,buy,item,label") fail("the clicks");
  // the click a label passed on is not passed on again, nor is the one it was clicked with
  for (const name of ["box", "label"]) {
    $("label").dispatchEvent(fx.events[name]);
    if (!$("box").checked) fail(`a label passed the kept click of ${name} on again`);
  }
  // the form submits again, with the point the image button was clicked at
  $("item").value = ++fx.sent;
  $("order").requestSubmit($("buy"));
  if (fx.submits !== submits + 1) fail("the form did not submit");
  // a kept click is activated again: it submits the form again, with its own point
  $("buy").dispatchEvent(fx.events.buy);
  if (fx.submits !== submits + 2) fail("a kept click did not submit the form again");
}
