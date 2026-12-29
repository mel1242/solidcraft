//! FBX: its objects are the components, and it says its own unit and axes.

use super::{ExportScope, ExportSpec, FormatSpec, ImportSpec, ImportTarget, Role, WriteKind, scene::Reader, write::FromDesign};

pub static FORMAT: FormatSpec = FormatSpec {
    id: "fbx",
    label: "FBX",
    extensions: &["fbx"],
    role: Role::Artifact,
    writes: &[&KIND],
    import: Some(ImportSpec { target: ImportTarget::Mesh, options: &[], native_only: false, also_as: &[], also_takes: &[], reader: Some(&Reader) }),
    export: Some(ExportSpec { command: "file.export", format: None, options: &[], scope: ExportScope::Bodies, lossless: false }),
};

pub(super) static KIND: WriteKind = WriteKind {
    names: &["fbx"],
    reply: "Fbx",
    label: "FBX",
    extension: "fbx",
    takes: &["hierarchy", "visible_only"],
    thumbnail: false,
    writer: &FromDesign("fbx (its looks come from the design; use file.export)"),
    cadmpeg: None,
};
