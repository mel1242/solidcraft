//! Scene files of other 3D programs (FBX, Blender, Unity): a design written as one, and
//! `file.convert`, which writes one 3D file as another without making it a design where neither
//! needs to be, so that shape keys, images, materials, nodes and layers are kept.
//!
//! Opening and inserting such a file is `doc.open`'s and `file.insert_mesh`'s, as for any mesh.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Value, json};
use solidcraft_doc::export_curves::sketch_at_copy;
use solidcraft_doc::{ModelState, SolvedSketch};
use solidcraft_geom::PlaneGeom as _;
use solidcraft_io::Format;
use solidcraft_io::scene_files::{self as scenes, DrawnSketch, Holds, Picture, Scene, SceneFormat, Shown, WriteOptions};

use super::CommandSpec;
use super::file::{self, usable_path, write_export_file};
use crate::params::{bad, str_};
use crate::schema::file::{ExportResult, FbxPresetParam, ModelThreads, UnityPipelineParam, UnityVersionParam};
use crate::schema::scene_files::{ConvertParams, ConvertResult};
use crate::schema::{TypedContract, output_schema_for};
use crate::view::{sketch_shown, sketch_shown_at};
use crate::{EngineError, Result, Session};

const CONVERT_CONTRACT: TypedContract<ConvertParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new("file.convert", "Convert 3D File", crate::checked!("file.convert", convert))
    .any_part()
    .icon("export")
    .noundo()
    .contract(&CONVERT_CONTRACT)
    .output(output_schema_for::<ConvertResult>)
    .params(concat!(
        "input: the 3D file to read (.fbx, .blend, .glb, .gltf, .unitypackage, a .unity or .prefab in its Unity project, the project's folder or a .zip of it, or any file SolidCraft opens); ",
        "output: the file to write (.fbx, .blend, .unitypackage, .glb, .obj, .stl, .3mf or another format file.export writes; with format: unity-project a .zip or the folder to make); ",
        "format?: as file.export takes it (default from the extension); ",
        "asset?: the part of a Unity package or project to read, by its path in it or the end of one (default its prefabs, models and meshes that no other prefab uses, else its scenes); ",
        "shape_keys?: {name: weight} (0 none, 1 full; default the file's own weights); ",
        "fbx_preset?: blender|unity (the program an FBX file is for: its axes and FBX version; default neither); fbx_custom?: bool (with fbx_preset, default false: true writes it so that the program reads all of it); ",
        "unity_version?: 2022.3|6000.0 (a project; default 2022.3); unity_pipeline?: built-in|universal (a package's materials; default built-in); ",
        "overwrite?: bool (default false) ",
        "→ {input, path, bytes, format, files, objects, meshes, shape_keys, materials, textures, layers, warnings}: from FBX, Blender, glTF and Unity files to FBX, Blender, Unity, GLB and OBJ, meshes, shape keys, materials, images, objects and layers are kept where the format has them; from any other file the bodies and their looks are; to a format for printing the meshes are written as the file shows them. The open design is unchanged",
    ))];

/// `fbx_preset` and `fbx_custom` for an FBX file, `unity_version` and `unity_pipeline` for a Unity
/// one.
fn write_options(p: &Value, cmd: &str, format: Format) -> Result<WriteOptions> {
    let (preset, custom) = crate::schema::file::fbx_options(p.get("fbx_preset"), p.get("fbx_custom"), format).map_err(|e| bad(cmd, e))?;
    let version = crate::schema::file::unity_version(p.get("unity_version"), format).map_err(|e| bad(cmd, e))?;
    let pipeline = crate::schema::file::unity_pipeline(p.get("unity_pipeline"), format).map_err(|e| bad(cmd, e))?;
    let mut options = WriteOptions::default();
    options.fbx.custom = custom;
    options.fbx.target = match preset {
        None => scenes::FbxTarget::Any,
        Some(FbxPresetParam::Blender) => scenes::FbxTarget::Blender,
        Some(FbxPresetParam::Unity) => scenes::FbxTarget::Unity,
    };
    if version == Some(UnityVersionParam::V6000_0) {
        options.unity.editor = scenes::Editor::V6000_0;
    }
    if pipeline == Some(UnityPipelineParam::Universal) {
        options.unity.pipeline = scenes::Pipeline::Universal;
    }
    Ok(options)
}

