"""The standalone viewer's opt-in ad frame rules (DESIGN "Frame lazy-loading policy", task ded77).

A launch passes a reviewed rule file (tools/view.py --frame-ad-rules FILE, VIEWER_FRAME_AD_RULES);
without one the pilot is off. The file is JSON:

    {"rules": [{"id": "doubleclick", "host": "doubleclick.net"},
               {"id": "example-ads", "host": "example.com", "path": "/ads/"}]}

`host` is a bare lowercase host name; it matches that host and its subdomains on a label boundary
(`doubleclick.net` matches `ad.doubleclick.net`, not `notdoubleclick.net`). `path`, optional,
starts with "/" and is a prefix of the URL's path. The runtime applies a rule only to an HTTP(S)
frame destination of another site than its embedder's (bridge.js frameAdRule).
"""
import json
import re

MAX_RULES = 256
_ID = re.compile(r"[A-Za-z0-9][A-Za-z0-9._-]{0,63}")
_LABEL = re.compile(r"[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?")


def _host(value):
    """`value` if it is a host name as a rule takes it, else None: lowercase labels, no scheme,
    port, path, wildcard or trailing dot; an IPv4 address is a host too."""
    if not isinstance(value, str) or not 1 <= len(value) <= 253:
        return None
    labels = value.split(".")
    return value if all(_LABEL.fullmatch(label) for label in labels) else None


def parse(text):
    """The rules in a rule file's text, as the runtime gets them (env.frameAdRules): a list of
    {"id", "host", "path"} with path None when absent. Raises ValueError naming what is wrong."""
    try:
        data = json.loads(text)
    except ValueError as e:
        raise ValueError(f"not JSON: {e}") from None
    if not isinstance(data, dict) or set(data) != {"rules"} or not isinstance(data["rules"], list):
        raise ValueError('the file must be an object with one key, "rules", a list')
    if not 1 <= len(data["rules"]) <= MAX_RULES:
        raise ValueError(f"between 1 and {MAX_RULES} rules are allowed")
    rules, ids = [], set()
    for n, rule in enumerate(data["rules"]):
        where = f"rule {n}"
        if not isinstance(rule, dict) or not {"id", "host"} <= set(rule) <= {"id", "host", "path"}:
            raise ValueError(f'{where}: needs "id" and "host", and may have only "path" besides')
        if not isinstance(rule["id"], str) or not _ID.fullmatch(rule["id"]) or rule["id"] in ids:
            raise ValueError(f"{where}: id must be a unique name of letters, digits, '.', '_' or '-'")
        ids.add(rule["id"])
        if _host(rule["host"]) is None:
            raise ValueError(f"{where} ({rule['id']}): host must be a bare lowercase host name "
                             "(no scheme, port, path or wildcard)")
        path = rule.get("path")
        if path is not None and (not isinstance(path, str) or not path.startswith("/") or len(path) > 1024
                                 or any(c in path for c in "?#") or any(c.isspace() for c in path)):
            raise ValueError(f"{where} ({rule['id']}): path must start with / and have no query, "
                             "fragment or spaces")
        rules.append({"id": rule["id"], "host": rule["host"], "path": path})
    return rules


def load(path):
    """The rules of the rule file at `path` (parse); ValueError names the file and the problem."""
    try:
        with open(path, encoding="utf-8") as f:
            text = f.read()
    except OSError as e:
        raise ValueError(f"{path}: {e.strerror}") from None
    try:
        return parse(text)
    except ValueError as e:
        raise ValueError(f"{path}: {e}") from None
