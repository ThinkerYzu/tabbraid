# Heap image experiment (task ecc1f)

An opt-in experiment: a checkpoint saves the page's plain objects and dense arrays as the words of their
SpiderMonkey cells, and a restore in a fresh process allocates raw tenured cells and copies the words in,
instead of creating each object and defining its properties. Their string values (task 520ac) are
imaged as characters and made again on restore: atoms by atomizing in the page's zone, other strings
as new tenured strings. Since task 72925 the loader places every cell in one contiguous range on Linux:
one chunk-aligned mapping of whole GC chunks, handed to the page's zone chunk by chunk, whose arenas
come from the GC's own arena allocation and go on the zone's arena lists, so the GC counts, sweeps,
compacts and frees them as any other. Since task c268c (engine format 4) an object reference in the
image is its target's offset in that range: writer and loader compute the same layout from how many
cells each alloc kind has, the loader refuses any offset that is not the start of a cell it places,
and a reference is restored as the range's start plus its offset (the free-list loader maps the
offset back to the cell). It needs an engine built with `heap-image.patch`; the default engine and
image format are unchanged.

| File | What it is |
|---|---|
| `heap-image.patch` | The engine patch: `js/experimental/HeapImage.h` (`JS::HeapImage::Write`, `Read`, `RelocatingGC`), `vm/HeapImage.cpp`, shell testing functions |
| `mozconfig-heap`, `mozconfig-heap-debug` | The optimized engine realsite links, and a debug engine with GC zeal for the checks |
| `build-engine.sh SRC` | Applies the patch to a Firefox checkout at the engine pin and builds both |
| `shell_test.js`, `run-checks.sh SRC` | The engine checks: cross-process restore (strings of every form included), mutation, minor and relocating GC, a full GC that collects atoms, zeal modes 4, 5, 7, 10, 11, 14 and 15, one-byte refusals, object offsets that name no cell, allocation failures; each read on both loaders, the contiguous one checked for every cell in its range at the offset the writer gave it |
| `format3-small.bin` | A 35-cell image of format 3 (the engine before c268c), which the checks expect refused by its version |

Build realsite against the experiment's engine (its own target directory keeps the default build apart):

```sh
export MRT_ENGINE_SOURCE=1 MRT_JS_OBJDIR=SRC/obj-js-heap CARGO_TARGET_DIR=/some/other/target
(cd mrt-js && cargo build --release --locked --bin realsite)
```

build.rs finds `js/experimental/HeapImage.h` and compiles the glue with it. A save uses the heap image only
with `MRT_HEAP_IMAGE=1`; a restore reads one whenever the image has it, into the contiguous range unless
`MRT_HEAP_IMAGE_LOADER=indexed` selects the loader before it (each cell from the zone's free lists).
The restore reports the range as `restore_heap_contiguous`, `_register` (ms), `_chunks`, `_arenas` and `_range_start` (its address, 0 on the free lists). `bench/checkpoint_pages.py` runs
the pages with `REALSITE_BIN` pointing at that realsite.