/// The design's bodies as an FBX, Blender or Unity file: the placed components as objects, the
/// bodies' meshes with their looks as materials. The files are made before any is written.
pub(super) fn export(s: &Session, cmd: &str, path: &str, format: Format, scene_format: SceneFormat, bodies: &[String], p: &Value) -> Result<Value> {
    let options = write_options(p, cmd, format)?;
    let quality = file::mesh_quality(p, cmd)?;
    let mut warnings = Vec::new();
    // A custom FBX holds all the design shows; chosen bodies are written without what is beside them.
    let shown = match options.fbx.custom {
        true => Some(shown(s, p.get("bodies").and_then(Value::as_array).is_none_or(Vec::is_empty), &mut warnings)?),
        false => None,
    };
    let scene = design_scene(s, cmd, path, bodies, quality.quality, file::hierarchy(p, cmd, format)?, shown.as_ref())?;
    warnings.extend(scene.notes.iter().cloned());
    let bound = super::render::bound_bodies(s, cmd)?;
    for (body, (setup, what)) in bound.iter().filter(|(b, _)| bodies.is_empty() || bodies.contains(b)) {
        warnings.push(format!(
            "{body}: render setup `{setup}` gives it {what}, which {} export does not write yet: written with its look",
            format.label()
        ));
    }
    let written = write(&scene, path, scene_format, &options, Overwrite::Yes)?;
    warnings.extend(written.warnings);
    let reply = ExportResult { path: path.to_string(), bytes: written.bytes, format: format!("{format:?}"), warnings, ..ExportResult::default() };
    serde_json::to_value(reply).map_err(|e| EngineError::Other(e.to_string()))
}

/// What the design shows beside its bodies' meshes: which bodies are hidden and, for the `whole`
/// design, the curves of the sketches and the pictures the view shows. `warnings` gets what the
/// design has that no FBX file can hold.
fn shown(s: &Session, whole: bool, warnings: &mut Vec<String>) -> Result<Shown> {
    let world = s.world_state()?;
    let hidden = world.bodies.iter().filter(|b| !s.body_visible(&b.name)).map(|b| b.name.clone()).collect();
    let mut shown = Shown { hidden, ..Default::default() };
    if whole {
        shown.sketches = drawn_sketches(s, &world)?;
        shown.pictures = pictures(s, warnings);
        left_out(s, warnings)?;
    }
    Ok(shown)
}

/// The curves of the sketches the view shows, at each placement they are shown at.
fn drawn_sketches(s: &Session, world: &ModelState) -> Result<Vec<DrawnSketch>> {
    let draw = |ss: &SolvedSketch| {
        let sketch = &ss.sketch;
        let helps = sketch
            .curves
            .iter()
            .zip(sketch.cut_sources())
            .map(|(c, source)| source || c.construction || c.centerline || c.infinite || c.spline_guide_owner().is_some());
        let planar = helps
            .enumerate()
            .filter(|(_, helps)| !helps)
            .map(|(at, _)| sketch.polyline(at).into_iter().map(|p| ss.plane.to_world(p)).collect::<Vec<_>>());
        let curves = planar.chain(sketch.wires.iter().map(|w| w.pts.clone())).filter(|points| points.len() > 1);
        DrawnSketch { name: ss.name.clone(), curves: curves.map(|points| points.iter().map(|p| [p.x, p.y, p.z]).collect()).collect() }
    };
    let mut out = Vec::new();
    for ss in &world.sketches {
        if sketch_shown(s, ss.feature) {
            out.push(draw(ss));
        }
        for copy in world.sketch_copies.get(&ss.feature).into_iter().flat_map(|copies| copies.iter()) {
            if sketch_shown_at(s, ss.feature, &copy.path) {
                out.push(draw(&sketch_at_copy(ss, &copy.delta)?));
            }
        }
    }
    out.retain(|sketch| !sketch.curves.is_empty());
    Ok(out)
}

