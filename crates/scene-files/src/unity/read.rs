//! Unity scenes, prefabs and models as a [`Scene`].

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use cad_geom::affine::{self, Matrix};
use cad_geom::trs::{self, Trs};
use solidcraft_color::srgb;

use super::hash::file_id;
use super::yaml::{self, Object, Yaml};
use super::{mesh, package, shapes};
use crate::scene::{file_name, last_part};
use crate::{Channel, Error, Layer, Loader, Map, Material, Mesh, Node, Pick, Result, Scene, Texture, blend, fbx, limits};

/// Deepest nesting of prefabs in prefabs.
const MAX_PREFABS: usize = 32;
/// Most assets read at once when none is named.
const MAX_ASSETS: usize = 200;
/// The ids of the only object in a material or mesh file, and of a built-in library.
const MESH_CLASS: i64 = 4_300_000;

/// Unity's frame (metres, Y up, left-handed) to the scene's.
fn to_scene() -> Matrix {
    affine::from_axes([[-1000.0, 0.0, 0.0], [0.0, 0.0, 1000.0], [0.0, -1000.0, 0.0]], [0.0; 3])
}

/// The scene's frame to Unity's.
pub(super) fn from_scene() -> Matrix {
    affine::from_axes([[-0.001, 0.0, 0.0], [0.0, 0.0, -0.001], [0.0, 0.001, 0.0]], [0.0; 3])
}

/// What an asset is by its name.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Scene,
    Prefab,
    Model,
    Other,
}

fn extension(path: &str) -> String {
    last_part(path).rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

fn kind(path: &str) -> Kind {
    match extension(path).as_str() {
        "unity" => Kind::Scene,
        "prefab" => Kind::Prefab,
        "fbx" | "blend" => Kind::Model,
        _ => Kind::Other,
    }
}

/// A reference to an object: the asset's GUID (empty: the same file) and the object's id in it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Ref {
    guid: String,
    id: i64,
}

impl Ref {
    /// `None` when it names nothing.
    fn of(v: &Yaml) -> Option<Self> {
        let id = v.get("fileID").int().filter(|id| *id != 0)?;
        Some(Self { guid: v.get("guid").text().to_ascii_lowercase(), id })
    }

    /// The reference as seen from outside the file `guid`.
    fn from(self, guid: &str) -> Self {
        if self.guid.is_empty() { Self { guid: guid.to_string(), ..self } } else { self }
    }
}

/// A GameObject while prefabs are put together, placed as Unity places it.
#[derive(Clone, Debug)]
struct Thing {
    name: String,
    parent: Option<usize>,
    place: Trs,
    mesh: Option<Ref>,
    materials: Vec<Option<Ref>>,
    active: bool,
    /// Whether what it draws is switched on.
    drawn: bool,
    layer: usize,
    /// Its blend shapes' weights, in per cent.
    weights: Vec<f64>,
}

impl Thing {
    fn new(name: &str) -> Self {
        Self {
            name: name.into(),
            parent: None,
            place: Trs::IDENTITY,
            mesh: None,
            materials: Vec::new(),
            active: true,
            drawn: true,
            layer: 0,
            weights: Vec::new(),
        }
    }
}

/// An asset's GameObjects, parents first, and which one each id in the asset belongs to.
#[derive(Clone, Debug, Default)]
struct Parts {
    things: Vec<Thing>,
    ids: HashMap<i64, usize>,
}

/// A model file read once.
struct Model {
    scene: Scene,
    /// Its meshes and materials by the ids Unity gives them.
    meshes: HashMap<i64, usize>,
    materials: HashMap<i64, usize>,
}

/// The assets of a project or package, and what was read of them.
pub struct Project<'a> {
    paths: BTreeMap<String, String>,
    guids: HashMap<String, String>,
    load: Loader<'a>,
    parts: HashMap<String, Rc<Parts>>,
    models: HashMap<String, Option<Rc<Model>>>,
    layer_names: Vec<String>,
    notes: Vec<String>,
}

/// Reads a package: its scenes, else its prefabs and models that are not part of another, or only
/// the asset `only` names by path (or by the end of it).
///
/// # Errors
/// It is not a Unity package, is damaged, has nothing with a shape, or is over the size limits.
pub fn read_package(bytes: &[u8], only: Option<&str>) -> Result<Scene> {
    let mut files: HashMap<String, Vec<u8>> = HashMap::new();
    for asset in package::read(bytes)? {
        if let Some(meta) = asset.meta {
            files.insert(format!("{}.meta", asset.path), meta);
        } else {
            // A package may leave the settings out; its folder still names the GUID.
            files.insert(format!("{}.meta", asset.path), format!("fileFormatVersion: 2\nguid: {}\n", asset.guid).into_bytes());
        }
        if let Some(bytes) = asset.bytes {
            files.insert(asset.path, bytes);
        }
    }
    let list: Vec<String> = files.keys().cloned().collect();
    let mut load = |path: &str| files.get(path).cloned().ok_or_else(|| format!("{path} is not in the package"));
    Project::open(&list, &mut load)?.read(only)
}

