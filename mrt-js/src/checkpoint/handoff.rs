//! (task 6284c) A binary image's validated graph handed to restore.js without JSON.
//!
//! A JSON image's graph reaches the page realm as the loader's JSON (`slots::loader_json`), which
//! `JS_ParseJSON` reads back: the graph is written out and parsed again, and every shaped object's
//! values and every array's elements become a JS list that restore.js reads once and drops.
//!
//! For a binary image the loader turns the validated [`Graph`] into a [`Tape`] once the checks are
//! done, and drops the slots there, as the JSON path drops them after writing its JSON: from then on
//! the graph takes about the image's own size, not a `Value` tree's. The tape is a list of the glue's
//! value builder operations (`mrt_js_graph_*`) in post order: a primitive or a key pushes a value,
//! an array or an object of n takes the n values (or key and value pairs) on top. [`build`] replays
//! it in the page realm: every value JSON.parse would have made of the loader's JSON, with no text in
//! between and nothing parsed.
//!
//! A record held as slots (a shaped object, or a record with an array's elements) is made without
//! its values: its other keys and `held`, true for a shaped object's values, false for elements.
//! Its values go to a second list of operations, found by record through `offsets`. Restore.js's
//! second pass calls `checkpointNatives.fill`, which calls back into [`mrt_checkpoint_fill`] here:
//! the values are defined on the record's cell one by one, with no JS list of them. They are those
//! restore.js's `defineData` defines from the loader's JSON: a bare number, string or boolean as
//! itself, `-0`, `NaN` and the infinities as numbers, `undefined` and `null`, a record or unique
//! symbol reference as that record's cell; any other tagged value is made as its tagged form and
//! decoded by restore.js's `value`.

use super::slots::{Graph, Prim, Slot};
use crate::MrtJs;
use serde_json::Value;
use std::cell::Cell;
use std::ffi::c_char;

// The glue's value kinds (mrt_js.h MRT_GRAPH_*), each also the tape operation that pushes one.
const UNDEFINED: u8 = 0;
const NULL: u8 = 1;
const FALSE: u8 = 2;
const TRUE: u8 = 3;
const NUMBER: u8 = 4;
const STRING: u8 = 5;
const ATOM: u8 = 6;
const REF: u8 = 8;
const TAGGED: u8 = 9;
/// Tape operation, var n: an array of the n values on top.
const OP_ARRAY: u8 = 20;
/// Tape operation, var n: an object of the n key and value pairs on top.
const OP_OBJECT: u8 = 21;

unsafe extern "C" {
    fn mrt_js_graph_begin(js: *mut MrtJs) -> i32;
    fn mrt_js_graph_push(js: *mut MrtJs, kind: i32, number: f64, text: *const c_char, len: usize);
    fn mrt_js_graph_array(js: *mut MrtJs, n: usize);
    fn mrt_js_graph_object(js: *mut MrtJs, n: usize);
    fn mrt_js_graph_finish(js: *mut MrtJs) -> i32;
    fn mrt_js_graph_end(js: *mut MrtJs);
    fn mrt_js_fill_put(js: *mut MrtJs, index: u32, kind: i32, number: f64, text: *const c_char, len: usize) -> i32;
}

/// Where replayed operations go: the glue's builder, or a test's.
trait Sink {
    fn push(&mut self, kind: u8, number: f64, text: &[u8]);
    fn array(&mut self, n: usize);
    fn object(&mut self, n: usize);
}

/// The glue's value builder on a page's context.
struct Glue(*mut MrtJs);

impl Sink for Glue {
    fn push(&mut self, kind: u8, number: f64, text: &[u8]) {
        unsafe { mrt_js_graph_push(self.0, i32::from(kind), number, text.as_ptr().cast(), text.len()) }
    }
    fn array(&mut self, n: usize) {
        unsafe { mrt_js_graph_array(self.0, n) }
    }
    fn object(&mut self, n: usize) {
        unsafe { mrt_js_graph_object(self.0, n) }
    }
}

/// A validated graph as builder operations (see the module comment).
pub(crate) struct Tape {
    /// the graph object, held records without their values
    graph: Vec<u8>,
    /// per held record: 1 for a shaped object's values or 0 for elements, var count, then the
    /// values (a value operation; REF and a var record id; or TAGGED, var length and the tagged
    /// value's operations)
    held: Vec<u8>,
    /// per record, where its values start in `held`; u32::MAX for a record without
    offsets: Vec<u32>,
}

