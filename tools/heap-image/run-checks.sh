#!/bin/sh
# (task ecc1f) The heap image experiment's engine checks (shell_test.js) on the two engines
# build-engine.sh made: a fixture written in one process and restored in fresh ones, under each GC
# zeal mode on the debug engine, the one-byte refusals, the allocation-failure paths (oomTest), and
# synthetic-js's 100,000 records on the optimized engine.
#
#   tools/heap-image/run-checks.sh /path/to/firefox-checkout
set -eu
here=$(cd "$(dirname "$0")" && pwd)
debug="$1/obj-js-heap-debug/dist/bin/js"
opt="$1/obj-js-heap/dist/bin/js"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/small" "$work/large" "$work/oom"
"$debug" "$here/shell_test.js" write "$work/small" 1000
for zeal in 0 4 5 7 10 11 14 15; do
  "$debug" "$here/shell_test.js" read "$work/small" "$zeal"
done
"$debug" "$here/shell_test.js" refuse "$work/small"
"$debug" "$here/shell_test.js" write "$work/oom" 10
"$debug" -e "const b = os.file.readFile('$work/oom/image.bin', 'binary'); let runs = 0;
  oomTest(() => { runs++; heapImageRead(b); }); gc(); relocatingGC(); print('OOM ok runs=' + runs);"
"$opt" "$here/shell_test.js" write "$work/large" 100000
"$opt" "$here/shell_test.js" read "$work/large"
"$opt" "$here/shell_test.js" read "$work/large"
echo "heap image engine checks passed"