impl<'a> Project<'a> {
    /// A project whose folder holds `files` (paths from it, with `/`), read through `load`.
    ///
    /// # Errors
    /// No file in it has a `.meta` file beside it, as every asset of a project does.
    pub fn open(files: &[String], load: Loader<'a>) -> Result<Self> {
        let mut paths = BTreeMap::new();
        let mut guids = HashMap::new();
        for file in files {
            let Some(path) = file.strip_suffix(".meta") else { continue };
            let Ok(meta) = load(file) else { continue };
            // The GUID is among the first lines; the rest is read when the asset is.
            let text = String::from_utf8_lossy(meta.get(..meta.len().min(4096)).unwrap_or_default());
            let guid = text.lines().find_map(|l| l.strip_prefix("guid:")).map(|g| g.trim().to_ascii_lowercase());
            if let Some(guid) = guid.filter(|g| g.len() == 32) {
                guids.insert(path.to_string(), guid.clone());
                paths.insert(guid, path.to_string());
            }
        }
        if paths.is_empty() {
            return Err(Error::Invalid("this is not a Unity project or package: none of its files has a .meta file".into()));
        }
        let mut layer_names = Vec::new();
        if let Ok(tags) = load("ProjectSettings/TagManager.asset")
            && let Some(tags) = yaml::objects(&tags)?.first()
        {
            layer_names.extend(tags.fields.get("layers").list().iter().map(|l| l.text().to_string()));
        }
        Ok(Self { paths, guids, load, parts: HashMap::new(), models: HashMap::new(), layer_names, notes: Vec::new() })
    }

    fn note(&mut self, text: String) {
        if !self.notes.contains(&text) {
            self.notes.push(text);
        }
    }

    /// Reads the asset `only` names, or what the project shows without one.
    ///
    /// # Errors
    /// Nothing in it has a shape, `only` names no asset, or it is over the size limits.
    pub fn read(mut self, only: Option<&str>) -> Result<Scene> {
        let chosen = match only {
            Some(name) => vec![self.named(name)?],
            None => self.shown()?,
        };
        let mut all = Parts::default();
        let single = chosen.len() == 1;
        for guid in &chosen {
            let path = self.paths.get(guid).cloned().unwrap_or_default();
            let parts = match self.parts(guid, 0) {
                Ok(parts) => parts,
                Err(e) if single => return Err(e),
                Err(e) => {
                    self.note(format!("\"{}\" was left out: {e}", last_part(&path)));
                    continue;
                }
            };
            let from = all.things.len();
            all.things.extend(parts.things.iter().cloned().map(|mut t| {
                t.parent = t.parent.map(|p| p + from);
                t
            }));
        }
        let name = match chosen.as_slice() {
            [guid] => self.paths.get(guid).map(|p| stem(p)).unwrap_or_default(),
            _ => String::new(),
        };
        self.scene(all, name)
    }

    /// The GUID of the asset with this path, or with this end of one.
    fn named(&self, name: &str) -> Result<String> {
        let name = name.replace('\\', "/");
        if let Some(guid) = self.guids.get(&name) {
            return Ok(guid.clone());
        }
        let end = format!("/{}", name.trim_start_matches('/'));
        let mut found: Vec<(&String, &String)> = self.guids.iter().filter(|(path, _)| path.ends_with(&end)).collect();
        found.sort();
        match found.as_slice() {
            [(_, guid)] => Ok((*guid).clone()),
            [] => Err(Error::Invalid(format!("there is no asset \"{name}\" in the Unity project or package"))),
            [(a, _), (b, _), ..] => Err(Error::Invalid(format!("\"{name}\" names several Unity assets, such as {a} and {b}: give the whole path"))),
        }
    }

    /// The scenes; without one, the prefabs and models that no other uses.
    fn shown(&mut self) -> Result<Vec<String>> {
        let of = |paths: &BTreeMap<String, String>, want: Kind| -> Vec<String> {
            let mut list: Vec<(&String, &String)> = paths.iter().filter(|(_, path)| kind(path) == want).map(|(g, p)| (p, g)).collect();
            list.sort();
            list.into_iter().map(|(_, guid)| guid.clone()).collect()
        };
        let mut chosen = of(&self.paths, Kind::Scene);
        if chosen.is_empty() {
            let prefabs = of(&self.paths, Kind::Prefab);
            let mut used: HashSet<String> = HashSet::new();
            if prefabs.len() <= MAX_ASSETS {
                for guid in &prefabs {
                    let Some(bytes) = self.paths.get(guid).and_then(|path| (self.load)(path).ok()) else { continue };
                    used.extend(guids_in(&bytes).into_iter().filter(|g| g != guid));
                }
            }
            chosen = prefabs;
            chosen.extend(of(&self.paths, Kind::Model));
            chosen.retain(|guid| !used.contains(guid));
        }
        if chosen.is_empty() {
            // Mesh assets alone.
            let meshes: Vec<String> =
                self.paths.iter().filter(|(_, p)| matches!(extension(p).as_str(), "asset" | "mesh")).map(|(g, _)| g.clone()).collect();
            chosen.extend(meshes);
        }
        if chosen.is_empty() {
            return Err(Error::Invalid("the Unity project or package has no scene, prefab, model or mesh".into()));
        }
        if chosen.len() > MAX_ASSETS {
            let some: Vec<&str> = chosen.iter().filter_map(|g| self.paths.get(g)).map(|p| last_part(p)).take(5).collect();
            return Err(Error::Limit(format!("it holds {} models and prefabs: name the one to read ({}, …)", chosen.len(), some.join(", "))));
        }
        Ok(chosen)
    }

