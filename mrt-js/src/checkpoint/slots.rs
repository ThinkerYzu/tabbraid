//! (task 0dc13) The image's graph records as the loader holds them while it validates them.
//!
//! A `serde_json::Value` tree costs about 1.7 KB of heap per compact record (a map node, the key
//! strings, and an array and a tag string per tagged value): 210 MB for `synthetic-js`'s 100,000
//! records, held while the check runs. The loader reads `graph.records` into [`Slot`]s instead: a
//! shaped record (`{type, shape, data, realm?}`) keeps its type, shape and realm inline and its data
//! as [`Prim`]s (24 bytes each, a number without a heap block), and a record with a dense array's
//! `elements` (or with `data` beside other keys) keeps them as [`Prim`]s beside the rest of the
//! record. Every other part of the image stays a `Value`.
//!
//! The validator still checks each record in its `Value` form: [`Slot::value`] makes it for the one
//! record being checked, so the checks are the same as for a tree parsed whole. A record that names
//! another (a home object, a class prototype) reads it through [`Slot::view`], which for a shaped
//! record is a stand-in holding its realm only: no cross-record check reads a record's shape, data or
//! elements.
//!
//! The graph goes to restore.js as JSON written from the slots ([`loader_json`]): a shaped record's
//! data and an array's elements are bare JSON numbers, strings and booleans where the tagged value
//! was `["n", number]`, `["s", text]` or `["b", bool]`, and tagged values otherwise.

use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::ser::{Serialize, SerializeMap, SerializeSeq, Serializer};
use serde_json::{Map, Number, Value};
use std::fmt;

/// A tagged value (`[tag, payload]`, capture.js) of a compact record, without the `Value` tree's
/// array and tag string.
pub(crate) enum Prim {
    /// `[tag, number]`, as `["n", 4.5]`
    Num(u8, Number),
    /// `[tag, text]`, as `["s", "a"]` or `["n", "-0"]`
    Text(u8, Box<str>),
    /// `[tag, bool]`, as `["b", true]`
    Bool(u8, bool),
    /// any other value: kept as it was read
    Other(Box<Value>),
}

impl Prim {
    pub(crate) fn from_value(v: Value) -> Prim {
        if let Value::Array(a) = &v
            && a.len() == 2
            && let Value::String(t) = &a[0]
            && t.len() == 1
        {
            let tag = t.as_bytes()[0];
            let Value::Array(mut a) = v else { unreachable!() };
            return match a.pop().unwrap() {
                Value::Number(n) => Prim::Num(tag, n),
                Value::String(s) => Prim::Text(tag, s.into_boxed_str()),
                Value::Bool(b) => Prim::Bool(tag, b),
                payload => {
                    a.push(payload);
                    Prim::Other(Box::new(Value::Array(a)))
                }
            };
        }
        Prim::Other(Box::new(v))
    }

    /// (task c39cc) The value as the image wrote it, taking it.
    pub(crate) fn into_value(self) -> Value {
        match self {
            Prim::Other(v) => *v,
            p => p.value(),
        }
    }

    /// The value as the image wrote it.
    pub(crate) fn value(&self) -> Value {
        let tagged = |tag: u8, payload: Value| Value::Array(vec![Value::String((tag as char).to_string()), payload]);
        match self {
            Prim::Num(t, n) => tagged(*t, Value::Number(n.clone())),
            Prim::Text(t, s) => tagged(*t, Value::String(s.to_string())),
            Prim::Bool(t, b) => tagged(*t, Value::Bool(*b)),
            Prim::Other(v) => (**v).clone(),
        }
    }
}

