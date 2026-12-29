//! Scene files of other 3D programs (FBX, Blender, Unity) and SolidCraft's designs: what such a
//! file brings into a design, a design's bodies as such a file, and one such file as another.
//!
//! The formats themselves are `solidcraft-scene-files`', which reads and writes plain
//! [`Scene`]s. A design has no place for texture coordinates, images or shape keys, so an import
//! says what it leaves out; [`convert`] keeps them, as no design is made on the way.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use cad_geom::polygon_shell::{group_areas, is_closed};
use cad_values::Vec3;
use solidcraft_doc::{Document, ModelState};
use solidcraft_scene_files::unity::{self, Project};
use solidcraft_scene_files::{Material, Mesh, Node, Split, blend, fbx, glb, obj};

pub use solidcraft_scene_files::Scene;
pub use solidcraft_scene_files::unity::{Editor, Options as UnityOptions, Pipeline};

use crate::glb::{GlbBody, GlbMaterial, GlbNode, GlbOptions};
use crate::{GltfImport, IoError, Loader, Result, limits, safe_zip, vfs};

/// Most files looked through in a Unity project's folder.
const MAX_PROJECT_FILES: usize = 400_000;
/// A Unity project's folder, by the folders in it.
const PROJECT_FOLDERS: [&str; 2] = ["Assets", "ProjectSettings"];

/// A kind of scene file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneFormat {
    Fbx,
    Blender,
    /// A Unity package.
    UnityPackage,
    /// A scene or prefab of a Unity project.
    UnityAsset,
    /// A Unity project: its folder, or a `.zip` of it.
    UnityProject,
    /// glTF binary, only written here.
    Glb,
    /// OBJ with its material library and images, only written here.
    Obj,
}

impl SceneFormat {
    /// The kind `name` names: a path, or the kind's own name (`unity-project`).
    pub fn of(name: &str) -> Option<Self> {
        let name = name.trim_end_matches(['/', '\\']).to_ascii_lowercase();
        let extension = name.rsplit(['/', '\\']).next().and_then(|n| n.rsplit_once('.')).map_or(name.as_str(), |(_, e)| e);
        Some(match extension {
            "fbx" => Self::Fbx,
            "blend" => Self::Blender,
            "unitypackage" => Self::UnityPackage,
            "unity" | "prefab" => Self::UnityAsset,
            "unity-project" | "zip" => Self::UnityProject,
            "glb" => Self::Glb,
            "obj" => Self::Obj,
            _ => return None,
        })
    }

    /// Whether [`read`] reads it.
    pub fn is_read(self) -> bool {
        !matches!(self, Self::Glb | Self::Obj)
    }

    /// Whether [`write`] writes it.
    pub fn is_written(self) -> bool {
        self != Self::UnityAsset
    }

    /// The program or standard it is of, for messages.
    fn name(self) -> &'static str {
        match self {
            Self::Fbx => "FBX",
            Self::Blender => "Blender",
            Self::UnityPackage => "Unity package",
            Self::UnityAsset => "Unity",
            Self::UnityProject => "Unity project",
            Self::Glb => "GLB",
            Self::Obj => "OBJ",
        }
    }
}

/// Whether `path` is the folder of a Unity project.
pub fn is_unity_project(path: &str) -> bool {
    PROJECT_FOLDERS.iter().all(|f| vfs::check(path).is_ok() && Path::new(path).join(f).is_dir())
}

/// Reads a scene file. `path` is where it is, for a prefab or scene, which needs the project it is
/// in; `load` reads the files beside it. `asset` names one asset of a Unity package or project.
///
/// # Errors
/// Why the file can't be read, in words for its user.
pub fn read(bytes: &[u8], path: &str, asset: Option<&str>, load: Loader<'_>) -> Result<Scene> {
    let format = SceneFormat::of(path).filter(|f| f.is_read()).ok_or_else(|| IoError::Format(path.into()))?;
    if asset.is_some() && !matches!(format, SceneFormat::UnityPackage | SceneFormat::UnityProject) {
        return Err(IoError::Invalid("`asset` names a part of a Unity package or project".into()));
    }
    let mut scene = match format {
        SceneFormat::Fbx => fbx::read(bytes, fbx::Axes::File, load)?,
        SceneFormat::Blender => blend::read(bytes, load)?,
        SceneFormat::UnityPackage => unity::read_package(bytes, asset)?,
        SceneFormat::UnityProject => read_zip(bytes, asset)?,
        _ => return read_unity_asset(path),
    };
    if scene.name.trim().is_empty() {
        scene.name = crate::mesh_stem(path);
    }
    Ok(scene)
}