    /// The GameObjects of an asset.
    fn parts(&mut self, guid: &str, level: usize) -> Result<Rc<Parts>> {
        if let Some(done) = self.parts.get(guid) {
            return Ok(done.clone());
        }
        if level > MAX_PREFABS {
            return Err(Error::Limit("prefabs are nested too deeply".into()));
        }
        let path = self.paths.get(guid).cloned().ok_or_else(|| Error::Invalid("a prefab it uses is not there".into()))?;
        let parts = match kind(&path) {
            Kind::Model => self.model_parts(guid, &path)?,
            Kind::Scene | Kind::Prefab => {
                let bytes = (self.load)(&path).map_err(Error::Invalid)?;
                if !yaml::is_text(&bytes) {
                    return Err(Error::Unsupported(format!(
                        "\"{}\" is saved as binary; set Asset Serialization to Force Text in the Unity project settings",
                        last_part(&path)
                    )));
                }
                self.text_parts(guid, &bytes, level)?
            }
            Kind::Other => {
                let mut thing = Thing::new(&stem(&path));
                thing.mesh = Some(Ref { guid: guid.into(), id: MESH_CLASS });
                Parts { things: vec![thing], ids: HashMap::new() }
            }
        };
        let parts = Rc::new(parts);
        self.parts.insert(guid.to_string(), parts.clone());
        Ok(parts)
    }

    /// A model file's nodes as GameObjects under one named after the file, as Unity makes them.
    fn model_parts(&mut self, guid: &str, path: &str) -> Result<Parts> {
        let model = self.model(guid).ok_or_else(|| Error::Invalid(format!("the model \"{}\" can't be read", last_part(path))))?;
        let scene = &model.scene;
        let mut out = Parts { things: vec![Thing::new(&stem(path))], ids: HashMap::new() };
        // A file with one top object gives it to the root itself.
        let tops: Vec<usize> = scene.nodes.iter().enumerate().filter(|(_, n)| n.parent.is_none()).map(|(i, _)| i).collect();
        let single = tops.len() == 1;
        let mut place = Vec::with_capacity(scene.nodes.len());
        let mut names: Vec<String> = Vec::with_capacity(scene.nodes.len());
        let roots = if single { vec!["//RootNode/root".to_string(), "//RootNode".to_string()] } else { vec!["//RootNode".to_string()] };
        let register = |ids: &mut HashMap<i64, usize>, name: &str, at: usize| {
            for kind in ["GameObject", "Transform", "MeshRenderer", "MeshFilter", "SkinnedMeshRenderer"] {
                ids.entry(file_id(kind, name, 0)).or_insert(at);
            }
        };
        for root in &roots {
            register(&mut out.ids, root, 0);
        }
        // What older versions called the root and its placement.
        out.ids.insert(100_000, 0);
        out.ids.insert(400_000, 0);
        for node in &scene.nodes {
            let mesh = node.mesh.map(|m| Ref { guid: guid.into(), id: -(m as i64) - 1 });
            let materials = node.slots.iter().map(|s| s.map(|m| Ref { guid: guid.into(), id: -(m as i64) - 1 })).collect();
            let parts = Trs::of(&node.local, 1.0).unwrap_or(Trs::IDENTITY);
            if single && node.parent.is_none() {
                if let Some(root) = out.things.first_mut() {
                    (root.place, root.mesh, root.materials, root.active) = (parts, mesh, materials, node.visible);
                }
                place.push(0);
                names.push(String::new());
                continue;
            }
            let above = node.parent.and_then(|p| place.get(p)).copied().unwrap_or(0);
            let name = format!("{}/{}", node.parent.and_then(|p| names.get(p)).map_or("", String::as_str), node.name);
            let at = out.things.len();
            for root in &roots {
                register(&mut out.ids, &format!("{root}{name}"), at);
            }
            register(&mut out.ids, &node.name, at);
            out.things.push(Thing { parent: Some(above), place: parts, mesh, materials, active: node.visible, ..Thing::new(&node.name) });
            place.push(at);
            names.push(name);
        }
        Ok(out)
    }

    /// A model file, in Unity's frame, with the materials its import settings give it.
    fn model(&mut self, guid: &str) -> Option<Rc<Model>> {
        if let Some(done) = self.models.get(guid) {
            return done.clone();
        }
        let path = self.paths.get(guid).cloned()?;
        let read = self.read_model(guid, &path);
        let model = match read {
            Ok(model) => Some(Rc::new(model)),
            Err(e) => {
                self.note(format!("the model \"{}\" was left out: {e}", last_part(&path)));
                None
            }
        };
        self.models.insert(guid.to_string(), model.clone());
        model
    }

