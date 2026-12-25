// The clicks fixture's check (task 7d843), on the source page and on each restored one. It leaves the
// page as it was, but for one more submission into the frame.
{
  const fail = what => { throw Error("clicks fixture: " + what); };
  const fx = clicksFixture, $ = id => document.getElementById(id), submits = fx.submits;
  if (!fx.answered()) fail("the frame's document " + $("frame").contentWindow.location.href);
  if (!$("box").checked || Object.keys(fx.events).sort().join() !== "box,buy,item,label") fail("the clicks");
  // a kept click that was activated is not activated again, and one a label passed on is not passed on again
  $("buy").dispatchEvent(fx.events.buy);
  if (fx.submits !== submits) fail("a kept click submitted the form again");
  $("label").dispatchEvent(fx.events.box);
  if (!$("box").checked) fail("a label passed a kept click on again");
  // the form submits again, with the point the image button was clicked at
  $("item").value = ++fx.sent;
  $("order").requestSubmit($("buy"));
  if (fx.submits !== submits + 1) fail("the form did not submit");
}