/// Reads the Unity project in `folder`, or only its asset `asset`.
///
/// # Errors
/// `folder` is no Unity project, or why what it shows can't be read.
pub fn read_unity_project(folder: &str, asset: Option<&str>) -> Result<Scene> {
    vfs::check(folder).map_err(|e| IoError::Invalid(vfs::named(folder, &e)))?;
    let root = PathBuf::from(folder);
    let files = project_files(&root)?;
    let mut load = |name: &str| limits::read(&root.join(name).to_string_lossy(), limits::Kind::Step).map_err(|e| e.to_string());
    let mut scene = Project::open(&files, &mut load)?.read(asset)?;
    if scene.name.is_empty() {
        scene.name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    }
    Ok(scene)
}

/// A `.unity` or `.prefab` file with the project it is in.
fn read_unity_asset(path: &str) -> Result<Scene> {
    let full = Path::new(path);
    let root = full.ancestors().skip(1).find(|f| f.join("Assets").is_dir());
    let Some(root) = root else {
        return Err(IoError::Invalid(
            "a Unity scene or prefab only names the models it shows: open it where it is in its Unity project (the folder with Assets in it), or export it from Unity as a package".into(),
        ));
    };
    let inside = full.strip_prefix(root).map_err(|e| IoError::Invalid(e.to_string()))?;
    read_unity_project(&root.to_string_lossy(), Some(&inside.to_string_lossy().replace('\\', "/")))
}

/// The files of a project's own folders, by path from it with `/`: not the ones Unity makes from
/// them (`Library`, `Temp`), which are many.
fn project_files(root: &Path) -> Result<Vec<String>> {
    let mut files = Vec::new();
    let mut folders: Vec<PathBuf> = ["Assets", "Packages", "ProjectSettings"].iter().map(|f| root.join(f)).filter(|f| f.is_dir()).collect();
    if folders.is_empty() {
        return Err(IoError::Invalid("this is not the folder of a Unity project: it has no Assets folder".into()));
    }
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            // A link may lead anywhere, itself included.
            if kind.is_dir() {
                folders.push(entry.path());
            } else if kind.is_file()
                && let Ok(inside) = entry.path().strip_prefix(root)
            {
                files.push(inside.to_string_lossy().replace('\\', "/"));
            }
            if files.len() + folders.len() > MAX_PROJECT_FILES {
                return Err(IoError::Invalid(format!("the Unity project has more than {MAX_PROJECT_FILES} files")));
            }
        }
    }
    files.sort_unstable();
    Ok(files)
}

fn read_zip(bytes: &[u8], asset: Option<&str>) -> Result<Scene> {
    let most = limits::Kind::Step.limit();
    let zip =
        safe_zip::read(bytes, safe_zip::Limits { max_entries: MAX_PROJECT_FILES, max_entry_bytes: most, max_total_bytes: most.saturating_mul(4) })
            .map_err(|e| IoError::Invalid(e.to_string()))?;
    // The project may be in a folder of the archive.
    let inside = zip.iter().find_map(|f| f.path.find("Assets/").filter(|at| *at == 0 || f.path.as_bytes().get(at - 1) == Some(&b'/')));
    let Some(at) = inside else {
        return Err(IoError::Invalid("this .zip holds no Unity project: it has no Assets folder".into()));
    };
    let files: HashMap<&str, &[u8]> = zip.iter().filter_map(|f| Some((f.path.get(at..)?, f.bytes.as_slice()))).collect();
    let mut list: Vec<String> = files.keys().map(|f| f.to_string()).collect();
    list.sort_unstable();
    let mut load = |name: &str| files.get(name).map(|b| b.to_vec()).ok_or_else(|| format!("{name} is not in the .zip"));
    Ok(Project::open(&list, &mut load)?.read(asset)?)
}