    fn read_model(&mut self, guid: &str, path: &str) -> Result<Model> {
        let bytes = (self.load)(path).map_err(Error::Invalid)?;
        let meta = (self.load)(&format!("{path}.meta")).unwrap_or_default();
        let meta = yaml::parse(&String::from_utf8_lossy(&meta))?;
        let settings = meta.get("ModelImporter").clone();
        let folder = path.rsplit_once('/').map_or("", |(f, _)| f).to_string();
        let load = &mut self.load;
        let mut beside = |name: &str| load(&format!("{folder}/{name}"));
        let scene = if extension(path) == "blend" {
            blend::read(&bytes, &mut beside)?
        } else {
            let baked = settings.get("meshes").get("bakeAxisConversion").text() == "1";
            fbx::read(&bytes, if baked { fbx::Axes::File } else { fbx::Axes::YUp }, &mut beside)?
        };
        let size = settings.get("meshes").real("globalScale", 1.0);
        let mut change = from_scene();
        if size > 0.0 && size != 1.0 {
            change = affine::concat(&change, &trs::scale_matrix([size; 3]));
        }
        let mut scene = scene.in_frame(&change)?.without_shear()?.0;
        for note in std::mem::take(&mut scene.notes) {
            self.note(format!("{}: {note}", last_part(path)));
        }
        // The names Unity knows the meshes by: the object that shows it, or the mesh's own.
        let mut meshes = HashMap::new();
        let mut count: HashMap<String, usize> = HashMap::new();
        for (at, mesh) in scene.meshes.iter().enumerate() {
            let owner = scene.nodes.iter().find(|n| n.mesh == Some(at)).map(|n| n.name.clone());
            for name in owner.into_iter().chain([mesh.name.clone()]).collect::<BTreeSet<_>>() {
                let nth = count.entry(name.clone()).or_default();
                meshes.entry(file_id("Mesh", &name, *nth)).or_insert(at);
                *nth += 1;
            }
            meshes.entry(MESH_CLASS + 2 * at as i64).or_insert(at);
        }
        let mut materials: HashMap<i64, usize> = HashMap::new();
        for (at, m) in scene.materials.iter().enumerate() {
            materials.entry(file_id("Material", &m.name, 0)).or_insert(at);
        }
        // Ids kept from an older version, by name.
        let table = settings.get("internalIDToNameTable").list().iter().map(|e| (e.get("first").map().first().cloned(), e.get("second").text()));
        let old = settings.get("fileIDToRecycleName").map().iter().map(|(id, name)| (Some((String::new(), Yaml::Text(id.clone()))), name.text()));
        for (first, name) in table.chain(old) {
            let Some(id) = first.and_then(|(_, id)| id.int()) else { continue };
            let named = scene.meshes.iter().position(|m| m.name == name);
            let shown = scene.nodes.iter().find(|n| n.name == name).and_then(|n| n.mesh);
            if let Some(at) = shown.or(named) {
                meshes.insert(id, at);
            }
        }
        // Materials given in place of the model's own.
        for entry in settings.get("externalObjects").list() {
            let (first, second) = (entry.get("first"), Ref::of(entry.get("second")));
            let place = scene.materials.iter().position(|m| m.name == first.get("name").text());
            if let (true, Some(at), Some(to)) = (first.get("type").text().ends_with("Material"), place, second)
                && let Some((material, textures)) = self.material_file(&to.from(guid))
            {
                let from = scene.textures.len();
                scene.textures.extend(textures);
                if let Some(slot) = scene.materials.get_mut(at) {
                    let name = slot.name.clone();
                    *slot = material;
                    slot.name = name;
                    slot.maps.values_mut().for_each(|m| m.texture += from);
                }
            }
        }
        Ok(Model { scene, meshes, materials })
    }

