//! (task c39cc) The binary checkpoint image (format 36), beside the JSON one (format 35).
//!
//! The layout is specified in the project's DESIGN.md ("Binary checkpoint image"). In short, all
//! integers little-endian, every variable part length-prefixed, nothing holding a pointer or an
//! offset into the file:
//!
//! ```text
//! magic      8 bytes  "\0tbckpt\n"            (never the start of a JSON image)
//! digest    32 bytes  SHA-256 of every byte after it
//! version   u32       BINARY_VERSION
//! registry  u32       the type registry's version
//! build     str16     GNU build IDs, as the JSON image's `build`
//! profile   str16
//! partition str16
//! meta      blob      JSON object: the image's other keys (bridge, global, bootstrap, windows,
//!                     workers, workerIds, host), until task ef234 converts them
//! arena     blob      the DOM arena's bytes (Dom::to_bytes), not base64
//! graph     blob      the graph section, below
//! ```
//!
//! `str16` is a u16 byte count and UTF-8 text; `blob` a u64 byte count and the bytes. In the graph
//! section every count, index and length is a `var`: unsigned LEB128 (7 bits a byte, low first),
//! at most u32, in its shortest form.
//!
//! ```text
//! strings   var count, then per string: var byte count, UTF-8   (property and shape names)
//! shapes    u8 0 (none: `shapes`, if any, is in `rest`) or 1, then var count and per shape:
//!           value prototype, u8 extensible (0 or 1), var n, n x var string index
//! rest      var byte count, JSON object: the graph's keys but `records` (and `shapes` when 1)
//! records   u8 0 (none) or 1, then var count and per record: u8 kind and its body
//! ```
//!
//! Record kinds: 0 a record in its JSON form (var byte count, JSON); 1 a shaped object of the
//! binary shapes table (var type, var shape, var realm or 0 for none, var n, n values); 2 a dense
//! array whose other properties are data properties with string names (var type, var realm or 0,
//! value prototype, u8 extensible, var property count and per property var string index, u8
//! flags, value, then var element count and the elements). A value is a u8 tag and its payload:
//! see [`tag`].
//!
//! The decoder gives back the [`ImageDoc`] the JSON reader would have made from the same image
//! (slots.rs), so the validator and restore.js are the same for both formats; the graph then
//! reaches restore.js from those slots without JSON (task 6284c, handoff.rs). A record or value of another form than these is carried as JSON, so any image the JSON writer can
//! write has a binary form with the same content. The decoder refuses, before it allocates or uses
//! them, a count larger than the bytes left could hold, a count past the image's limits, an unknown
//! tag or kind, a string or shape index out of its table, a record reference past the record count,
//! text that is not UTF-8, a JSON part that does not parse and bytes after the last part.

use super::slots::{Graph, ImageDoc, Prim, Slot};
use super::{Error, MAX_IMAGE_BYTES, MAX_OBJECT_PROPERTIES, MAX_RECORDS};
use serde_json::{Map, Number, Value};
use std::collections::HashMap;

/// The first eight bytes of a binary image. A JSON image starts with `tabbraid-checkpoint`.
pub const MAGIC: &[u8; 8] = b"\0tbckpt\n";
/// The binary image's format version. The JSON image stays at [`super::FORMAT_VERSION`].
pub const BINARY_VERSION: u32 = 36;
/// The bytes before the part the digest covers: [`MAGIC`] and the SHA-256 digest.
pub const SEAL_BYTES: usize = MAGIC.len() + 32;

/// The value tags. Each names the tagged JSON value (capture.js `value`) it stands for.
pub mod tag {
    /// var byte count, a JSON value: any value of another form
    pub const JSON: u8 = 0;
    /// `["u"]`
    pub const UNDEFINED: u8 = 1;
    /// `["z"]`
    pub const NULL: u8 = 2;
    /// `["b", false]`, `["b", true]`
    pub const FALSE: u8 = 3;
    pub const TRUE: u8 = 4;
    /// `["n", n]` with n a JSON integer read as i64 (zigzag var: 2n, or -2n - 1 for a negative n),
    /// as u64 past i64 (8 bytes), or any other JSON number as the f64's bits (8 bytes; never NaN or
    /// infinite)
    pub const INT: u8 = 5;
    pub const UINT: u8 = 6;
    pub const FLOAT: u8 = 7;
    /// `["n", "-0" | "NaN" | "Infinity" | "-Infinity"]`: u8 0, 1, 2 or 3
    pub const SPECIAL: u8 = 8;
    /// `["s", text]`: var byte count, UTF-8
    pub const STRING: u8 = 9;
    /// `["r", id]`: var record index, below the record count
    pub const REF: u8 = 10;
    /// `["y", id]`: var record index (a unique symbol's), below the record count
    pub const SYMBOL: u8 = 11;
    /// `["N", digits]`: a BigInt's decimal digits, as a string
    pub const BIGINT: u8 = 12;
    /// `["S", hex]`: a string with a lone surrogate, its UTF-16 code units in hex, as a string
    pub const UTF16: u8 = 13;
}

const SPECIALS: [&str; 4] = ["-0", "NaN", "Infinity", "-Infinity"];

/// Record kinds (see the module comment).
mod kind {
    pub const JSON: u8 = 0;
    pub const SHAPED: u8 = 1;
    pub const ARRAY: u8 = 2;
}

/// Whether `image` is a binary image (by its magic; its digest is checked by [`decode`]).
pub fn is_binary(image: &[u8]) -> bool {
    image.starts_with(MAGIC)
}

/// What the header of a binary image names, and what [`decode`] checks it against.
pub struct Header<'a> {
    pub registry: u32,
    pub build: &'a str,
    pub profile: &'a str,
    pub partition: &'a str,
}

