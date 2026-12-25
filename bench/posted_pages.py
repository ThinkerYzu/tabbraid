"""Answers for the pages bridge-cases/controls-restore-posted*, which say how they were asked for.

Used by test_runtime_control.py's server and by the project's tools/controls-restore-firefox.py, so
that both browsers get the same answers (GAPS B526)."""
import html
from pathlib import Path


class PostedPages:
    """A mixin for an http.server.SimpleHTTPRequestHandler. In a page whose name has "posted",
    @REQUEST@ becomes GET, or POST with how many requests its URL has had and the body sent.

    The count tells a kept answer from one the server gave again. A GET has none: Firefox may take it
    from its HTTP cache, which TabBraid does not have. The query chooses the answer's
    headers: nostore, nocache; see303 and keep307 redirect to the same page; status404 and the like
    answer with that status."""

    counts = None       # {(port, path): requests}, given by the subclass

    def posted_page(self):
        """Answers the request if it is for such a page; whether it was."""
        path, _, query = self.path.partition("?")
        if "posted" not in path or not path.endswith(".html"):
            return False
        body = self.rfile.read(int(self.headers.get("Content-Length") or 0)).decode("utf-8", "replace")
        for word, status in (("see303", 303), ("keep307", 307)):
            if word in query:
                self.send_response(status)
                self.send_header("Location", path + "?" + query.replace(word, "after" + word[-3:]))
                self.send_header("Content-Length", "0")
                self.end_headers()
                return True
        key = self.server.server_port, self.path
        self.counts[key] = self.counts.get(key, 0) + 1
        if "multipart" in (self.headers.get("Content-Type") or ""):
            body = "multipart " + body.split("\r\n\r\n", 1)[-1].split("\r\n", 1)[0]
        text = (Path(self.directory) / path.lstrip("/")).read_text()
        data = text.replace("@REQUEST@", html.escape(f"POST {self.counts[key]} {body}" if self.command == "POST" else "GET")).encode()
        self.send_response(int(query[6:]) if query.startswith("status") else 200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        if "nocache" in query:
            self.send_header("Cache-Control", "no-cache")
        self.end_headers()      # (nostore: the servers' own end_headers)
        self.wfile.write(data)
        return True
