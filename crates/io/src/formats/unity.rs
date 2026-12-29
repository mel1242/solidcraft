//! Unity packages, projects (a `.zip` of the folder) and the scenes and prefabs in a project.

use super::{
    ExportScope, ExportSpec, FormatSpec, ImportSpec, ImportTarget, OptionKind, OptionSpec, Role, WriteKind, scene::Reader, write::FromDesign,
};

/// The Unity version a project says it was made with; both read the same assets.
const VERSION: OptionSpec = OptionSpec {
    param: "unity_version",
    label: "Unity version",
    kind: OptionKind::Choice { choices: &[("2022.3", "2022.3 LTS"), ("6000.0", "Unity 6 (6000.0)")], default: 0 },
};

/// The shaders its materials are for.
const PIPELINE: OptionSpec = OptionSpec {
    param: "unity_pipeline",
    label: "Render pipeline",
    kind: OptionKind::Choice { choices: &[("built-in", "Built-in"), ("universal", "Universal (URP)")], default: 0 },
};

const READ: ImportSpec =
    ImportSpec { target: ImportTarget::Mesh, options: &[], native_only: false, also_as: &[], also_takes: &[], reader: Some(&Reader) };

pub static PACKAGE: FormatSpec = FormatSpec {
    id: "unitypackage",
    label: "Unity package",
    extensions: &["unitypackage"],
    role: Role::Artifact,
    writes: &[&PACKAGE_KIND],
    import: Some(READ),
    export: Some(ExportSpec { command: "file.export", format: None, options: &[PIPELINE], scope: ExportScope::Bodies, lossless: false }),
};

pub static ASSET: FormatSpec = FormatSpec {
    id: "unity-asset",
    label: "Unity scene or prefab",
    extensions: &["prefab", "unity"],
    role: Role::Artifact,
    writes: &[],
    import: Some(READ),
    export: None,
};

/// `file.export` writes the project's folder too, for a path that is no `.zip`. A `.zip` is not
/// opened: that is a plugin or a board to install or insert. `file.convert` reads one.
pub static PROJECT: FormatSpec = FormatSpec {
    id: "unity-project",
    label: "Unity project (.zip)",
    extensions: &["zip"],
    role: Role::Artifact,
    writes: &[&PROJECT_KIND],
    import: None,
    export: Some(ExportSpec {
        command: "file.export",
        format: Some("unity-project"),
        options: &[VERSION],
        scope: ExportScope::Bodies,
        lossless: false,
    }),
};

pub(super) static PACKAGE_KIND: WriteKind = WriteKind {
    names: &["unitypackage"],
    reply: "UnityPackage",
    label: "Unity package",
    extension: "unitypackage",
    takes: &["hierarchy", "unity_pipeline", "visible_only"],
    thumbnail: false,
    writer: &FromDesign("unitypackage (its looks come from the design; use file.export)"),
    cadmpeg: None,
};

pub(super) static PROJECT_KIND: WriteKind = WriteKind {
    names: &["unity-project"],
    reply: "UnityProject",
    label: "Unity project",
    extension: "zip",
    takes: &["hierarchy", "unity_version", "visible_only"],
    thumbnail: false,
    writer: &FromDesign("unity-project (a project folder; use file.export)"),
    cadmpeg: None,
};