/// Writes tape operations.
struct Writer<'a>(&'a mut Vec<u8>);

impl Writer<'_> {
    fn var(&mut self, mut v: u64) {
        loop {
            let byte = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                self.0.push(byte);
                return;
            }
            self.0.push(byte | 0x80);
        }
    }

    fn op(&mut self, op: u8) {
        self.0.push(op);
    }

    fn number(&mut self, n: f64) {
        self.op(NUMBER);
        self.0.extend_from_slice(&n.to_le_bytes());
    }

    fn text(&mut self, kind: u8, s: &str) {
        self.op(kind);
        self.var(s.len() as u64);
        self.0.extend_from_slice(s.as_bytes());
    }

    fn list(&mut self, op: u8, n: usize) {
        self.op(op);
        self.var(n as u64);
    }

    /// `v` as JSON.parse makes it of its JSON text (a number as its f64, as serde_json writes it and
    /// JSON.parse reads it back), its strings made as `string`: STRING, or ATOM for the shapes
    /// table, whose names fill uses as property keys for every object of the shape.
    fn value(&mut self, v: &Value, string: u8) {
        match v {
            Value::Null => self.op(NULL),
            Value::Bool(b) => self.op(if *b { TRUE } else { FALSE }),
            Value::Number(n) => self.number(n.as_f64().unwrap_or(f64::NAN)),
            Value::String(s) => self.text(string, s),
            Value::Array(items) => {
                for item in items {
                    self.value(item, string);
                }
                self.list(OP_ARRAY, items.len());
            }
            Value::Object(map) => {
                for (k, item) in map {
                    self.text(ATOM, k);
                    self.value(item, string);
                }
                self.list(OP_OBJECT, map.len());
            }
        }
    }

    /// A held value (see [`Tape::held`]).
    fn prim(&mut self, p: &Prim) {
        match p {
            Prim::Num(b'n', n) => return self.number(n.as_f64().unwrap_or(f64::NAN)),
            Prim::Text(b's', s) => return self.text(STRING, s),
            Prim::Bool(b'b', b) => return self.op(if *b { TRUE } else { FALSE }),
            Prim::Num(b'r' | b'y', n) => {
                if let Some(id) = n.as_u64().filter(|&id| id < u32::MAX as u64) {
                    self.op(REF);
                    return self.var(id);
                }
            }
            Prim::Text(b'n', s) => {
                let special = match &**s {
                    "-0" => Some(-0.0),
                    "NaN" => Some(f64::NAN),
                    "Infinity" => Some(f64::INFINITY),
                    "-Infinity" => Some(f64::NEG_INFINITY),
                    _ => None,
                };
                if let Some(n) = special {
                    return self.number(n);
                }
            }
            Prim::Other(v) => match v.as_array().map(Vec::as_slice) {
                Some([Value::String(t)]) if t == "u" => return self.op(UNDEFINED),
                Some([Value::String(t)]) if t == "z" => return self.op(NULL),
                _ => {}
            },
            _ => {}
        }
        // any other value: its tagged form, for restore.js's `value`, after its operations' length
        let mut ops = Vec::new();
        Writer(&mut ops).value(&p.value(), STRING);
        self.op(TAGGED);
        self.var(ops.len() as u64);
        self.0.extend_from_slice(&ops);
    }

    /// A record in restore.js's form: as written, or for a record held as slots its other keys and
    /// `held`, with its values written to `held` and their place to `offset`.
    fn record(&mut self, slot: &Slot, held: &mut Vec<u8>, offset: &mut u32) {
        let mut hold = |kind: u8, values: &[Prim]| {
            *offset = u32::try_from(held.len()).expect("held values past u32");
            let mut w = Writer(held);
            w.op(kind);
            w.var(values.len() as u64);
            for p in values {
                w.prim(p);
            }
        };
        match slot {
            Slot::Full(v) => self.value(v, STRING),
            // ([`Tape::new`] leaves these out of `records`: in its image form for any other caller)
            Slot::Heap { .. } => self.value(&slot.value(), STRING),
            Slot::Shaped { ty, shape, realm, data } => {
                let mut n = 0;
                for (k, v) in [("type", Some(ty)), ("shape", Some(shape)), ("realm", realm.as_ref())] {
                    if let Some(v) = v {
                        self.text(ATOM, k);
                        self.value(v, STRING);
                        n += 1;
                    }
                }
                self.text(ATOM, "held");
                self.op(TRUE);
                self.list(OP_OBJECT, n + 1);
                hold(1, data);
            }
            Slot::Split { rest, data, elements } => {
                for (k, v) in rest {
                    self.text(ATOM, k);
                    self.value(v, STRING);
                }
                self.text(ATOM, "held");
                self.op(if data.is_some() { TRUE } else { FALSE });
                self.list(OP_OBJECT, rest.len() + 1);
                // (the validator allows data only with a shape, elements only on an array without
                // one: never both)
                match (data, elements) {
                    (Some(values), _) => hold(1, values),
                    (None, Some(values)) => hold(0, values),
                    (None, None) => {}
                }
            }
        }
    }
}

