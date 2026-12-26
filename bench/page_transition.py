"""The server's side of http-viewer/page-transition.html: serves the page and keeps what its cases log.

Used by test_http_viewer.py and by the tool that records Firefox's log (page-transition.firefox.txt).
"""
import json
import re
import threading
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

PATH = "/page-transition"
PAGE = Path(__file__).resolve().parent / "http-viewer" / "page-transition.html"


class Log:
    def __init__(self):
        self.lock = threading.Lock()
        self.pages = {}                 # case -> {when a page of it was made: its lines}
        self.done = threading.Event()   # the page came to the end of its list

    def cases(self):
        """The names of all cases, in the page's order."""
        table = PAGE.read_text().split("const CASES = {", 1)[1].split("\n};", 1)[0]
        return re.findall(r'^  "([a-z-]+)":', table, re.M)

    def answer(self, path, body):
        """The answer to a request, (status, headers, body), or None when it is not for this page."""
        url = urlsplit(path)
        html = {"Content-Type": "text/html; charset=utf-8"}
        if url.path == PATH:
            return 200, html, PAGE.read_bytes()
        if url.path == PATH + "/redirect":
            return 302, {**html, "Location": parse_qs(url.query)["to"][0]}, b""
        if url.path == PATH + "/report":
            case, made, lines = json.loads(body)
            with self.lock:
                self.pages.setdefault(case, {}).setdefault(made, []).extend(lines)
            if not case:
                self.done.set()
            return 200, {**html, "Access-Control-Allow-Origin": "*"}, b""
        return None

    def text(self, cases):
        """The log: each case's name, then its pages' lines, the pages in the order they were made."""
        out = []
        with self.lock:
            for case in cases:
                out.append(f"== {case}\n")
                for _, lines in sorted(self.pages.get(case, {}).items()):
                    out += [f"  {line}\n" for line in lines]
        return "".join(out)
