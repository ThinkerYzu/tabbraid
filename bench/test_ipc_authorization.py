"""The launcher's authorization of runtime IPC (task 19e0d; SPEC "Runtime IPC authorization").

    python3 bench/test_ipc_authorization.py

Frames and Runtime are taken out of mini_realsites.py without importing it (the module runs a
session), as test_api_processes.py does. The runtimes are records with no process: each test plays a
runtime that is already sandboxed but untrusted, sends the launcher a request naming contexts,
origins and frames that are not its own, and checks that it is refused and that no runtime's queue,
port table or frame record changed. Authorized messaging between a page and its frames, transferred
ports, resizing and the contexts of a restored checkpoint go on as before.

The direct API channel's check is tested in mrt-api (direct_fetch.rs,
calls_naming_another_site_are_refused).
"""
import ast
import base64
import concurrent.futures
import copy
import json
import os
import re
import socket
from pathlib import Path
import sys
import tempfile
import threading
import time
from types import SimpleNamespace
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import kept_files
import viewer_windows


def load(names, **settings):
    """The classes and assignments `names` of mini_realsites.py, in one namespace with `settings`."""
    tree = ast.parse((HERE / "mini_realsites.py").read_text())
    nodes = [n for n in tree.body
             if (isinstance(n, (ast.ClassDef, ast.FunctionDef)) and n.name in names)
             or (isinstance(n, ast.Assign) and any(isinstance(t, ast.Name) and t.id in names for t in n.targets))]
    namespace = {"os": os, "re": re, "sys": sys, "threading": threading, "time": time, "json": __import__("json"), "uuid": __import__("uuid"), "errno": __import__("errno"),
                 "NO_FIREFOX": False, "API_ROUTED": set(), "API_SLOW_MS": 0, "BACKGROUND": False, "CHECKPOINT_PROFILE": "test",
                 "OUT_DIR": tempfile.gettempdir(), **settings}
    exec(compile(ast.Module(body=nodes, type_ignores=[]), "mini_realsites.py", "exec"), namespace)
    return namespace


NS = load(("Frames", "FrameSessions", "Runtime", "FRAME_OPS", "is_javascript_url", "may_navigate", "may_navigate_opener", "may_navigate_frame", "hears_closed_window", "answer_at",
           "same_origin", "left_entries", "moved_entries", "data_document", "returned_entries", "next_name", "returned_referrer", "entry_nav", "navigation_entries",
           "kept_controls", "FRAME_CONTROLS_S"), document_global=lambda url, headers: ("/".join(url.split("/")[:3]), False, False))


def site(url):
    """A stand-in for Firefox's site: the scheme and the last two labels of the host."""
    scheme, _, rest = url.partition("://")
    host = rest.split("/")[0].split(":")[0]
    return f"{scheme}://{'.'.join(host.split('.')[-2:])}"


def runtime(fid, origin, parent=None):
    rt = NS["Runtime"](None, fid, origin, None, parent)
    rt.site = site(origin)
    return rt


