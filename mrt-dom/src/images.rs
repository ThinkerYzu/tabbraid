//! The state of `<img>` and `<input type=image>` elements' current image requests (Gecko:
//! nsImageLoadingContent's mCurrentRequest and the BROKEN element state): what layout needs to size them
//! (mrt-layout's nsImageFrame.rs).
//!
//! The requests themselves stay in the JS layer (bridge.js `imageStates`), which writes the state here
//! whenever it changes (`mrt_dom_set_image_state`). An element without an entry has no request: no `src`,
//! or an image the runtime does not load (`srcset`, `<picture>`, `loading=lazy`: GAPS B133), or a document
//! without scripts. Layout treats it as broken, as Gecko does an image without a request.
use crate::{Dom, NodeId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageState {
    /// Its image is not there yet.
    Loading,
    /// Its natural size, in CSS pixels.
    Loaded { width: u32, height: u32 },
    /// The load failed.
    Broken,
}

impl ImageState {
    /// The state as bridge.js and a saved DOM write it: 1 loading, 2 loaded, 3 broken (the size only
    /// for 2); `None` for any other number.
    pub fn from_parts(status: u32, width: u32, height: u32) -> Option<ImageState> {
        match status {
            1 => Some(ImageState::Loading),
            2 => Some(ImageState::Loaded { width, height }),
            3 => Some(ImageState::Broken),
            _ => None,
        }
    }

    pub fn parts(self) -> (u32, u32, u32) {
        match self {
            ImageState::Loading => (1, 0, 0),
            ImageState::Loaded { width, height } => (2, width, height),
            ImageState::Broken => (3, 0, 0),
        }
    }
}

impl Dom {
    pub fn image_state(&self, id: NodeId) -> Option<ImageState> {
        self.image_states.get(&id).copied()
    }

    /// Sets or, with `None`, removes an element's image state. Returns whether it changed.
    pub fn set_image_state(&mut self, id: NodeId, state: Option<ImageState>) -> bool {
        match state {
            Some(s) => self.image_states.insert(id, s) != Some(s),
            None => self.image_states.remove(&id).is_some(),
        }
    }
}