impl Tape {
    /// The tape of validated `graph` (taken, and dropped here): the graph's keys and `records`, as
    /// `slots::loader_json` and JSON.parse would make them, each record held as slots without its
    /// values.
    ///
    /// (task 1d903) A heap image placeholder ([`Slot::Heap`]) is not written: `records` holds the
    /// other records in id order, and `heapRuns` says where the placeholders were, as
    /// `[first record id, first cell, count]` for each run of consecutive ids with consecutive
    /// cells, in id order. restore.js puts the other records back at their ids from the runs. A
    /// graph without placeholders gets no `heapRuns` and is written as before.
    pub(crate) fn new(graph: Graph) -> Tape {
        let records = graph.records.as_deref().unwrap_or(&[]);
        let mut tape = Tape { graph: Vec::new(), held: Vec::new(), offsets: vec![u32::MAX; records.len()] };
        let mut w = Writer(&mut tape.graph);
        let mut n = 0;
        if let Value::Object(rest) = &graph.rest {
            for (k, v) in rest {
                // (the validator refuses a graph with `heapRuns`: only this writes it)
                if k == "records" || k == "heapRuns" {
                    continue;
                }
                w.text(ATOM, k);
                w.value(v, if k == "shapes" { ATOM } else { STRING });
                n += 1;
            }
        }
        let mut runs: Vec<[u32; 3]> = Vec::new();
        w.text(ATOM, "records");
        let mut written = 0;
        for (id, (slot, offset)) in records.iter().zip(tape.offsets.iter_mut()).enumerate() {
            if let Slot::Heap { cell, .. } = slot {
                let id = id as u32;
                match runs.last_mut() {
                    Some([first, first_cell, count]) if *first + *count == id && *first_cell + *count == *cell => *count += 1,
                    _ => runs.push([id, *cell, 1]),
                }
                continue;
            }
            w.record(slot, &mut tape.held, offset);
            written += 1;
        }
        w.list(OP_ARRAY, written);
        if !runs.is_empty() {
            w.text(ATOM, "heapRuns");
            for run in &runs {
                for v in run {
                    w.number(f64::from(*v));
                }
                w.list(OP_ARRAY, 3);
            }
            w.list(OP_ARRAY, runs.len());
            n += 1;
        }
        w.list(OP_OBJECT, n + 1);
        tape.graph.shrink_to_fit();
        tape.held.shrink_to_fit();
        tape
    }
}

/// Reads a tape the loader wrote (so nothing in it is malformed; a short read ends with None).
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn u8(&mut self) -> Option<u8> {
        let b = *self.bytes.get(self.at)?;
        self.at += 1;
        Some(b)
    }

    fn var(&mut self) -> Option<u64> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let b = self.u8()?;
            v |= u64::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return Some(v);
            }
        }
        None
    }

    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let out = self.bytes.get(self.at..self.at.checked_add(n)?)?;
        self.at += n;
        Some(out)
    }

    /// A value operation's payload: its number (a record id for REF), or its text.
    fn payload(&mut self, op: u8) -> Option<(f64, &'a [u8])> {
        match op {
            NUMBER => Some((f64::from_le_bytes(self.take(8)?.try_into().ok()?), &[])),
            STRING | ATOM => {
                let n = self.var()? as usize;
                Some((0.0, self.take(n)?))
            }
            REF => Some((self.var()? as f64, &[])),
            UNDEFINED | NULL | FALSE | TRUE => Some((0.0, &[])),
            _ => None,
        }
    }

    /// Replay one operation on the builder; returns how many values it left on the stack (one) less
    /// how many it took.
    fn replay(&mut self, sink: &mut impl Sink) -> Option<i64> {
        let op = self.u8()?;
        match op {
            OP_ARRAY | OP_OBJECT => {
                let n = self.var()? as usize;
                if op == OP_ARRAY {
                    sink.array(n)
                } else {
                    sink.object(n)
                }
                Some(1 - if op == OP_OBJECT { 2 * n as i64 } else { n as i64 })
            }
            _ => {
                let (number, text) = self.payload(op)?;
                sink.push(op, number, text);
                Some(1)
            }
        }
    }

    /// Replay the operations of one value (a held value's tagged form: their length, then them),
    /// which leave one value more on the stack.
    fn replay_value(&mut self, sink: &mut impl Sink) -> Option<()> {
        let n = self.var()? as usize;
        let mut ops = Reader { bytes: self.take(n)?, at: 0 };
        let mut made = 0;
        while ops.at < ops.bytes.len() {
            made += ops.replay(sink)?;
        }
        (made == 1).then_some(())
    }

    /// Replay a whole list of operations; None if it is cut short.
    fn replay_all(&mut self, sink: &mut impl Sink) -> Option<()> {
        while self.at < self.bytes.len() {
            self.replay(sink)?;
        }
        Some(())
    }
}