// ---------------------------------------------------------------------------------------------
// Writer

struct Writer {
    out: Vec<u8>,
}

impl Writer {
    fn u8(&mut self, v: u8) {
        self.out.push(v);
    }
    fn u16(&mut self, v: u16) {
        self.out.extend_from_slice(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.out.extend_from_slice(&v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.out.extend_from_slice(&v.to_le_bytes());
    }
    /// An unsigned LEB128 integer: 7 bits a byte, low first, the high bit set on all but the last.
    fn var(&mut self, mut v: u64) {
        loop {
            let byte = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                self.out.push(byte);
                return;
            }
            self.out.push(byte | 0x80);
        }
    }
    /// A count or an index, a [`Writer::var`] of at most u32; `None` past u32 (the caller then
    /// carries the part as JSON or fails).
    fn count(&mut self, n: usize) -> Option<()> {
        self.var(u32::try_from(n).ok()? as u64);
        Some(())
    }
    fn str16(&mut self, s: &str) -> Option<()> {
        self.u16(u16::try_from(s.len()).ok()?);
        self.out.extend_from_slice(s.as_bytes());
        Some(())
    }
    fn text(&mut self, s: &str) -> Option<()> {
        self.count(s.len())?;
        self.out.extend_from_slice(s.as_bytes());
        Some(())
    }
    fn blob(&mut self, bytes: &[u8]) {
        self.u64(bytes.len() as u64);
        self.out.extend_from_slice(bytes);
    }
    fn json(&mut self, v: &Value) -> Option<()> {
        let text = serde_json::to_vec(v).ok()?;
        self.count(text.len())?;
        self.out.extend_from_slice(&text);
        Some(())
    }
}

/// The property and shape names, each written once.
#[derive(Default)]
struct Strings<'a> {
    list: Vec<&'a str>,
    index: HashMap<&'a str, u32>,
}

impl<'a> Strings<'a> {
    fn id(&mut self, s: &'a str) -> Option<u32> {
        if let Some(&id) = self.index.get(s) {
            return Some(id);
        }
        let id = u32::try_from(self.list.len()).ok()?;
        self.list.push(s);
        self.index.insert(s, id);
        Some(id)
    }
}

/// Write `p` as a tagged value; its JSON form when no tag fits.
fn write_prim(w: &mut Writer, p: &Prim) {
    let done = match p {
        Prim::Num(b'n', n) => {
            if let Some(i) = n.as_i64() {
                w.u8(tag::INT);
                // (zigzag: small negative integers short too)
                w.var(((i << 1) ^ (i >> 63)) as u64);
            } else if let Some(u) = n.as_u64() {
                w.u8(tag::UINT);
                w.u64(u);
            } else {
                w.u8(tag::FLOAT);
                w.out.extend_from_slice(&n.as_f64().unwrap_or(0.0).to_bits().to_le_bytes());
            }
            true
        }
        Prim::Num(t @ (b'r' | b'y'), n) => match n.as_u64().and_then(|id| u32::try_from(id).ok()) {
            Some(id) => {
                w.u8(if *t == b'r' { tag::REF } else { tag::SYMBOL });
                w.var(id as u64);
                true
            }
            None => false,
        },
        Prim::Text(b'n', s) => match SPECIALS.iter().position(|x| x == &&**s) {
            Some(i) => {
                w.u8(tag::SPECIAL);
                w.u8(i as u8);
                true
            }
            None => false,
        },
        Prim::Text(t @ (b's' | b'N' | b'S'), s) if u32::try_from(s.len()).is_ok() => {
            w.u8(match t {
                b's' => tag::STRING,
                b'N' => tag::BIGINT,
                _ => tag::UTF16,
            });
            w.text(s);
            true
        }
        Prim::Bool(b'b', b) => {
            w.u8(if *b { tag::TRUE } else { tag::FALSE });
            true
        }
        Prim::Other(v) => match v.as_array().map(Vec::as_slice) {
            Some([Value::String(t)]) if t == "u" => {
                w.u8(tag::UNDEFINED);
                true
            }
            Some([Value::String(t)]) if t == "z" => {
                w.u8(tag::NULL);
                true
            }
            _ => false,
        },
        _ => false,
    };
    if !done {
        w.u8(tag::JSON);
        // (a value too large for a u32 count cannot be in an image of MAX_IMAGE_BYTES)
        w.json(&p.value()).expect("value larger than an image");
    }
}

/// Write a `Value` holding a tagged value (a prototype, a property's value).
fn write_value(w: &mut Writer, v: &Value) {
    write_prim(w, &Prim::from_value(v.clone()));
}

/// A shaped record's fields as the binary form writes them, or `None` to write it as JSON.
fn shaped_fields(ty: &Value, shape: &Value, realm: &Option<Value>) -> Option<(u32, u32, u32)> {
    let ty = u32::try_from(ty.as_u64()?).ok()?;
    let shape = u32::try_from(shape.as_u64()?).ok()?;
    let realm = match realm {
        None => 0,
        Some(r) => u32::try_from(r.as_u64()?).ok().filter(|&r| r >= 1)?,
    };
    Some((ty, shape, realm))
}