/// The canvases and decals the view shows, at each placement of their components.
fn pictures(s: &Session, warnings: &mut Vec<String>) -> Vec<Picture> {
    let doc = file::shown_document(s);
    let placements = doc.placements();
    file::shown_decals(&doc, &s.model.state(), warnings)
        .into_iter()
        .map(|decal| {
            let placed = placements.iter().filter(|(component, path, _)| *component == decal.component && s.occurrence_visible(path));
            Picture {
                name: decal.name,
                corners: decal.local.map(|p| [p.x, p.y, p.z]),
                places: placed.map(|(.., at)| *at).collect(),
                image: decal.image,
            }
        })
        .collect()
}

/// Says in `warnings` what the design has that an FBX file has no place for.
fn left_out(s: &Session, warnings: &mut Vec<String>) -> Result<()> {
    if !s.doc.point_clouds.is_empty() {
        warnings.push(format!("point clouds left out ({}): FBX holds surfaces, not points", s.doc.point_clouds.len()));
    }
    let threads = file::cosmetic_threads(s, &ModelThreads::All)?;
    if !threads.is_empty() {
        let names: Vec<&str> = threads.iter().map(|(_, name)| name.as_str()).collect();
        warnings.push(format!("cosmetic threads are written as smooth faces ({}): model_threads: all models them in the file", names.join(", ")));
    }
    if !s.doc.assembly.joints.is_empty() {
        warnings.push(format!("joints left out ({}): FBX holds where the parts are, not how they move", s.doc.assembly.joints.len()));
    }
    Ok(())
}

/// The design's bodies as a scene named after the file, with the rest it shows when `shown` has it.
fn design_scene(
    s: &Session,
    cmd: &str,
    path: &str,
    bodies: &[String],
    quality: solidcraft_io::MeshQuality,
    hierarchy: bool,
    shown: Option<&Shown>,
) -> Result<Scene> {
    let glass = super::render::glass_bodies(s, cmd, bodies)?;
    let options = solidcraft_io::GlbOptions { quality, hierarchy, glass };
    let world = s.world_state()?;
    Ok(scenes::from_design(&file::shown_document(s), &s.model.state(), &world, bodies, &stem(path), &options, shown)?)
}

fn stem(path: &str) -> String {
    let name = Path::new(path.trim_end_matches(['/', '\\'])).file_stem().map(|n| n.to_string_lossy().trim().to_string());
    name.filter(|n| !n.is_empty()).unwrap_or_else(|| "Scene".into())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Overwrite {
    Yes,
    No,
}

struct Written {
    files: Vec<String>,
    bytes: usize,
    warnings: Vec<String>,
}

/// Writes the scene to `path`: one file, a file with others beside it (OBJ), or a Unity project as
/// a folder or a `.zip`.
fn write(scene: &Scene, path: &str, format: SceneFormat, options: &WriteOptions, overwrite: Overwrite) -> Result<Written> {
    solidcraft_io::vfs::check_new(path).map_err(|e| EngineError::Other(solidcraft_io::vfs::named(path, &e)))?;
    let name = stem(path);
    let (mut files, warnings) = scenes::write(scene, format, &name, options)?;
    let folder = Path::new(path);
    let zip = folder.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip"));
    let targets: Vec<(String, Vec<u8>)> = match format {
        SceneFormat::UnityProject if zip => vec![(path.to_string(), scenes::zipped(&files, &name)?)],
        SceneFormat::UnityProject => files.into_iter().map(|(inside, bytes)| (folder.join(inside).to_string_lossy().into_owned(), bytes)).collect(),
        _ => {
            // The first file is the one asked for, whatever extension it was given.
            if let Some(first) = files.first_mut() {
                first.0 = folder.file_name().map_or(name, |n| n.to_string_lossy().into_owned());
            }
            files.into_iter().map(|(file, bytes)| (folder.with_file_name(file).to_string_lossy().into_owned(), bytes)).collect()
        }
    };
    if overwrite == Overwrite::No {
        refuse_taken(targets.iter().map(|(target, _)| target.as_str()))?;
    }
    for (target, bytes) in &targets {
        write_export_file(target, bytes)?;
    }
    Ok(Written { bytes: targets.iter().map(|t| t.1.len()).sum(), files: targets.into_iter().map(|t| t.0).collect(), warnings })
}

/// Refuses files to write of which one is there already.
pub(super) fn refuse_taken<'a>(mut targets: impl Iterator<Item = &'a str>) -> Result<()> {
    match targets.find(|target| solidcraft_io::vfs::exists(target)) {
        Some(taken) => Err(EngineError::Other(format!("{taken} is already there: give another output, or overwrite: true to replace it"))),
        None => Ok(()),
    }
}