/// Make `tape`'s graph in `js`'s page realm as `$mrtGraph`, the object restore.js takes. False if
/// the glue failed to make a value.
pub(crate) fn build(js: *mut MrtJs, tape: &Tape) -> bool {
    unsafe { mrt_js_graph_begin(js) };
    if (Reader { bytes: &tape.graph, at: 0 }).replay_all(&mut Glue(js)).is_none() {
        return false;
    }
    unsafe { mrt_js_graph_finish(js) != 0 }
}

thread_local! {
    /// The tape restore.js is being run over, while [`Filling`] lives.
    static FILLING: Cell<*const Tape> = const { Cell::new(std::ptr::null()) };
}

/// While it lives, `checkpointNatives.fill` reads the held values of the tape it was made with;
/// then the builder's stack is released.
pub(crate) struct Filling(*mut MrtJs);

impl Filling {
    /// `tape` must outlive the value returned.
    pub(crate) fn new(js: *mut MrtJs, tape: &Tape) -> Filling {
        FILLING.with(|f| f.set(tape));
        Filling(js)
    }
}

impl Drop for Filling {
    fn drop(&mut self) {
        FILLING.with(|f| f.set(std::ptr::null()));
        unsafe { mrt_js_graph_end(self.0) };
    }
}

/// `checkpointNatives.fill`'s way back (glue native_checkpoint.h): define record `id`'s held values
/// on the cell it was given, a shaped object's (`data` 1) or an array's elements (`data` 0). 0 when
/// the record holds no such values, or a value could not be defined (the exception pending).
#[unsafe(no_mangle)]
extern "C" fn mrt_checkpoint_fill(js: *mut MrtJs, id: u32, data: i32) -> i32 {
    let tape = FILLING.with(Cell::get);
    if tape.is_null() {
        return 0;
    }
    // SAFETY: set by a Filling, which outlives the script that calls this
    let tape = unsafe { &*tape };
    let Some(&offset) = tape.offsets.get(id as usize).filter(|&&o| o != u32::MAX) else { return 0 };
    let mut r = Reader { bytes: &tape.held, at: offset as usize };
    if r.u8().map(i32::from) != Some(data) {
        return 0;
    }
    let Some(count) = r.var() else { return 0 };
    for i in 0..count {
        let Some(op) = r.u8() else { return 0 };
        let ok = if op == TAGGED {
            r.replay_value(&mut Glue(js)).is_some() && unsafe { mrt_js_fill_put(js, i as u32, i32::from(TAGGED), 0.0, std::ptr::null(), 0) != 0 }
        } else {
            match r.payload(op) {
                Some((number, text)) => unsafe { mrt_js_fill_put(js, i as u32, i32::from(op), number, text.as_ptr().cast(), text.len()) != 0 },
                None => false,
            }
        };
        if !ok {
            return 0;
        }
    }
    1
}

#[cfg(test)]
mod tests {
    //! The tape without the engine: replayed into `Value`s, with each held record's values put back
    //! as restore.js's `defineData` reads them, it must give the loader's JSON of the same graph.
    use super::*;
    use crate::checkpoint::binary;
    use crate::checkpoint::slots::loader_json;

    /// Builds `Value`s; a REF is `["r", id]` and TAGGED leaves the tagged value as it is.
    #[derive(Default)]
    struct Values(Vec<Value>);

