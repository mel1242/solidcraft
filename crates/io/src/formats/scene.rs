//! The reader the scene formats share: FBX, Blender and Unity files ([`crate::scene_files`]).

use super::{FormatReader, ImportTarget, Imported, MeshRead, ReadOptions, SourceFile};
use crate::Result;

pub(super) struct Reader;

impl FormatReader for Reader {
    fn read(&self, file: &mut SourceFile<'_>, _want: ImportTarget, _options: &ReadOptions) -> Result<Imported> {
        let scene = crate::scene_files::read(file.bytes, file.path, None, file.load)?;
        let import = crate::scene_files::import(scene, file.path)?;
        Ok(Imported::Mesh(Box::new(MeshRead { import, y_up: Some(false), prepared: None })))
    }
}