class Authorization(unittest.TestCase):
    """A page (http://a.test) with two cross-site frames in runtimes of their own, B (frame 1) and
    C (frame 2), siblings in one tab; frame 4 is a root window of the page's runtime that B embeds
    (an A frame in a B frame); the page has a window of another origin of its site (mrt-ctx-0)."""

    def setUp(self):
        self.page = runtime(None, "http://a.test")
        self.frames = NS["Frames"](None, "t", self.page, [])
        f = self.frames
        f.site_of = site
        f.dropped = True             # (no bridge tab: close_frame touches no Marionette)
        self.b = runtime(1, "http://b.test", self.page)
        self.c = runtime(2, "http://c.test", self.page)
        for rt in (self.b, self.c):
            f.runtimes.append(rt)
            f.frame_host[rt.id] = rt
            f.frame_parent[rt.id] = self.page
            f.frame_origin[rt.id] = rt.origin
            f.frame_opener_origin[rt.id] = self.page.origin
            rt.frames.append((rt.id, rt.origin + "/"))
        f.frame_host[4], f.frame_parent[4] = self.page, self.b
        f.frame_origin[4], f.frame_opener_origin[4] = "http://a.test", "http://b.test"
        self.page.frames.append((4, "http://a.test/inner"))
        f.contexts.append("http://x.a.test/")
        f.context_owner[0] = (self.page, "http://x.a.test")

    def state(self):
        """Everything a refused request must leave as it was."""
        f = self.frames
        ports = {ident: (owner.id, peer) for ident, (owner, peer) in f.frame_ports.items()}
        return copy.deepcopy(([r.queue for r in f.runtimes], ports, sorted(f.frame_loaded),
                              sorted(f.frame_host), sorted(f.frame_parent), dict(f.frame_sizes)))

    def refused(self, rt, req):
        before, denied = self.state(), sum(self.frames.ipc_denied.values())
        reply = self.frames.handle(rt, dict(req))
        self.assertEqual(self.state(), before, req)
        self.assertEqual(sum(self.frames.ipc_denied.values()), denied + 1, req)
        return reply

    def message(self, to, **fields):
        return {"op": "frameMessage", "to": to, "data": {"v": 1}, "targetOrigin": "*", "time": 1.0, **fields}

    def navigated(self):
        """B's frame loaded another document itself: its runtime, under the frame id 5"""
        new = runtime(5, "http://c.test", self.page)
        new.frames.append((5, "http://c.test/"))
        self.frames.move_frame(self.b, new)
        self.frames.frame_host[5], self.frames.frame_origin[5] = new, new.origin
        self.frames.runtimes.append(new)
        return new

    # -- the frames that a frame reads as its parent's (task 7f4cfbed) ---------------------------

    def tell_frames(self):
        """The page has B's frame, one of its own and C's, and its window is number 0"""
        self.frames.handle(self.page, {"op": "frameList", "window": 0, "frames": [[11, 1, ""], [12, None, "own"], [13, 2, ""]], "askers": [[1, 11], [2, 13]]})

    def siblings(self, rt, **fields):
        return self.frames.handle(rt, {"op": "frameSiblings", **fields})["ok"]

    def test_siblings_name_only_the_askers_own_frames(self):
        self.assertEqual(self.siblings(self.b), [])
        self.tell_frames()
        self.assertEqual(self.siblings(self.b), [[11, 1, True, "", "sibling:11"], [12, None, False, "own", "sibling:12"], [13, None, False, "", "sibling:13"]])
        self.assertEqual([e[:4] for e in self.siblings(self.c, frame=2)], [[11, None, False, ""], [12, None, False, "own"], [13, 2, True, ""]])
        # a root window of B's runtime beside B's first
        self.frames.frame_host[6], self.frames.frame_parent[6] = self.b, self.page
        self.frames.handle(self.page, {"op": "frameList", "window": 0, "frames": [[11, 1, ""], [14, 6, ""]], "askers": [[1, 11], [6, 14]]})
        self.assertEqual([e[:4] for e in self.siblings(self.b, frame=6)], [[11, 1, True, ""], [14, 6, False, ""]])
        ask = {"op": "frameEmbedder", "frame": 6, "others": [None]}
        self.assertEqual(self.frames.handle(self.b, dict(ask))["ok"], 0)
        # another window of the page embeds that frame
        self.frames.handle(self.page, {"op": "frameList", "window": 7, "frames": [[14, 6, ""]], "askers": [[6, 14]]})
        self.assertIsNone(self.frames.handle(self.b, dict(ask))["ok"])

    def test_siblings_of_a_frame_of_another_runtime_are_refused(self):
        self.tell_frames()
        for op in ("frameSiblings", "frameEmbedder"):
            self.assertIsNone(self.refused(self.b, {"op": op, "frame": 2, "others": [None]})["ok"])

    def test_frames_are_told_by_their_embedder_only(self):
        self.tell_frames()
        # (C names B's frame, and itself, which it does not embed)
        self.frames.handle(self.c, {"op": "frameList", "window": 0, "frames": [[1, 1, ""]], "askers": [[1, 1], [2, 1]]})
        self.assertEqual(len(self.siblings(self.b)), 3)
        self.assertEqual(len(self.siblings(self.c)), 3)

    def test_siblings_after_a_frame_navigated_itself(self):
        self.tell_frames()
        new = self.navigated()
        self.assertEqual([e[:4] for e in self.siblings(new)], [[11, 5, True, ""], [12, None, False, "own"], [13, None, False, ""]])
        self.assertEqual(self.siblings(self.c)[0][:4], [11, None, False, ""])

    # -- messages between the frames of one embedder (task 049ebce7) ------------------------------

    def test_message_to_a_sibling_of_another_runtime(self):
        self.tell_frames()
        self.frames.handle(self.b, self.message("sibling:13", targetOrigin="http://b.test"))
        self.assertEqual(self.c.queue, [])
        self.frames.handle(self.b, self.message("sibling:13", targetOrigin="http://c.test"))
        [got] = self.c.queue
        self.assertEqual((got["from"], got["to"], got["sibling"], got["origin"]), ("parent", 2, 11, "http://b.test"))
        self.assertEqual(self.page.queue, [])

    def test_message_to_a_frame_of_the_embedders_runtime(self):
        self.tell_frames()
        self.frames.handle(self.b, self.message("sibling:12", targetOrigin="http://a.test"))
        [got] = self.page.queue
        # (the page knows that frame's origin, so it checks the target's)
        self.assertEqual((got["from"], got["toFrame"], got["targetOrigin"], got["origin"]), (1, 12, "http://a.test", "http://b.test"))

    def test_message_from_a_frame_of_the_embedders_runtime(self):
        self.tell_frames()
        self.frames.handle(self.page, self.message(1, window=12))
        self.assertEqual([m["sibling"] for m in self.b.queue], [12])
        # C's frame does not run in the page's runtime
        self.refused(self.page, self.message(1, window=13))
        # the page itself, and a window that is no frame the driver knows, are seen as the embedder
        self.frames.handle(self.page, self.message(1, window=0))
        self.frames.handle(self.page, self.message(1, window=99))
        self.assertEqual([(m["from"], "sibling" in m, "source" in m) for m in self.b.queue[1:]], [("parent", False, False)] * 2)

    def test_message_to_no_sibling_goes_nowhere(self):
        before = self.state()
        self.frames.handle(self.b, self.message("sibling:13"))       # (no list yet)
        self.tell_frames()
        self.frames.handle(self.b, self.message("sibling:99"))
        self.assertEqual(self.state(), before)
        # (one frame speaks for another, and a target of another form)
        self.refused(self.b, self.message("sibling:13", frame=2))
        self.refused(self.b, self.message("sibling:-1"))
        self.refused(self.b, self.message(2))
        self.refused(self.b, self.message("window:1"))

    def test_message_to_a_sibling_that_navigated_itself(self):
        self.tell_frames()
        new = self.navigated()
        self.frames.handle(self.c, self.message("sibling:11"))
        self.assertEqual([(m["to"], m["sibling"]) for m in new.queue], [(5, 13)])
        self.assertEqual(self.b.queue, [])

    def test_an_opaque_origin_is_no_target(self):
        self.tell_frames()
        self.frames.frame_origin[2] = "null"
        self.frames.handle(self.b, self.message("sibling:13", targetOrigin="null"))
        self.assertEqual(self.c.queue, [])

    # -- the names of frames, and the frames that an embedder reads of its frame (task b99e8b26) ---

    def children(self, rt, to):
        return self.frames.handle(rt, {"op": "frameChildren", "to": to})["ok"]

    def tell_own_frames(self):
        """B's window has a frame of its own named "inner" and one that runs in the page's runtime (6)"""
        self.frames.frame_host[6], self.frames.frame_parent[6] = self.page, self.b
        self.frames.handle(self.b, {"op": "frameList", "own": True, "window": 0, "frames": [[21, None, "inner"], [22, 6, ""]], "askers": [[6, 22]]})

    def test_embedder_reads_its_frames_frames(self):
        self.assertEqual(self.children(self.page, 1), [])
        self.tell_own_frames()
        self.assertEqual(self.children(self.page, 1), [[21, None, False, "inner", "window:1:21"], [22, 6, False, "", "window:1:22"]])
        # only the embedder may, and only of a frame that is its own
        for rt, to in ((self.c, 1), (self.b, 1), (self.page, 6), (self.page, None), (self.page, "parent")):
            self.assertIsNone(self.refused(rt, {"op": "frameChildren", "to": to})["ok"])

    def test_own_frames_are_told_by_the_frames_runtime_only(self):
        self.tell_own_frames()
        self.frames.handle(self.c, {"op": "frameList", "own": True, "frame": 1, "window": 0, "frames": [[9, None, "forged"]], "askers": []})
        self.assertEqual(len(self.children(self.page, 1)), 2)

    def test_names_of_a_frame(self):
        self.tell_frames()
        name = lambda: self.siblings(self.c)[0][3]
        self.frames.handle(self.page, {"op": "frameName", "to": 1, "name": "by-attribute"})
        self.assertEqual(name(), "by-attribute")
        self.frames.handle(self.b, {"op": "frameName", "frame": None, "name": "by-script"})
        self.assertEqual(name(), "by-script")
        for fields in ({"to": 1}, {"frame": 1}):
            self.refused(self.c, {"op": "frameName", "name": "forged", **fields})
        self.assertEqual(name(), "by-script")

    def test_name_and_frames_after_a_frame_navigated_itself(self):
        self.tell_frames()
        self.tell_own_frames()
        self.frames.handle(self.b, {"op": "frameName", "name": "kept"})
        self.navigated()
        self.assertEqual(self.siblings(self.c)[0][:4], [11, None, False, "kept"])
        self.assertEqual(self.children(self.page, 1), [])

    # -- windows two and more steps away (task 3514e5bf) ------------------------------------------

    def tell_far_frames(self):
        """The page's own frame (12) has a frame of its own (15); B's window has one of its own (21) and
        one in a third runtime, D (frame 7, number 22)."""
        self.tell_frames()
        self.frames.handle(self.page, {"op": "frameList", "window": 12, "frames": [[15, None, "deep"]], "askers": []})
        d = self.d = runtime(7, "http://d.test", self.b)
        self.frames.runtimes.append(d)
        self.frames.frame_host[7], self.frames.frame_parent[7], self.frames.frame_origin[7] = d, self.b, d.origin
        d.frames.append((7, "http://d.test/"))
        self.frames.handle(self.b, {"op": "frameList", "own": True, "window": 0, "frames": [[21, None, "inner"], [22, 7, ""]], "askers": [[7, 22]]})
        self.frames.handle(d, {"op": "frameList", "own": True, "window": 0, "frames": [[31, None, "tip"]], "askers": []})

    # -- user activation across runtimes (GAPS B645) --------------------------------------------

    def activate(self, rt, **fields):
        """The driver's answer to a click in a window of `rt` (`fields`: which, or that script used it up),
        and what it queued, by the runtime's id"""
        for r in self.frames.runtimes:
            r.queue = []
        answer = self.frames.handle(rt, {"op": "userActivation", "isNew": True, **fields})["ok"]
        return answer, {r.id: [{k: v for k, v in m.items() if k not in ("kind", "time")} for m in r.queue] for r in self.frames.runtimes if r.queue}

    def tell_frame_in_far_frame(self):
        """tell_far_frames, and B also has a frame of the page's site, which runs in the page's runtime
        (frame 4, B's number 23, its window's number there 5), with a frame of its own (41)"""
        self.tell_far_frames()
        self.frames.handle(self.b, {"op": "frameList", "own": True, "window": 0, "frames": [[21, None, "inner"], [22, 7, ""], [23, 4, ""]], "askers": [[7, 22], [4, 23]]})
        self.frames.handle(self.page, {"op": "frameList", "own": True, "frame": 4, "window": 5, "frames": [[41, None, ""]], "askers": []})

    def test_activation_reaches_the_windows_around(self):
        self.tell_frame_in_far_frame()
        around = lambda origin, isNew, *above: {"above": list(above), "below": [], "origin": origin, "isNew": isNew}
        # D's window, or a frame in it: B's and the page's, whose sites are others
        for number in (0, 31):
            self.assertEqual(self.activate(self.d, window=number), (None, {
                1: [around("http://d.test", False, {"frame": None})], None: [around("http://d.test", False, {"window": 0})]}))
        # the page's site in B's frame, or a frame in that: the page runs in the runtime that asks
        for number in (5, 41):
            self.assertEqual(self.activate(self.page, ctx="mrt-frame-4", frame=4, window=number), (
                around("http://a.test", True, {"window": 0}), {1: [around("http://a.test", False, {"frame": None})]}))

    def test_activation_reaches_the_frames_of_its_origin(self):
        self.tell_frame_in_far_frame()
        inside = {"above": [], "below": [4], "origin": "http://a.test", "isNew": True}
        self.assertEqual(self.activate(self.page, window=0), (inside, {}))
        # in a runtime of its own, as in the HTTP viewer
        own = runtime(4, "http://a.test", self.b)
        self.frames.runtimes.append(own)
        self.frames.frame_host[4] = own
        self.assertEqual(self.activate(self.page, window=0), (None, {4: [{**inside, "below": [None]}]}))
        # not from the page's frame beside B's, nor for an opaque origin
        self.assertEqual(self.activate(self.page, window=12), (None, {}))
        self.assertEqual(self.activate(self.page, window=0, origin="null"), (None, {}))

    def test_used_activation_is_taken_from_the_whole_tab(self):
        self.tell_far_frames()
        used = [{"used": True}]
        self.assertEqual(self.activate(self.c, used=True), (None, {None: used, 1: used, 7: used}))
        self.b.done = True
        self.assertEqual(self.activate(self.page, used=True), (None, {2: used, 7: used}))

    def test_activation_of_another_runtimes_window_is_refused(self):
        self.tell_far_frames()
        for rt, fields in ((self.b, {"frame": 2}), (self.page, {"window": 11}), (self.b, {"origin": "http://a.test"}), (self.b, {"ctx": "mrt-frame-2"})):
            self.assertIsNone(self.refused(rt, {"op": "userActivation", "window": 0, **fields})["ok"])

    def names(self, rt, to, **fields):
        return [e[4] for e in self.frames.handle(rt, {"op": "frameChildren", "to": to, **fields})["ok"]]

    def test_frames_of_windows_further_away(self):
        self.tell_far_frames()
        self.assertEqual(self.names(self.page, 1, window=0), ["window:1:21", "window:1:22"])
        self.assertEqual(self.names(self.page, "window:1:22", window=0), ["window:7:31"])
        self.assertEqual(self.names(self.c, "sibling:12"), ["window:0:15"])
        self.assertEqual(self.names(self.c, "sibling:11"), ["window:1:21", "window:1:22"])
        # D reads the page's frames: its own embedder is one of them
        self.assertEqual(self.names(self.d, "window:0:0"), ["parent", "window:0:12", "window:0:13"])
        for unknown in ("sibling:99", "window:0:99", "window:99:1", "window:7:0"):
            self.assertEqual(self.names(self.c, unknown), [] if unknown != "window:7:0" else ["window:7:31"])
        self.refused(self.c, {"op": "frameChildren", "to": "sibling:12", "frame": 1})

    def test_parent_of_a_window_further_away(self):
        self.tell_far_frames()
        up = lambda rt, to, **fields: self.frames.handle(rt, {"op": "frameParent", "to": to, **fields})["ok"]
        self.assertEqual(up(self.page, "window:1:22", window=0), [None, False, 1])
        self.assertEqual(up(self.page, "window:7:31", window=0), [None, False, "window:1:22"])
        self.assertEqual(up(self.c, "window:0:15"), [None, False, "sibling:12"])
        self.assertEqual(up(self.c, "sibling:12"), [None, False, "parent"])
        self.assertIsNone(up(self.d, "window:0:0"))
        self.refused(self.c, {"op": "frameParent", "to": 1})

    def test_windows_of_a_runtime_above_its_own_frame(self):
        """frameAncestors (task 372b5af6): D's window embeds frame 8, which runs in the page's runtime:
        above it are D's, B's and the page's window. Frame 9 is below it, in D's runtime."""
        self.tell_far_frames()
        ancestors = lambda rt, **fields: self.frames.handle(rt, {"op": "frameAncestors", **fields})["ok"]
        self.assertEqual(ancestors(self.d), [])
        f = self.frames
        f.frame_host[8], f.frame_parent[8], f.frame_origin[8] = self.page, self.d, "http://a.test:81"
        f.handle(self.d, {"op": "frameList", "own": True, "window": 0, "frames": [[32, 8, ""]], "askers": [[8, 32]]})
        self.assertEqual(ancestors(self.page, frame=8), [0])
        f.frame_host[9], f.frame_parent[9], f.frame_origin[9] = self.d, self.page, self.d.origin
        f.handle(self.page, {"op": "frameList", "own": True, "frame": 8, "window": 16, "frames": [[17, 9, ""]], "askers": [[9, 17]]})
        self.assertEqual(ancestors(self.d, frame=9), [0])
        for rt, frame in ((self.c, 8), (self.b, 8), (self.page, 9)):
            self.assertIsNone(self.refused(rt, {"op": "frameAncestors", "frame": frame})["ok"])

    def test_messages_between_windows_further_away(self):
        self.tell_far_frames()
        self.frames.handle(self.page, self.message("window:1:22", window=0, targetOrigin="http://b.test"))
        self.assertEqual(self.d.queue, [])
        self.frames.handle(self.page, self.message("window:1:22", window=0, targetOrigin="http://d.test"))
        [got] = self.d.queue
        self.assertEqual((got["from"], got["to"], got["source"], got["origin"]), ("parent", 7, "window:0:0", "http://a.test"))
        # the answer: the page's runtime checks the target's origin
        self.frames.handle(self.d, self.message(got["source"], window=0, targetOrigin="http://a.test"))
        [got] = self.page.queue
        self.assertEqual((got["from"], got["toFrame"], got["source"], got["targetOrigin"]), (None, 0, "window:1:22", "http://a.test"))
        # C to a frame of the page's own frame, and to one that runs in B's runtime
        self.frames.handle(self.c, self.message("window:0:15", window=0))
        self.assertEqual((self.page.queue[1]["from"], self.page.queue[1]["toFrame"]), (2, 15))
        self.frames.handle(self.c, self.message("window:1:21", window=0))
        self.assertEqual((self.b.queue[0]["toFrame"], self.b.queue[0]["source"]), (21, "window:0:13"))
        # a window that is not there gets none, and one of another runtime sends none
        before = self.state()
        self.frames.handle(self.c, self.message("window:0:99", window=0))
        self.assertEqual(self.state(), before)

    def test_frames_of_a_removed_window_are_forgotten(self):
        self.tell_far_frames()
        self.frames.handle(self.page, {"op": "frameList", "window": 0, "frames": [[11, 1, ""], [13, 2, ""]], "askers": [[1, 11], [2, 13]]})
        self.assertEqual(self.names(self.c, "window:0:12"), [])
        self.assertNotIn(12, self.page.window_frames)

    # -- a frame that navigated itself (GAPS B608) --------------------------------------------

    def test_old_frame_id_reaches_the_new_document(self):
        # the page has not heard of the new id yet; the target's origin is the new document's
        new = self.navigated()
        self.frames.handle(self.page, self.message(1, targetOrigin="http://b.test"))
        self.assertEqual(new.queue, [])
        self.frames.handle(self.page, self.message(1, targetOrigin="http://c.test"))
        self.assertEqual([m["to"] for m in new.queue], [5])
        self.assertEqual(self.b.queue, [])

    def test_old_frame_id_is_only_its_embedders(self):
        self.navigated()
        self.refused(self.c, self.message(1))
        self.refused(self.c, {"op": "frameResize", "to": 1, "width": 10, "height": 10})
        self.frames.handle(self.c, {"op": "frameClose", "to": 1})
        self.assertIn(5, self.frames.frame_host)

    def test_old_frame_id_closes_the_new_document(self):
        new = self.navigated()
        self.frames.handle(self.page, {"op": "frameClose", "to": 1})
        self.assertTrue(new.done)
        self.assertNotIn(5, self.frames.frame_parent)

    def test_frame_navigates_twice(self):
        first, second = self.navigated(), runtime(6, "http://b.test", self.page)
        self.frames.move_frame(first, second)
        self.assertEqual([self.frames.current_frame(self.page, i) for i in (1, 5, 6, 2)], [6, 6, 6, 2])

    def test_frame_does_not_unload_the_page(self):
        self.frames.handle(self.b, {"op": "navigateDone"})
        self.assertFalse(self.frames.unloaded)

    # -- the tab's history and the frames of other sites (GAPS B616) --------------------------

    def kept(self, rt, **docs):
        """What is kept of the documents the frame of `rt` had: `docs`, by d<number>"""
        documents = self.frames.frame_documents(rt)
        documents["docs"].update({int(k[1:]): {"url": url, "referrer": "", "state": None, "posted": None, "inherited": None} for k, url in docs.items()})
        return documents

    def test_page_sends_a_frame_to_an_earlier_document(self):
        documents = self.kept(self.b, d0="http://b.test/first")
        self.frames.handle(self.page, {"op": "tabHistory", "traverse": [[self.b.tab_frame, 0], [99, 0], ["x"], 3]})
        self.assertEqual((self.b.queue, documents["want"], self.c.queue), ([{"kind": "traverse", "doc": 0, "time": 0}], 0, []))

    def test_frame_does_not_choose_what_the_history_went_to(self):
        # a frame sends no other frame anywhere, and does not say where the page is
        documents = self.kept(self.b, d0="http://b.test/first")
        self.page.tab_at = [1, 2]
        self.frames.handle(self.c, {"op": "tabHistory", "traverse": [[self.b.tab_frame, 0]], "at": 7, "length": 9})
        self.assertEqual((self.b.queue, documents["want"], self.page.tab_at), ([], None, [1, 2]))
        self.assertEqual(self.frames.handle(self.c, {"op": "tabHistory"}), {"ok": 2})
        # and it gets an earlier document of its own only when the history went there
        self.frames.navigate_frame.__globals__["NO_FIREFOX"] = True
        self.frames.viewer = type("Viewer", (), {"wake": lambda self: None})()
        self.assertEqual(self.frames.navigate_frame(self.b, {"op": "navigate", "url": "http://b.test/", "kept": 0}), {"err": "no such history entry"})

    def test_frame_goes_in_the_tabs_history(self):
        for delta in (-1, "x", 1.5, True):
            self.frames.handle(self.b, {"op": "tabHistory", "go": delta})
        self.assertEqual(self.page.queue, [{"kind": "tabHistory", "do": "go", "delta": -1, "time": 0}])

    def test_removed_frame_leaves_the_history(self):
        self.kept(self.b, d0="http://b.test/first")
        number = self.b.tab_frame
        self.frames.handle(self.page, {"op": "frameClose", "to": 1})
        self.assertEqual([m for m in self.page.queue if m["kind"] == "tabHistory"], [{"kind": "tabHistory", "do": "drop", "slots": [number], "time": 0}])
        self.assertEqual(self.page.tab_frames, {})

    def test_history_entries_that_moved(self):
        moved = NS["moved_entries"]
        table = {0: "a", 1: "b", 3: "d"}
        self.assertEqual(moved([0, None, 3], [table]), [{0: "a", 2: "d"}])
        for was in (None, "x", [3, 0], [0, 0], [True], ["1"]):
            self.assertEqual(moved(was, [table]), [table], was)

    def test_data_documents(self):
        read = lambda url: (lambda out: out["ok"]["raw"] if "ok" in out else None)(NS["data_document"](url))
        self.assertEqual(read("data:text/html,<p>%C3%A4%23</p>#part"), "<p>\u00e4#</p>".encode())
        self.assertEqual(read("DATA:Text/HTML;charset=utf-8;base64,PHA%2B YQ"), b"<p>a")
        for url in ("data:text/html", "data:,x", "data:image/png;base64,AA==", "data:text/html;base64,A"):
            self.assertIsNone(read(url), url)

    # -- the sessionStorage kept for a frame's next document (GAPS B617) -----------------------

    def stored(self, rt):
        return {kept["origin"]: kept["items"] for kept in self.frames.sessions.of(rt)}

    def store(self, rt, *items, **fields):
        return self.frames.handle(rt, {"op": "frameSession", "origin": rt.origin, "items": [list(i) for i in items], **fields})

    def test_next_document_gets_what_the_last_one_stored(self):
        self.store(self.b, ("a", "1"), ("b", "2"), ("c", "3"))
        self.store(self.b, ("a", "4", True), ("b", None))
        again = runtime(7, "http://b.test", self.page)
        self.assertEqual(self.stored(again), {"http://b.test": [["c", "3"], ["a", "4"]]})
        # (a second frame of the origin adds to it)
        self.store(again, ("d", "5"))
        self.assertEqual(self.stored(self.b), {"http://b.test": [["c", "3"], ["a", "4"], ["d", "5"]]})
        self.store(self.b, ("e", "6"), cleared=True)
        self.assertEqual(self.stored(again), {"http://b.test": [["e", "6"]]})
        self.frames.sessions.clear()
        self.assertEqual(self.stored(again), {})

    def test_stored_items_are_their_partitions(self):
        self.store(self.b, ("a", "1"))
        self.assertEqual(self.stored(self.c), {})
        other_page = runtime(None, "http://other.test")
        self.assertEqual(self.stored(runtime(7, "http://b.test", other_page)), {})
        below = runtime(8, "http://b.test", self.page)
        below.ancestor = True
        self.assertEqual(self.stored(below), {})
        opaque = runtime(10, "http://b.test", self.page)
        opaque.origin = "null"
        self.assertEqual(self.stored(opaque), {})
        # (a frame inside another frame, under the same page)
        self.assertEqual(self.stored(runtime(9, "http://b.test", self.c)), {"http://b.test": [["a", "1"]]})

    def test_stored_items_of_another_origin_are_refused(self):
        self.refused(self.b, {"op": "frameSession", "origin": "http://c.test", "items": [["a", "1"]]})
        self.refused(self.b, {"op": "frameSession", "origin": "null", "items": [["a", "1"]]})
        self.refused(self.b, {"op": "frameSession", "ctx": "mrt-frame-2", "items": [["a", "1"]]})
        self.refused(self.page, {"op": "frameSession", "origin": "http://a.test", "items": [["a", "1"]]})
        for items in (None, "ab", [["a", 1]], [[["a"], "1"]], [["a"]], ["ab"]):
            self.frames.handle(self.b, {"op": "frameSession", "items": items})
        self.assertEqual(self.frames.sessions.state(), [])

    def test_stored_items_keep_to_the_quota(self):
        half = "x" * (3 * 1024 * 1024)
        self.store(self.b, ("a", half))
        self.store(self.b, ("b", half))
        self.assertEqual([k for k, _ in self.stored(self.b)["http://b.test"]], ["a"])

    # -- refused ------------------------------------------------------------------------------

    def test_forged_origin(self):
        # a frame runtime speaking for its own frame with another origin: refused, nothing queued
        self.assertEqual(self.refused(self.b, self.message("parent", frame=1, origin="http://a.test")), {"ok": None})
        self.assertEqual(self.refused(self.b, {"op": "storage", "origin": "http://a.test", "call": "getItem"})["err"][:15],
                         "not authorized:")

    def test_sibling_frame_identity(self):
        # B speaks for its sibling C's frame, or posts to it: neither reaches anyone
        self.refused(self.b, self.message("parent", frame=2, origin="http://b.test"))
        self.refused(self.b, self.message(2, origin="http://b.test"))
        self.refused(self.b, {"op": "frameLoaded", "frame": 2})
        self.refused(self.b, {"op": "frameResize", "to": 2, "width": 10, "height": 10})

    def test_other_runtime_contexts(self):
        # another runtime's bridge context: its first window's, a root window it does not run, a
        # window context the page opened, and a context that never existed
        for ctx in ("mrt-frame-2", "mrt-frame-4", "mrt-ctx-0", "mrt-ctx-9", "mrt-frame-x", 7):
            reply = self.refused(self.b, {"op": "fetch", "ctx": ctx, "url": "http://b.test/", "origin": "http://b.test"})
            self.assertIn("not authorized", reply["err"])

    def test_unrelated_tab(self):
        # a runtime of another tab: nothing in this tab's records is its own
        stranger = runtime(1, "http://b.test")
        self.refused(stranger, self.message("parent", frame=1, origin="http://b.test"))
        self.refused(stranger, self.message(2, origin="http://b.test", ctx="mrt-frame-1"))
        self.refused(stranger, {"op": "cookie", "ctx": "mrt-frame-1", "url": "http://b.test/"})

    def test_frame_context_of_another_site(self):
        reply = self.refused(self.page, {"op": "frameContext", "url": "http://b.test/", "origin": "http://a.test"})
        self.assertIn("not authorized", reply["err"])

    def test_stale_root_window(self):
        # B's element drops frame 4 (its root window in the page's runtime): the window's context
        # and the messages for it go with it
        self.assertEqual(self.frames.handle(self.b, {"op": "frameClose", "to": 4, "time": 2.0}), {"ok": None})
        self.assertEqual([m["kind"] for m in self.page.queue], ["close"])
        self.refused(self.page, {"op": "fetch", "ctx": "mrt-frame-4", "url": "http://a.test/", "origin": "http://a.test"})
        self.refused(self.page, self.message("parent", frame=4, ctx="mrt-frame-4", origin="http://a.test"))
        self.refused(self.b, self.message(4, origin="http://b.test"))

    def test_stale_frame_runtime(self):
        # the page drops C: a message to C's frame afterwards reaches no runtime, and C's own
        # context is no one's
        self.frames.handle(self.page, {"op": "frameClose", "to": 2, "time": 2.0})
        self.assertTrue(self.c.done)
        self.refused(self.page, self.message(2, origin="http://a.test"))
        self.refused(self.c, {"op": "fetch", "url": "http://c.test/", "origin": "http://c.test"} | {"ctx": "mrt-frame-2"})

    # -- authorized ---------------------------------------------------------------------------

    def test_parent_and_child_messages(self):
        f = self.frames
        self.assertEqual(f.handle(self.b, self.message("parent", frame=1, origin="http://b.test")), {"ok": None})
        self.assertEqual(f.handle(self.page, self.message(1, origin="http://a.test", targetOrigin="http://b.test")), {"ok": None})
        # the page's window of another origin of its site: its own origin, from the driver's record
        self.assertEqual(f.handle(self.page, self.message(2, ctx="mrt-ctx-0", origin="http://x.a.test")), {"ok": None})
        # an opaque origin claims less than its window's
        self.assertEqual(f.handle(self.page, self.message(2, origin="null")), {"ok": None})
        # the root window 4 to its embedder B
        self.assertEqual(f.handle(self.page, self.message("parent", frame=4, ctx="mrt-frame-4", origin="http://a.test")), {"ok": None})
        self.assertEqual([(m["from"], m["origin"]) for m in self.page.queue], [(1, "http://b.test")])
        self.assertEqual([(m["from"], m["origin"]) for m in self.b.queue], [("parent", "http://a.test"), (4, "http://a.test")])
        self.assertEqual([m["origin"] for m in self.c.queue], ["http://x.a.test", "null"])
        self.assertEqual(f.ipc_denied, {})

    def test_frames_of_an_opaque_window(self):
        # a sandboxed frame's window, and the frames in it: of its runtime's site only, and never with
        # another origin than its own
        ask = lambda url, **fields: self.frames.authorize(self.b, {"op": "frameContext", "url": url, "origin": "null", **fields})
        self.assertIsNone(ask("http://b.test/"))
        self.b.origin, self.b.sandboxed = "null", True
        self.assertIsNone(ask("http://b.test/"))
        self.assertIsNotNone(ask("http://a.test/"))
        self.assertIsNotNone(ask("http://b.test/", origin="http://b.test"))
        req = {"op": "frameContext", "url": "http://b.test/"}
        self.assertIsNone(self.frames.authorize(self.b, req))
        self.assertEqual(req["origin"], "null")

    def test_missing_origin_is_the_window_s(self):
        req = self.message(1)
        self.assertIsNone(self.frames.authorize(self.page, req))
        self.assertEqual(req["origin"], "http://a.test")
        req = {"op": "frameOpen", "ctx": "mrt-ctx-0", "url": "http://b.test/"}
        self.assertIsNone(self.frames.authorize(self.page, req))
        self.assertEqual(req["origin"], "http://x.a.test")

    def test_opener_messages(self):
        # a message to a top-level window the page opened (or to its opener) carries the window's
        # origin; a forged one is refused before the window op runs
        sent = []
        self.frames.window_op = lambda rt, req: sent.append(req["origin"]) or {"ok": None}
        msg = {"op": "windowMessage", "to": 1, "data": {}, "targetOrigin": "*"}
        self.assertIn("not authorized", self.refused(self.page, dict(msg, origin="http://b.test"))["err"])
        self.assertEqual(self.frames.handle(self.page, dict(msg, ctx="mrt-ctx-0", origin="http://x.a.test")), {"ok": None})
        self.assertEqual(sent, ["http://x.a.test"])

    # -- frames of a top-level window of another tab (task 43f2bc1d) -------------------------------

    def test_frames_as_another_tab_has_them(self):
        at = lambda place: self.frames.frames_at(self.page, place)
        none = {"frames": [], "parent": None}
        self.assertEqual(at(None), none)
        self.tell_frames()
        self.assertEqual(at(None), {"frames": [["", "window:0:11"], ["own", "window:0:12"], ["", "window:0:13"]], "parent": None})
        # a frame in a runtime of its own, and a frame of it
        self.frames.handle(self.b, {"op": "frameList", "own": True, "window": 0, "frames": [[21, None, "deep"]], "askers": []})
        self.assertEqual(at("window:0:11"), {"frames": [["deep", "window:1:21"]], "parent": None})
        self.assertEqual(at("window:1:21"), {"frames": [], "parent": "window:0:11"})
        for bad in ("window:0:99", "window:9:1", "parent", 1, "sibling:11"):
            self.assertEqual(at(bad), none, bad)

    def test_message_from_another_tab_to_a_frame(self):
        self.tell_frames()
        message = {"kind": "windowMessage", "from": 1, "source": "window:0:5"}
        to = lambda place, origin="*": self.frames.message_from_tab(self.page, place, origin, message)
        # the page's runtime checks the origin of its own frame
        self.assertEqual(to("window:0:12", "http://x.test"), (self.page, {**message, "toFrame": 12}))
        # the driver checks that of a frame in a runtime of its own, which gets the source too (task 396c7482)
        self.assertEqual(to("window:0:11", "http://b.test"), (self.b, {**message, "to": 1}))
        self.assertIsNone(to("window:0:11", "http://a.test"))
        self.assertIsNone(to("window:0:99"))
        self.assertIsNone(to("parent"))
        self.frames.frame_origin[1] = "null"
        self.assertIsNone(to("window:0:11", "null"))

    def test_navigation_of_a_frame_by_another_tab(self):
        """Task a3eae432: the frame, or a window above it, must be of the sender's origin"""
        self.tell_frames()
        self.frames.handle(self.page, {"op": "frameList", "window": 12, "frames": [[15, None, "deep"]], "askers": [], "origins": [[15, "http://y.a.test"]]})
        tell = lambda origins: self.frames.handle(self.page, {"op": "frameList", "window": 0, "frames": [[11, 1, ""], [12, None, "own"], [13, 2, ""]],
                                                              "askers": [[1, 11], [2, 13]], "origins": origins})
        # (that of a frame in another runtime is the driver's to know, not the page's to say)
        tell([[12, "http://x.a.test"], [11, "http://evil.test"], [99, "http://evil.test"]])
        self.assertEqual(self.page.window_origins, {12: "http://x.a.test", 15: "http://y.a.test"})

        def ask(place, origin, url="http://z.test/"):
            answer, change = self.frames.navigation_from_tab(self.page, place, {"origin": origin, "url": url, "referrer": "r", "replace": True})
            return answer, change and (change[0], {k: v for k, v in change[1].items() if k in ("to", "toFrame")})
        refused, dropped = ({"refused": True}, None), ({}, None)
        own, far, deep = ({}, (self.page, {"toFrame": 12})), ({}, (self.b, {"to": 1})), ({}, (self.page, {"toFrame": 15}))
        for place, origin, expected in (
                ("window:0:12", "http://x.a.test", own), ("window:0:12", "http://a.test", own), ("window:0:12", "http://y.a.test", refused),
                ("window:0:12", "http://b.test", refused), ("window:0:12", "null", refused), ("window:0:12", None, refused),
                ("window:0:11", "http://b.test", far), ("window:0:11", "http://a.test", far), ("window:0:11", "http://evil.test", refused),
                ("window:0:15", "http://y.a.test", deep), ("window:0:15", "http://x.a.test", deep), ("window:0:15", "http://a.test", deep),
                ("window:0:15", "http://b.test", refused), ("window:0:99", "http://a.test", dropped), ("parent", "http://a.test", dropped)):
            self.assertEqual(ask(place, origin), expected, (place, origin))
        # a javascript: URL runs only in a document of the sender's origin, and is never refused
        self.assertEqual(ask("window:0:12", "http://x.a.test", "javascript:1"), own)
        self.assertEqual(ask("window:0:12", "http://a.test", "javascript:1"), dropped)
        self.assertEqual(ask("window:0:12", "http://b.test", "javascript:1"), dropped)
        # the frame has another document, then it is gone, and with it the frames in it
        tell([[12, "http://a.test"]])
        self.assertEqual(ask("window:0:12", "http://x.a.test"), refused)
        self.frames.handle(self.page, {"op": "frameList", "window": 0, "frames": [], "askers": []})
        self.assertEqual(self.page.window_origins, {})

    def test_message_to_another_tab_names_the_sending_frame(self):
        self.tell_frames()
        self.assertEqual(self.frames.place_of(self.page, 0), {})
        self.assertEqual(self.frames.place_of(self.page, 12), {"source": "window:0:12"})
        # (a frame in a shadow tree is in no window's list)
        self.assertEqual(self.frames.place_of(self.page, 77), {"source": None})
        self.frames.window_op = lambda rt, req: {"ok": None}
        msg = {"op": "windowMessage", "to": 1, "data": {}, "targetOrigin": "*"}
        self.assertEqual(self.frames.handle(self.page, dict(msg, window=12)), {"ok": None})
        self.assertIn("not authorized", self.refused(self.page, dict(msg, window=11))["err"])

    def test_drivers_ask_each_other(self):
        ends = socket.socketpair()
        a, b = (viewer_windows.Link(sock, lambda place, navigation, name=name: [name, place]) for sock, name in zip(ends, "ab"))
        got = []
        readers = [threading.Thread(target=lambda link=link: got.extend(link.messages())) for link in (a, b)]
        for reader in readers:
            reader.start()
        with concurrent.futures.ThreadPoolExecutor(8) as pool:
            asks = [(link, n, pool.submit(link.ask, n)) for n in range(40) for link in (a, b)]
            for link, n, answer in asks:
                self.assertEqual(answer.result(), ["b" if link is a else "a", n])
        a.send({"kind": "message", "data": 1})
        # an ask that is waiting when the other end goes ends at once, and so does a later one
        b.answer = lambda place, navigation: b.close()
        start = time.monotonic()
        self.assertIsNone(a.ask(None))
        self.assertIsNone(a.ask(None))
        self.assertLess(time.monotonic() - start, viewer_windows.ANSWER_TIMEOUT)
        a.close()
        for reader in readers:
            reader.join(5)
            self.assertFalse(reader.is_alive())
        self.assertEqual(got, [{"kind": "message", "data": 1}])
        self.assertEqual((a.asked, b.asked), ({}, {}))

    def test_steps_to_a_window(self):
        """Task d3bad0b3: what a runtime may call a window, and how a driver passes on what is for a farther one"""
        for name, steps in ((3, [3]), ("opener", ["opener"]), ("opener/opener", ["opener", "opener"]), ("1/2", [1, 2]), ("1/2/3", [1, 2, 3])):
            self.assertEqual(viewer_windows.window_steps(name), steps)
            self.assertEqual(viewer_windows.window_called(steps), name)
        for bad in (None, True, 1.5, "", "self", "1", "1/opener", "opener/1", "opener/", "/", "1//2", "-1/2", "1/\u0662", ["opener"], {}):
            self.assertIsNone(viewer_windows.window_steps(bad), bad)
        passed = lambda step, hops, **fields: viewer_windows.passed_on(step, {"kind": "message", "hops": hops, **fields})
        self.assertEqual(passed(2, ["opener"]), ("opener", {"kind": "message", "hops": [], "via": [2]}))
        self.assertEqual(passed(1, ["opener", "opener"], via=[2]), ("opener", {"kind": "message", "hops": ["opener"], "via": [1, 2]}))
        self.assertEqual(passed("opener", [1, 2], via=["opener"]), (1, {"kind": "message", "hops": [2], "via": ["opener", "opener"]}))
        # (not to a sibling, nor back)
        self.assertEqual((passed(1, [2]), passed("opener", ["opener"])), ((None, None), (None, None)))

    def test_windows_pass_on(self):
        """Task d3bad0b3: a driver in the middle passes messages, asks and the end of a window on, both ways at
        once, but not for a window that was opened without an opener"""
        links = []

        def link(answer, ask_farther=lambda ask: None):
            """A window's link to the middle driver, and that one's end of it"""
            ends = socket.socketpair()
            made = viewer_windows.Link(ends[0], answer), viewer_windows.Link(ends[1], None, ask_farther)
            links.extend(made)
            return made
        delivered, got = [], {"above": [], 1: [], 2: []}
        windows = viewer_windows.Windows(None, None, "demo", None, delivered.append, lambda: None, lambda: [None, None], None)
        above, windows.opener = link(lambda place, navigation: ["above", place, navigation], windows.ask_below)
        below = {}
        process = SimpleNamespace(wait=lambda timeout=None: 0, returncode=0)
        for n, opener in ((1, True), (2, False)):
            below[n], mine = link(lambda place, navigation, n=n: [n, place, navigation], lambda ask, n=n: windows.ask_above(n, ask))
            windows.children[n] = {"link": mine, "proc": process, "state": "ready", "name": "", "opener": opener, "disowned": False, "origin": None, "ended": False}
        readers = [threading.Thread(target=lambda name=name, link=link: got[name].extend(link.messages()), daemon=True) for name, link in (("above", above), *below.items())]
        readers.append(threading.Thread(target=lambda: [windows.pass_down(msg) for msg in windows.opener.messages()], daemon=True))
        serving = {n: threading.Thread(target=windows.serve, args=(n, windows.children[n]["link"], process), daemon=True) for n in below}
        for thread in (*readers, *serving.values()):
            thread.start()
        start = time.monotonic()
        with concurrent.futures.ThreadPoolExecutor(8) as pool:
            asks = [(expected, i, pool.submit(asker.ask, i, None, hops)) for i in range(40)
                    for expected, asker, hops in (("above", below[1], ["opener"]), (1, above, [1]))]
            for expected, i, answer in asks:
                self.assertEqual(answer.result(), [expected, i, None])
        # (two drivers that wait for each other's answers would take that long)
        self.assertLess(time.monotonic() - start, viewer_windows.ANSWER_TIMEOUT)
        for asker, hops in ((below[2], ["opener"]), (above, [2]), (above, [9]), (below[1], [2]), (above, ["opener"])):
            self.assertIsNone(asker.ask(None, None, hops), hops)
        for sender, hops in ((above, [1]), (above, [2]), (below[1], ["opener"]), (below[2], ["opener"]), (below[1], [2])):
            sender.send({"kind": "message", "data": 1, "hops": hops})
        below[1].send({"kind": "message", "data": 2, "via": [7]})
        below[1].send({"kind": "gone", "via": [7]})
        for n in below:
            below[n].send({"kind": "closed"})
            serving[n].join(5)
            self.assertFalse(serving[n].is_alive())
        for made in links:
            made.close()
        for thread in readers:
            thread.join(5)
            self.assertFalse(thread.is_alive())
        self.assertEqual(got, {"above": [{"kind": "message", "data": 1, "hops": [], "via": [1]}, {"kind": "gone", "hops": [], "via": [1, 7]},
                                         {"kind": "gone", "hops": [], "via": [1]}],
                               1: [{"kind": "message", "data": 1, "hops": [], "via": ["opener"]}], 2: []})
        self.assertEqual(delivered, [{"kind": "windowMessage", "data": 2, "via": [7], "from": "1/7"}, {"kind": "windowClosed", "from": "1/7"},
                                     {"kind": "windowClosed", "from": 1}, {"kind": "windowClosed", "from": 2}])

    def test_window_found_by_its_name(self):
        """Task 4204a9f2: a window that gave up its opener is found by its name only from its own origin, and
        window.open makes the caller its opener again, which a link does not"""
        mine, theirs = socket.socketpair()
        self.addCleanup(mine.close)
        self.addCleanup(theirs.close)
        got = theirs.makefile("r")
        self.addCleanup(got.close)
        windows = viewer_windows.Windows(None, None, "demo", None, None, lambda: None, lambda: [None, None], None)
        child = {"link": viewer_windows.Link(mine, None), "state": "ready", "disowned": False, "origin": None}
        windows.children[1], windows.names["w"], windows.next = child, 1, 2

        def opens(origin, **fields):
            """What reached the window: its opener is set again or not, or None: another window is made"""
            with patch.object(viewer_windows, "child_env", side_effect=OSError("no other window here")):
                reply = windows.open(self.page, {"url": "http://z.test/", "name": "w", "origin": origin, "opener": True, "user": True, **fields}, None)
            if reply == {"ok": {"blocked": True}}:
                return "blocked"
            return json.loads(got.readline())["opener"] if "ok" in reply else None
        self.assertEqual((opens("http://b.test"), windows.disowned(1)), (False, (False, None)))
        child.update(disowned=True, origin="http://a.test")
        for origin in ("http://b.test", "http://x.a.test", "null"):
            self.assertIsNone(opens(origin, script=True), origin)
        self.assertEqual((opens("http://a.test"), windows.disowned(1)), (False, (True, "http://a.test")))
        self.assertEqual((opens("http://a.test", script=True), windows.disowned(1)[0]), (True, False))
        # (task f8536aca) with noopener a link finds it, window.open does not
        self.assertEqual((opens("http://b.test", opener=False), opens("http://b.test", opener=False, script=True)), (False, None))
        # (task 8f6de4fa) without user activation an open window is found too, but none is opened
        self.assertEqual([opens("http://a.test", user=False, script=True), opens("http://a.test", user=False), opens("http://a.test", user=False, name="new"),
                          opens("http://a.test", user=False, opener=False, script=True)], [True, False, "blocked", "blocked"])
        child.update(disowned=True, origin="null")
        self.assertIsNone(opens("null"))
        self.assertEqual(opens("null", user=False), "blocked")

    def test_window_navigations(self):
        # a location change of another top-level window carries the window's origin, claimed or not
        sent = []
        self.frames.window_op = lambda rt, req: sent.append(req["origin"]) or {"ok": None}
        msg = {"op": "windowNavigate", "to": "opener", "url": "javascript:1"}
        self.assertIn("not authorized", self.refused(self.page, dict(msg, origin="http://b.test"))["err"])
        for extra in ({}, {"origin": "http://a.test"}, {"origin": "null"}, {"ctx": "mrt-ctx-0"}):
            self.assertEqual(self.frames.handle(self.page, dict(msg, **extra)), {"ok": None})
        self.assertEqual(sent, ["http://a.test", "http://a.test", "null", "http://x.a.test"])

    def test_window_ops_of_a_loading_document(self):
        # the document that is replacing the page may use the windows; a runtime of no document here may not
        self.frames.window_op = lambda rt, req: {"ok": req["origin"]}
        msg = {"op": "windowMessage", "to": "opener", "data": {}, "targetOrigin": "*"}
        new = runtime(None, "http://d.test")
        self.assertIn("err", self.frames.handle(new, dict(msg)))
        self.frames.loading = new
        self.assertEqual(self.frames.handle(new, dict(msg)), {"ok": "http://d.test"})
        self.assertEqual(self.frames.handle(self.page, dict(msg)), {"ok": "http://a.test"})

    def test_window_ops_of_a_frame_runtime(self):
        """Task 396c7482: a frame in a runtime of its own uses the windows of other tabs as its page does,
        with its own origin and as itself; it opens none, and does not close or change its page's"""
        self.tell_frames()
        self.frames.window_op = lambda rt, req: {"ok": req.get("origin")}
        message = {"op": "windowMessage", "to": "opener", "data": {}, "targetOrigin": "*", "window": 0}
        self.assertEqual(self.frames.handle(self.b, dict(message)), {"ok": "http://b.test"})
        self.assertIn("not authorized", self.refused(self.b, dict(message, origin="http://a.test"))["err"])
        self.assertIn("not authorized", self.refused(self.page, dict(message, window=11))["err"])
        self.assertEqual(self.frames.place_of(self.b, 0), {"source": "window:0:11"})
        self.assertEqual(self.frames.handle(self.b, {"op": "windowNavigate", "to": 1, "url": "/"}), {"ok": "http://b.test"})
        for op in ({"op": "windowFrames", "to": "opener"}, {"op": "windowOpener", "to": 1}, {"op": "windowClose", "to": 1}):
            self.assertIn("ok", self.frames.handle(self.b, op), op)
        for op in ({"op": "openWindow", "url": "/"}, {"op": "windowClose", "to": "self"}, {"op": "windowDisown"}):
            self.assertIn("err", self.frames.handle(self.b, op), op)
            self.assertIn("ok", self.frames.handle(self.page, op), op)

    def test_opener_of_the_page_as_a_frame_has_it(self):
        self.tell_far_frames()
        has = lambda rt, to, **fields: self.frames.handle(rt, {"op": "frameOpener", "to": to, **fields})["ok"]
        self.assertFalse(has(self.b, "parent"))
        self.frames.has_opener = lambda: True
        self.assertTrue(has(self.b, "parent"))
        self.assertTrue(has(self.d, "window:0:0"))
        # only the page's window has one
        for rt, to in ((self.d, "parent"), (self.b, "sibling:12"), (self.d, "window:0:12"), (self.d, "window:9:9")):
            self.assertFalse(has(rt, to), to)
        self.assertIsNone(self.refused(self.c, {"op": "frameOpener", "to": "parent", "frame": 1})["ok"])

    def test_opener_that_hears_a_closed_window(self):
        hears = NS["hears_closed_window"]
        self.assertTrue(hears("http://a.test", "http://a.test", site))
        self.assertTrue(hears("http://a.test:1", "http://x.a.test:2", site))
        self.assertFalse(hears("http://a.test", "http://b.test", site))
        self.assertFalse(hears("http://a.test", "https://a.test", site))
        # (no known site)
        self.assertTrue(hears("null", "http://b.test", site))
        self.assertTrue(hears("http://a.test", None, site))

    def test_javascript_url_needs_one_origin(self):
        may, a = NS["may_navigate"], "http://a.test"
        for url in ("javascript:1", "JavaScript:1", " \x01\tjavascript:1", "java\nscr\tipt\r:1", "\njavascript\t:1"):
            self.assertTrue(may(a, a, url), url)
            for sender, target in (("http://b.test", a), ("http://x.a.test", a), ("http://a.test:81", a), ("https://a.test", a),
                                   ("null", "null"), ("null", a), (a, "null"), (None, a), (None, None)):
                self.assertFalse(may(sender, target, url), (sender, target, url))
        for url in ("http://c.test/", "https://c.test/?javascript:1", "/javascript:1", "about:blank"):
            self.assertTrue(may("http://b.test", a, url), url)

    def test_navigating_the_opener(self):
        may, a, b = NS["may_navigate_opener"], "http://a.test", "http://b.test"
        for sender, opener, above in ((a, a, None), (a, "http://x.a.test", None), (a, "http://a.test:81", b), (a, b, a), (a, "null", a)):
            self.assertTrue(may(sender, opener, above, site), (sender, opener, above))
        for sender, opener, above in ((a, b, None), (a, b, b), (a, b, "http://c.test"), (a, b, "http://x.a.test"), (a, b, "http://a.test:81"),
                                      (a, "null", None), (a, None, None), ("null", "null", "null"), ("null", a, None), (None, None, None)):
            self.assertFalse(may(sender, opener, above, site), (sender, opener, above))

    def test_transferred_ports(self):
        f = self.frames
        port = {"id": self.page.port_scope + "p1", "other": self.page.port_scope + "p2", "held": []}
        self.assertEqual(f.handle(self.page, self.message(1, origin="http://a.test", data={"t": [port]})), {"ok": None})
        self.assertIs(f.frame_ports[port["id"]][0], self.b)
        # B sends on its end to the entangled one, the page's; the page gets it
        self.assertEqual(f.handle(self.b, {"op": "framePort", "id": port["other"], "message": {"v": 2}, "time": 3.0}), {"ok": None})
        self.assertEqual([m["kind"] for m in self.page.queue], ["framePort"])
        # C cannot use B's end
        before = self.state()
        f.handle(self.c, {"op": "framePort", "id": port["other"], "message": {"v": 3}, "time": 3.0})
        self.assertEqual(self.state(), before)

    def test_load_resize_and_context(self):
        f = self.frames
        self.assertEqual(f.handle(self.b, {"op": "frameLoaded", "frame": 1}), {"ok": None})
        self.assertIn(1, f.frame_loaded)
        self.assertIsNone(f.authorize(self.page, {"op": "frameResize", "to": 1, "width": 5, "height": 5}))
        self.assertIsNone(f.authorize(self.page, {"op": "frameContext", "url": "http://y.a.test/", "origin": "http://a.test"}))

    def test_frame_document_jobs(self):
        # (B550) only the runtime that asked for a frame's document polls or cancels its job
        f = self.frames
        f.context_jobs["j"] = {"rt": self.page}
        for call in ("poll", "cancel"):
            self.assertIsNone(f.authorize(self.page, {"op": "frameContext", "call": call, "id": "j"}))
            for rt, ident in ((self.b, "j"), (self.page, "k"), (self.page, None), (self.page, ["j"])):
                self.refused(rt, {"op": "frameContext", "call": call, "id": ident})
        self.refused(self.page, {"op": "frameContext", "call": "start", "url": "http://b.test/", "origin": "http://a.test"})

    def test_frame_navigation_initiator(self):
        # (GAPS B462) the window a frame's navigation comes from is one of the runtime's, and the
        # request carries that window's own origin; no other request names one
        f = self.frames
        def req(ctx, op="fetch", **more):
            return {"op": op, "url": "http://a.test/", "navigate": True, "frame": True, "initiator": {"ctx": ctx, "origin": None, "referrer": "http://x.a.test/p", "x": 1}, **more}
        good = req("mrt-ctx-0")
        self.assertIsNone(f.authorize(self.page, good))
        self.assertEqual(good["initiator"], {"origin": "http://x.a.test", "referrer": "http://x.a.test/p", "referrerPolicy": "", "metaReferrer": ""})
        lying = req(None)
        lying["initiator"]["origin"] = "http://b.test"
        self.assertIsNone(f.authorize(self.page, lying))
        self.assertEqual(lying["initiator"]["origin"], "http://a.test")
        for bad in (req("mrt-frame-1"), req("mrt-ctx-9"), req(None, frame=False), req(None, op="cookie")):
            self.assertIsNotNone(f.authorize(self.page, bad), bad)

    def test_kept_initiator(self):
        # (task 67d2ce47) a reload or a Back of a frame names the origin that navigated it before: any of the
        # runtime's own site, and no other
        f = self.frames
        def origin(rt, by, op="fetch", **more):
            req = {"op": op, "url": "http://a.test/", "navigate": True, "frame": True, "initiator": {"ctx": None, "origin": rt.origin, "by": by, "referrer": ""}, **more}
            self.assertIsNone(f.authorize(rt, req))
            self.assertNotIn("by", req["initiator"])
            return req["initiator"]["origin"]
        for by in ("http://a.test", "http://y.a.test", "http://a.test:81"):
            self.assertEqual(origin(self.page, by), by)
            self.assertEqual(origin(self.page, by, op="frameContext", call="start"), by)
            self.assertEqual(origin(self.b, by), "null")
        for by in ("http://b.test", "https://a.test", "null", "", "a.test", "http://a.test/", "http://b.test/.a.test", "http://b.test@a.test", 1, True, [], {}):
            self.assertEqual(origin(self.page, by), "null", by)
        self.assertEqual(origin(self.page, None), "http://a.test")
        other = {"op": "fetch", "url": "http://a.test/", "navigate": True, "frame": True, "initiator": {"ctx": "mrt-frame-1", "by": "http://a.test"}}
        self.assertIsNotNone(f.authorize(self.page, other))

    def test_location_of_an_embedded_frame(self):
        # (task 1225d030) the embedder loads the document that it sets its frame's location to; only a change of
        # the fragment goes to the frame, with the origin of the window that asked
        f = self.frames
        f.frame_url.update({1: "http://b.test/p#x", 2: "http://c.test/p"})
        ask = lambda rt, to, url, **more: f.handle(rt, {"op": "frameNavigate", "to": to, "url": url, "referrer": "http://a.test/", "replace": True, **more})
        self.assertEqual([ask(self.page, 1, url) for url in ("http://b.test/q", "http://b.test/p", "http://b.test/q#y", "about:blank")], [{"ok": 1}] * 4)
        self.assertEqual(ask(self.page, 1, "javascript:1#"), {"ok": None})
        self.assertEqual(self.b.queue, [])
        for claimed in ({}, {"ctx": "mrt-ctx-0"}):
            self.assertEqual(ask(self.page, 1, "http://b.test/p#y", **claimed), {"ok": None})
        self.assertEqual([(m["kind"], m["to"], m["origin"], m["url"], m["replace"]) for m in self.b.queue],
                         [("windowNavigate", 1, origin, "http://b.test/p#y", True) for origin in ("http://a.test", "http://x.a.test")])
        self.b.queue.clear()
        # (task 962ec3ae) the URL that the frame's document has after pushState counts; only the frame's own
        # runtime tells it, and only one of its origin
        tell = lambda rt, url, **more: f.handle(rt, {"op": "frameURL", "url": url, **more})
        for rt, url, more in ((self.c, "http://b.test/q", {"frame": 1}), (self.page, "http://b.test/q", {"frame": 1}),
                              (self.b, "http://c.test/q", {}), (self.b, None, {})):
            tell(rt, url, **more)
            self.assertEqual(f.frame_url_now, {})
        tell(self.b, "http://b.test/q")
        self.assertEqual([ask(self.page, 1, url) for url in ("http://b.test/p#y", "http://b.test/q#y")], [{"ok": 1}, {"ok": None}])
        self.assertEqual([m["url"] for m in self.b.queue], ["http://b.test/q#y"])
        self.b.queue.clear()
        # not a frame of another runtime, nor with another origin
        for rt, to, more in ((self.c, 1, {}), (self.b, 2, {}), (self.page, 9, {}), (self.page, 1, {"origin": "http://b.test"})):
            self.assertEqual(ask(rt, to, "http://b.test/p#y", **more), {"ok": None})
        self.assertEqual((self.b.queue, self.c.queue), ([], []))
        # a frame that navigated itself is known by its earlier id too
        self.navigated()
        self.assertEqual(f.frame_url_now, {})
        f.frame_url[5] = "http://b.test/next"
        self.assertEqual(ask(self.page, 1, "http://b.test/q"), {"ok": 5})

    def test_navigation_of_another_tab(self):
        # (task 896cb634) the request for a location change that another tab's window made carries the origin
        # recorded with the change: once, for the runtime that got it. Any other token gives no origin.
        f = self.frames
        change = lambda rt, origin="http://b.test": f.sent_navigation(rt, {"kind": "windowNavigate", "origin": origin})["sent"]
        def sender(rt, token, op="fetch", **more):
            req = {"op": op, "url": "http://a.test/", "navigate": True, "frame": True, "initiatorSite": "http://a.test", "underOtherSite": False}
            req.update({"sent": token} if op == "navigate" else {"initiator": {"sent": token, "ctx": None, "origin": "http://a.test"}}, **more)
            self.assertIsNone(f.authorize(rt, req))
            self.assertNotIn("sent", req)
            self.assertNotIn("underOtherSite", req)
            if op == "navigate":
                return req["origin"], req["initiatorSite"]
            self.assertNotIn("initiatorSite", req)
            return req["initiator"]["origin"]
        token = change(self.page)
        self.assertEqual(sender(self.b, token), "null")
        self.assertEqual(sender(self.page, token, call="poll"), "null")
        self.assertEqual(sender(self.page, token, call="start"), "http://b.test")
        self.assertEqual([sender(self.page, token, call=call) for call in ("poll", "poll", "cancel")], ["http://b.test"] * 3)
        self.assertEqual(sender(self.page, token, call="start"), "null")
        for forged in ("", "x", 1, True, [token], {}):
            self.assertEqual(sender(self.page, forged), "null")
            self.assertEqual(sender(self.page, forged, op="navigate"), ("null", "null"))
        self.assertEqual(sender(self.page, change(self.page), op="frameOpen"), "http://b.test")
        self.assertEqual(sender(self.page, change(self.page, "http://x.b.test:81"), op="navigate"), ("http://x.b.test:81", site("http://x.b.test:81/")))
        self.assertEqual(sender(self.page, change(self.page, None), op="navigate"), ("null", "null"))
        # a runtime names its own window's origin, or none, without a token
        own = {"op": "navigate", "url": "http://b.test/", "origin": "http://a.test", "initiatorSite": "http://b.test"}
        self.assertIsNone(f.authorize(self.page, own))
        self.assertEqual((own["origin"], own.get("initiatorSite")), ("http://a.test", None))
        self.assertIsNotNone(f.authorize(self.page, dict(own, origin="http://b.test")))
        # the changes of a runtime that ended are forgotten, and so are the oldest of very many
        old, first = change(self.b), change(self.page)
        self.b.done = True
        change(self.page)
        self.assertNotIn(old, f.sent_navigations)
        for _ in range(1100):
            change(self.page)
        self.assertEqual((len(f.sent_navigations), sender(self.page, first)), (1000, "null"))

    def test_form_of_another_tab(self):
        # (task eb861f85) what a form that another tab's window submits here sends stays in the driver: the
        # runtime is told only the method, and the request with its token gets the rest, once
        f = self.frames
        doc = {"csp": [], "referrerPolicy": "origin", "coep": ""}
        sent = {"url": "http://b.test/form", "method": "POST", "body": "secret", "bodyBase64": None, "contentType": "text/plain",
                "referrer": "http://b.test/secret", "referrerPolicy": "", "metaReferrer": "", "user": True, "doc": doc}
        def change(rt, request):
            told = f.sent_navigation(rt, {"kind": "windowNavigate", "origin": "http://b.test", "url": "http://b.test/form", "request": request})
            self.assertNotIn("secret", json.dumps(told))
            self.assertNotIn("request", told)
            return told
        def asked(rt, token, **more):
            req = {"op": "navigate", "url": "http://a.test/", "method": "POST", "body": "forged", "bodyBase64": "Zm9yZ2Vk", "contentType": "x/forged",
                   "referrer": "http://a.test/own", "metaReferrer": "unsafe-url", "doc": {"forged": True}, "sent": token, **more}
            self.assertIsNone(f.authorize(rt, req))
            return req
        told = change(self.page, sent)
        self.assertEqual(told["method"], "POST")
        nothing = {"method": "GET", "body": None, "bodyBase64": None, "contentType": None}
        def gets_nothing(req):
            self.assertEqual({k: req[k] for k in nothing}, nothing)
            self.assertEqual((req["origin"], req.get("doc")), ("null", None))
        gets_nothing(asked(self.b, told["sent"]))       # (another runtime's token)
        req = asked(self.page, told["sent"])
        self.assertEqual({k: req[k] for k in sent}, sent)
        self.assertEqual(req["origin"], "http://b.test")
        gets_nothing(asked(self.page, told["sent"]))
        for forged in ("x", 1, [], {}):
            gets_nothing(asked(self.page, forged))
        # a location change has no body, and one whose sender's policies are not known none of these
        policies = {"referrer": "http://b.test/secret", "referrerPolicy": "", "metaReferrer": "origin", "doc": doc}
        told = change(self.page, policies)
        self.assertNotIn("method", told)
        req = asked(self.page, told["sent"])
        self.assertEqual({k: req[k] for k in (*policies, *nothing)}, {**policies, **nothing})
        req = asked(self.page, change(self.page, None)["sent"])
        self.assertEqual({k: req[k] for k in nothing}, nothing)
        self.assertEqual((req["origin"], req.get("doc")), ("http://b.test", None))
        # without a token it is the runtime's own form, but never with policies that it names
        own = {"op": "navigate", "url": "http://b.test/", "origin": "http://a.test", "method": "POST", "body": "x", "doc": {"forged": True}}
        self.assertIsNone(f.authorize(self.page, own))
        self.assertEqual((own["method"], own["body"], own.get("doc")), ("POST", "x", None))

    def test_kept_frame_controls(self):
        # the states of the frames of other sites a page names as it is left (B495): only of a frame
        # the naming runtime embeds, and only for a URL of the frame's own origin
        f = self.frames
        answers = {1: {"url": "http://b.test/x", "controls": {"=input:>d0>": {"value": "b"}, "=frame>0": {"remote": 2}}},
                   2: {"url": "http://c.test/x", "controls": {"=input:>d0>": {"value": "c"}}}}
        self.b.navigation = {"referrer": "http://a.test/"}
        self.b.url = "http://b.test/opened"
        self.b.initiator = "http://x.a.test"
        b = {"url": "http://b.test/x", "referrer": "http://a.test/", "initiator": "http://x.a.test", "controls": answers[1]["controls"], "frames": {}}
        kept = lambda owner, *ids: f.kept_frames(owner, {f"=frame>{i}": {"remote": fid} for i, fid in enumerate(ids)}, answers)
        self.assertEqual(kept(self.page, 1), {1: b})            # (frame 2 is the page's, not B's)
        self.assertEqual(kept(self.c, 1, 2), {})
        self.assertEqual(kept(self.page, "1", None, 9, [1]), {})
        self.assertEqual(f.kept_frames(self.page, {"=frame>0": {"url": "http://a.test/", "controls": {"=frame>0": {"remote": 1}}}}, answers), {1: b})
        f.frame_parent[2] = self.b
        self.assertEqual(kept(self.page, 1)[1]["frames"], {2: {"url": "http://c.test/x", "referrer": "", "initiator": None, "controls": answers[2]["controls"], "frames": {}}})
        # its document's history.state goes with it (B527), also of a no-store one
        answers[1]["state"] = ["o", 0, {"n": 1}]
        self.b.no_store = True
        self.assertEqual(list(kept(self.page, 1)[1]["controls"]), ["=frame>0"])
        self.assertEqual(kept(self.page, 1)[1]["state"], ["o", 0, {"n": 1}])
        # without a good answer, the document as it was opened, with no states (B496)
        opened = {1: {"url": "http://b.test/opened", "referrer": "http://a.test/", "initiator": "http://x.a.test", "controls": {}, "frames": {}}}
        answers[1]["url"] = "http://c.test/x"
        self.assertEqual(kept(self.page, 1), opened)
        del answers[1]
        self.assertEqual(kept(self.page, 1), opened)
        # the answer to a form (B526): by the id the driver has for it, never one the runtime names, and
        # not for a URL script gave the document since
        self.b.posted = ("d" * 32, "http://b.test/x")
        for url, ident in (("http://b.test/x", "d" * 32), ("http://b.test/x#y", "d" * 32), ("http://b.test/pushed", None)):
            answers[1] = {"url": url, "controls": {}, "answer": "e" * 32, "posted": "e" * 32}
            self.assertEqual(kept(self.page, 1)[1].get("posted"), ident)
        # and one that was gone at the Back before, whose frame has no runtime
        self.page.kept_frames = {8: {"url": "http://b.test/x", "posted": "d" * 32}}
        f.frame_parent[8] = self.page
        self.assertEqual(kept(self.page, 8), self.page.kept_frames)
        self.assertEqual(kept(self.b, 8), {})
        # an answer counts for the last question only, and for the runtime that gives it
        f.controls_ask = (7, 0.0, {})
        for ask in (6, 7):
            f.handle(self.b, {"op": "frameControls", "ask": ask, "states": {"url": str(ask)}, "frame": 2})
        self.assertEqual(f.controls_ask[2], {1: {"url": "7"}})

    def test_history_entries_of_a_page(self):
        # what a page says of the tab's history as it is left, and what a page loaded again gets (B579):
        # only the entries of its own document, and only while that is of the same origin
        left, returned = NS["left_entries"], NS["returned_entries"]
        entry = lambda url, document, state, scroll=None: {"url": url, "document": document, "referrer": f"from {document}", "state": state, "scroll": scroll, "nav": ["k", "i", None]}
        given = left
        left = lambda kept, history, *rest: given(kept, dict(history, nav=[["k", "i", None]] * 4), *rest)
        a, a2, b = "http://a.test/", "http://a.test/2", "http://b.test/"
        first = left({}, {"entries": [a, a2], "own": [True, True], "states": ["s0", None], "scrolls": [None, [0, 9]]}, a2, 0, "from 0")
        self.assertEqual(first, {0: entry(a, 0, "s0"), 1: entry(a2, 0, None, [0, 9])})
        # the next document speaks for its own entries only: neither for the others' nor for another origin's
        second = left(first, {"entries": [a, a2, b, a], "own": [False, False, True, True], "states": ["x", "x", "s2", "x"], "scrolls": []}, b, 1, "from 1")
        self.assertEqual(second, dict(first) | {2: entry(b, 1, "s2")})
        # one that names another URL there, or a shorter history, ends the kept entry
        self.assertEqual(left(second, {"entries": [a, b], "own": [False, False]}, b, 1, "from 1"), {0: first[0]})
        self.assertEqual(left(second, {}, b, 1, "from 1"), {})
        entries = [a, a2, b]
        self.assertEqual(returned(second, entries, 1, a2 + "#f"),
                         (0, {"own": [True, True, False], "states": ["s0", None, None], "scrolls": [None, [0, 9], None]}))
        self.assertEqual(returned(second, entries, 2, b), (1, {"own": [False, False, True], "states": [None, None, "s2"], "scrolls": [None] * 3}))
        # redirected to another origin, or an entry the driver knows nothing of
        self.assertEqual(returned(second, entries, 1, b), (None, {}))
        self.assertEqual(returned({}, entries, 1, a2), (None, {}))
        # the referrer goes by the entry, not by its URL
        referrer = NS["returned_referrer"]
        self.assertEqual([referrer(second, entries, i) for i in range(3)], ["from 0", "from 0", "from 1"])
        self.assertEqual((referrer(second, [a, b, b], 1), referrer({}, entries, 1)), ("", ""))

    def test_name_of_the_next_document(self):
        # (05e6a) window.name of the page's next document, and what is kept of it with the tab's entries
        a, a2, b = "http://a.test/", "http://a.test/2", "http://b.test/"
        def after(kept, entries, index, to, name="n", returns_to=None, opener=False, same_site=True):
            kept, was = dict(kept), entries[index]
            same = NS["same_origin"](was, to)
            return NS["next_name"](kept, {"entries": entries, "index": index}, entries, returns_to, name, was, to, same, same_site, opener), kept
        self.assertEqual(after({}, [a], 0, a2), ("n", {}))
        # another origin: the name stays with the page's entry and its neighbours of that origin
        there = {1: (a, "n"), 2: (a2, "n")}
        self.assertEqual(after({}, [b, a, a2, b, a], 1, b), ("", there))
        self.assertEqual(after({}, [b, a, a2, b, a], 1, b, opener=True), ("n", there))
        # another site takes it away from these, but not from a window with an opener
        self.assertEqual(after({1: (a, "x")}, [b, a], 1, b, same_site=False), ("", {1: (a, "")}))
        self.assertEqual(after({}, [b, a], 1, b, same_site=False, opener=True), ("n", {1: (a, "n")}))
        # a return gives it once, also in place of the name that an opener keeps
        self.assertEqual(after(there, [b, a, a2, b], 3, a2, "m", 2, opener=True), ("n", {3: (b, "m")}))
        # but not to an entry with another URL by now, nor to a document that a redirect led elsewhere
        self.assertEqual(after({0: (a2, "n")}, [a, b], 1, a, "m", 0)[0], "")
        self.assertEqual(after({0: (a, "n")}, [a, b], 1, b, "m", 0)[0], "m")
        # a page whose list has another origin's URL at its place keeps nothing there
        kept = {}
        self.assertEqual(NS["next_name"](kept, {"entries": [b], "index": 0}, [b, b], None, "n", a, b, False, True, False), "")
        self.assertEqual(kept, {})

    def test_navigation_api_entries(self):
        # (ca4e1) what a new document's Navigation API gets of the tab's entries: those of its own origin next
        # to its own, and nothing of the page before it when it is of another origin or came through one
        left, given = NS["left_entries"], NS["navigation_entries"]
        a, a2, b = "http://a.test/", "http://a.test/2", "http://b.test/"
        # an entry without a key gets one, which then stays; what is no string is not taken over
        kept = left({}, {"entries": [a], "own": [True], "nav": [[None, 7, {"x": 1}]]}, a, 0, "")
        key, ident, state = kept[0]["nav"]
        self.assertEqual((type(key), type(ident), state), (str, str, None))
        kept = {i: {"url": url, "nav": [f"k{i}", f"i{i}", f"s{i}"]} for i, url in enumerate([a, b, a, a2, a])}
        def get(entries, index, dest, how, at, coming=None, crossed=False):
            nav, activation = given(kept, entries, index, dest, how, coming, at, crossed)
            return [n and n[0] for n in nav], __import__("json").loads(activation)
        five = [a, b, a, a2, a]
        self.assertEqual(get(five, 3, a2, "traverse", 2), ([None, None, "k2", "k3", "k4"], {"type": "traverse", "from": [a, "k2", "i2", "s2"]}))
        self.assertEqual(get(five, 1, b, "traverse", 2), ([None, "k1", None, None, None], {"type": "traverse", "from": None}))
        self.assertEqual(get([a, b, a, a2], 3, a2, "push", 2, ["new", "id", "s"]), ([None, None, "k2", "new"], {"type": "push", "from": [a, "k2", "i2", "s2"]}))
        # a replaced entry's key stays, but not over another origin, whose document names a new one
        self.assertEqual(get(five, 2, a2, "replace", 2, [None, None, None])[0], [None, None, "k2", "k3", "k4"])
        nav, activation = get([a, b, b], 2, b, "replace", 2, ["given", None, None])
        self.assertEqual((nav[:2], activation["from"]), ([None, "k1"], None))
        self.assertNotIn(nav[2], ("k2", "given"))
        nav, activation = get([a, b, a, a2], 3, a2, "push", 2, ["given", None, None], crossed=True)
        self.assertEqual((nav[:3], activation["from"]), ([None, None, "k2"], None))
        self.assertNotEqual(nav[3], "given")

    def test_form_sent_again(self):
        # (3c586) only a user's agreement, given to that runtime, lets a reload send a form again, once
        f, ident = self.frames, "d" * 32
        events = []
        f.viewer = type("Viewer", (), {"ask_to_send_form": lambda self, fid, url, agreed: events.append((fid, url, agreed))})()
        def asks(rt, **req):
            req = {"op": "fetch", "navigate": True, "frame": True, "call": "start", "url": "http://a.test/x", "method": "GET", **req}
            self.assertIsNone(f.authorize(rt, req))
            self.assertNotIn("resend", req)
            self.assertEqual(req["method"], "POST" if "postedForm" in req else "GET")
            return req.get("postedForm")
        def grant():
            f.ask_to_send_form(self.page, "http://a.test/x", ident, True)
            fid, url, agreed = events.pop()
            self.assertEqual((fid, url), (None, "http://a.test/x"))
            event = agreed()
            self.assertEqual((event["type"], event["frame"]), ("viewer-resend", True))
            return event["grant"]
        self.assertIsNone(asks(self.page, postedForm=ident))
        self.assertIsNone(asks(self.page, resend=1))        # (asked, not agreed)
        n = grant()
        for forged in (n + 1, str(n), True, None, [n]):
            self.assertIsNone(asks(self.page, resend=forged, postedForm=ident))
        self.assertIsNone(asks(self.b, resend=n))
        self.assertIsNone(asks(self.page, resend=n, frame=False))
        self.assertIsNone(asks(self.page, resend=n, call="poll"))
        self.assertEqual(asks(self.page, resend=n), ident)
        self.assertIsNone(asks(self.page, resend=n))
        old, new = grant(), grant()
        self.assertIsNone(asks(self.page, resend=old))
        self.assertEqual(asks(self.page, op="navigate", resend=new), ident)

    def test_frames_under_another_site(self):
        # (task 0982b872) whether a frame has another site's frame above it follows from the frames above it
        # alone: not from its own site, and not for a frame below a frame of the page's site
        under = self.frames.under_other_site
        own = runtime(11, "http://a.test", self.page)
        opaque = runtime(12, "http://a.test", self.page)
        opaque.origin = "null"
        below = runtime(13, "http://a.test", self.b)
        self.assertEqual([under(rt) for rt in (self.page, own, self.b, opaque, below, runtime(14, "http://a.test", own))],
                         [False, False, True, True, True, False])

    def test_kept_frame_documents(self):
        # a page gone back to names a frame it had (B496): the driver opens the URL it kept for it, once,
        # and only what is the page's own
        f, opened = self.frames, []
        f.viewer = object()
        f.start_standalone = lambda parent, req, fid, site, w, h, kept: opened.append((req, kept))
        kept = {"url": "http://c.test/secret", "referrer": "http://a.test/p", "controls": {}, "frames": {}}
        self.page.kept_frames = {5: kept}
        ask = lambda rt, states: f.open_standalone(rt, {"op": "frameOpen", "url": "http://b.test/src", "origin": rt.origin, "states": states})
        for rt, states in ((self.b, 5), (self.page, 6), (self.page, "5"), (self.page, [5])):
            self.assertEqual(ask(rt, states), {"ok": {"missing": True}})
        reply = ask(self.page, 5)
        self.assertEqual(list(reply["ok"]), ["id", "fetching"])
        self.assertEqual(ask(self.page, 5), {"ok": {"missing": True}})
        for thread in f.threads:
            thread.join()
        (req, got), = opened
        self.assertIs(got, kept)
        self.assertEqual((req["url"], req["initiator"]["referrer"], req["initiator"]["origin"]), ("http://c.test/secret", "http://a.test/p", "http://a.test"))
        self.assertIsNone(req["postedAnswer"])
        self.page.kept_frames = {5: dict(kept, posted="d" * 32)}
        ask(self.page, 5)
        f.threads[-1].join()
        self.assertEqual(opened[-1][0]["postedAnswer"], "d" * 32)

    def test_restored_contexts(self):
        # a checkpoint's manifest names each context's runtime; a restore gives each its own again,
        # and one of a runtime that is not restored to no one
        live = [self.page, self.b, self.c]
        for rt in live:
            rt.ckpt_partition = rt.site
        self.frames.context_owner[1] = (self.b, "http://w.b.test")
        self.frames.contexts.append("http://w.b.test/")
        self.page.referrer = "http://a.test/before"
        self.store(self.b, ("a", "1"))
        self.frames.frame_url_now[1] = "http://b.test/pushed"
        manifest = self.frames.checkpoint_manifest(live, lambda rt: None)
        self.assertEqual(manifest["page"]["referrer"], "http://a.test/before")
        self.assertEqual(manifest["contextOwners"], [[0, None, "http://x.a.test"], [1, 1, "http://w.b.test"]])
        page = runtime(None, "http://a.test")
        restored = NS["Frames"](None, "t", page, [])
        restored.site_of = site
        restored.dropped = True
        restored.restore_frames(dict(manifest, frames=[], frameTable=[], framePorts=[]) | {"contextOwners": manifest["contextOwners"]})
        self.assertEqual(restored.frame_url_now, {1: "http://b.test/pushed"})
        self.assertEqual(restored.window_origin(page, "mrt-ctx-0"), "http://x.a.test")
        self.assertIsNone(restored.window_origin(page, "mrt-ctx-1"))
        self.assertEqual(restored.sessions.of(runtime(7, "http://b.test", page)), [{"origin": "http://b.test", "items": [["a", "1"]]}])


