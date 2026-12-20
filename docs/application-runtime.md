# Headless application scripts on Linux

Build with `python3 tools/build.py`. Run `python3 tools/test_application.py` from the repository root to exercise the runtime against a local host and check the browser globals.

A trusted host creates a connected Unix stream socket pair. Launch
`tabbraid --application-runtime --host-rpc-fd N` with only the child end
passed above fd 2. Close that end in the parent and close both ends on
launch failure. The launcher execs the isolated Python supervisor once.
It marks the socket close-on-exec and never opens a profile or listener.
Each execution uses a disposable native `application` binary connected
by private pipes. Linux terminates it if the supervisor dies.

Exchange UTF-8 JSON-RPC 2.0 objects prefixed by a four-byte big-endian
length. Use increasing `host-1`, `host-2` request IDs. Start with
`runtime.hello` and parameters `{"version":1,"limits":...}` using all
keys in `tools/application.py`'s `CAP`. Use the returned limits.
The supervisor requires at least 512 frame bytes, 1024 queue bytes,
4 MiB of heap and depth three. Reconnect before 65,536 executions.

Send `runtime.run` with a unique string `execution`, `timeoutMs`, JSON
`args`, synchronous factory expression `sdk` and async function expression
`source`. For example, use `h => h` and
`async (args, h) => await h.call("read", args)`. While waiting, respond
to `host.call` requests by their `js-` IDs. The supervisor supplies the
execution ID. Authorize every method and parameter in the host, including
all browser access. A successful run returns the summary directly.
Outstanding calls at settlement drain within the deadline and fail the run.
Revoke access before issuing `runtime.cancel` with the execution ID.
Expect a separate acknowledgement and terminal reply. Reap a stuck
supervisor after one second of grace. Never replay uncertain writes.

The JS heap bounds live Promise jobs. A process deadline covers compilation,
job draining and teardown. The supervisor samples worker RSS and retires
workers above 384 MiB. Sampling can miss peaks. The runtime trusts the
native engine and bindings. It provides neither an OS memory ceiling nor
containment of a native engine compromise.
