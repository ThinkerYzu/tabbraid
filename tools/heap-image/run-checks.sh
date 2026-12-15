#!/bin/sh
# (task ecc1f) The heap image experiment's engine checks (shell_test.js) on the two engines
# build-engine.sh made: a fixture written in one process and restored in fresh ones, under each GC
# zeal mode on the debug engine, the one-byte refusals, the allocation-failure paths (oomTest), and
# synthetic-js's 100,000 records on the optimized engine. (task 72925) Each read check runs on both
# loaders: cells in one mapped range (contiguous, the default) and cells from the free lists (indexed).
# (task c268c) The refusals include object offsets that name no cell and an image of format 3.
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
for loader in contiguous indexed; do
  for zeal in 0 4 5 7 10 11 14 15; do
    "$debug" "$here/shell_test.js" read "$work/small" "$zeal" "$loader"
  done
done
"$debug" "$here/shell_test.js" refuse "$work/small" "$here/format3-small.bin"
"$debug" "$here/shell_test.js" write "$work/oom" 10
for contiguous in true false; do
  "$debug" -e "const b = os.file.readFile('$work/oom/image.bin', 'binary'); let runs = 0;
    oomTest(() => { runs++; heapImageRead(b, { contiguous: $contiguous }); }); gc(); relocatingGC();
    print('OOM ok contiguous=$contiguous runs=' + runs);"
done
"$opt" "$here/shell_test.js" write "$work/large" 100000
"$opt" "$here/shell_test.js" read "$work/large"
"$opt" "$here/shell_test.js" read "$work/large"
"$opt" "$here/shell_test.js" read "$work/large" 0 indexed
echo "heap image engine checks passed"
