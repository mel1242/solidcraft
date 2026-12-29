//! Unity files: packages (`.unitypackage`), and the scenes, prefabs, models, meshes and materials
//! of a project that keeps its assets as text (Unity's default, "Force Text").
//!
//! Written from Unity's public manual (the text scene format, its class ids and `.meta` files, the
//! ModelImporter and TagManager settings) for 2022.3 and 6000.0, whose files of these kinds are
//! the same. No Unity code or asset is used.

mod hash;
mod mesh;
mod package;
mod read;
mod shapes;
mod write;
mod yaml;

pub use package::Asset;
pub use read::{Project, read_package};
pub use write::{Editor, Options, Pipeline, write_package, write_project};

/// Whether `bytes` start as a Unity package may: a gzip file.
pub fn is_package(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x1f, 0x8b])
}

#[cfg(test)]
mod tests;