/// Cuts a polygon into triangles, as the other mesh readers do.
fn split(points: &[[f64; 3]]) -> Option<Vec<[usize; 3]>> {
    let corners: Vec<Vec3> = points.iter().map(|&[x, y, z]| Vec3::new(x, y, z)).collect();
    crate::polygon::beyond_a_fan(&corners)
}

const SPLIT: Split<'static> = &split;

/// A scene's visible objects as an import: each object a component placed as the file has it, with
/// a mesh body for each of its materials, its shape keys at the weights the file shows. The
/// coordinates have Z up.
///
/// # Errors
/// Nothing in it is visible, or its meshes are over the size limits.
pub fn import(mut scene: Scene, file: &str) -> Result<GltfImport> {
    let shown = scene.shown();
    let hidden = scene.nodes.iter().zip(&shown).filter(|(n, shown)| n.mesh.is_some() && !**shown).count();
    for (node, shown) in scene.nodes.iter_mut().zip(shown) {
        if !shown {
            node.mesh = None;
        }
    }
    let mut left = std::mem::take(&mut scene.notes);
    if hidden > 0 {
        left.push(format!("{hidden} hidden object{} left out", if hidden == 1 { " was" } else { "s were" }));
    }
    let (images, keys) = (scene.textures.len(), scene.meshes.iter().map(|m| m.keys.len()).sum::<usize>());
    if images > 0 {
        let some = if images == 1 { "1 image was".to_string() } else { format!("{images} images were") };
        left.push(format!("{some} left out: a design has no place for images on a mesh (file.convert keeps them in a file that has one)"));
    }
    if keys > 0 {
        left.push(
            "shape keys are built into the shape at the weights shown (file.convert can set them, and keeps them in a file that has them)".into(),
        );
    }
    let mut scene = scene.without_empty_nodes();
    for mesh in &mut scene.meshes {
        mesh.points = mesh.posed(|k| k.weight);
        mesh.keys.clear();
        mesh.uvs.clear();
        mesh.colors.clear();
    }
    for material in &mut scene.materials {
        material.maps.clear();
    }
    let whole = keep_whole(&mut scene);
    if whole > 0 {
        let some = if whole == 1 { "1 mesh with several materials is".to_string() } else { format!("{whole} meshes with several materials are") };
        left.push(format!("{some} kept whole, to stay closed, in the look that covers most of it: a body cut up by material would be open"));
    }
    scene.textures.clear();
    if !scene.nodes.iter().any(|n| n.mesh.is_some()) {
        return Err(IoError::Invalid(format!("{file}: it shows no mesh{}", left.first().map(|n| format!(" ({n})")).unwrap_or_default())));
    }
    // Through the glTF reader, which makes components of placed, shared and scaled objects.
    let (bytes, _) = glb::write_with(&scene, SPLIT, glb::Up::Z)?;
    let mut import = crate::read_gltf(&bytes, file, &mut |name| Err(name.to_string()))?;
    import.feature.warnings.extend(left);
    Ok(import)
}

/// Gives each mesh that is closed, but would not be when cut up by material, one material: the one
/// that covers most of it. A body holds one look, and one that is open can't be printed or made
/// solid. Returns how many meshes it changed.
fn keep_whole(scene: &mut Scene) -> usize {
    let mut chosen: BTreeMap<usize, usize> = BTreeMap::new();
    for (at, mesh) in scene.meshes.iter_mut().enumerate() {
        let areas = group_areas(&mesh.points, &mesh.starts, &mesh.corners, |f| mesh.slot(f));
        let closed = |faces: &dyn Fn(usize) -> bool| is_closed(&mesh.points, &mesh.starts, &mesh.corners, faces);
        if areas.len() < 2 || areas.keys().all(|slot| closed(&|f| mesh.slot(f) == *slot)) || !closed(&|_| true) {
            continue;
        }
        let Some((most, _)) = areas.into_iter().max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0))) else { continue };
        mesh.face_slots.clear();
        chosen.insert(at, most as usize);
    }
    for node in &mut scene.nodes {
        if let Some(slot) = node.mesh.and_then(|m| chosen.get(&m)) {
            node.slots = vec![node.slots.get(*slot).copied().flatten()];
        }
    }
    chosen.len()
}

