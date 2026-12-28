"""Top-level windows of the HTTP viewer (DESIGN "Top-level windows in the HTTP viewer", GAPS B188).

A page's new window (a link or form with a new-window target, a modified click, window.open) runs in
a child driver: another mini_realsites.py process with its own viewer listener, session directory,
runtime and API processes, on the same profile store, so the two windows share cookies and storage.
The opener's driver and the child are linked by a socketpair carrying JSON lines:

  opener -> child   {"kind": "message", "origin", "data", "targetOrigin"}   postMessage; also "source", the
                    place of the frame that sent it (null: one that no script reaches), and "frame",
                    the place of the frame it is for, unless that is the page's window;
                    "afterClose": the sender's page has closed itself (hears_closed_window)
                    {"kind": "navigate", "origin", "url", "referrer", "replace", "activated"}
                    location set: by replace(), and whether its caller had user activation. Neither for
                    a link, form or window.open with its name; those have "opener": true if they make the page its
                    opener again. "request": what the window's request has of the sender (sender_request)
                    {"kind": "origins", "origins": [page, its opener, ...]}  where the opener's page is now, and each
                    window above it, up to one that has no opener (None)
                    {"kind": "close"}                                        close()
  child -> opener   {"kind": "ready", "viewer", "url", "pid"}               its listener is up
                    {"kind": "failed", "why"}                                its document did not load
                    {"kind": "message" | "navigate", ...}                    to window.opener
                    {"kind": "disowned", "origin"}                           its page set opener = null; again with the
                    origin of each later document
                    {"kind": "closed"}                                       it ended
  either way        {"kind": "ask", "id", "place"}                          the frames of the page's window
                    {"kind": "answer", "id", "answer"}                       or of its frame at "place"
                    {"kind": "ask", "id", "place", "navigation"}             location set of that frame; the answer
                    says whether it is refused. "navigation": {"origin", "url", "referrer", "replace", "activated"}

A frame's place is "window:R:N", as within a tab (mini_realsites.py window_name).

A window more than one opener away is named by the steps to it (window_steps), each "opener" or the number
that the driver there gave a window: ["opener", "opener"] is the opener's opener, [1, 2] window 2 of window 1.
A message or an ask for it carries `hops`, the steps that are left, and `via`, those from the driver that gets
it back to the sender. Each driver on the way takes one and passes it on (passed_on); a window without an
opener ends the way. {"kind": "gone", "via"} tells the openers above that a window ended.

`Windows` is the opener's side (the windows its page opened); `ChildLink` is the child's side.
`origin` is the sending window's, as its driver knows it: a javascript: URL runs only in a document of
that origin (mini_realsites.py may_navigate). A window may navigate its opener only by the origins in
"origins" (may_navigate_opener), which are sent when it opens and at each navigation of either page,
before the new document's scripts run. The opener may navigate the window until that is "disowned", then
only by its origin.
A closed link ends the child, so the tree of drivers ends with the launcher's.
"""
import json
import os
import queue
import socket
import subprocess
import sys
import threading
import time


ANSWER_TIMEOUT = 2      # seconds; the page's script waits meanwhile


def sender_request(rt, req):
    """What the request of a document has of the window that navigates another one to it (`req`, from runtime
    `rt`): a form's method and body, the user activation, and the referrer with the policies that apply to it."""
    return {"method": req.get("method") or "GET", "body": req.get("body"), "bodyBase64": req.get("bodyBase64"), "contentType": req.get("contentType"),
            "referrer": req.get("referrer") or "", "referrerPolicy": req.get("referrerPolicy") or "", "metaReferrer": req.get("metaReferrer") or "",
            "user": bool(req.get("user")), "doc": rt.doc}


def window_steps(name):
    """The steps to the window that a runtime calls `name`: a number, "opener", or several joined by "/", all
    of one kind. None for anything else, as a runtime is untrusted."""
    if type(name) is int:
        return [name]
    steps = name.split("/") if isinstance(name, str) else []
    if steps and all(step == "opener" for step in steps):
        return steps
    if len(steps) > 1 and all(step.isascii() and step.isdigit() for step in steps):
        return [int(step) for step in steps]
    return None