/// A dense array record's own properties as `(name, flags, value)`, when every one is a data
/// property with a string name and flags of one byte; and its type, realm, prototype and
/// extensibility. `None` to write it as JSON.
#[allow(clippy::type_complexity)]
fn array_fields(rest: &Map<String, Value>) -> Option<(u32, u32, &Value, bool, Vec<(&str, u8, &Value)>)> {
    if !rest.keys().all(|k| matches!(k.as_str(), "type" | "realm" | "proto" | "extensible" | "props")) {
        return None;
    }
    let (ty, realm) = (rest.get("type")?, rest.get("realm").cloned());
    let (ty, _, realm) = shaped_fields(ty, &Value::from(0), &realm)?;
    let proto = rest.get("proto")?;
    let extensible = rest.get("extensible")?.as_bool()?;
    let mut props = Vec::new();
    for p in rest.get("props")?.as_array()? {
        match p.as_array()?.as_slice() {
            [Value::String(name), Value::String(d), value, flags] if d == "d" => {
                props.push((name.as_str(), u8::try_from(flags.as_u64()?).ok()?, value));
            }
            _ => return None,
        }
    }
    Some((ty, realm, proto, extensible, props))
}

/// The shapes table (`graph.shapes`) as `(prototype, extensible, names)`, or `None` to leave it in
/// the graph's JSON part.
fn shapes_fields(shapes: &Value) -> Option<Vec<(&Value, bool, Vec<&str>)>> {
    let mut out = Vec::new();
    for s in shapes.as_array()? {
        match s.as_array()?.as_slice() {
            [proto, Value::Bool(ext), Value::Array(names)] => {
                out.push((proto, *ext, names.iter().map(Value::as_str).collect::<Option<Vec<_>>>()?));
            }
            _ => return None,
        }
    }
    Some(out)
}

/// The graph section of `graph`.
pub(crate) fn encode_graph(graph: &Graph) -> Vec<u8> {
    let mut strings = Strings::default();
    let mut body = Writer { out: Vec::new() };
    let mut rest = match &graph.rest {
        Value::Object(m) => m.clone(),
        _ => Map::new(),
    };
    // shapes
    let mut shape_count = None;
    match graph.rest.get("shapes").and_then(shapes_fields) {
        Some(shapes) => {
            shape_count = Some(shapes.len());
            body.u8(1);
            body.count(shapes.len()).expect("shapes past u32");
            for (proto, ext, names) in &shapes {
                write_value(&mut body, proto);
                body.u8(*ext as u8);
                body.count(names.len()).expect("names past u32");
                for name in names {
                    body.var(strings.id(name).expect("strings past u32") as u64);
                }
            }
            rest.remove("shapes");
        }
        None => body.u8(0),
    }
    body.json(&Value::Object(rest)).expect("graph larger than an image");
    // records
    match &graph.records {
        None => body.u8(0),
        Some(records) => {
            body.u8(1);
            body.count(records.len()).expect("records past u32");
            for slot in records {
                encode_record(&mut body, &mut strings, slot, shape_count);
            }
        }
    }
    let mut w = Writer { out: Vec::with_capacity(body.out.len() + 64 * strings.list.len()) };
    w.count(strings.list.len()).expect("strings past u32");
    for s in &strings.list {
        w.text(s).expect("string past u32");
    }
    w.out.extend_from_slice(&body.out);
    w.out
}

/// Write record `slot`; `shapes` is the binary shapes table's length (`None`: the table is in the
/// JSON part, and a shaped record goes as JSON too).
fn encode_record<'a>(w: &mut Writer, strings: &mut Strings<'a>, slot: &'a Slot, shapes: Option<usize>) {
    match slot {
        Slot::Shaped { ty, shape, realm, data } => {
            if let Some((ty, shape, realm)) = shaped_fields(ty, shape, realm)
                && shapes.is_some_and(|n| (shape as usize) < n)
                && u32::try_from(data.len()).is_ok()
            {
                w.u8(kind::SHAPED);
                w.var(ty as u64);
                w.var(shape as u64);
                w.var(realm as u64);
                w.count(data.len()).unwrap();
                for p in data {
                    write_prim(w, p);
                }
                return;
            }
        }
        Slot::Split { rest, data: None, elements: Some(elements) } => {
            if let Some((ty, realm, proto, ext, props)) = array_fields(rest)
                && u32::try_from(elements.len()).is_ok()
            {
                w.u8(kind::ARRAY);
                w.var(ty as u64);
                w.var(realm as u64);
                write_value(w, proto);
                w.u8(ext as u8);
                w.count(props.len()).unwrap();
                for (name, flags, value) in props {
                    w.var(strings.id(name).expect("strings past u32") as u64);
                    w.u8(flags);
                    write_value(w, value);
                }
                w.count(elements.len()).unwrap();
                for p in elements {
                    write_prim(w, p);
                }
                return;
            }
        }
        _ => {}
    }
    w.u8(kind::JSON);
    w.json(&slot.value()).expect("record larger than an image");
}

/// A whole binary image: `(seal, body)`, the magic and digest and what the digest covers, to be
/// written one after the other (as the JSON save writes its digest line and body).
pub(crate) fn encode_image(header: &Header, meta: &Value, arena: &[u8], graph: &[u8]) -> Result<(Vec<u8>, Vec<u8>), Error> {
    let too_long = || Error::Ineligible("image header field too long".into());
    let mut w = Writer { out: Vec::with_capacity(64 + arena.len() + graph.len()) };
    w.u32(BINARY_VERSION);
    w.u32(header.registry);
    w.str16(header.build).ok_or_else(too_long)?;
    w.str16(header.profile).ok_or_else(too_long)?;
    w.str16(header.partition).ok_or_else(too_long)?;
    w.blob(&serde_json::to_vec(meta).unwrap());
    w.blob(arena);
    w.blob(graph);
    Ok((seal(&w.out), w.out))
}

/// [`MAGIC`] and the SHA-256 digest of `body`.
pub fn seal(body: &[u8]) -> Vec<u8> {
    use sha2::Digest;
    let mut out = Vec::with_capacity(SEAL_BYTES);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&sha2::Sha256::digest(body));
    out
}