fn convert(_s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "file.convert";
    let path = |key: &str| str_(p, key).filter(|path| usable_path(path)).ok_or_else(|| bad(cmd, format!("`{key}` is required")));
    let (input, output) = (path("input")?, path("output")?);
    let named = str_(p, "format");
    let format = Format::from_name(named.unwrap_or(output)).map_err(|_| {
        let kind = named.map_or_else(|| format!("`{output}` does not say the format to write by its extension"), |f| format!("`{f}` is no format"));
        bad(cmd, format!("{kind}: name one of fbx, blend, unitypackage, unity-project, glb, obj, stl, 3mf or another that file.export writes"))
    })?;
    let overwrite = match p.get("overwrite") {
        None | Some(Value::Null | Value::Bool(false)) => Overwrite::No,
        Some(Value::Bool(true)) => Overwrite::Yes,
        Some(_) => return Err(bad(cmd, "`overwrite` must be true or false")),
    };
    let weights = weights(p, cmd)?;
    let options = write_options(p, cmd, format)?;
    let asset = str_(p, "asset").filter(|a| !a.trim().is_empty());
    let target = format.scene().or_else(|| SceneFormat::of(format.extension()).filter(|_| [Format::GLB, Format::OBJ].contains(&format)));
    // Before a long conversion; the files beside this one are known once it is done.
    if overwrite == Overwrite::No && target.is_none() && solidcraft_io::vfs::is_file(output) {
        refuse_taken(std::iter::once(output))?;
    }
    let mut warnings = Vec::new();
    let read = read_scene(input, asset)?;
    if read.is_none() && (asset.is_some() || !weights.is_empty()) {
        return Err(bad(cmd, "`asset` is for Unity files, and `shape_keys` for FBX, Blender, glTF and Unity ones"));
    }
    let mut reply = ConvertResult { input: input.to_string(), path: output.to_string(), format: format!("{format:?}"), ..Default::default() };
    // Without a scene file to read or to write, or for a format with no place for one, a design of
    // its own stands between: the open one is left as it is.
    let mut between = Session { keep_files: overwrite == Overwrite::No, ..Session::default() };
    let scene = match (read, target) {
        (Some(mut scene), target) => {
            let missing = scenes::set_shape_keys(&mut scene, &weights);
            if !missing.is_empty() {
                let known: Vec<&str> = scene.meshes.iter().flat_map(|m| &m.keys).map(|k| k.name.as_str()).take(12).collect();
                let known = if known.is_empty() { "it has none".to_string() } else { format!("it has {}", known.join(", ")) };
                return Err(bad(cmd, format!("no shape key is named {}: {known}", missing.join(", "))));
            }
            count(&mut reply, Holds::of(&scene));
            if target.is_none() {
                file::add_scene(&mut between, input, scene, &mut warnings)?;
                None
            } else {
                warnings.append(&mut scene.notes);
                Some(scene)
            }
        }
        (None, _) => {
            let opened = between.execute("doc.open", &json!({"path": input}))?;
            warnings.extend(warnings_of(&opened));
            // A design without bodies holds none of what is counted.
            let holds = scenes::holds_of_design(&between.doc, &between.model.state(), &*between.world_state()?);
            count(&mut reply, holds.unwrap_or_default());
            None
        }
    };
    let scene = match (scene, target) {
        (None, Some(_)) => {
            let mut scene = design_scene(&between, cmd, output, &[], solidcraft_io::MeshQuality::default(), true, None)?;
            warnings.append(&mut scene.notes);
            Some(scene)
        }
        (scene, _) => scene,
    };
    match (scene, target) {
        (Some(scene), Some(target)) => {
            let written = write(&scene, output, target, &options, overwrite)?;
            (reply.files, reply.bytes) = (written.files, written.bytes);
            warnings.extend(written.warnings);
        }
        _ => {
            let mut export = json!({"path": output});
            if let Some(named) = named {
                export["format"] = json!(named);
            }
            let written = between.execute("file.export", &export)?;
            let list = written.get("files").and_then(Value::as_array).into_iter().flatten();
            reply.files = list.filter_map(Value::as_str).map(str::to_string).collect();
            if reply.files.is_empty() {
                reply.files.push(output.to_string());
            }
            // The exports write the files beside it first.
            if let Some(files) = reply.files.iter().position(|f| f == output).and_then(|at| reply.files.get_mut(..=at)) {
                files.rotate_right(1);
            }
            reply.bytes = reply.files.iter().filter_map(|f| solidcraft_io::vfs::len(f).ok()).sum::<u64>() as usize;
            reply.path = str_(&written, "path").unwrap_or(output).to_string();
            warnings.extend(warnings_of(&written));
        }
    }
    reply.warnings = each_once(warnings);
    serde_json::to_value(reply).map_err(|e| EngineError::Other(e.to_string()))
}