def window_called(steps):
    """What a runtime calls the window that `steps` lead to (window_steps)"""
    return steps[0] if len(steps) == 1 else "/".join(map(str, steps))


def passed_on(step, msg):
    """`msg`, which came from the window at `step` for a farther one: the next step, and the message for the
    driver there. (None, None) if it turns back: only the windows above and below one another are named."""
    hop, *hops = msg["hops"]
    if (hop == "opener") == (step == "opener"):
        return None, None
    return hop, {**msg, "hops": hops, "via": [step, *(msg.get("via") or [])]}


class Link:
    """One end of a socketpair: JSON lines out (thread-safe), JSON lines in. `answer(place, navigation)`:
    what an `ask` of the other end gets; it runs in the thread that reads the messages. `ask_farther(ask)`: the
    answer to one for a farther window (`hops`); it waits for another driver, so it runs in a thread of its own."""

    def __init__(self, sock, answer, ask_farther=lambda ask: None):
        self.sock = sock
        self.file = sock.makefile("r", encoding="utf-8")
        self.lock = threading.Lock()
        self.answer = answer
        self.ask_farther = ask_farther
        self.asked = {}         # the number of an ask without an answer -> its queue
        self.last_ask = 0
        self.ended = False

    def ask(self, place, navigation=None, hops=()):
        """The other end's answer about `place`, or None if it ended or took too long: the frames there, or
        whether it refuses to make the location change `navigation`. `hops`: the steps from there to the window
        that is asked. The caller must hold no lock that this
        end's `answer` needs: both ends may ask at once."""
        with self.lock:
            if self.ended:
                return None
            self.last_ask += 1
            number, got = self.last_ask, queue.SimpleQueue()
            self.asked[number] = got
        try:
            return got.get(timeout=ANSWER_TIMEOUT) if self.send({"kind": "ask", "id": number, "place": place, "navigation": navigation, **({"hops": list(hops)} if hops else {})}) else None
        except queue.Empty:
            return None
        finally:
            with self.lock:
                del self.asked[number]

    def send(self, msg):
        """Send one message; False once the other end is gone."""
        data = (json.dumps(msg) + "\n").encode()
        with self.lock:
            try:
                self.sock.sendall(data)
                return True
            except OSError:
                return False

    def messages(self):
        """The messages from the other end, until it closes; asks and answers are dealt with here."""
        try:
            for line in self.file:
                try:
                    msg = json.loads(line)
                except ValueError:
                    continue
                if not isinstance(msg, dict):
                    continue
                if msg.get("kind") == "ask" and msg.get("hops"):
                    # (that driver may be asking through this one at the same time)
                    threading.Thread(target=lambda ask=msg: self.send({"kind": "answer", "id": ask.get("id"), "answer": self.ask_farther(ask)}),
                                     name="farther-ask", daemon=True).start()
                elif msg.get("kind") == "ask":
                    self.send({"kind": "answer", "id": msg.get("id"), "answer": self.answer(msg.get("place"), msg.get("navigation"))})
                elif msg.get("kind") == "answer":
                    with self.lock:
                        got = self.asked.get(msg.get("id"))
                    if got is not None:
                        got.put(msg.get("answer"))
                else:
                    yield msg
        except (OSError, ValueError):
            return
        finally:
            with self.lock:
                self.ended = True
                for got in self.asked.values():
                    got.put(None)

    def close(self):
        try:
            self.sock.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass
        self.sock.close()


def child_env(out_dir, n, runtime, url, request_fd, link_fd, store):
    """The environment of window `n`'s driver: this one's, with its own listener (a free port of the
    same loopback host), session directory and first page, no runtime control, and this driver's
    profile store `store` (a launcher's, or a direct run's own). `request_fd`: the file with the request
    that opened it."""
    env = dict(os.environ, MRT_VIEWER_STORE=store)
    if any([env.pop(key, None) for key in ("VIEWER_CONTROL", "VIEWER_MCP", "VIEWER_MCP_STDIO")]):
        # (the control helper the service injected; the child has no control endpoint)
        env.pop("MRT_EVAL_BEFORE", None)
    host = env["VIEWER_HTTP"].rsplit(":", 1)[0]
    session = os.path.join(out_dir, f"window-{n}")
    env.update(VIEWER_HTTP=f"{host}:0", MINI_DIR=session, MINI_OUT=os.path.join(session, "report.json"),
               MRT_CONSOLE_DIR=os.path.join(session, "console"), ONLY=runtime, EXTRA_SITES=json.dumps({runtime: url}),
               MRT_WINDOW=str(request_fd), MRT_WINDOW_FD=str(link_fd))
    return env, session