    /// The GameObjects of a scene or prefab file.
    fn text_parts(&mut self, guid: &str, bytes: &[u8], level: usize) -> Result<Parts> {
        let objects = yaml::objects(bytes)?;
        if objects.len() > limits::MAX_NODES * 10 {
            return Err(Error::Limit("a Unity scene holds too many objects".into()));
        }
        let by_id: HashMap<i64, &Object> = objects.iter().map(|o| (o.id, o)).collect();
        let mut things: Vec<Thing> = Vec::new();
        let mut ids: HashMap<i64, usize> = HashMap::new();
        // Which placement each thing hangs from, by id.
        let mut above: Vec<i64> = Vec::new();
        for o in objects.iter().filter(|o| o.class == 1 && !o.fields.get("m_Name").text().is_empty()) {
            let mut thing = Thing::new(o.fields.get("m_Name").text());
            thing.active = o.fields.get("m_IsActive").text() != "0";
            thing.layer = o.fields.size("m_Layer");
            ids.insert(o.id, things.len());
            things.push(thing);
            above.push(0);
        }
        let own = |v: &Yaml| v.get("fileID").int().unwrap_or(0);
        for o in &objects {
            let Some(&at) = ids.get(&own(o.fields.get("m_GameObject"))) else { continue };
            let Some(thing) = things.get_mut(at) else { continue };
            match o.class {
                // Transform, RectTransform
                4 | 224 => {
                    let [x, y, z, w] = o.fields.get("m_LocalRotation").reals(["x", "y", "z", "w"], 0.0);
                    thing.place = Trs {
                        translation: o.fields.get("m_LocalPosition").reals(["x", "y", "z"], 0.0),
                        rotation: if [x, y, z, w] == [0.0; 4] { [1.0, 0.0, 0.0, 0.0] } else { [w, x, y, z] },
                        scale: o.fields.get("m_LocalScale").reals(["x", "y", "z"], 1.0),
                    };
                    if let Some(slot) = above.get_mut(at) {
                        *slot = own(o.fields.get("m_Father"));
                    }
                }
                // MeshFilter
                33 => thing.mesh = Ref::of(o.fields.get("m_Mesh")).map(|r| r.from(guid)),
                // MeshRenderer, SkinnedMeshRenderer
                23 | 137 => {
                    thing.drawn = o.fields.get("m_Enabled").text() != "0";
                    thing.materials = o.fields.get("m_Materials").list().iter().map(|m| Ref::of(m).map(|r| r.from(guid))).collect();
                    if o.class == 137 {
                        thing.mesh = Ref::of(o.fields.get("m_Mesh")).map(|r| r.from(guid));
                        thing.weights = o.fields.get("m_BlendShapeWeights").list().iter().map(|w| w.number().unwrap_or(0.0)).collect();
                        if !o.fields.get("m_Bones").list().is_empty() {
                            self.note("bones are read as empty objects: a mesh they bend is in its rest shape".into());
                        }
                    }
                }
                // Terrain
                218 => self.note(format!("the terrain \"{}\" is not read", thing.name)),
                _ => continue,
            }
            ids.insert(o.id, at);
        }
        // Objects of this file that stand for one of a placed prefab's, by the instance.
        let mut stand: HashMap<i64, Vec<&Object>> = HashMap::new();
        for o in &objects {
            for field in ["m_PrefabInstance", "m_PrefabInternal"] {
                let instance = own(o.fields.get(field));
                if instance != 0 {
                    stand.entry(instance).or_default().push(o);
                }
            }
        }
        // Prefabs placed in this one, each as a copy with its changes.
        for o in objects.iter().filter(|o| o.class == 1001) {
            let Some(source) = Ref::of(o.fields.get("m_SourcePrefab")).or_else(|| Ref::of(o.fields.get("m_ParentPrefab"))) else { continue };
            let parts = match self.parts(&source.guid, level + 1) {
                Ok(parts) => parts,
                Err(e) => {
                    let name = self.paths.get(&source.guid).map_or("a prefab", |p| last_part(p)).to_string();
                    self.note(format!("\"{name}\" was left out: {e}"));
                    continue;
                }
            };
            let mut copy = (*parts).clone();
            let change = o.fields.get("m_Modification");
            for m in change.get("m_Modifications").list() {
                let target = m.get("target").get("fileID").int().unwrap_or(0);
                if let Some(thing) = copy.ids.get(&target).and_then(|at| copy.things.get_mut(*at)) {
                    modify(thing, m.get("propertyPath").text(), m.get("value"), m.get("objectReference"), guid);
                }
            }
            let from = things.len();
            if from + copy.things.len() > limits::MAX_NODES {
                return Err(Error::Limit(format!("a Unity scene holds more than {} objects", limits::MAX_NODES)));
            }
            for mut thing in copy.things {
                // Its root hangs from where the instance says; the others from their own parents.
                above.push(if thing.parent.is_none() { own(change.get("m_TransformParent")) } else { 0 });
                thing.parent = thing.parent.map(|p| p + from);
                things.push(thing);
            }
            for (id, at) in &copy.ids {
                // How Unity names a prefab's object inside the file that places it.
                ids.entry((o.id ^ id) & i64::MAX).or_insert(at + from);
            }
            for s in stand.get(&o.id).into_iter().flatten() {
                let original = Ref::of(s.fields.get("m_CorrespondingSourceObject")).or_else(|| Ref::of(s.fields.get("m_PrefabParentObject")));
                if let Some(at) = original.and_then(|r| copy.ids.get(&r.id)) {
                    ids.insert(s.id, at + from);
                }
            }
        }
        for (thing, father) in things.iter_mut().zip(&above) {
            if *father != 0 {
                let known = ids.get(father).copied();
                if known.is_none() && !by_id.contains_key(father) {
                    continue;
                }
                thing.parent = known;
            }
        }
        sorted(Parts { things, ids })
    }

    /// The material of a file, with its textures (its maps name them from 0).
    fn material_file(&mut self, to: &Ref) -> Option<(Material, Vec<Texture>)> {
        let path = self.paths.get(&to.guid).cloned()?;
        if extension(&path) != "mat" {
            return None;
        }
        let bytes = (self.load)(&path).ok()?;
        let objects = yaml::objects(&bytes).ok()?;
        let object = objects.iter().find(|o| o.class == 21 && o.id == to.id).or_else(|| objects.iter().find(|o| o.class == 21))?;
        Some(self.look(&object.fields, &stem(&path)))
    }

