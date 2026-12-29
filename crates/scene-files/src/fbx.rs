//! FBX 7.x files, binary and text.
//!
//! Written from the public descriptions of the format (the FBX SDK's published help on its
//! properties and the node transform, and the binary layout published at
//! <https://code.blender.org/2013/08/fbx-binary-file-format-specification/>); the constants at a
//! binary file's end are those of the `fbxcel` crate (MIT OR Apache-2.0), see ATTRIBUTION.md.

mod ascii;
mod read;
mod tree;
mod write;

pub use read::{Axes, read};
pub use write::write;

/// Largest FBX file read.
pub const MAX_FBX_BYTES: usize = 1 << 30;

/// Whether `bytes` start as an FBX file does, binary or text.
pub fn is_fbx(bytes: &[u8]) -> bool {
    bytes.starts_with(tree::MAGIC) || ascii::version(bytes).is_some()
}

#[cfg(test)]
mod tests;
