//! Editable subdivision cages in Blender documents. The SDNA table describes
//! the file's own layouts; no Blender implementation is linked or required.
//! Format reference: <https://developer.blender.org/docs/features/core/dna/>.
use crate::{IoError, Result};
use solidcraft_feature_forms::Cage;
use solidcraft_scene_files::blend::{dna, expanded};

mod mesh;
mod write;

pub const MAX_BLEND_BYTES: usize = 256 << 20;
const SUBSURF_USE_CREASE: u64 = 1 << 4;

#[derive(Clone, Debug)]
pub struct Object {
    pub name: String,
    /// Millimetres in the document's world frame, with reflected winding fixed.
    pub cage: Cage,
    pub levels: usize,
}

/// An evaluated CAD display mesh, exported without a subdivision modifier.
#[derive(Clone, Debug)]
pub struct SurfaceObject {
    pub name: String,
    pub mesh: std::sync::Arc<solidcraft_geom::Mesh>,
}

#[derive(Clone, Debug, Default)]
pub struct Import {
    pub objects: Vec<Object>,
    /// Unsupported objects are reported individually, never silently flattened.
    pub rejected: Vec<String>,
}

impl From<solidcraft_scene_files::Error> for IoError {
    fn from(e: solidcraft_scene_files::Error) -> Self {
        IoError::Invalid(e.to_string())
    }
}

fn bad(message: impl Into<String>) -> IoError {
    IoError::Invalid(format!("Blender: {}", message.into()))
}

/// Read all supported mesh objects as independent editable Forms. Unsupported
/// modifiers are explicit rejections, so their evaluated appearance is not lost
/// without notice. Loading a file never executes its scripts.
pub fn read(bytes: &[u8]) -> Result<Import> {
    let bytes = expanded(bytes, MAX_BLEND_BYTES)?;
    let file = dna::File::read(&bytes)?;
    mesh::read(&file)
}

/// Export editable cages with Catmull-Clark modifiers and normalized creases.
/// Millimetres are retained through the scene unit scale.
pub fn write(objects: &[Object]) -> Result<Vec<u8>> {
    write::write(objects)
}

/// Export evaluated surfaces as triangle meshes. This preserves the displayed
/// shape of constrained and locally refined Forms without substituting a cage.
pub fn write_surfaces(objects: &[SurfaceObject]) -> Result<Vec<u8>> {
    write::write_surfaces(objects)
}