/// The body of a binary `image` if its digest matches; for tests and tools that change an image
/// and seal it again with [`seal`].
pub fn unseal(image: &[u8]) -> Option<&[u8]> {
    let (head, body) = (image.get(..SEAL_BYTES)?, &image[SEAL_BYTES..]);
    (head == seal(body).as_slice()).then_some(body)
}

// ---------------------------------------------------------------------------------------------
// Reader

/// A malformed part, reported as `invalid image` or `invalid graph` by the caller.
#[derive(Debug)]
pub(crate) struct Malformed;

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn left(&self) -> usize {
        self.bytes.len() - self.at
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], Malformed> {
        if n > self.left() {
            return Err(Malformed);
        }
        let out = &self.bytes[self.at..self.at + n];
        self.at += n;
        Ok(out)
    }
    fn u8(&mut self) -> Result<u8, Malformed> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, Malformed> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32, Malformed> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Result<u64, Malformed> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    /// A [`Writer::var`]: at most 10 bytes, in its shortest form (no last byte 0 after another).
    fn var(&mut self) -> Result<u64, Malformed> {
        let mut v = 0u64;
        for i in 0..10 {
            let byte = self.u8()?;
            if i == 9 && byte > 1 {
                return Err(Malformed);
            }
            v |= ((byte & 0x7f) as u64) << (7 * i);
            if byte & 0x80 == 0 {
                return if i > 0 && byte == 0 { Err(Malformed) } else { Ok(v) };
            }
        }
        Err(Malformed)
    }
    /// A [`Reader::var`] of at most u32.
    fn var32(&mut self) -> Result<u32, Malformed> {
        u32::try_from(self.var()?).map_err(|_| Malformed)
    }
    /// A count of items at least `min_bytes` each, at most `max`: refused before anything is
    /// allocated for it when the bytes left could not hold that many.
    fn count(&mut self, min_bytes: usize, max: usize) -> Result<usize, Malformed> {
        let n = self.var32()? as usize;
        if n > max || n.saturating_mul(min_bytes) > self.left() {
            return Err(Malformed);
        }
        Ok(n)
    }
    fn utf8(&mut self, n: usize) -> Result<&'a str, Malformed> {
        std::str::from_utf8(self.take(n)?).map_err(|_| Malformed)
    }
    fn str16(&mut self) -> Result<&'a str, Malformed> {
        let n = self.u16()? as usize;
        self.utf8(n)
    }
    fn text(&mut self) -> Result<&'a str, Malformed> {
        let n = self.var32()? as usize;
        self.utf8(n)
    }
    fn blob(&mut self) -> Result<&'a [u8], Malformed> {
        let n = usize::try_from(self.u64()?).map_err(|_| Malformed)?;
        self.take(n)
    }
    fn json<T: serde::de::DeserializeOwned>(&mut self) -> Result<T, Malformed> {
        let n = self.var32()? as usize;
        serde_json::from_slice(self.take(n)?).map_err(|_| Malformed)
    }
    fn end(&self) -> Result<(), Malformed> {
        if self.left() == 0 { Ok(()) } else { Err(Malformed) }
    }
}

/// What the graph section's values may name: the record count, for [`tag::REF`] and
/// [`tag::SYMBOL`].
struct Bounds {
    records: usize,
}

fn read_prim(r: &mut Reader, b: &Bounds) -> Result<Prim, Malformed> {
    let tagged = |t: &str| Prim::Other(Box::new(Value::Array(vec![Value::String(t.into())])));
    Ok(match r.u8()? {
        tag::JSON => Prim::from_value(r.json()?),
        tag::UNDEFINED => tagged("u"),
        tag::NULL => tagged("z"),
        tag::FALSE => Prim::Bool(b'b', false),
        tag::TRUE => Prim::Bool(b'b', true),
        tag::INT => {
            let z = r.var()?;
            Prim::Num(b'n', Number::from((z >> 1) as i64 ^ -((z & 1) as i64)))
        }
        tag::UINT => {
            let u = r.u64()?;
            // (an integer i64 holds is written as INT: another form of it is not the writer's)
            if i64::try_from(u).is_ok() {
                return Err(Malformed);
            }
            Prim::Num(b'n', Number::from(u))
        }
        tag::FLOAT => Prim::Num(b'n', Number::from_f64(f64::from_bits(r.u64()?)).ok_or(Malformed)?),
        tag::SPECIAL => Prim::Text(b'n', (*SPECIALS.get(r.u8()? as usize).ok_or(Malformed)?).into()),
        tag::STRING => Prim::Text(b's', r.text()?.into()),
        tag::BIGINT => Prim::Text(b'N', r.text()?.into()),
        tag::UTF16 => Prim::Text(b'S', r.text()?.into()),
        t @ (tag::REF | tag::SYMBOL) => {
            let id = r.var32()?;
            if id as usize >= b.records {
                return Err(Malformed);
            }
            Prim::Num(if t == tag::REF { b'r' } else { b'y' }, Number::from(id))
        }
        _ => return Err(Malformed),
    })
}

fn read_value(r: &mut Reader, b: &Bounds) -> Result<Value, Malformed> {
    Ok(read_prim(r, b)?.into_value())
}

/// A u32 realm: 0 for none, else the realm's index.
fn realm(r: &mut Reader) -> Result<Option<Value>, Malformed> {
    Ok(match r.var32()? {
        0 => None,
        n => Some(Value::from(n)),
    })
}