    fn look(&mut self, fields: &Yaml, fallback: &str) -> (Material, Vec<Texture>) {
        let name = fields.get("m_Name").text();
        let mut m = Material::new(if name.is_empty() { fallback } else { name });
        let saved = fields.get("m_SavedProperties");
        // Lists of one-field maps, by name.
        let of = |list: &str| -> HashMap<String, Yaml> { saved.get(list).list().iter().flat_map(|e| e.map().iter().cloned()).collect() };
        let (numbers, colors, images) = (of("m_Floats"), of("m_Colors"), of("m_TexEnvs"));
        let number = |names: &[&str]| names.iter().find_map(|n| numbers.get(*n)?.number());
        let color = |names: &[&str]| names.iter().find_map(|n| colors.get(*n)).map(|c| c.reals(["r", "g", "b", "a"], 1.0));
        let keywords: Vec<&str> = ["m_ValidKeywords", "m_InvalidKeywords"]
            .iter()
            .flat_map(|k| fields.get(k).list())
            .map(Yaml::text)
            .chain(fields.get("m_ShaderKeywords").text().split_whitespace())
            .collect();
        let unit = |x: f64| x.clamp(0.0, 1.0);
        let base = color(&["_BaseColor", "_Color"]).unwrap_or([1.0; 4]);
        m.color = [base[0], base[1], base[2]].map(|v| srgb::decode(unit(v)));
        // Seen through only when the shader is set to.
        let clear = number(&["_Surface"]) == Some(1.0)
            || number(&["_Mode"]).is_some_and(|mode| mode >= 2.0)
            || fields.get("m_CustomRenderQueue").number().is_some_and(|q| q >= 3000.0);
        let cut = number(&["_AlphaClip"]) == Some(1.0) || number(&["_Mode"]) == Some(1.0);
        m.opacity = if clear { unit(base[3]) } else { 1.0 };
        m.metallic = unit(number(&["_Metallic"]).unwrap_or(0.0));
        let mut textures = Vec::new();
        let mut map = |project: &mut Self, names: &[&str]| -> Option<Map> {
            let (image, to) = names.iter().find_map(|n| Some((images.get(*n)?, Ref::of(images.get(*n)?.get("m_Texture"))?)))?;
            let texture = project.texture(&to)?;
            let mut map = Map::new(textures.len());
            textures.push(texture);
            map.scale = image.get("m_Scale").reals(["x", "y"], 1.0);
            map.offset = image.get("m_Offset").reals(["x", "y"], 0.0);
            Some(map)
        };
        if let Some(t) = map(self, &["_BaseMap", "_MainTex", "_BaseColorMap"]) {
            if clear || cut {
                m.maps.insert(Channel::Opacity, Map { pick: Pick::Alpha, ..t.clone() });
            }
            m.maps.insert(Channel::Color, t);
        }
        if let Some(mut t) = map(self, &["_BumpMap", "_NormalMap"]) {
            t.strength = number(&["_BumpScale", "_NormalScale"]).unwrap_or(1.0);
            m.maps.insert(Channel::Normal, t);
        }
        let metallic = map(self, &["_MetallicGlossMap"]);
        let smooth =
            if metallic.is_some() { ["_Smoothness", "_GlossMapScale", "_Glossiness"] } else { ["_Smoothness", "_Glossiness", "_GlossMapScale"] };
        m.roughness = 1.0 - unit(number(&smooth).unwrap_or(0.5));
        if let Some(t) = metallic {
            // Red is how metallic it is, and alpha how smooth.
            m.maps.insert(Channel::Roughness, Map { pick: Pick::Alpha, invert: true, ..t.clone() });
            m.maps.insert(Channel::Metallic, Map { pick: Pick::Red, ..t });
        }
        if let Some(t) = map(self, &["_OcclusionMap"]) {
            m.maps.insert(Channel::Occlusion, Map { pick: Pick::Green, ..t });
        }
        if keywords.contains(&"_EMISSION") {
            // A bright colour is kept linear.
            m.emission = color(&["_EmissionColor"]).map_or([0.0; 3], |c| [c[0], c[1], c[2]].map(|v| v.max(0.0)));
            if let Some(t) = map(self, &["_EmissionMap"]) {
                m.maps.insert(Channel::Emission, t);
            }
        }
        (m, textures)
    }

    fn texture(&mut self, to: &Ref) -> Option<Texture> {
        let path = self.paths.get(&to.guid).cloned();
        let Some(bytes) = path.as_ref().and_then(|p| (self.load)(p).ok()) else {
            self.note("some images its materials use are not in it".into());
            return None;
        };
        let path = path?;
        Some(Texture { name: stem(&path), file: file_name(last_part(&path), "Texture.png"), bytes: bytes.into() })
    }

    /// The things as a scene: their meshes and materials looked up, in the scene's frame.
    fn scene(mut self, all: Parts, name: String) -> Result<Scene> {
        let mut scene = Scene { name, ..Default::default() };
        let mut meshes: HashMap<Ref, Option<usize>> = HashMap::new();
        let mut weighed: HashMap<(usize, Vec<u64>), usize> = HashMap::new();
        let mut materials: HashMap<Ref, Option<usize>> = HashMap::new();
        let mut layers: BTreeMap<usize, usize> = BTreeMap::new();
        let grouped = all.things.iter().any(|t| t.layer != 0);
        for thing in all.things {
            let mut node = Node { parent: thing.parent, ..Node::new(thing.name.clone()) };
            node.local = thing.place.matrix().unwrap_or(affine::IDENTITY);
            node.visible = thing.active;
            if let Some(to) = &thing.mesh {
                let at = match meshes.get(to) {
                    Some(done) => *done,
                    None => {
                        let found = self.mesh(to, &thing.name)?;
                        let at = found.map(|mesh| {
                            scene.meshes.push(mesh);
                            scene.meshes.len() - 1
                        });
                        meshes.insert(to.clone(), at);
                        at
                    }
                };
                node.mesh = at.map(|at| shaped(&mut scene, &mut weighed, at, &thing.weights));
                // A renderer that is off hides its own shape only.
                node.visible &= thing.drawn;
                for slot in &thing.materials {
                    let at = match slot {
                        None => None,
                        Some(to) => match materials.get(to) {
                            Some(done) => *done,
                            None => {
                                let at = self.material(to, &mut scene);
                                materials.insert(to.clone(), at);
                                at
                            }
                        },
                    };
                    node.slots.push(at);
                }
            }
            if grouped {
                let next = layers.len();
                node.layers.push(*layers.entry(thing.layer).or_insert(next));
            }
            scene.nodes.push(node);
        }
        let mut named: Vec<(usize, usize)> = layers.into_iter().map(|(layer, at)| (at, layer)).collect();
        named.sort_unstable();
        let builtin = ["Default", "TransparentFX", "Ignore Raycast", "", "Water", "UI"];
        scene.layers = named
            .into_iter()
            .map(|(_, layer)| {
                let own = self.layer_names.get(layer).map(String::as_str).filter(|n| !n.is_empty());
                let name = own.or_else(|| builtin.get(layer).copied().filter(|n| !n.is_empty()));
                Layer { name: name.map_or_else(|| format!("Layer {layer}"), str::to_string), parent: None, visible: true }
            })
            .collect();
        scene.notes = std::mem::take(&mut self.notes);
        if scene.meshes.is_empty() {
            let why = scene.notes.first().map(|n| format!(" ({n})")).unwrap_or_default();
            return Err(Error::Invalid(format!("the Unity file has no mesh that can be read{why}")));
        }
        let scene = shared_textures(scene).in_frame(&to_scene())?;
        scene.check()?;
        Ok(scene)
    }