class KeptFiles(unittest.TestCase):
    """The bytes of file inputs' files while their page is left (kept_files.py, task ef9bb084)."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name) / "kept"
        self.kept = kept_files.KeptFiles(self.folder)

    def ask(self, call, origin="http://a.test", **req):
        return self.kept.handle(origin, dict(req, call=call))

    def keep(self, data, origin="http://a.test"):
        ident = self.ask("start", origin, size=len(data))["ok"]
        for at in range(0, len(data), 4):
            self.assertEqual(self.ask("write", origin, id=ident, bytes=base64.b64encode(data[at:at + 4]).decode()), {"ok": None})
        self.assertEqual(self.ask("end", origin, id=ident), {"ok": True})
        return ident

    def test_kept_and_read(self):
        first, empty = self.keep(b"0123456789"), self.keep(b"")
        with patch.object(kept_files, "READ_BYTES", 6):
            self.assertEqual([base64.b64decode(self.ask("read", id=first, at=at)["ok"]) for at in (0, 6, 10)], [b"012345", b"6789", b""])
        self.assertEqual([self.ask("has", id=i)["ok"] for i in (first, empty, "0" * 32, None, "../x")], [True, True, False, False, False])
        self.kept.clear()
        self.assertEqual((self.ask("has", id=first), self.folder.exists()), ({"ok": False}, False))

    def test_only_for_their_origin(self):
        ident = self.keep(b"secret")
        self.assertEqual(self.ask("has", "http://b.test", id=ident), {"ok": False})
        self.assertIn("err", self.ask("read", "http://b.test", id=ident, at=0))

    def test_incomplete_and_invalid(self):
        ident = self.ask("start", size=3)["ok"]
        self.assertEqual(self.ask("has", id=ident), {"ok": False})
        self.assertIn("err", self.ask("read", id=ident, at=0))
        self.assertEqual(self.ask("end", id=ident), {"ok": False})
        ident = self.ask("start", size=3)["ok"]
        self.assertIn("err", self.ask("write", id=ident, bytes=base64.b64encode(b"four").decode()))
        self.assertEqual(list(self.folder.iterdir()), [])
        ident = self.keep(b"done")
        self.assertIn("err", self.ask("write", id=ident, bytes=""))
        for at in (-1, None, "0"):
            self.assertIn("err", self.ask("read", id=ident, at=at))
        for size in (-1, None, 1.5, kept_files.MAX_SET_BYTES + 1):
            self.assertEqual(self.ask("start", size=size), {"ok": None})

    def test_least_recently_used_goes_first(self):
        with patch.object(kept_files, "MAX_BYTES", 10):
            first, second = self.keep(b"four"), self.keep(b"4444")
            self.ask("has", id=first)
            third = self.keep(b"more")
            self.assertEqual([self.ask("has", id=i)["ok"] for i in (first, second, third)], [True, False, True])
            self.assertEqual(len(list(self.folder.iterdir())), 2)


if __name__ == "__main__":
    unittest.main()
