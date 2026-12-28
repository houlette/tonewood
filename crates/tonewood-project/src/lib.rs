//! The `.songproj` song model and its edits (storage follows).
#![allow(dead_code)]

mod error;
mod history;
pub mod model;
mod ops;
mod patch;
mod validate;

pub use model::FORMAT_VERSION;