    /// The mesh a reference names, in Unity's frame.
    fn mesh(&mut self, to: &Ref, user: &str) -> Result<Option<Mesh>> {
        if to.guid == shapes::LIBRARY {
            let found = shapes::built_in(to.id);
            if found.is_none() {
                self.note(format!("the built-in mesh of \"{user}\" is not known"));
            }
            return Ok(found);
        }
        let Some(path) = self.paths.get(&to.guid).cloned() else {
            self.note(format!("the mesh of \"{user}\" is not in it"));
            return Ok(None);
        };
        if kind(&path) == Kind::Model {
            let Some(model) = self.model(&to.guid) else { return Ok(None) };
            // A negative place is this reader's own (`model_parts`), any other one Unity's id.
            let place = usize::try_from(-1 - to.id).ok().filter(|i| to.id < 0 && *i < model.scene.meshes.len());
            let only = (model.scene.meshes.len() == 1).then_some(0);
            let at = model.meshes.get(&to.id).copied().or(place).or(only);
            if at.is_none() {
                self.note(format!("the mesh of \"{user}\" was not found in \"{}\"", last_part(&path)));
            }
            return Ok(at.and_then(|at| model.scene.meshes.get(at)).cloned());
        }
        if !matches!(extension(&path).as_str(), "asset" | "mesh" | "prefab" | "unity") {
            self.note(format!("the mesh of \"{user}\" is in \"{}\", which is not read here", last_part(&path)));
            return Ok(None);
        }
        let bytes = (self.load)(&path).map_err(Error::Invalid)?;
        if !yaml::is_text(&bytes) {
            self.note(format!("\"{}\" is saved as binary and was left out", last_part(&path)));
            return Ok(None);
        }
        let objects = yaml::objects(&bytes)?;
        let object = objects.iter().find(|o| o.class == 43 && o.id == to.id).or_else(|| objects.iter().find(|o| o.class == 43));
        match object.map(|o| mesh::read(&o.fields)) {
            Some(Ok(mesh)) => Ok(Some(mesh)),
            Some(Err(e @ Error::Limit(_))) => Err(e),
            Some(Err(e)) => {
                self.note(e.to_string());
                Ok(None)
            }
            None => Ok(None),
        }
    }

    fn material(&mut self, to: &Ref, scene: &mut Scene) -> Option<usize> {
        if let Some(path) = self.paths.get(&to.guid).cloned()
            && kind(&path) == Kind::Model
        {
            let model = self.model(&to.guid)?;
            let place = usize::try_from(-1 - to.id).ok().filter(|i| to.id < 0 && *i < model.scene.materials.len());
            let at = model.materials.get(&to.id).copied().or(place)?;
            let mut m = model.scene.materials.get(at)?.clone();
            for map in m.maps.values_mut() {
                let texture = model.scene.textures.get(map.texture)?.clone();
                map.texture = scene.textures.len();
                scene.textures.push(texture);
            }
            scene.materials.push(m);
            return Some(scene.materials.len() - 1);
        }
        let Some((mut m, textures)) = self.material_file(to) else {
            // Unity's own default material is grey.
            if !to.guid.starts_with("0000000000000000") {
                self.note("some materials its objects use are not in it".into());
            }
            return None;
        };
        m.maps.values_mut().for_each(|map| map.texture += scene.textures.len());
        scene.textures.extend(textures);
        scene.materials.push(m);
        Some(scene.materials.len() - 1)
    }
}

/// The mesh with these blend shape weights: itself when they are its own, else a copy.
fn shaped(scene: &mut Scene, weighed: &mut HashMap<(usize, Vec<u64>), usize>, at: usize, weights: &[f64]) -> usize {
    let Some(mesh) = scene.meshes.get(at) else { return at };
    let wanted: Vec<f64> = mesh.keys.iter().enumerate().map(|(i, k)| weights.get(i).map_or(k.weight, |w| w / 100.0)).collect();
    if mesh.keys.iter().zip(&wanted).all(|(k, w)| k.weight == *w) {
        return at;
    }
    let key = (at, wanted.iter().map(|w| w.to_bits()).collect());
    if let Some(done) = weighed.get(&key) {
        return *done;
    }
    let mut copy = mesh.clone();
    for (key, weight) in copy.keys.iter_mut().zip(&wanted) {
        key.weight = *weight;
    }
    // The first object to show the mesh sets it; one with other weights gets a copy.
    let first = !weighed.keys().any(|(m, _)| *m == at) && !scene.nodes.iter().any(|n| n.mesh == Some(at));
    let place = if first {
        if let Some(slot) = scene.meshes.get_mut(at) {
            *slot = copy;
        }
        at
    } else {
        scene.meshes.push(copy);
        scene.meshes.len() - 1
    };
    weighed.insert(key, place);
    place
}

