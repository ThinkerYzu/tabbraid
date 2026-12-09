"""The standalone viewer's opt-in scripted frame policy (task 85de4, docs/viewer.md).

A launch passes an operator's policy script (tools/view.py --frame-policy-script FILE,
VIEWER_FRAME_POLICY_SCRIPT); without one nothing changes. The file is a classic JavaScript script
that defines a function `decide(facts)`. The runtime runs it in a global of its own with only the
ECMAScript builtins, within a time budget (mrt-js/glue/mrt_js.cpp __mrtFramePolicy, bridge.js
setUpFramePolicyScript). Here the driver only checks that the file is UTF-8 text of a bounded size;
the runtime compiles it, and a script that does not compile or define decide is reported in the
runtime's log as `frame-policy script-off` and left out (the built-in policy decides).
"""
import os

MAX_BYTES = 64 * 1024


def load(path):
    """{"source", "name"} for the policy script at `path`: its text and file name, as the runtime
    gets them (env.framePolicyScript, env.framePolicyName). ValueError names the file and the problem."""
    try:
        with open(path, "rb") as f:
            data = f.read(MAX_BYTES + 1)
    except OSError as e:
        raise ValueError(f"{path}: {e.strerror}") from None
    if len(data) > MAX_BYTES:
        raise ValueError(f"{path}: larger than {MAX_BYTES} bytes")
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError as e:
        raise ValueError(f"{path}: not UTF-8 ({e.reason} at byte {e.start})") from None
    if not text.strip():
        raise ValueError(f"{path}: empty")
    return {"source": text, "name": os.path.basename(str(path))}
