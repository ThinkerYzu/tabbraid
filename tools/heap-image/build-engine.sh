#!/bin/sh
# (task ecc1f) Build the heap image experiment's two engines from a Firefox checkout at the engine pin
# (docs/build.md): the patch applied, then an optimized objdir (obj-js-heap, for realsite) and a debug
# one with GC zeal (obj-js-heap-debug, for shell_test.js's GC checks).
#
#   tools/heap-image/build-engine.sh /path/to/firefox-checkout
#
# Use a separate checkout or git worktree: the patch is never part of the default engine. Set RUSTC
# and CARGO to a toolchain the tree's configure accepts if the default one is refused. If the
# sysroot's glibc predates sys/single_threaded.h and the compile stops on it, remove
# dist/system_wrappers/sys/single_threaded.h from the objdir and run the script again.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
src=$(cd "$1" && pwd)
if git -C "$src" apply --check "$here/heap-image.patch" 2>/dev/null; then
  git -C "$src" apply "$here/heap-image.patch"
elif ! git -C "$src" apply --reverse --check "$here/heap-image.patch" 2>/dev/null; then
  echo "heap-image.patch neither applies nor is applied in $src" >&2
  exit 1
fi
for config in mozconfig-heap mozconfig-heap-debug; do
  (cd "$src" && MOZCONFIG="$here/$config" ./mach build)
done
echo "engines: $src/obj-js-heap (realsite: MRT_ENGINE_SOURCE=1 MRT_JS_OBJDIR=$src/obj-js-heap) and $src/obj-js-heap-debug"