/// Read straight from the image's JSON: a two-element list whose first element is a one-letter string
/// becomes a tagged form without a `Value` list; anything else is kept as read.
impl<'de> Deserialize<'de> for Prim {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Prim;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Prim, A::Error> {
                let mut read = Vec::new();
                if let Some(first) = seq.next_element::<Value>()? {
                    read.push(first);
                    if let Some(second) = seq.next_element::<Value>()? {
                        read.push(second);
                        while let Some(more) = seq.next_element::<Value>()? {
                            read.push(more);
                        }
                    }
                }
                Ok(Prim::from_value(Value::Array(read)))
            }
            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Prim, A::Error> {
                Value::deserialize(de::value::MapAccessDeserializer::new(map)).map(|v| Prim::Other(Box::new(v)))
            }
            fn visit_bool<E>(self, v: bool) -> Result<Prim, E> {
                Ok(Prim::Other(Box::new(Value::Bool(v))))
            }
            fn visit_i64<E>(self, v: i64) -> Result<Prim, E> {
                Ok(Prim::Other(Box::new(Value::from(v))))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Prim, E> {
                Ok(Prim::Other(Box::new(Value::from(v))))
            }
            fn visit_f64<E>(self, v: f64) -> Result<Prim, E> {
                Ok(Prim::Other(Box::new(Value::from(v))))
            }
            fn visit_str<E>(self, v: &str) -> Result<Prim, E> {
                Ok(Prim::Other(Box::new(Value::String(v.to_string()))))
            }
            fn visit_unit<E>(self) -> Result<Prim, E> {
                Ok(Prim::Other(Box::new(Value::Null)))
            }
        }
        d.deserialize_any(V)
    }
}

/// The form restore.js reads (see the module comment): a bare number, string or boolean for
/// `["n", number]`, `["s", text]` and `["b", bool]`, the tagged value otherwise.
impl Serialize for Prim {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Prim::Num(b'n', n) => n.serialize(s),
            Prim::Text(b's', t) => t.serialize(s),
            Prim::Bool(b'b', b) => b.serialize(s),
            Prim::Other(v) => v.serialize(s),
            _ => self.value().serialize(s),
        }
    }
}

/// A list of [`Prim`]s, or, for a key that should hold one and does not, the value as read (for the
/// validator to refuse).
enum PrimList {
    List(Vec<Prim>),
    Not(Value),
}

impl<'de> Deserialize<'de> for PrimList {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = PrimList;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<PrimList, A::Error> {
                let mut list = Vec::with_capacity(seq.size_hint().unwrap_or(0).min(4096));
                while let Some(p) = seq.next_element::<Prim>()? {
                    list.push(p);
                }
                Ok(PrimList::List(list))
            }
            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<PrimList, A::Error> {
                Value::deserialize(de::value::MapAccessDeserializer::new(map)).map(PrimList::Not)
            }
            fn visit_bool<E>(self, v: bool) -> Result<PrimList, E> {
                Ok(PrimList::Not(Value::Bool(v)))
            }
            fn visit_i64<E>(self, v: i64) -> Result<PrimList, E> {
                Ok(PrimList::Not(Value::from(v)))
            }
            fn visit_u64<E>(self, v: u64) -> Result<PrimList, E> {
                Ok(PrimList::Not(Value::from(v)))
            }
            fn visit_f64<E>(self, v: f64) -> Result<PrimList, E> {
                Ok(PrimList::Not(Value::from(v)))
            }
            fn visit_str<E>(self, v: &str) -> Result<PrimList, E> {
                Ok(PrimList::Not(Value::String(v.to_string())))
            }
            fn visit_unit<E>(self) -> Result<PrimList, E> {
                Ok(PrimList::Not(Value::Null))
            }
        }
        d.deserialize_any(V)
    }
}

/// One record of the graph (see the module comment).
pub(crate) enum Slot {
    /// a record with neither `data` nor `elements`, or not an object
    Full(Value),
    /// `{type, shape, data, realm?}` with `data` a list: a plain object of a shared shape
    Shaped { ty: Value, shape: Value, realm: Option<Value>, data: Vec<Prim> },
    /// any other record with `data` or `elements` lists: the other keys in `rest`
    Split { rest: Map<String, Value>, data: Option<Vec<Prim>>, elements: Option<Vec<Prim>> },
    /// (task 1d903) a heap image cell's placeholder `{type, heap}`, read from a binary image's kind
    /// 3 record: its type and cell index, with no map. The validator checks it without making its
    /// `Value`, and the tape leaves it out of restore.js's records (handoff.rs `heapRuns`).
    Heap { ty: Value, cell: u32 },
}

impl Slot {
    /// The record's `type` field.
    pub(crate) fn ty(&self) -> &Value {
        match self {
            Slot::Full(v) => &v["type"],
            Slot::Shaped { ty, .. } => ty,
            Slot::Split { rest, .. } => rest.get("type").unwrap_or(&Value::Null),
            Slot::Heap { ty, .. } => ty,
        }
    }

