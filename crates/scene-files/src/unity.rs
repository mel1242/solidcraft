//! Unity files: packages (`.unitypackage`), and the scenes, prefabs, models, meshes and materials
//! of a project that keeps its assets as text (Unity's default, "Force Text").
//!
//! Written from Unity's public manual (the text scene format, its class ids and `.meta` files, the
//! ModelImporter and TagManager settings) for 2022.3 and 6000.0, whose files of these kinds are
//! the same. No Unity code or asset is used.

mod choose;
mod hash;
mod mesh;
mod package;
mod read;
mod shapes;
mod write;
mod yaml;

pub use choose::{AssetKind, Entry, GameObject, Model};
pub use read::{Project, package_files};
pub use write::{Editor, Options, Pipeline, write_package, write_project};

#[cfg(test)]
mod tests;
