//! The legacy Rules Library where none can exist (see `mod legacy_store` in
//! prompt_store.rs): opening it always finds no library.

use anyhow::Result;
use gpui::{AppContext, Task};
use std::path::Path;

use crate::{PromptId, PromptMetadata};

pub(crate) enum PromptStore {}

impl PromptStore {
    pub(crate) fn open(_db_path: &Path) -> Result<Option<Self>> {
        Ok(None)
    }

    pub(crate) fn load(&self, _id: PromptId, _cx: &impl AppContext) -> Task<Result<String>> {
        match *self {}
    }

    pub(crate) fn all_prompt_metadata(&self) -> &[PromptMetadata] {
        match *self {}
    }
}