/// One change of a prefab's object where it is placed.
fn modify(thing: &mut Thing, path: &str, value: &Yaml, object: &Yaml, guid: &str) {
    let number = value.number();
    let index = |path: &str, start: &str| path.strip_prefix(start).and_then(|r| r.strip_suffix(']')).and_then(|n| n.parse::<usize>().ok());
    if let Some((field, axis)) = path.rsplit_once('.')
        && let Some(v) = number
    {
        let at = match axis {
            "x" => 0,
            "y" => 1,
            "z" => 2,
            _ => 3,
        };
        match field {
            "m_LocalPosition" => {
                if let Some(slot) = thing.place.translation.get_mut(at) {
                    *slot = v;
                }
                return;
            }
            "m_LocalScale" => {
                if let Some(slot) = thing.place.scale.get_mut(at) {
                    *slot = v;
                }
                return;
            }
            "m_LocalRotation" => {
                // Kept as w, x, y, z.
                if let Some(slot) = thing.place.rotation.get_mut((at + 1) % 4) {
                    *slot = v;
                }
                return;
            }
            _ => {}
        }
    }
    match path {
        "m_Name" => thing.name = value.text().to_string(),
        "m_IsActive" => thing.active = value.text() != "0",
        "m_Enabled" => thing.drawn = value.text() != "0",
        "m_Layer" => thing.layer = value.text().parse().unwrap_or(0),
        "m_Mesh" => thing.mesh = Ref::of(object).map(|r| r.from(guid)),
        _ => {
            if let Some(at) = index(path, "m_Materials.Array.data[").filter(|at| *at < 1024) {
                if thing.materials.len() <= at {
                    thing.materials.resize(at + 1, None);
                }
                if let Some(slot) = thing.materials.get_mut(at) {
                    *slot = Ref::of(object).map(|r| r.from(guid));
                }
            } else if let (Some(at), Some(v)) = (index(path, "m_BlendShapeWeights.Array.data[").filter(|at| *at < 65_536), number) {
                if thing.weights.len() <= at {
                    thing.weights.resize(at + 1, 0.0);
                }
                if let Some(slot) = thing.weights.get_mut(at) {
                    *slot = v;
                }
            }
        }
    }
}

/// The parts with each thing after its parent.
fn sorted(parts: Parts) -> Result<Parts> {
    let count = parts.things.len();
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); count];
    let mut waiting = Vec::new();
    for (i, thing) in parts.things.iter().enumerate().rev() {
        match thing.parent.and_then(|p| children.get_mut(p)) {
            Some(list) => list.push(i),
            None => waiting.push(i),
        }
    }
    let mut order = Vec::with_capacity(count);
    while let Some(i) = waiting.pop() {
        order.push(i);
        waiting.extend(children.get(i).into_iter().flatten());
    }
    if order.len() != count {
        return Err(Error::Invalid("a Unity object is its own parent".into()));
    }
    let mut to = vec![0; count];
    for (new, old) in order.iter().enumerate() {
        if let Some(slot) = to.get_mut(*old) {
            *slot = new;
        }
    }
    let mut things: Vec<Option<Thing>> = parts.things.into_iter().map(Some).collect();
    let things = order.iter().filter_map(|&i| things.get_mut(i).and_then(Option::take)).map(|mut t| {
        t.parent = t.parent.and_then(|p| to.get(p).copied());
        t
    });
    Ok(Parts { things: things.collect(), ids: parts.ids.into_iter().filter_map(|(id, at)| Some((id, *to.get(at)?))).collect() })
}

/// The scene with each image once.
fn shared_textures(mut scene: Scene) -> Scene {
    let mut places: HashMap<(String, std::sync::Arc<[u8]>), usize> = HashMap::new();
    let mut kept = Vec::new();
    let mut to = Vec::new();
    for t in std::mem::take(&mut scene.textures) {
        let next = kept.len();
        let at = *places.entry((t.file.clone(), t.bytes.clone())).or_insert(next);
        if at == next {
            kept.push(t);
        }
        to.push(at);
    }
    for map in scene.materials.iter_mut().flat_map(|m| m.maps.values_mut()) {
        map.texture = to.get(map.texture).copied().unwrap_or(map.texture);
    }
    scene.textures = kept;
    scene
}

/// Every GUID a text asset names.
fn guids_in(bytes: &[u8]) -> HashSet<String> {
    let text = String::from_utf8_lossy(bytes);
    text.match_indices("guid: ").filter_map(|(at, mark)| text.get(at + mark.len()..at + mark.len() + 32)).map(str::to_ascii_lowercase).collect()
}

fn stem(path: &str) -> String {
    let name = last_part(path);
    name.rsplit_once('.').map_or(name, |(s, _)| s).to_string()
}