    /// The record as the image wrote it, made for the validator's check of this one record.
    pub(crate) fn value(&self) -> std::borrow::Cow<'_, Value> {
        let list = |l: &[Prim]| Value::Array(l.iter().map(Prim::value).collect());
        match self {
            Slot::Full(v) => std::borrow::Cow::Borrowed(v),
            Slot::Shaped { ty, shape, realm, data } => {
                let mut m = Map::new();
                m.insert("type".into(), ty.clone());
                m.insert("shape".into(), shape.clone());
                if let Some(realm) = realm {
                    m.insert("realm".into(), realm.clone());
                }
                m.insert("data".into(), list(data));
                std::borrow::Cow::Owned(Value::Object(m))
            }
            Slot::Split { rest, data, elements } => {
                let mut m = rest.clone();
                if let Some(data) = data {
                    m.insert("data".into(), list(data));
                }
                if let Some(elements) = elements {
                    m.insert("elements".into(), list(elements));
                }
                std::borrow::Cow::Owned(Value::Object(m))
            }
            Slot::Heap { ty, cell } => std::borrow::Cow::Owned(heap_value(ty, *cell)),
        }
    }

    /// The record as another record's check reads it (record `id`): whole, but without `data` and
    /// `elements`, from `stand_ins` (made by [`stand_ins`]); `plain` (`{}`) for a shaped record
    /// without a realm and (task 1d903) for a heap placeholder, whose `type` and `heap` no other
    /// record's check reads.
    pub(crate) fn view<'a>(&'a self, id: usize, plain: &'a Value, stand_ins: &'a std::collections::HashMap<usize, Value>) -> &'a Value {
        match self {
            Slot::Full(v) => v,
            _ => stand_ins.get(&id).unwrap_or(plain),
        }
    }
}

/// A heap image cell's placeholder in its image form, `{type, heap}`.
fn heap_value(ty: &Value, cell: u32) -> Value {
    Value::Object(Map::from_iter([("type".to_string(), ty.clone()), ("heap".to_string(), Value::from(cell))]))
}

/// The stand-ins [`Slot::view`] returns for the records it does not hold as a `Value`: for each
/// shaped record with a realm, `{"realm": realm}`; for each split record, its other keys.
pub(crate) fn stand_ins(slots: &[Slot]) -> std::collections::HashMap<usize, Value> {
    let mut out = std::collections::HashMap::new();
    for (id, slot) in slots.iter().enumerate() {
        match slot {
            Slot::Shaped { realm: Some(realm), .. } => {
                out.insert(id, Value::Object(Map::from_iter([("realm".to_string(), realm.clone())])));
            }
            Slot::Split { rest, .. } => {
                out.insert(id, Value::Object(rest.clone()));
            }
            _ => {}
        }
    }
    out
}

impl<'de> Deserialize<'de> for Slot {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Slot;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Slot, A::Error> {
                let mut rest = Map::new();
                let (mut data, mut elements) = (None, None);
                while let Some(key) = map.next_key::<String>()? {
                    // (a repeated key: the last one, as a Value map keeps)
                    match key.as_str() {
                        "data" | "elements" => {
                            let target = if key == "data" { &mut data } else { &mut elements };
                            *target = None;
                            rest.remove(&key);
                            match map.next_value::<PrimList>()? {
                                PrimList::List(l) => *target = Some(l),
                                PrimList::Not(v) => {
                                    rest.insert(key, v);
                                }
                            }
                        }
                        _ => {
                            let v = map.next_value::<Value>()?;
                            rest.insert(key, v);
                        }
                    }
                }
                let shaped = data.is_some()
                    && elements.is_none()
                    && rest.contains_key("type")
                    && rest.contains_key("shape")
                    && rest.keys().all(|k| matches!(k.as_str(), "type" | "shape" | "realm"));
                if shaped {
                    return Ok(Slot::Shaped {
                        ty: rest.remove("type").unwrap(),
                        shape: rest.remove("shape").unwrap(),
                        realm: rest.remove("realm"),
                        data: data.unwrap(),
                    });
                }
                if data.is_none() && elements.is_none() {
                    return Ok(Slot::Full(Value::Object(rest)));
                }
                Ok(Slot::Split { rest, data, elements })
            }
            fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Slot, A::Error> {
                Value::deserialize(de::value::SeqAccessDeserializer::new(seq)).map(Slot::Full)
            }
            fn visit_bool<E>(self, v: bool) -> Result<Slot, E> {
                Ok(Slot::Full(Value::Bool(v)))
            }
            fn visit_i64<E>(self, v: i64) -> Result<Slot, E> {
                Ok(Slot::Full(Value::from(v)))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Slot, E> {
                Ok(Slot::Full(Value::from(v)))
            }
            fn visit_f64<E>(self, v: f64) -> Result<Slot, E> {
                Ok(Slot::Full(Value::from(v)))
            }
            fn visit_str<E>(self, v: &str) -> Result<Slot, E> {
                Ok(Slot::Full(Value::String(v.to_string())))
            }
            fn visit_unit<E>(self) -> Result<Slot, E> {
                Ok(Slot::Full(Value::Null))
            }
        }
        d.deserialize_any(V)
    }
}