fn warnings_of(reply: &Value) -> impl Iterator<Item = String> {
    reply.get("warnings").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string)
}

/// The warnings without the ones said before.
pub(super) fn each_once(mut warnings: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    warnings.retain(|w| seen.insert(w.clone()));
    warnings
}

fn count(reply: &mut ConvertResult, holds: Holds) {
    (reply.objects, reply.meshes, reply.shape_keys) = (holds.objects, holds.meshes, holds.shape_keys);
    (reply.materials, reply.textures, reply.layers) = (holds.materials, holds.textures, holds.layers);
}

/// `shape_keys`: a weight for each name, from 0 to 1 and past them where a file allows it.
fn weights(p: &Value, cmd: &str) -> Result<BTreeMap<String, f64>> {
    let wrong = || bad(cmd, "`shape_keys` must be an object of names and weights, such as {\"Smile\": 1}");
    match p.get("shape_keys") {
        None | Some(Value::Null) => Ok(BTreeMap::new()),
        Some(Value::Object(list)) => list
            .iter()
            .map(|(name, weight)| {
                let weight = weight.as_f64().filter(|w| w.is_finite() && w.abs() <= 100.0).ok_or_else(wrong)?;
                Ok((name.clone(), weight))
            })
            .collect(),
        Some(_) => Err(wrong()),
    }
}

/// The scene in an FBX, Blender, glTF or Unity file; `None` for any other file.
fn read_scene(input: &str, asset: Option<&str>) -> Result<Option<Scene>> {
    let named = |e: solidcraft_io::IoError| EngineError::Other(format!("{input}: {e}"));
    if scenes::is_unity_project(input) {
        return scenes::UnityFiles::open(input).and_then(|files| files.read(asset)).map(Some).map_err(named);
    }
    if !SceneFormat::of(input).is_some_and(SceneFormat::is_read) {
        return Ok(None);
    }
    let kind = solidcraft_io::limits::Kind::Step;
    let bytes = solidcraft_io::limits::read(input, kind).map_err(|e| EngineError::Other(solidcraft_io::vfs::named(input, &e)))?;
    let folder = Path::new(input).parent().map(Path::to_path_buf).unwrap_or_default();
    let mut load = |name: &str| solidcraft_io::limits::read(&folder.join(name).to_string_lossy(), kind).map_err(|e| e.to_string());
    scenes::read(&bytes, input, asset, &mut load).map(Some).map_err(named)
}

#[cfg(test)]
#[path = "scene_files_tests.rs"]
mod tests;
