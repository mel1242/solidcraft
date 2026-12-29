//! Blender documents: the meshes of the scene they open on, as components. Editable Forms cages
//! are read by a command of their own (`form.blend.import`).

use super::{ExportScope, ExportSpec, FormatSpec, ImportSpec, ImportTarget, Role, WriteKind, scene::Reader, write::FromDesign};

pub static FORMAT: FormatSpec = FormatSpec {
    id: "blend",
    label: "Blender",
    extensions: &["blend"],
    role: Role::Artifact,
    writes: &[&KIND],
    import: Some(ImportSpec { target: ImportTarget::Mesh, options: &[], native_only: false, also_as: &[], also_takes: &[], reader: Some(&Reader) }),
    export: Some(ExportSpec { command: "file.export", format: None, options: &[], scope: ExportScope::Bodies, lossless: false }),
};

pub(super) static KIND: WriteKind = WriteKind {
    names: &["blend"],
    reply: "Blend",
    label: "Blender",
    extension: "blend",
    takes: &["hierarchy", "visible_only"],
    thumbnail: false,
    writer: &FromDesign("blend (its looks come from the design; use file.export)"),
    cadmpeg: None,
};