    impl Sink for Values {
        fn push(&mut self, kind: u8, number: f64, text: &[u8]) {
            let text = || String::from_utf8(text.to_vec()).unwrap();
            self.0.push(match kind {
                UNDEFINED => serde_json::json!(["u"]),
                NULL => Value::Null,
                FALSE => Value::Bool(false),
                TRUE => Value::Bool(true),
                NUMBER => serde_json::Number::from_f64(number).map(Value::Number).unwrap_or_else(|| {
                    // as restore.js's `value` reads the tagged forms of the special numbers
                    let name = if number.is_nan() { "NaN" } else if number > 0.0 { "Infinity" } else { "-Infinity" };
                    serde_json::json!(["n", name])
                }),
                STRING | ATOM => Value::String(text()),
                REF => serde_json::json!(["r", number as u64]),
                _ => panic!("kind {kind}"),
            })
        }
        fn array(&mut self, n: usize) {
            let items = self.0.split_off(self.0.len() - n);
            self.0.push(Value::Array(items));
        }
        fn object(&mut self, n: usize) {
            let pairs = self.0.split_off(self.0.len() - 2 * n);
            let mut map = serde_json::Map::new();
            for pair in pairs.chunks(2) {
                map.insert(pair[0].as_str().unwrap().to_string(), pair[1].clone());
            }
            self.0.push(Value::Object(map));
        }
    }

    /// A held value as the loader's JSON gives it: bare when restore.js's `value` would make the
    /// same of the bare form.
    fn loader_form(v: &Value) -> Value {
        match v.as_array().map(Vec::as_slice) {
            Some([Value::String(t), Value::Number(n)]) if t == "n" => Value::Number(n.clone()),
            Some([Value::String(t), s @ Value::String(_)]) if t == "s" => s.clone(),
            Some([Value::String(t), b @ Value::Bool(_)]) if t == "b" => b.clone(),
            _ => v.clone(),
        }
    }

    /// The tape of `graph`, replayed, with the held values put back.
    fn replayed(graph: Graph) -> Value {
        let tape = Tape::new(graph);
        let mut out = Values::default();
        (Reader { bytes: &tape.graph, at: 0 }).replay_all(&mut out).unwrap();
        assert_eq!(out.0.len(), 1);
        let mut made = out.0.pop().unwrap();
        for (id, &offset) in tape.offsets.iter().enumerate() {
            let record = &mut made["records"][id];
            if offset == u32::MAX {
                assert!(record.get("held").is_none());
                continue;
            }
            let mut r = Reader { bytes: &tape.held, at: offset as usize };
            let data = r.u8().unwrap() == 1;
            assert_eq!(record["held"], Value::Bool(data));
            let mut values = Vec::new();
            for _ in 0..r.var().unwrap() {
                let op = r.u8().unwrap();
                let mut one = Values::default();
                if op == TAGGED {
                    r.replay_value(&mut one).unwrap();
                } else {
                    let (number, text) = r.payload(op).unwrap();
                    one.push(op, number, text);
                }
                values.push(one.0.pop().unwrap());
            }
            let record = record.as_object_mut().unwrap();
            record.remove("held");
            record.insert(if data { "data" } else { "elements" }.into(), Value::Array(values));
        }
        made
    }