class Windows:
    """The top-level windows a driver's page opened (its children). `runtime` is the runtime name
    each window's viewer lists (the opener's), `store` the profile store they share; `deliver(msg)` queues a message for the driver's
    current document, one still loading included (windowMessage, windowClosed, windowNavigate); `viewer()` is the current viewer,
    told of each window's state for the browser tab it shows it in; `origins()` the origins of the
    driver's current document and of the windows above it (None: no opener); `frames(place, navigation)` what a
    window may know of this page's frames, or its location change of one (Link's `answer`); `opener` the
    link to this page's own opener (ChildLink), if it has one."""

    def __init__(self, out_dir, script, runtime, store, deliver, viewer, origins, frames, opener=None):
        self.out_dir, self.script, self.runtime, self.store = out_dir, script, runtime, store
        self.deliver, self.viewer, self.origins, self.frames, self.opener = deliver, viewer, origins, frames, opener
        self.lock = threading.Lock()
        self.telling = threading.Lock()     # (origins are read and sent in one order)
        self.children = {}      # number -> {"link", "proc", "name", "state", "url", "viewer", "disowned", "origin"}
        self.names = {}         # a window name -> its number, while it is open (none without an opener)
        self.next = 1
        self.log = []           # each window's opening and end, for the report

    def open(self, rt, req, initiator_site):
        """openWindow from the page's runtime `rt`: the window's number at once (its load goes on in its
        driver); a window this page opened by the same name is navigated instead. One that gave up its
        opener is found by its name only from its own origin (BrowsingContext::FindWithNameInSubtree), and
        one opened without an opener never. window.open with noopener looks for none (nsGlobalWindowOuter::
        WindowExists), but a link or form does: its target is chosen before its rel is read. Without user
        activation (`user`) only a window that is found is used: a new one is a blocked pop-up."""
        name, origin, sent = req.get("name") or "", req.get("origin") or rt.origin, sender_request(rt, req)
        with self.lock:
            n = self.names.get(name) if name and (req.get("opener") or not req.get("script")) else None
            child = self.children.get(n) if n is not None else None
            found = child is not None and (not child["disowned"] or origin == child["origin"] != "null")
            reused = found and child["state"] in ("opening", "ready")
            if reused:
                # (window.open sets the opener again, a link does not: nsWindowWatcher::OpenWindowInternal)
                again = bool(req.get("script") and req.get("opener"))
                if again:
                    child["disowned"] = False
            elif not req.get("user"):
                return {"ok": {"blocked": True}}
            else:
                n = self.next
                self.next += 1
        if reused:
            # (without the lock: a posted file can be more than the socket holds)
            child["link"].send({"kind": "navigate", "origin": origin, "url": req["url"], "opener": again, "request": {**sent, "url": req["url"]}})
            return {"ok": {"id": n, "reused": True}}
        ss = req.get("sessionStorage") or {}
        request = {**sent, "url": req["url"], "origin": origin, "initiatorSite": initiator_site,
                   "name": name, "opener": bool(req.get("opener")), "openerOrigins": self.origins(),
                   "sessionStorage": ss if req.get("opener") else {}, "number": n}
        opened = []
        try:
            mine, theirs = socket.socketpair()
            opened += [mine, theirs]
            # (a file, not the environment, where Linux refuses a string over 128 KiB: a posted File)
            request_file = os.fdopen(os.memfd_create("mrt-window"), "w+")
            opened.append(request_file)
            json.dump(request, request_file)
            request_file.flush()
            env, session = child_env(self.out_dir, n, self.runtime, req["url"], request_file.fileno(), theirs.fileno(), self.store)
            os.makedirs(session, exist_ok=True)
            log = open(os.path.join(self.out_dir, f"window-{n}.log"), "w")
            opened.append(log)
            args = [sys.executable] + (["-S"] if sys.flags.no_site else []) + [self.script]
            proc = subprocess.Popen(args, env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT, pass_fds=(theirs.fileno(), request_file.fileno()))
        except OSError as e:
            # Out of descriptors (EMFILE, B365) or processes: this window.open fails, as a blocked
            # popup does (null in the page), and the service and its other windows go on.
            for f in opened:
                f.close()
            print(f"window {n}: not opened: {e!r}"[:300], file=sys.stderr, flush=True)
            return {"err": f"window.open: {e!r}"[:300]}
        theirs.close()
        request_file.close()
        log.close()
        link = Link(mine, self.frames, lambda ask: self.ask_above(n, ask)) if req.get("opener") else Link(mine, lambda place, navigation: None)
        with self.lock:
            self.children[n] = {"link": link, "proc": proc, "name": name, "state": "opening", "url": req["url"], "viewer": None, "ended": False,
                                "opener": bool(req.get("opener")), "disowned": False, "origin": None}
            if name and req.get("opener"):
                self.names[name] = n
            self.log.append({"window": n, "url": req["url"], "name": name, "opener": bool(req.get("opener")), "pid": proc.pid})
        self.tell_origins()     # (one of them may have changed since the request was made)
        viewer = self.viewer()
        if viewer:
            viewer.window_event(n, "opening", url=req["url"])
        threading.Thread(target=self.serve, args=(n, link, proc), name=f"window{n}", daemon=True).start()
        return {"ok": {"id": n}}

    def serve(self, n, link, proc):
        """Window n's messages, until its driver ends."""
        for msg in link.messages():
            kind = msg.get("kind")
            if kind == "ready":
                self._state(n, "ready", viewer=msg.get("viewer"), url=msg.get("url"))
            elif kind == "failed":
                self._state(n, "failed", why=str(msg.get("why") or "")[:500])
            elif kind == "disowned":
                with self.lock:
                    self.children[n].update(disowned=True, origin=msg.get("origin"))
            elif kind == "closed":
                break
            elif kind in ("message", "gone") and msg.get("hops"):
                self.pass_up(n, msg)
            elif kind == "gone":
                self.deliver({"kind": "windowClosed", "from": window_called([n, *msg["via"]])})
                self.pass_up(n, {**msg, "hops": ["opener"]})
            elif kind == "message" and msg.get("via"):
                self.deliver(dict(msg, kind="windowMessage", **{"from": window_called([n, *msg["via"]])}))
            elif kind in ("message", "navigate"):
                self.deliver(dict(msg, kind="windowMessage" if kind == "message" else "windowNavigate", **{"from": n}))
        link.close()
        try:
            proc.wait(timeout=30)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
        with self.lock:
            child = self.children.get(n)
            failed = child is not None and child["state"] == "failed"
            if child is not None and child["name"] and self.names.get(child["name"]) == n:
                del self.names[child["name"]]
            for entry in self.log:
                if entry["window"] == n:
                    entry["exit"] = proc.returncode
        if not failed:
            self._state(n, "closed")
        self.deliver({"kind": "windowClosed", "from": n})
        self.pass_up(n, {"kind": "gone", "hops": ["opener"]})
        with self.lock:
            child["ended"] = True

    def _state(self, n, state, **fields):
        with self.lock:
            child = self.children.get(n)
            if child is not None:
                child["state"] = state
                child.update(fields)
            for entry in self.log:
                if entry["window"] == n:
                    entry["state"] = state
                    if fields.get("why"):
                        entry["why"] = fields["why"]
        viewer = self.viewer()
        if viewer:
            viewer.window_event(n, state, **fields)

    def has_opener(self, n):
        """Whether window n was opened with this page as its opener: only then the windows above and below it
        know of each other"""
        with self.lock:
            child = self.children.get(n)
        return child is not None and child["opener"]

    def pass_up(self, n, msg):
        """Pass on what window n sent to a window above this page's (`hops`)"""
        hop, passed = passed_on(n, msg)
        if hop is not None and self.opener is not None and self.has_opener(n):
            self.opener.send(passed)

    def ask_above(self, n, ask):
        """The answer to what window n asks a window above this page's (`hops`), or None"""
        hop, passed = passed_on(n, ask)
        if hop is None or self.opener is None or not self.has_opener(n):
            return None
        return self.opener.ask(ask.get("place"), ask.get("navigation"), passed["hops"])

    def pass_down(self, msg):
        """Pass on what a window above sent to one below this page's (`hops`)"""
        hop, passed = passed_on("opener", msg)
        if hop is not None and self.has_opener(hop):
            self.send(hop, passed)

    def ask_below(self, ask):
        """The answer to what a window above asks one below this page's (`hops`), or None"""
        hop, passed = passed_on("opener", ask)
        return self.ask(hop, ask.get("place"), ask.get("navigation"), passed["hops"]) if hop is not None and self.has_opener(hop) else None

    def send(self, n, msg):
        """A message for window n (a number this page's script got); dropped once it has ended."""
        with self.lock:
            child = self.children.get(n)
        if child is not None and child["state"] in ("opening", "ready"):
            child["link"].send(msg)

    def disowned(self, n):
        """Whether window n gave up its opener, and the origin of its document if it did"""
        with self.lock:
            child = self.children.get(n)
        return (child["disowned"], child["origin"]) if child is not None else (False, None)

    def ask(self, n, place, navigation=None, hops=()):
        """The frames of window n, or of its frame at `place`, or whether it refuses `navigation` of that
        frame, or the same of a window below it, at `hops` (Link.ask); None until its document
        is there, and once it ended."""
        with self.lock:
            child = self.children.get(n)
        return child["link"].ask(place, navigation, hops) if child is not None and child["state"] == "ready" else None

    def tell_origins(self):
        """Tell every open window the origins its navigations of its opener are checked against."""
        with self.telling:
            msg = {"kind": "origins", "origins": self.origins()}
            for n in self.running():
                self.send(n, msg)

    def running(self):
        """The numbers of the windows whose driver has not ended, whatever state they reported; one that
        has is no longer in the viewer's list of open windows either."""
        with self.lock:
            return [n for n, child in self.children.items() if not child["ended"]]

    def close_open(self, timeout):
        """Close every window and wait up to `timeout` seconds for their drivers to end (each ends the
        windows its own page opened first): how many there were, and the numbers still running."""
        numbers = self.running()
        with self.lock:
            children = [self.children[n] for n in numbers]
        for child in children:
            child["link"].close()
        end = time.monotonic() + timeout
        while (left := [n for n in self.running() if n in numbers]) and time.monotonic() < end:
            time.sleep(0.02)
        return len(numbers), left

    def close_all(self):
        """The opener's driver ends: every window it opened ends with it (their links close)."""
        with self.lock:
            children = list(self.children.values())
        for child in children:
            child["link"].close()
        for child in children:
            try:
                child["proc"].wait(timeout=20)
            except subprocess.TimeoutExpired:
                child["proc"].kill()
                child["proc"].wait()


