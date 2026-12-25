"""The bytes of the files in a page's file inputs, kept while the page is left, for a Back or a reload.

A runtime sends them when its document is left (bridge.js keepFiles) and the document's states have
only the id. The runtime that loads the document again reads them with it (keptFiles). Gecko keeps such
files in the session history entry (HTMLInputElement::SaveState).

Each set of files is one file in a folder of this run, which only the user can read. The least recently
used go first when there are too many. A runtime is untrusted: an id is random, and counts only for the
origin that made it.
"""
import base64, contextlib, os, secrets, shutil, threading

MAX_SET_BYTES = 64 * 1024 * 1024        # as a choice in the viewer (http_viewer.py MAX_CHOICE_BYTES)
MAX_BYTES = 4 * MAX_SET_BYTES
MAX_SETS = 256
READ_BYTES = 3 * 0x55555


class KeptFiles:
    def __init__(self, folder):
        self.folder = os.path.abspath(folder)
        self.lock = threading.Lock()
        self.sets = {}          # id -> {origin, size, at: bytes written, whole}, the last used at the end
        self.clear()

    def clear(self):
        with self.lock:
            self.sets.clear()
            shutil.rmtree(self.folder, ignore_errors=True)

    def path(self, ident):
        return os.path.join(self.folder, ident)

    def _drop(self, ident):
        del self.sets[ident]
        with contextlib.suppress(FileNotFoundError):
            os.unlink(self.path(ident))

    def handle(self, origin, req):
        """A runtime's `keptFiles` request for a window of `origin`:

        start {size}: the id for that many bytes, or null when they are too many
        write {id, bytes}: the next bytes, as base64
        end {id}: whether all of them came; without it the set is not kept
        has {id}: whether it is kept
        read {id, at}: the bytes from there, as base64, as many as one reply carries"""
        call, ident = req.get("call"), req.get("id")
        with self.lock:
            if call == "start":
                return {"ok": self._start(origin, req.get("size"))}
            held = self.sets.get(ident) if isinstance(ident, str) else None
            if held is None or held["origin"] != origin or held["whole"] == (call in ("write", "end")):
                return {"ok": False} if call in ("has", "end") else {"err": "these files are not kept"}
            if call == "write":
                data = base64.b64decode(req.get("bytes") or "", validate=True)
                if held["at"] + len(data) > held["size"]:
                    self._drop(ident)
                    return {"err": "more bytes than announced"}
                with open(self.path(ident), "ab") as f:
                    f.write(data)
                held["at"] += len(data)
                return {"ok": None}
            if call == "end":
                if held["at"] != held["size"]:
                    self._drop(ident)
                    return {"ok": False}
                held["whole"] = True
                return {"ok": True}
            if call == "has":
                self.sets[ident] = self.sets.pop(ident)
                return {"ok": True}
            if call == "read":
                at = req.get("at")
                if type(at) is not int or at < 0:
                    return {"err": "invalid offset"}
                with open(self.path(ident), "rb") as f:
                    f.seek(at)
                    return {"ok": base64.b64encode(f.read(READ_BYTES)).decode()}
            return {"err": "invalid call"}

    def _start(self, origin, size):
        if type(size) is not int or not 0 <= size <= MAX_SET_BYTES:
            return None
        while self.sets and (len(self.sets) >= MAX_SETS or sum(s["size"] for s in self.sets.values()) + size > MAX_BYTES):
            self._drop(next(iter(self.sets)))
        os.makedirs(self.folder, mode=0o700, exist_ok=True)
        ident = secrets.token_hex(16)
        os.close(os.open(self.path(ident), os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600))
        self.sets[ident] = {"origin": origin, "size": size, "at": 0, "whole": False}
        return ident