/// How a scene is written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WriteOptions {
    pub unity: UnityOptions,
}

/// A scene as the files of `format`: one named `name` with the format's extension, and the ones it
/// needs beside it (OBJ). A Unity project's paths are from its folder.
///
/// # Errors
/// Why the format can't hold the scene.
pub fn write(scene: &Scene, format: SceneFormat, name: &str, options: &WriteOptions) -> Result<(Vec<(String, Vec<u8>)>, Vec<String>)> {
    let one = |(bytes, notes): (Vec<u8>, Vec<String>), extension: &str| (vec![(format!("{name}.{extension}"), bytes)], notes);
    Ok(match format {
        SceneFormat::Fbx => one(fbx::write(scene)?, "fbx"),
        SceneFormat::Blender => one(blend::write(scene)?, "blend"),
        SceneFormat::UnityPackage => one(unity::write_package(scene, &options.unity)?, "unitypackage"),
        SceneFormat::UnityProject => unity::write_project(scene, &options.unity)?,
        SceneFormat::Glb => one(glb::write_with(scene, SPLIT, glb::Up::Y)?, "glb"),
        SceneFormat::Obj => obj::write(scene, name)?,
        SceneFormat::UnityAsset => {
            return Err(IoError::Format(format!("{} (a prefab is written in a .unitypackage or a Unity project)", format.name())));
        }
    })
}

/// The files of a Unity project in one `.zip`, in a folder named `name`.
///
/// # Errors
/// The archive can't be made.
pub fn zipped(files: &[(String, Vec<u8>)], name: &str) -> Result<Vec<u8>> {
    let named: Vec<(String, &[u8])> = files.iter().map(|(path, bytes)| (format!("{name}/{path}"), bytes.as_slice())).collect();
    let list: Vec<(&str, &[u8])> = named.iter().map(|(path, bytes)| (path.as_str(), *bytes)).collect();
    safe_zip::write(&list).map_err(|e| IoError::Invalid(e.to_string()))
}

/// The bodies of a design as a scene, as a GLB export has them: each occurrence an object that
/// holds its component's bodies, each body with the looks the design shows. `world` is the model
/// placed, as for [`crate::export_glb`].
///
/// # Errors
/// There is nothing to export, or the bodies' meshes are over the size limits.
pub fn from_design(doc: &Document, model: &ModelState, world: &ModelState, bodies: &[String], name: &str, options: &GlbOptions) -> Result<Scene> {
    let (tree, bodies, materials) = crate::glb::design_parts(doc, model, world, bodies, options)?;
    let scene = scene_of(name, &tree, bodies, &materials)?;
    scene.check()?;
    Ok(scene)
}

fn scene_of(name: &str, tree: &[GlbNode], bodies: Vec<GlbBody>, materials: &[GlbMaterial]) -> Result<Scene> {
    let mut scene = Scene { name: name.into(), ..Default::default() };
    if materials.iter().any(|m| m.glass.is_some()) {
        scene.notes.push("glass is written as a see-through surface: how it bends and absorbs light is left out".into());
    }
    scene.materials = materials.iter().map(look).collect();
    scene.nodes = tree.iter().map(|n| Node { parent: n.parent, local: n.matrix, ..Node::new(n.name.clone()) }).collect();
    // The placements of one part share its mesh.
    let mut known: HashMap<String, Vec<usize>> = HashMap::new();
    for body in bodies {
        let (mesh, slots) = welded(&body)?;
        if mesh.face_count() == 0 {
            continue;
        }
        let same = known.entry(body.name.clone()).or_default();
        let at = match same.iter().find(|&&at| scene.meshes.get(at) == Some(&mesh)) {
            Some(at) => *at,
            None => {
                scene.meshes.push(mesh);
                same.push(scene.meshes.len() - 1);
                scene.meshes.len() - 1
            }
        };
        let slots = slots.into_iter().map(Some).collect();
        scene.nodes.push(Node { parent: body.parent, mesh: Some(at), slots, ..Node::new(body.name) });
    }
    if scene.meshes.is_empty() {
        return Err(IoError::Empty);
    }
    Ok(scene)
}