def opening_request(fd):
    """The request that opened this window, from the file its opener's driver made (MRT_WINDOW)."""
    with os.fdopen(fd) as f:
        f.seek(0)       # (the position is the opener's too, at the end)
        return json.load(f)


class ChildLink:
    """The child's side: its link to the opener's driver (MRT_WINDOW_FD) and the request that opened
    it (from MRT_WINDOW's file). `on_message(msg)` gets the opener's messages, `on_ask(place, navigation)`
    answers its asks, `on_farther_ask(ask)` those for a window below this one; `on_end()` runs when the link
    closes (the opener's driver ended): this window ends too."""

    def __init__(self, request, fd):
        self.request = request
        self.link = Link(socket.socket(fileno=fd), lambda place, navigation: self.on_ask(place, navigation), lambda ask: self.on_farther_ask(ask))
        self.on_message = None
        self.on_ask = None
        self.on_farther_ask = None
        self.on_end = None
        self.ready_sent = False
        self.ended = False

    def start(self):
        threading.Thread(target=self._serve, name="opener-link", daemon=True).start()

    def _serve(self):
        for msg in self.link.messages():
            if self.on_message:
                self.on_message(msg)
        self.ended = True
        if self.on_end:
            self.on_end()

    def send(self, msg):
        if msg.get("kind") == "ready":
            self.ready_sent = True
        return self.link.send(msg)

    def ask(self, place, navigation=None, hops=()):
        return self.link.ask(place, navigation, hops)
