//! bridge.js and prelude.js for mrt-js: their text, and the names each of their pieces (DESIGN
//! "Bindings made on first use") takes as parameters.
mod glue;
pub use glue::{bridge, prelude};

/// What build.rs found each piece of bridge.js to need: "name param..." per line.
pub const PIECES: &str = include_str!(concat!(env!("OUT_DIR"), "/bridge.txt"));
/// The same for prelude.js.
pub const PRELUDE_PIECES: &str = include_str!(concat!(env!("OUT_DIR"), "/prelude.txt"));