/// Read a graph section: the [`Graph`] the JSON reader makes from the graph's JSON.
pub(crate) fn decode_graph(bytes: &[u8]) -> Result<Graph, Malformed> {
    let mut r = Reader { bytes, at: 0 };
    // (each string at least its 4-byte count)
    let n = r.count(1, MAX_IMAGE_BYTES as usize)?;
    let mut strings = Vec::with_capacity(n);
    for _ in 0..n {
        strings.push(r.text()?);
    }
    let string = |r: &mut Reader| -> Result<&str, Malformed> { strings.get(r.var32()? as usize).copied().ok_or(Malformed) };
    // Shapes and arrays' prototypes are read before the record count is: a reference in them is
    // checked once it is known.
    let unbounded = Bounds { records: usize::MAX };
    let shapes = match r.u8()? {
        0 => None,
        1 => {
            // (a prototype tag, the extensible byte and the name count: 3 bytes at least)
            let n = r.count(3, MAX_RECORDS)?;
            let mut shapes = Vec::with_capacity(n);
            for _ in 0..n {
                let proto = read_value(&mut r, &unbounded)?;
                let ext = match r.u8()? {
                    0 => false,
                    1 => true,
                    _ => return Err(Malformed),
                };
                let names = r.count(1, MAX_OBJECT_PROPERTIES)?;
                let mut list = Vec::with_capacity(names);
                for _ in 0..names {
                    list.push(Value::String(string(&mut r)?.to_string()));
                }
                shapes.push(Value::Array(vec![proto, Value::Bool(ext), Value::Array(list)]));
            }
            Some(shapes)
        }
        _ => return Err(Malformed),
    };
    let mut rest = match r.json::<Value>()? {
        Value::Object(m) => m,
        _ => return Err(Malformed),
    };
    let records = match r.u8()? {
        0 => None,
        1 => {
            // (a kind byte and at least one byte after it)
            let n = r.count(2, MAX_RECORDS)?;
            let b = Bounds { records: n };
            let shape_count = shapes.as_ref().map_or(0, Vec::len);
            let mut records = Vec::with_capacity(n);
            for _ in 0..n {
                records.push(match r.u8()? {
                    kind::JSON => r.json::<Slot>()?,
                    kind::SHAPED => {
                        let ty = Value::from(r.var32()?);
                        let shape = r.var32()?;
                        // (a shaped record names a shape of the binary table)
                        if shape as usize >= shape_count {
                            return Err(Malformed);
                        }
                        let realm = realm(&mut r)?;
                        let n = r.count(1, MAX_OBJECT_PROPERTIES)?;
                        let mut data = Vec::with_capacity(n);
                        for _ in 0..n {
                            data.push(read_prim(&mut r, &b)?);
                        }
                        Slot::Shaped { ty, shape: Value::from(shape), realm, data }
                    }
                    kind::ARRAY => {
                        let mut m = Map::new();
                        m.insert("type".into(), Value::from(r.var32()?));
                        if let Some(realm) = realm(&mut r)? {
                            m.insert("realm".into(), realm);
                        }
                        m.insert("proto".into(), read_value(&mut r, &b)?);
                        let ext = match r.u8()? {
                            0 => false,
                            1 => true,
                            _ => return Err(Malformed),
                        };
                        m.insert("extensible".into(), Value::Bool(ext));
                        let n = r.count(3, MAX_OBJECT_PROPERTIES)?;
                        let mut props = Vec::with_capacity(n);
                        for _ in 0..n {
                            let name = string(&mut r)?.to_string();
                            let flags = r.u8()?;
                            let value = read_value(&mut r, &b)?;
                            props.push(Value::Array(vec![Value::String(name), Value::String("d".into()), value, Value::from(flags)]));
                        }
                        m.insert("props".into(), Value::Array(props));
                        let n = r.count(1, MAX_OBJECT_PROPERTIES)?;
                        let mut elements = Vec::with_capacity(n);
                        for _ in 0..n {
                            elements.push(read_prim(&mut r, &b)?);
                        }
                        Slot::Split { rest: m, data: None, elements: Some(elements) }
                    }
                    _ => return Err(Malformed),
                });
            }
            Some(records)
        }
        _ => return Err(Malformed),
    };
    r.end()?;
    if let Some(shapes) = shapes {
        // a shape's prototype naming a record names one that exists
        let count = records.as_ref().map_or(0, Vec::len);
        for s in &shapes {
            if let Value::Array(p) = &s[0]
                && p.len() == 2
                && p[0] == "r"
                && p[1].as_u64().is_none_or(|id| id as usize >= count)
            {
                return Err(Malformed);
            }
        }
        if rest.insert("shapes".into(), Value::Array(shapes)).is_some() {
            return Err(Malformed);
        }
    }
    if records.is_some() && rest.contains_key("records") {
        return Err(Malformed);
    }
    Ok(Graph { rest: Value::Object(rest), records })
}

/// What a checked binary image holds: the image's other keys (`meta`), the DOM arena's bytes and
/// the graph.
pub(crate) struct Decoded {
    pub(crate) meta: Value,
    pub(crate) arena: Vec<u8>,
    pub(crate) graph: Graph,
}

