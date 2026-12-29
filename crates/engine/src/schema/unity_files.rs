//! Contracts and reply types for `file.unity_contents` and `file.insert_unity` in
//! `cmd/unity_files.rs`, and for `doc.open`'s `models`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// One model of a Unity package or project.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(deny_unknown_fields)]
pub struct UnityModelParam {
    /// The asset: its path in the package or project, or the end of one (`Props/Crate.prefab`).
    pub asset: String,
    /// One object of a scene or prefab, with the objects below it: its place in the `objects`
    /// `file.unity_contents` lists for the asset, from 0. Default: all of the asset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<usize>,
}

/// List what there is to choose in a Unity package or project.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct UnityContentsParams {
    /// The package (.unitypackage), the project's folder or a .zip of it, or a scene or prefab in
    /// a project (.unity, .prefab).
    pub path: String,
    /// The scene or prefab whose objects to list, by its path in the project or the end of one.
    /// Default: the one `path` names, else none.
    #[serde(default)]
    pub asset: Option<String>,
}

/// What `file.unity_contents` returns.
#[derive(Debug, Serialize, JsonSchema)]
pub struct UnityContents {
    /// The package or project, as given.
    pub path: String,
    /// What it is called.
    pub name: String,
    /// The assets with a shape: prefabs, then models and meshes, then scenes, each by path.
    pub assets: Vec<UnityAsset>,
    /// The scene or prefab `objects` are of.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
    /// The objects of `asset`, each after the one it is below.
    pub objects: Vec<UnityObject>,
}

/// An asset with a shape.
#[derive(Debug, Serialize, JsonSchema)]
pub struct UnityAsset {
    /// Its path in the package or project.
    pub path: String,
    /// `prefab`, `model` (a file of another 3D program, such as FBX), `mesh` or `scene`.
    pub kind: String,
    /// Whether a prefab beside it shows it already.
    pub used: bool,
}

/// An object of a scene or prefab.
#[derive(Debug, Serialize, JsonSchema)]
pub struct UnityObject {
    /// Its name.
    pub name: String,
    /// The place in the list of the object it is below; none for one at the top.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<usize>,
    /// Whether it shows a mesh itself.
    pub mesh: bool,
    /// Whether it is on.
    pub active: bool,
}

/// Insert models of a Unity package or project into the open design.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct InsertUnityParams {
    /// The package or project, as `file.unity_contents` takes it.
    pub path: String,
    /// The models to insert, each in a component of its own. Default: the prefabs, models and
    /// meshes no other prefab uses (its scenes when there are none), in one component.
    #[serde(default)]
    pub models: Option<Vec<UnityModelParam>>,
}

/// What `file.insert_unity` returns.
#[derive(Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct InsertedUnity {
    /// The package or project, as given.
    pub path: String,
    /// The components made, in the order of `models`.
    pub models: Vec<InsertedUnityModel>,
    /// The bodies made, over all models.
    pub bodies: Vec<String>,
    /// What a design has no place for, or could not be read.
    pub warnings: Vec<String>,
}

/// One model inserted.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct InsertedUnityModel {
    /// The component made for it (its id).
    pub component: u64,
    /// The component's name.
    pub component_name: String,
    /// The component's occurrence in the design; none when it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurrence: Option<u64>,
    /// The bodies made for it.
    pub bodies: Vec<String>,
}

/// What `doc.open` returns for models of a Unity package or project (`models`, or a project's
/// folder).
#[derive(Debug, Serialize, JsonSchema)]
pub struct OpenedUnity {
    /// What was inserted into the new design.
    #[serde(flatten)]
    pub inserted: InsertedUnity,
    /// How many features the design has.
    pub features: usize,
    /// How many of them failed to evaluate.
    pub errors: usize,
}
