"""Checks of the WPT runner (bench/wpt_run.py with wptserve, task df66f). Build realsite and mrt-api first:

    python3 -S bench/test_wpt_runner.py

Each check is a runner defect fixed in task df66f, with the upstream file that shows it: the test
list follows WPT's manifest rules, wptserve runs the Python handlers and pipes, the worker variants
run, the second origin's frames load, a long test reports, and the runtime performs testdriver.js's
WebDriver actions (clicks, focus, wheel and touch).
"""
import json
import os
from pathlib import Path
import shutil
import socket
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
os.environ.setdefault("WPT_TIMEOUT", "40")
import wpt_run  # noqa: E402


def passed(entry):
    return {s["name"] for s in entry["subtests"] if s["status"] == "PASS"}


class WptRunner(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.work = Path(tempfile.mkdtemp(prefix="mrt-wpt-check-"))
        wpt_run.write_environment(cls.work)
        cls.server, http_port, https_port = wpt_run.start_server(cls.work)
        cls.port = (http_port, https_port)

    @classmethod
    def tearDownClass(cls):
        wpt_run.stop_server(cls.server)
        if not wpt_run.KEEP:
            shutil.rmtree(cls.work, ignore_errors=True)

    def run_test(self, url):
        return wpt_run.run_one(url, self.port, self.work)

    def test_list_follows_the_manifest(self):
        """Worker variants are listed, and a file whose name has '-ref' in a word is not taken for
        a reference file (the old list dropped Node-append-meta-referrer-and-script-from-fragment)."""
        tests = wpt_run.test_files(["dom/abort", "dom/events/event-global.worker.js",
                                    "dom/nodes/insertion-removing-steps"])
        self.assertIn("/dom/abort/AbortSignal.any.worker.html", tests)
        self.assertIn("/dom/events/event-global.worker.html", tests)
        self.assertIn("/dom/nodes/insertion-removing-steps/Node-append-meta-referrer-and-script-from-fragment.html", tests)

    def test_server_ports(self):
        """Every port of wptserve answers once start_server returned, and a reserved port is refused
        to others but not to wptserve (task 84e8f)."""
        ports = json.loads((self.work / "wptserve.json").read_text())["ports"]
        for port in sum(ports.values(), []):
            self.assertTrue(wpt_run.accepts(port), (port, ports))
        reserved = wpt_run.reserve_ports(1)[0]
        with reserved, socket.socket() as other, socket.socket() as server:
            with self.assertRaises(OSError):
                other.bind(reserved.getsockname())
            server.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)   # as wptserve's
            server.bind(reserved.getsockname())
            server.listen()
            self.assertTrue(wpt_run.accepts(reserved.getsockname()[1]))

    def test_unreachable_page_names_the_cause(self):
        """A page that cannot be fetched has the reason in its message, also when the same page ran
        before and left its log (task 84e8f)."""
        url = "/dom/nodes/Document-URL.html"
        self.assertEqual(self.run_test(url)["status"], "OK")
        with wpt_run.reserve_ports(1)[0] as closed:
            port = closed.getsockname()[1]
            r = wpt_run.run_one(url, (port, port), self.work)
        self.assertEqual(r["status"], "CRASH", r)
        self.assertIn("Connection refused", r["message"], r)

    def test_python_handler(self):
        """/common/redirect.py (wptserve's Python handler) redirects, so document.URL is the target."""
        r = self.run_test("/dom/nodes/Document-URL.html")
        self.assertEqual((r["status"], len(passed(r))), ("OK", 1), r)

    def test_python_handler_headers(self):
        """support/contenttype_setter.py answers with the Content-Type it is asked for."""
        r = self.run_test("/dom/nodes/Document-contentType/contentType/contenttype_mimeheader_01.html")
        self.assertEqual((r["status"], len(passed(r))), ("OK", 1), r)

    def test_names_with_line_separators(self):
        """A test's name can hold U+0085, U+2028 or U+2029, which the result line keeps as they are:
        only a line feed ends that line (task 9360bb22)."""
        r = self.run_test("/mrt-tests/line-separator-names.html")
        self.assertEqual((r["status"], len(r["subtests"])), ("OK", 8), r)
        for separator in "\x85\u2028\u2029":
            self.assertIn(f"a{separator}b", passed(r), r)

    def test_dedicated_worker_variant(self):
        r = self.run_test("/dom/abort/AbortSignal.any.worker.html")
        self.assertEqual((r["status"], len(passed(r))), ("OK", 2), r)

    def test_second_origin_frames(self):
        """get-host-info's cross-origin frames (www1, the second port) load and run."""
        r = self.run_test("/dom/nodes/moveBefore/iframe-document-preserve.window.html")
        self.assertEqual(r["status"], "OK", r)
        cross = {n for n in (s["name"] for s in r["subtests"]) if "cross-origin" in n}
        self.assertEqual(len(cross), 4, r)
        self.assertLessEqual(cross, passed(r), r)

    def test_long_test_reports(self):
        """A test the manifest marks long gets past testharness.js's 60 s timeout (--timer-limit),
        so it ends as TIMEOUT with its subtests rather than with no result."""
        r = wpt_run.run_one("/dom/events/Event-dispatch-on-disabled-elements.html", self.port, self.work, "long")
        self.assertIn(r["status"], ("OK", "TIMEOUT"), r)
        self.assertGreaterEqual(len(passed(r)), 6, r)

    # The runtime's WebDriver input (bridge.js __mrtTestDriver, TESTDRIVER=1)
    def test_driver_click(self):
        """test_driver.click: pointerdown, mousedown, pointerup, mouseup and a trusted click."""
        r = self.run_test("/dom/events/Event-dispatch-redispatch.html")
        self.assertEqual((r["status"], len(passed(r))), ("OK", 4), r)

    def test_driver_focus_and_pointer(self):
        for url in ("/dom/events/focus-event-document-move.html", "/dom/events/pointer-event-document-move.html",
                    "/dom/events/no-focus-events-at-clicking-editable-content-in-link.html"):
            r = self.run_test(url)
            self.assertEqual(r["status"], "OK", r)
            self.assertEqual(len(passed(r)), len(r["subtests"]), r)

    def test_driver_wheel_and_touch_cancelability(self):
        """A wheel or touch event with only passive listeners on its path is not cancelable."""
        base = "/dom/events/non-cancelable-when-passive/"
        for name in ("passive-wheel-event-listener-on-div", "non-passive-wheel-event-listener-on-div",
                     "passive-touchstart-event-listener-on-div", "non-passive-touchmove-event-listener-on-body"):
            r = self.run_test(base + name + ".html")
            self.assertEqual((r["status"], len(passed(r))), ("OK", 1), (name, r))

    def test_driver_slotted(self):
        """The driver's pointer, press and wheel at a slotted element go up the flat tree, through the
        slot in an open and in a closed shadow root (B500, task 8c6f2)."""
        r = self.run_test("/mrt-tests/driver-slotted.html")
        self.assertEqual((r["status"], len(passed(r))), ("OK", 2), r)

    def test_driver_submits_forms(self):
        """The driver's click on a submit, image or reset button and its Enter in a field submit or
        reset the form, once (B520, task 076b7)."""
        for url, count in (("/mrt-tests/driver-submit.html", 9), ("/xhr/formdata/submitter-coordinate-value.html", None)):
            r = self.run_test(url)
            self.assertEqual((r["status"], len(passed(r))), ("OK", count or len(r["subtests"])), r)
            self.assertTrue(r["subtests"], r)

    def test_driver_keys(self):
        """The driver's Enter fires the change of what it typed before the form is submitted, and its
        Enter and Space click the focused button, box, summary or link (B568, task c4221c7f)."""
        for url, count in (("/mrt-tests/driver-keys.html", 13), ("/uievents/interface/keyboard-click-event.html", 4),
                           ("/html/semantics/forms/the-button-element/button-activate-keyup-prevented.html", 1),
                           ("/html/semantics/interactive-elements/the-details-element/details-keyboard-activation.html", 1)):
            r = self.run_test(url)
            self.assertEqual((r["status"], len(passed(r)), len(r["subtests"])), ("OK", count, count), r)

    def test_https(self):
        """An .https. file loads over https with wptserve's own certificate (API_CA)."""
        r = self.run_test("/dom/nodes/Document-createEvent.https.html")
        self.assertEqual(r["status"], "OK", r)
        self.assertGreaterEqual(len(passed(r)), 261, r)

    def test_cross_origin_listener_equivalent(self):
        """bench/wpt/tests' equivalent of EventListener-addEventListener.sub.window.js (www1)."""
        r = self.run_test("/mrt-tests/EventListener-addEventListener-cross-origin-window.sub.html")
        self.assertEqual((r["status"], len(passed(r))), ("OK", 1), r)

    def test_document_domain(self):
        """bench/wpt/tests' check of document.domain (B300, task ef984): the setter's refusals, and a
        www1 frame reachable, also through a WindowProxy taken before, once both documents set it."""
        r = self.run_test("/mrt-tests/document-domain.sub.html")
        self.assertEqual((r["status"], len(passed(r))), ("OK", 2), r)

    def test_final_dom_fixes(self):
        """bench/wpt/tests' regression of 3ac91's final fixes: adoptNode of a template's contents,
        default-passive mousewheel, [[Set]] through a collection prototype, relatedTarget retargeted
        against non-node targets (0/4 on runtime 6261f5c); and 3bf98's two dispatch cases where the
        runtime follows the DOM text and relatedTarget.window.html does not (no path when the
        retargeted relatedTarget is the target; targets kept for the activation behavior)."""
        r = self.run_test("/mrt-tests/dom-final-fixes.html")
        self.assertEqual((r["status"], len(passed(r))), ("OK", 6), r)

    def test_activation_behavior(self):
        """bench/wpt/tests' regression of e57f4: one activation target per click (a label with a control
        or a button inside a submit button or a link activates nothing around it), form reset, a
        summary's toggle and its ToggleEvent, submit and reset stopping at an ancestor form (0/4 on
        runtime 91bc694). And of B644: a label with no control to click leaves the click to those."""
        r = self.run_test("/mrt-tests/activation-behavior.html")
        self.assertEqual((r["status"], len(passed(r))), ("OK", 5), r)

    def test_frame_goes_back_to_a_data_document(self):
        """bench/wpt/tests' check of a frame that goes from a data: document to another one and back
        (GAPS B673). Not measured: Firefox 162's content process crashed there."""
        r = self.run_test("/mrt-tests/frame-data-history.html")
        self.assertEqual((r["status"], len(passed(r))), ("OK", 1), r)

    def test_document_write_parser(self):
        """bench/wpt/tests' regression of B54 (1a22b): document.write parsed as it is written. During
        the load a write goes at the parser's place and its scripts run before write returns;
        open() inside a parser-run script is a no-op; a script-created parser's nodes are there
        before close(); document.open keeps no-quirks mode; write(null) writes "null" (ERROR on
        runtime b570334: the write during the load replaced the document)."""
        r = self.run_test("/mrt-tests/document-write-parser.html")
        self.assertEqual((r["status"], len(passed(r))), ("OK", 5), r)

    def test_event_listener_realm(self):
        """bench/wpt/tests' regression of 284bb: window.event is set on the window of the listener's
        or handler's function realm (not the adding script's window, nor the target's), and a
        listener's throw is reported in its realm with each window's event restored (0/3 on runtime
        563fb28)."""
        r = self.run_test("/mrt-tests/event-listener-realm.html")
        self.assertEqual((r["status"], len(passed(r))), ("OK", 3), r)

    def test_sequence_conversion_glue(self):
        """bench/wpt/tests' regression of bbf02: abort steps run with the page's array iterator and
        next replaced; setLineDash and URLSearchParams convert sequences as Web IDL does (@@iterator
        and next read once, CreateDataProperty past a getter-only Array.prototype index, pairs of
        exactly two, records and primitives) (1/4 on runtime 69fff6c)."""
        r = self.run_test("/mrt-tests/sequence-conversion-glue.html")
        self.assertEqual((r["status"], len(passed(r))), ("OK", 4), r)

    def test_beforeunload_coercion_event(self):
        """bench/wpt/tests' equivalent of event-global-is-still-set-when-coercing-beforeunload-result.html
        (task 3ac91): window.event while a beforeunload handler's result is converted, without navigation."""
        r = self.run_test("/mrt-tests/beforeunload-coercion-event.html")
        self.assertEqual((r["status"], len(passed(r))), ("OK", 2), r)

    def test_cloned_script_already_started(self):
        """bench/wpt/tests' check of HTML's script cloning steps (task 3ac91): copies of started scripts
        made by cloneNode, importNode and Range.cloneContents, and a frame rebuilt from a copy of its
        own tree, do not run (0/2 before the arena's EL_SCRIPT_STARTED; the cause of
        Range-surroundContents.html's intermittent 14,0 failure)."""
        r = self.run_test("/mrt-tests/cloned-script-already-started.html")
        self.assertEqual((r["status"], len(passed(r))), ("OK", 2), r)

    def test_driver_send_keys(self):
        """test_driver.send_keys types into a number input (an HTML file, used here for the executor)."""
        r = self.run_test("/html/semantics/forms/the-input-element/maxlength-number.html")
        self.assertEqual((r["status"], len(passed(r))), ("OK", 1), r)


if __name__ == "__main__":
    unittest.main()
