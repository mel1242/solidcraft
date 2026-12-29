//! Choosing models in a Unity package or project: what there is (`file.unity_contents`), and the
//! chosen ones in the open design (`file.insert_unity`) or in a new one (`doc.open` with `models`).

use serde_json::{Value, json};
use solidcraft_doc::Document;
use solidcraft_io::scene_files::{self as scenes, AssetKind, UnityFiles, UnityModel};

use super::CommandSpec;
use super::file::{self, usable_path};
use crate::params::{bad, str_};
use crate::schema::unity_files::{
    InsertUnityParams, InsertedUnity, InsertedUnityModel, OpenedUnity, UnityAsset, UnityContents, UnityContentsParams, UnityModelParam, UnityObject,
};
use crate::schema::{TypedContract, output_schema_for};
use crate::{EngineError, Result, Session};

/// Most models inserted at once.
const MAX_MODELS: usize = 200;

const CONTENTS_CONTRACT: TypedContract<UnityContentsParams> = TypedContract::new();
const INSERT_CONTRACT: TypedContract<InsertUnityParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("file.unity_contents", "List Unity Models", crate::checked!("file.unity_contents", contents))
        .any_part()
        .icon("list")
        .noundo()
        .contract(&CONTENTS_CONTRACT)
        .output(output_schema_for::<UnityContents>)
        .params(concat!(
            "path: a Unity package (.unitypackage), a project's folder or a .zip of it, or a .unity or .prefab file in a project; ",
            "asset?: the scene or prefab whose objects to list (default the one `path` names) ",
            "→ {path, name, assets: [{path, kind: prefab|model|mesh|scene, used}], asset?, objects: [{name, parent?, mesh, active}]}: what file.insert_unity and doc.open take in `models`. The open design is unchanged",
        )),
    CommandSpec::new("file.insert_unity", "Insert Unity Models", crate::checked!("file.insert_unity", insert))
        .any_part()
        .icon("mesh_import")
        .contract(&INSERT_CONTRACT)
        .output(output_schema_for::<InsertedUnity>)
        .params(concat!(
            "path: a Unity package (.unitypackage), a project's folder or a .zip of it, or a .unity or .prefab file in a project; ",
            "models?: [{asset, object?}] (each in a component of its own; asset: a path in the project or the end of one, object: the place in file.unity_contents's `objects` of one object of a scene or prefab, with what is below it; ",
            "default the prefabs, models and meshes that no other prefab uses, else the scenes) ",
            "→ {path, models: [{component, component_name, occurrence?, bodies}], bodies, warnings}",
        )),
];

fn files(p: &Value, cmd: &str) -> Result<(String, UnityFiles)> {
    let path = str_(p, "path").filter(|path| usable_path(path)).ok_or_else(|| bad(cmd, "`path` is required"))?;
    Ok((path.to_string(), UnityFiles::open(path)?))
}

fn contents(_s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "file.unity_contents";
    let (path, files) = files(p, cmd)?;
    let asset = str_(p, "asset").map(str::to_string).or_else(|| files.asset.clone());
    let objects = asset.as_deref().map(|asset| files.objects(asset)).transpose()?.unwrap_or_default();
    let kind = |kind| match kind {
        AssetKind::Prefab => "prefab",
        AssetKind::Model => "model",
        AssetKind::Mesh => "mesh",
        AssetKind::Scene => "scene",
    };
    let assets = files.assets()?.into_iter().map(|a| UnityAsset { path: a.path, kind: kind(a.kind).into(), used: a.used }).collect();
    let objects = objects.into_iter().map(|o| UnityObject { name: o.name, parent: o.parent, mesh: o.mesh, active: o.active }).collect();
    let reply = UnityContents { path, name: files.name, assets, asset, objects };
    serde_json::to_value(reply).map_err(|e| bad(cmd, e.to_string()))
}

/// What `models` names; nothing when it is left out.
fn models(p: &Value, cmd: &str) -> Result<Vec<UnityModel>> {
    let Some(list) = p.get("models").filter(|v| !v.is_null()) else { return Ok(Vec::new()) };
    let list: Vec<UnityModelParam> = serde_json::from_value(list.clone())
        .map_err(|e| bad(cmd, format!("`models` must be a list such as [{{\"asset\": \"Crate.prefab\"}}]: {e}")))?;
    if list.is_empty() || list.len() > MAX_MODELS {
        return Err(bad(cmd, format!("`models` must name 1 to {MAX_MODELS} models")));
    }
    Ok(list.into_iter().map(|m| UnityModel { asset: m.asset, object: m.object }).collect())
}

fn insert(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "file.insert_unity";
    let models = models(p, cmd)?;
    let (path, files) = files(p, cmd)?;
    let scenes = if models.is_empty() { vec![files.read(None)?] } else { files.read_models(&models)? };
    let mut reply = InsertedUnity { path, ..Default::default() };
    for scene in scenes {
        let made: InsertedUnityModel = serde_json::from_value(file::add_scene(s, &reply.path, scene, &mut reply.warnings)?)
            .map_err(|e| EngineError::Other(format!("the import: {e}")))?;
        reply.bodies.extend(made.bodies.iter().cloned());
        reply.models.push(made);
    }
    reply.warnings = super::scene_files::each_once(reply.warnings);
    serde_json::to_value(reply).map_err(|e| bad(cmd, e.to_string()))
}

/// Whether `doc.open` leaves the file to [`open`]: chosen models, or a project's folder.
pub(super) fn opens(p: &Value, path: &str) -> bool {
    p.get("models").is_some_and(|v| !v.is_null()) || scenes::is_unity_project(path)
}

/// `doc.open` for models of a Unity package or project: a new, unsaved design that holds them.
pub(super) fn open(s: &mut Session, p: &Value, path: &str) -> Result<OpenedUnity> {
    let models = models(p, "doc.open")?;
    let name = match models.as_slice() {
        [UnityModel { object: None, asset }] => solidcraft_io::mesh_stem(asset),
        _ => solidcraft_io::mesh_stem(path),
    };
    let mut fresh = Session::new(Document::new(&name));
    fresh.set_validation(s.validation());
    let mut params = json!({"path": path});
    if let Some(models) = p.get("models") {
        params["models"] = models.clone();
    }
    let inserted: InsertedUnity = serde_json::from_value(insert(&mut fresh, &params)?).map_err(|e| bad("doc.open", e.to_string()))?;
    // One model is the design: its component is the one being worked in.
    if let [only] = inserted.models.as_slice() {
        fresh.active_component = only.component;
        fresh.active_occurrence_path = Some(fresh.doc.first_path(only.component));
    }
    fresh.undo.clear();
    fresh.opened_from_import();
    s.replace_design(fresh);
    let errors = s.model.results.iter().filter(|r| r.error.is_some()).count();
    Ok(OpenedUnity { inserted, features: s.doc.features.len(), errors })
}

#[cfg(test)]
#[path = "unity_files_tests.rs"]
mod tests;