/// The loader's form of a record (see the module comment).
impl Serialize for Slot {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Slot::Full(v) => v.serialize(s),
            Slot::Heap { ty, cell } => heap_value(ty, *cell).serialize(s),
            Slot::Shaped { ty, shape, realm, data } => {
                let mut m = s.serialize_map(None)?;
                m.serialize_entry("type", ty)?;
                m.serialize_entry("shape", shape)?;
                if let Some(realm) = realm {
                    m.serialize_entry("realm", realm)?;
                }
                m.serialize_entry("data", data)?;
                m.end()
            }
            Slot::Split { rest, data, elements } => {
                let mut m = s.serialize_map(None)?;
                for (k, v) in rest {
                    m.serialize_entry(k, v)?;
                }
                if let Some(data) = data {
                    m.serialize_entry("data", data)?;
                }
                if let Some(elements) = elements {
                    m.serialize_entry("elements", elements)?;
                }
                m.end()
            }
        }
    }
}

/// An image's (or a worker's) graph: `records` as [`Slot`]s (None when it is not a list), the
/// other keys in `rest` (an object; empty when the graph is not one).
pub(crate) struct Graph {
    pub(crate) rest: Value,
    pub(crate) records: Option<Vec<Slot>>,
}

impl Graph {
    /// The graph of an already parsed `Value` (a worker's part of its page's image).
    pub(crate) fn from_value(v: Value) -> Graph {
        serde_json::from_value(v).unwrap_or(Graph { rest: Value::Object(Map::new()), records: None })
    }
}

impl<'de> Deserialize<'de> for Graph {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Graph;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Graph, A::Error> {
                let mut rest = Map::new();
                let mut records = None;
                while let Some(key) = map.next_key::<String>()? {
                    if key == "records" {
                        records = None;
                        rest.remove("records");
                        match map.next_value::<SlotList>()? {
                            SlotList::List(l) => records = Some(l),
                            SlotList::Not(v) => {
                                rest.insert(key, v);
                            }
                        }
                    } else {
                        let v = map.next_value::<Value>()?;
                        rest.insert(key, v);
                    }
                }
                Ok(Graph { rest: Value::Object(rest), records })
            }
            fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Graph, A::Error> {
                de::IgnoredAny::deserialize(de::value::SeqAccessDeserializer::new(seq))?;
                Ok(Graph { rest: Value::Object(Map::new()), records: None })
            }
            fn visit_bool<E>(self, _: bool) -> Result<Graph, E> {
                Ok(Graph { rest: Value::Object(Map::new()), records: None })
            }
            fn visit_i64<E>(self, _: i64) -> Result<Graph, E> {
                Ok(Graph { rest: Value::Object(Map::new()), records: None })
            }
            fn visit_u64<E>(self, _: u64) -> Result<Graph, E> {
                Ok(Graph { rest: Value::Object(Map::new()), records: None })
            }
            fn visit_f64<E>(self, _: f64) -> Result<Graph, E> {
                Ok(Graph { rest: Value::Object(Map::new()), records: None })
            }
            fn visit_str<E>(self, _: &str) -> Result<Graph, E> {
                Ok(Graph { rest: Value::Object(Map::new()), records: None })
            }
            fn visit_unit<E>(self) -> Result<Graph, E> {
                Ok(Graph { rest: Value::Object(Map::new()), records: None })
            }
        }
        d.deserialize_any(V)
    }
}

/// `records` as a list of [`Slot`]s, or the value read where it is not a list.
enum SlotList {
    List(Vec<Slot>),
    Not(Value),
}