    /// (task 1d903) Heap image placeholders read from a binary image are held without a map and
    /// left out of the tape's records: `heapRuns` says where they were, one run per stretch of
    /// consecutive ids and cells, and the other records keep their order and their held values.
    #[test]
    fn tape_leaves_heap_placeholders_out() {
        let graph = serde_json::json!({
            "shapes": [[["i", ["Object", "prototype"]], true, ["a"]]],
            "heapCells": 5,
            "records": [
                {"type": 1, "shape": 0, "data": [["r", 1]]},
                {"type": 1, "heap": 0},
                {"type": 2, "heap": 1},
                {"type": 9, "description": null},
                {"type": 1, "heap": 3},
                {"type": 1, "heap": 4},
                {"type": 1, "heap": 2},
            ],
        });
        let read: Graph = serde_json::from_value(graph).unwrap();
        let bytes = binary::encode_graph(&read);
        let decoded = binary::decode_graph(&bytes).unwrap();
        let cells: Vec<Option<u32>> = decoded
            .records
            .as_deref()
            .unwrap()
            .iter()
            .map(|slot| match slot {
                Slot::Heap { cell, .. } => Some(*cell),
                _ => None,
            })
            .collect();
        assert_eq!(cells, [None, Some(0), Some(1), None, Some(3), Some(4), Some(2)]);
        // (kind 3 again when written back, and the same form as the map it replaces)
        assert_eq!(binary::encode_graph(&decoded), bytes);
        assert_eq!(decoded.records.as_deref().unwrap()[2].value().into_owned(), serde_json::json!({"type": 2, "heap": 1}));
        let tape = Tape::new(decoded);
        let mut out = Values::default();
        (Reader { bytes: &tape.graph, at: 0 }).replay_all(&mut out).unwrap();
        let made = out.0.pop().unwrap();
        assert_eq!(made["heapRuns"], serde_json::json!([[1.0, 0.0, 2.0], [4.0, 3.0, 2.0], [6.0, 2.0, 1.0]]));
        let records = made["records"].as_array().unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0]["held"], true);
        assert_eq!(records[1], serde_json::json!({"type": 9.0, "description": null}));
        assert_eq!(tape.offsets.len(), 7);
        assert!(tape.offsets[0] != u32::MAX && tape.offsets[1..].iter().all(|&o| o == u32::MAX));
    }

    /// Every value form a shaped object or an array can hold, a JSON-form record, and refs; read
    /// from the graph's JSON and from its binary form.
    #[test]
    fn tape_gives_the_loader_json() {
        let values = serde_json::json!([["u"], ["z"], ["b", true], ["b", false], ["n", 0], ["n", -7], ["n", 4.5], ["n", 18446744073709551615u64],
            ["n", "-0"], ["n", "NaN"], ["n", "Infinity"], ["n", "-Infinity"], ["s", ""], ["s", "é \"q\"\n😀"], ["r", 0], ["y", 3],
            ["N", "123456789012345678901234567890"], ["S", "d800"], ["i", ["Object", "prototype"]], ["Y", "reg"], ["W", "iterator"]]);
        let n = values.as_array().unwrap().len();
        let names: Vec<String> = (0..n).map(|i| format!("k{i}")).collect();
        let graph = serde_json::json!({
            "shapes": [[["i", ["Object", "prototype"]], true, names], [["z"], false, []]],
            "globals": [["x", "d", ["r", 1], 7]],
            "records": [
                {"type": 1, "shape": 0, "data": values},
                {"type": 2, "proto": ["i", ["Array", "prototype"]], "extensible": true, "props": [["length", "d", ["n", n], 1]], "elements": values},
                {"type": 1, "shape": 1, "realm": 1, "data": []},
                {"type": 9, "description": null},
                {"type": 1, "proto": ["z"], "extensible": false, "props": [["__proto__", "d", ["n", 1], 7], ["a", "g", ["r", 0], ["u"], 2]]},
            ],
        });
        let read: Graph = serde_json::from_value(graph.clone()).unwrap();
        let decoded = binary::decode_graph(&binary::encode_graph(&read)).unwrap();
        let mut expected: Value = serde_json::from_slice(&loader_json(&read)).unwrap();
        let mut from_binary = replayed(decoded);
        let mut made = replayed(read);
        // A held value as restore.js's defineData reads each: a tagged number, string or boolean
        // bare; undefined and null tagged or bare; -0 the number; a unique symbol's reference the
        // record's cell, as a record reference is.
        let held = |v: &Value| match v.as_array().map(Vec::as_slice) {
            Some([Value::String(t)]) if t == "z" => Value::Null,
            Some([Value::String(t), Value::String(s)]) if t == "n" && s == "-0" => serde_json::json!(-0.0),
            Some([Value::String(t), id]) if t == "y" => serde_json::json!(["r", id]),
            _ => loader_form(v),
        };
        for graph in [&mut made, &mut from_binary, &mut expected] {
            for record in graph["records"].as_array_mut().unwrap() {
                for key in ["data", "elements"] {
                    if let Some(list) = record.get_mut(key) {
                        *list = Value::Array(list.as_array().unwrap().iter().map(held).collect());
                    }
                }
            }
        }
        // (numbers as JS has them: f64s)
        fn numbers(v: &Value) -> Value {
            match v {
                Value::Number(n) => serde_json::Number::from_f64(n.as_f64().unwrap()).map(Value::Number).unwrap(),
                Value::Array(a) => Value::Array(a.iter().map(numbers).collect()),
                Value::Object(m) => Value::Object(m.iter().map(|(k, v)| (k.clone(), numbers(v))).collect()),
                v => v.clone(),
            }
        }
        assert_eq!(numbers(&made), numbers(&expected));
        assert_eq!(numbers(&from_binary), numbers(&expected));
        // -0 stays -0
        assert!(made["records"][0]["data"][8].as_f64().unwrap().is_sign_negative());
    }
}