/// Check a binary `image` (whole, at most [`MAX_IMAGE_BYTES`]) and read it.
///
/// In this order, each before anything after it is read: the digest (`corrupt image`), the
/// version (`incompatible format`), the registry (`incompatible type registry`), the build
/// (`incompatible build`), the profile (`other profile`) and the partition (`other partition`)
/// against `expect`; then the three parts' lengths and the meta part (`invalid image`) and the
/// graph section (`invalid graph`).
pub(crate) fn decode(image: &[u8], expect: &Header) -> Result<Decoded, Error> {
    use Error::Rejected;
    let body = unseal(image).ok_or(Rejected("corrupt image"))?;
    super::restore_lap("open_digest");
    let mut r = Reader { bytes: body, at: 0 };
    let invalid = |_| Rejected("invalid image");
    if r.u32().map_err(invalid)? != BINARY_VERSION {
        return Err(Rejected("incompatible format"));
    }
    if r.u32().map_err(invalid)? != expect.registry {
        return Err(Rejected("incompatible type registry"));
    }
    if r.str16().map_err(invalid)? != expect.build {
        return Err(Rejected("incompatible build"));
    }
    if r.str16().map_err(invalid)? != expect.profile {
        return Err(Rejected("other profile"));
    }
    if r.str16().map_err(invalid)? != expect.partition {
        return Err(Rejected("other partition"));
    }
    let meta = r.blob().map_err(invalid)?;
    let arena = r.blob().map_err(invalid)?;
    let graph = r.blob().map_err(invalid)?;
    r.end().map_err(invalid)?;
    let meta: Value = serde_json::from_slice(meta).map_err(|_| Rejected("invalid image"))?;
    // (the header's keys and the parts' are not in it)
    let Value::Object(m) = &meta else { return Err(Rejected("invalid image")) };
    if ["format", "version", "registry", "build", "profile", "partition", "arena", "graph"].iter().any(|k| m.contains_key(*k)) {
        return Err(Rejected("invalid image"));
    }
    super::restore_lap("open_parse");
    let graph = decode_graph(graph).map_err(|_| Rejected("invalid graph"))?;
    super::restore_lap("open_graph_decode");
    Ok(Decoded { meta, arena: arena.to_vec(), graph })
}

/// The binary image with the same content as the JSON image whose body (the part after its digest
/// line) is `body`; `None` when its header fields are missing. For tests and tools that convert an
/// image; it checks nothing a restore checks.
pub fn convert_json_body(body: &[u8]) -> Option<Vec<u8>> {
    let ImageDoc { rest, graph } = serde_json::from_slice(body).ok()?;
    let Value::Object(mut m) = rest else { return None };
    let text = |m: &mut Map<String, Value>, k: &str| match m.remove(k) {
        Some(Value::String(s)) => Some(s),
        _ => None,
    };
    if m.remove("format").is_none() || m.remove("version").is_none() {
        return None;
    }
    let registry = u32::try_from(m.remove("registry")?.as_u64()?).ok()?;
    let (build, profile, partition) = (text(&mut m, "build")?, text(&mut m, "profile")?, text(&mut m, "partition")?);
    let arena = super::base64_decode(&text(&mut m, "arena")?)?;
    let graph = encode_graph(&graph.unwrap_or(Graph { rest: Value::Object(Map::new()), records: None }));
    let header = Header { registry, build: &build, profile: &profile, partition: &partition };
    let (seal, body) = encode_image(&header, &Value::Object(m), &arena, &graph).ok()?;
    Some([seal, body].concat())
}

