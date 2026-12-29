//! Contract and reply type for `file.convert` in `cmd/scene_files.rs`.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::file::{FbxPresetParam, UnityPipelineParam, UnityVersionParam};

/// Write a 3D file as another format, leaving the open design unchanged.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ConvertParams {
    /// The file to read: FBX, Blender (.blend), glTF (.glb, .gltf), a Unity package
    /// (.unitypackage), a scene or prefab in a Unity project (.unity, .prefab), the project's folder
    /// or a .zip of it, or any other file SolidCraft opens.
    pub input: String,
    /// The file to write: .fbx, .blend, .unitypackage, .glb, .obj, .stl, .3mf or another format
    /// `file.export` writes. With `format: unity-project`, a .zip or the folder to make.
    pub output: String,
    /// The format, when the output's extension alone does not name it, as `file.export` takes it.
    /// Default: from the extension.
    #[serde(default)]
    pub format: Option<String>,
    /// The part of a Unity package or project to read, by its path in it or the end of one
    /// (`Props/Crate.prefab`). Default: its prefabs, models and meshes that no other prefab uses;
    /// without any, its scenes.
    #[serde(default)]
    pub asset: Option<String>,
    /// Shape key (blend shape) weights to set by name, 0 for none and 1 for full. A format without
    /// shape keys, such as STL or 3MF, gets the shape they give. Default: the weights in the file.
    #[serde(default)]
    pub shape_keys: Option<BTreeMap<String, f64>>,
    /// FBX only: the program the file is for, `blender` (4.5 LTS) or `unity` (2022.3): its axes,
    /// metres and FBX version. Default: neither.
    #[serde(default)]
    pub fbx_preset: Option<FbxPresetParam>,
    /// FBX with `fbx_preset` only: true writes it so that the program reads all of it. Default:
    /// false.
    #[serde(default)]
    pub fbx_custom: Option<bool>,
    /// Unity project only: the Unity version it opens in, `2022.3` (2022.3.22f1) or `6000.0`
    /// (6000.0.67f1). Default: 2022.3.
    #[serde(default)]
    pub unity_version: Option<UnityVersionParam>,
    /// Unity package only: the render pipeline its materials are for, `built-in` or `universal`
    /// (URP). Default: built-in.
    #[serde(default)]
    pub unity_pipeline: Option<UnityPipelineParam>,
    /// Allow replacing the output file, or files in the output folder. Default: false.
    #[serde(default)]
    pub overwrite: Option<bool>,
}

/// What `file.convert` returns.
#[derive(Debug, Default, Serialize, JsonSchema)]
pub struct ConvertResult {
    /// The file read, as given.
    pub input: String,
    /// The file or folder written.
    pub path: String,
    /// The bytes written, over every file.
    pub bytes: usize,
    /// The format written, as `file.export` names it.
    pub format: String,
    /// Every file written: the one at `path` first, then the ones beside it or in it.
    pub files: Vec<String>,
    /// The objects read, empty ones that hold others included.
    pub objects: usize,
    /// The meshes read.
    pub meshes: usize,
    /// The shape keys read, over all meshes.
    pub shape_keys: usize,
    /// The materials read.
    pub materials: usize,
    /// The images found.
    pub textures: usize,
    /// The layers read: Blender collections, FBX display layers or Unity layers.
    pub layers: usize,
    /// What the file read or the format written has no place for.
    pub warnings: Vec<String>,
}