fn look(m: &GlbMaterial) -> Material {
    let linear = m.color.map(solidcraft_color::srgb::decode8);
    let (color, opacity) = m.glass.as_ref().map_or((linear, m.alpha), |g| (g.tint, 0.25));
    Material { color, opacity, metallic: m.metallic, roughness: m.roughness, ior: m.ior.max(1.0), ..Material::new(m.name.clone()) }
}

/// A body's mesh with one point where its faces meet, each corner keeping its face's normal, and
/// the materials its faces' slots name.
fn welded(body: &GlbBody) -> Result<(Mesh, Vec<usize>)> {
    let source = &body.mesh;
    let mut mesh = Mesh { name: body.name.clone(), starts: vec![0], ..Default::default() };
    let mut places: HashMap<[u64; 3], u32> = HashMap::new();
    let to: Vec<u32> = source
        .positions
        .iter()
        .map(|p| {
            let p = [p.x, p.y, p.z];
            let next = mesh.points.len() as u32;
            *places.entry(p.map(|v| (v + 0.0).to_bits())).or_insert_with(|| {
                mesh.points.push(p);
                next
            })
        })
        .collect();
    let shaded = source.normals.len() == source.positions.len();
    let mut slots: Vec<usize> = Vec::new();
    let mut slot_of: BTreeMap<usize, u32> = BTreeMap::new();
    for (t, triangle) in source.triangle_indices().iter().enumerate() {
        let corner = |i: u32| to.get(i as usize).copied();
        let [Some(a), Some(b), Some(c)] = triangle.map(corner) else {
            return Err(IoError::Invalid(format!("{}: its mesh names a point that is not there", body.name)));
        };
        if a == b || b == c || c == a {
            continue;
        }
        mesh.corners.extend([a, b, c]);
        mesh.starts.push(mesh.corners.len() as u32);
        if shaded {
            mesh.normals.extend(triangle.iter().filter_map(|&i| source.normals.get(i as usize)).map(|n| [n.x, n.y, n.z]));
        }
        let material = source.tri_face.get(t).and_then(|f| body.faces.get(f)).copied().unwrap_or(body.material);
        let next = slots.len() as u32;
        mesh.face_slots.push(*slot_of.entry(material).or_insert_with(|| {
            slots.push(material);
            next
        }));
    }
    mesh.smooth = vec![shaded; mesh.face_count()];
    if slots.len() < 2 {
        mesh.face_slots.clear();
    }
    Ok((mesh, slots))
}

/// Sets shape keys to these weights by name, in every mesh that has one of that name. Returns the
/// names no mesh has.
pub fn set_shape_keys(scene: &mut Scene, weights: &BTreeMap<String, f64>) -> Vec<String> {
    let mut missing = Vec::new();
    for (name, weight) in weights {
        let mut found = false;
        for key in scene.meshes.iter_mut().flat_map(|m| &mut m.keys).filter(|k| k.name == *name) {
            key.weight = *weight;
            found = true;
        }
        if !found {
            missing.push(name.clone());
        }
    }
    missing
}

/// What a scene holds, for a reply.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Holds {
    pub objects: usize,
    pub meshes: usize,
    pub shape_keys: usize,
    pub materials: usize,
    pub textures: usize,
    pub layers: usize,
}

impl Holds {
    pub fn of(scene: &Scene) -> Self {
        Self {
            objects: scene.nodes.len(),
            meshes: scene.meshes.len(),
            shape_keys: scene.meshes.iter().map(|m| m.keys.len()).sum(),
            materials: scene.materials.len(),
            textures: scene.textures.iter().filter(|t| !t.bytes.is_empty()).count(),
            layers: scene.layers.len(),
        }
    }
}

#[cfg(test)]
#[path = "scene_files_tests.rs"]
mod tests;