/// The JSON image body (the part after the digest line) with the same content as the binary
/// `image`, whose digest must match; `None` for one that is malformed. For tests and tools that
/// read or change an image; it checks no header field against the process.
pub fn json_body(image: &[u8]) -> Option<Vec<u8>> {
    let body = unseal(image)?;
    let mut r = Reader { bytes: body, at: 0 };
    let version = r.u32().ok()?;
    let registry = r.u32().ok()?;
    let (build, profile, partition) = (r.str16().ok()?, r.str16().ok()?, r.str16().ok()?);
    let (meta, arena, graph) = (r.blob().ok()?, r.blob().ok()?, r.blob().ok()?);
    r.end().ok()?;
    let Value::Object(mut m) = serde_json::from_slice(meta).ok()? else { return None };
    let Graph { rest, records } = decode_graph(graph).ok()?;
    let Value::Object(mut graph) = rest else { return None };
    if let Some(records) = records {
        graph.insert("records".into(), Value::Array(records.iter().map(|s| s.value().into_owned()).collect()));
    }
    m.insert("format".into(), Value::from(super::FORMAT));
    m.insert("version".into(), Value::from(version));
    m.insert("registry".into(), Value::from(registry));
    m.insert("build".into(), Value::from(build));
    m.insert("profile".into(), Value::from(profile));
    m.insert("partition".into(), Value::from(partition));
    m.insert("arena".into(), Value::from(super::base64_encode(arena)));
    m.insert("graph".into(), Value::Object(graph));
    serde_json::to_vec(&Value::Object(m)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checkpoint::slots::loader_json;

    fn graph_of(json: &str) -> Graph {
        serde_json::from_str(json).unwrap()
    }

    /// The graph after a binary round trip, as the loader would get it, is the JSON reader's.
    fn same(json: &str) {
        let read = graph_of(json);
        let bytes = encode_graph(&read);
        let back = decode_graph(&bytes).unwrap_or_else(|_| panic!("decode {json}"));
        assert_eq!(back.rest, read.rest, "{json}");
        assert_eq!(loader_json(&back), loader_json(&read), "{json}");
        let (a, b) = (read.records.unwrap_or_default(), back.records.unwrap_or_default());
        assert_eq!(a.len(), b.len());
        for (x, y) in a.iter().zip(&b) {
            assert_eq!(x.value(), y.value(), "{json}");
            assert_eq!(std::mem::discriminant(x), std::mem::discriminant(y), "{json}");
        }
    }

    const VALUES: &str = r#"[["u"],["z"],["b",true],["b",false],["n",0],["n",-1],["n",9007199254740991],
        ["n",18446744073709551615],["n",-9223372036854775808],["n",1.5],["n",-0.0],["n",1e300],["n",5e-324],
        ["n","-0"],["n","NaN"],["n","Infinity"],["n","-Infinity"],["s",""],["s","a\"\\\n\u0000é中😀"],
        ["S","d800"],["N","-123456789012345678901234567890"],["r",0],["r",2],["y",3],["W","iterator"],
        ["Y","k"],["i",["Object","prototype"]],["i",["%Window%"],1],["m",0],["n","Nope"],["s",5],["r",-1],
        ["r",4294967296],["q",1],[],["s"],["s","a","b"],5,"bare",null,true,{"a":1}]"#;

    #[test]
    fn round_trip_common_records() {
        let json = format!(
            r#"{{"shapes":[[["i",["Object","prototype"]],true,["id","row","cell","value","done"]],[["r",0],false,[]],[["z"],true,["a","a"]]],
            "frames":[],"modules":[],
            "records":[
              {{"type":1,"shape":0,"data":[["n",1],["s","x"],["r",1],["n","-0"],["b",false]]}},
              {{"type":1,"shape":1,"data":[],"realm":2}},
              {{"type":2,"proto":["i",["Array","prototype"]],"extensible":true,"props":[["length","d",["n",3],2],["x","d",["r",0],7]],"elements":[["r",1],["u"],["r",2]]}},
              {{"type":2,"proto":["i",["Array","prototype"]],"extensible":false,"props":[["length","d",["n",{n}],2]],"elements":{values}}},
              {{"type":1,"shape":2,"data":{values}}},
              {{"type":1,"proto":["z"],"extensible":true,"props":[["g","a",["u"],["u"],4]]}},
              {{"type":2,"proto":["i",["Array","prototype"]],"extensible":true,"props":[[["W","iterator"],"d",["u"],7]],"elements":[]}},
              {{"type":2,"proto":["i",["Array","prototype"]],"extensible":true,"props":[],"elements":[],"stamp":1}},
              {{"type":1,"shape":0,"data":[],"realm":0}},
              {{"type":1,"shape":"0","data":[]}},
              {{"type":1,"data":[["n",1]],"elements":[["n",2]]}},
              {{"type":7,"scope":["r",0],"names":["a"]}},
              [1,2],
              "odd"
            ]}}"#,
            n = 46,
            values = VALUES
        );
        same(&json);
    }

    #[test]
    fn round_trip_graph_forms() {
        same(r#"{"records":[]}"#);
        same(r#"{"frames":[]}"#);
        same(r#"{"records":{"not":"a list"},"shapes":[]}"#);
        same(r#"{"records":[],"shapes":"no"}"#);
        same(r#"{"records":[],"shapes":[[["z"],1,[]]]}"#);
        same(r#"{"records":[{"type":1,"shape":0,"data":[]}],"shapes":[[["z"],true,[5]]]}"#);
    }

    #[test]
    fn records_are_binary() {
        // the common records do not fall back to JSON
        let g = graph_of(
            r#"{"shapes":[[["z"],true,["a"]]],"records":[{"type":1,"shape":0,"data":[["s","x"]]},
            {"type":2,"proto":["z"],"extensible":true,"props":[["length","d",["n",1],2]],"elements":[["r",0]]}]}"#,
        );
        let bytes = encode_graph(&g);
        assert!(!bytes.windows(4).any(|w| w == b"type"), "a record went as JSON");
        // and a large array of shaped objects is smaller than its JSON
        let mut json = String::from(r#"{"shapes":[[["i",["Object","prototype"]],true,["id","row","cell","value","done"]]],"records":["#);
        for i in 0..1000 {
            json += &format!(r#"{{"type":1,"shape":0,"data":[["n",{i}],["n",{}],["s","c{i}"],["n",{}.25],["b",false]]}},"#, i / 10, i);
        }
        json.pop();
        json += "]}";
        let g = graph_of(&json);
        let bytes = encode_graph(&g);
        assert!(bytes.len() * 2 < json.len(), "{} vs {}", bytes.len(), json.len());
        same(&json);
    }

    fn sample() -> Vec<u8> {
        encode_graph(&graph_of(&format!(
            r#"{{"shapes":[[["r",1],true,["a","b"]]],"frames":[],"records":[
              {{"type":1,"shape":0,"data":[["r",1],["s","é"]]}},
              {{"type":2,"proto":["z"],"extensible":true,"props":[["length","d",["n",2],2]],"elements":[["n",1.5],["y",0]]}},
              {{"type":1,"proto":["z"],"extensible":true,"props":[]}},
              {{"type":1,"shape":0,"data":{VALUES}}}]}}"#
        )))
    }

    #[test]
    fn every_truncation_refused() {
        let bytes = sample();
        assert!(decode_graph(&bytes).is_ok());
        for n in 0..bytes.len() {
            assert!(decode_graph(&bytes[..n]).is_err(), "truncated at {n}");
        }
        let mut more = bytes.clone();
        more.push(0);
        assert!(decode_graph(&more).is_err(), "trailing byte");
    }

    #[test]
    fn every_byte_changed_is_refused_or_decodes() {
        // No change of one byte panics or allocates past the image; many are refused here.
        let bytes = sample();
        let mut refused = 0;
        for i in 0..bytes.len() {
            for x in [0x01, 0x80, 0xff] {
                let mut b = bytes.clone();
                b[i] ^= x;
                if decode_graph(&b).is_err() {
                    refused += 1;
                }
            }
        }
        assert!(refused > bytes.len(), "{refused} of {}", 3 * bytes.len());
    }

    /// Write a graph section by hand: no strings, no shapes, `{}` rest, then `records`.
    fn hand(records: &[u8], count: u64) -> Vec<u8> {
        let mut w = Writer { out: Vec::new() };
        w.var(0);
        w.u8(0);
        w.json(&Value::Object(Map::new()));
        w.u8(1);
        w.var(count);
        w.out.extend_from_slice(records);
        w.out
    }

    #[test]
    fn malformed_parts_refused() {
        let ok = |b: &[u8]| decode_graph(b).is_ok();
        // a JSON record, then the same with each malformation
        let rec = [kind::JSON, 2, b'{', b'}'];
        assert!(ok(&hand(&rec, 1)));
        // a count past the bytes left, before any allocation; past u32
        assert!(!ok(&hand(&rec, u32::MAX as u64)));
        assert!(!ok(&hand(&rec, 1 << 40)));
        assert!(!ok(&hand(&rec, 2)));
        // a JSON length past the end, and a JSON part that does not parse
        assert!(!ok(&hand(&[kind::JSON, 100, b'{', b'}'], 1)));
        assert!(!ok(&hand(&[kind::JSON, 2, b'[', b'}'], 1)));
        // an unknown kind
        assert!(!ok(&hand(&[9, 2, b'{', b'}'], 1)));
        // a shaped record without a shapes table
        assert!(!ok(&hand(&[kind::SHAPED, 1, 0, 0, 0], 1)));
        // a value's tag, reference, string and number checks, in an array's elements
        let array = |elements: &[u8], n: u8| [&[kind::ARRAY, 2, 0, tag::NULL, 1, 0, n][..], elements].concat();
        assert!(ok(&hand(&array(&[tag::REF, 0], 1), 1)));
        assert!(!ok(&hand(&array(&[tag::REF, 1], 1), 1)), "reference past the records");
        assert!(!ok(&hand(&array(&[tag::SYMBOL, 1], 1), 1)), "symbol past the records");
        assert!(!ok(&hand(&array(&[tag::REF, 0x80, 0], 1), 1)), "overlong varint");
        assert!(!ok(&hand(&array(&[tag::INT, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x02], 1), 1)), "varint past u64");
        assert!(ok(&hand(&array(&[tag::INT, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01], 1), 1)), "i64::MIN");
        assert!(!ok(&hand(&array(&[99], 1), 1)), "unknown tag");
        assert!(!ok(&hand(&array(&[tag::SPECIAL, 4], 1), 1)), "unknown special number");
        assert!(!ok(&hand(&array(&[tag::STRING, 2, 0xc3, 0x28], 1), 1)), "not UTF-8");
        assert!(!ok(&hand(&array(&[tag::STRING, 0xff, 0xff, 0xff, 0x0f], 1), 1)), "string past the end");
        let nan = f64::NAN.to_bits().to_le_bytes();
        assert!(!ok(&hand(&array(&[&[tag::FLOAT][..], &nan].concat(), 1), 1)), "NaN as a float");
        let small = 5u64.to_le_bytes();
        assert!(!ok(&hand(&array(&[&[tag::UINT][..], &small].concat(), 1), 1)), "UINT an INT holds");
        assert!(!ok(&hand(&array(&[tag::NULL], 100), 1)), "element count past the bytes left");
        // an extensible byte other than 0 or 1
        let mut ext = array(&[], 0);
        ext[4] = 2;
        assert!(!ok(&hand(&ext, 1)));
    }

    #[test]
    fn image_header_checked_in_order() {
        let header = Header { registry: 7, build: "exe:1;mozjs:2", profile: "p", partition: "q" };
        let graph = encode_graph(&graph_of(r#"{"frames":[],"records":[]}"#));
        let (seal_, body) = encode_image(&header, &serde_json::json!({"host": null}), b"arena", &graph).unwrap();
        let image = [seal_.clone(), body.clone()].concat();
        assert!(is_binary(&image));
        let d = decode(&image, &header).ok().unwrap();
        assert_eq!(d.arena, b"arena");
        assert_eq!(d.meta, serde_json::json!({"host": null}));
        let reason = |image: &[u8], h: &Header| decode(image, h).err().unwrap().reason();
        let other = |f: &dyn Fn(&mut Header)| {
            let mut h = Header { ..header };
            f(&mut h);
            reason(&image, &h)
        };
        assert_eq!(other(&|h| h.registry = 8), "incompatible type registry");
        assert_eq!(other(&|h| h.build = "exe:1;mozjs:3"), "incompatible build");
        assert_eq!(other(&|h| h.profile = "x"), "other profile");
        assert_eq!(other(&|h| h.partition = "x"), "other partition");
        // a flipped bit anywhere, or a byte short or more: corrupt
        for i in [0usize, 9, 40, image.len() - 1] {
            let mut b = image.clone();
            b[i] ^= 1;
            assert_eq!(reason(&b, &header), "corrupt image", "bit at {i}");
        }
        assert_eq!(reason(&image[..image.len() - 1], &header), "corrupt image");
        assert_eq!(reason(&[&image[..], b"x"].concat(), &header), "corrupt image");
        // sealed again: the checks behind the digest
        let resealed = |body: &[u8]| [seal(body), body.to_vec()].concat();
        let mut v = body.clone();
        v[0] = 35;
        assert_eq!(reason(&resealed(&v), &header), "incompatible format");
        assert_eq!(reason(&resealed(&body[..body.len() - 1]), &header), "invalid image");
        assert_eq!(reason(&resealed(&[&body[..], b"x"].concat()), &header), "invalid image");
        // a meta part holding a header key
        let (s, b) = encode_image(&header, &serde_json::json!({"profile": "p"}), b"", &graph).unwrap();
        assert_eq!(reason(&[s, b].concat(), &header), "invalid image");
        // a graph section the decoder refuses
        let (s, b) = encode_image(&header, &serde_json::json!({}), b"", &graph[..graph.len() - 1]).unwrap();
        assert_eq!(reason(&[s, b].concat(), &header), "invalid graph");
    }
}
