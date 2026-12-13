//! Reading and writing of Figma `.fig` files (fig-kiwi container + Kiwi encoding).

pub mod container;
pub mod kiwi;

pub use kiwi::{Schema, V};

/// Figma's binary Kiwi schema, used when creating new files.
pub const SCHEMA: &[u8] = include_bytes!("../assets/figma.kiwi");