impl<'de> Deserialize<'de> for SlotList {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        // (read as a Value first only when it is not a list)
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = SlotList;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<SlotList, A::Error> {
                let mut list = Vec::with_capacity(seq.size_hint().unwrap_or(0).min(4096));
                while let Some(slot) = seq.next_element::<Slot>()? {
                    list.push(slot);
                }
                Ok(SlotList::List(list))
            }
            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<SlotList, A::Error> {
                Value::deserialize(de::value::MapAccessDeserializer::new(map)).map(SlotList::Not)
            }
            fn visit_bool<E>(self, v: bool) -> Result<SlotList, E> {
                Ok(SlotList::Not(Value::Bool(v)))
            }
            fn visit_i64<E>(self, v: i64) -> Result<SlotList, E> {
                Ok(SlotList::Not(Value::from(v)))
            }
            fn visit_u64<E>(self, v: u64) -> Result<SlotList, E> {
                Ok(SlotList::Not(Value::from(v)))
            }
            fn visit_f64<E>(self, v: f64) -> Result<SlotList, E> {
                Ok(SlotList::Not(Value::from(v)))
            }
            fn visit_str<E>(self, v: &str) -> Result<SlotList, E> {
                Ok(SlotList::Not(Value::String(v.to_string())))
            }
            fn visit_unit<E>(self) -> Result<SlotList, E> {
                Ok(SlotList::Not(Value::Null))
            }
        }
        d.deserialize_any(V)
    }
}

/// A whole image: its `graph` as a [`Graph`], every other key a `Value` in `rest`. Not an object:
/// an empty `rest` (whose header the loader then refuses) and no graph.
pub(crate) struct ImageDoc {
    pub(crate) rest: Value,
    pub(crate) graph: Option<Graph>,
}

impl<'de> Deserialize<'de> for ImageDoc {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = ImageDoc;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<ImageDoc, A::Error> {
                let mut rest = Map::new();
                let mut graph = None;
                while let Some(key) = map.next_key::<String>()? {
                    if key == "graph" {
                        graph = Some(map.next_value::<Graph>()?);
                    } else {
                        let v = map.next_value::<Value>()?;
                        rest.insert(key, v);
                    }
                }
                Ok(ImageDoc { rest: Value::Object(rest), graph })
            }
            fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<ImageDoc, A::Error> {
                de::IgnoredAny::deserialize(de::value::SeqAccessDeserializer::new(seq))?;
                Ok(ImageDoc { rest: Value::Object(Map::new()), graph: None })
            }
            fn visit_bool<E>(self, _: bool) -> Result<ImageDoc, E> {
                Ok(ImageDoc { rest: Value::Object(Map::new()), graph: None })
            }
            fn visit_i64<E>(self, _: i64) -> Result<ImageDoc, E> {
                Ok(ImageDoc { rest: Value::Object(Map::new()), graph: None })
            }
            fn visit_u64<E>(self, _: u64) -> Result<ImageDoc, E> {
                Ok(ImageDoc { rest: Value::Object(Map::new()), graph: None })
            }
            fn visit_f64<E>(self, _: f64) -> Result<ImageDoc, E> {
                Ok(ImageDoc { rest: Value::Object(Map::new()), graph: None })
            }
            fn visit_str<E>(self, _: &str) -> Result<ImageDoc, E> {
                Ok(ImageDoc { rest: Value::Object(Map::new()), graph: None })
            }
            fn visit_unit<E>(self) -> Result<ImageDoc, E> {
                Ok(ImageDoc { rest: Value::Object(Map::new()), graph: None })
            }
        }
        d.deserialize_any(V)
    }
}

/// The graph's JSON for restore.js: `rest`'s keys and `records` in the loader's form.
pub(crate) fn loader_json(graph: &Graph) -> Vec<u8> {
    struct Out<'a>(&'a Graph);
    impl Serialize for Out<'_> {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            let mut m = s.serialize_map(None)?;
            if let Value::Object(rest) = &self.0.rest {
                for (k, v) in rest {
                    m.serialize_entry(k, v)?;
                }
            }
            m.serialize_entry("records", &Records(self.0.records.as_deref().unwrap_or(&[])))?;
            m.end()
        }
    }
    struct Records<'a>(&'a [Slot]);
    impl Serialize for Records<'_> {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            let mut seq = s.serialize_seq(Some(self.0.len()))?;
            for slot in self.0 {
                seq.serialize_element(slot)?;
            }
            seq.end()
        }
    }
    serde_json::to_vec(&Out(graph)).unwrap()
}
