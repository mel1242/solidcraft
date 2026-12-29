//! A Blender document's objects as a [`Scene`]: the meshes as they are before modifiers, with their
//! shape keys, materials, images and collections.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use cad_geom::affine::{self, IDENTITY, Matrix};
use cad_geom::polygon_normals;
use cad_geom::trs::{self, TurnOrder};
use solidcraft_color::srgb;

use super::dna::{Block, File, Numbers, View, text};
use super::{bad, expanded, nodes};
use crate::frame::Frame;
use crate::scene::{Room, file_name, image_extension, last_part};
use crate::{ColorLayer, Layer, Loader, Mesh, Node, Result, Scene, ShapeKey, Texture, UvLayer, limits};

/// `Object.type` of the kinds this reads.
const EMPTY: u64 = 0;
const MESH: u64 = 1;
/// The bit of `Base.flag` that says an object is hidden with the eye in the outliner.
const BASE_HIDDEN: u64 = 1 << 8;
/// The bits of `LayerCollection.flag` that say a collection is left out or hidden.
const LAYER_OUT: u64 = 1 << 4 | 1 << 7;
/// `Mesh.flag` with Auto Smooth on, and `MEdge.flag` of a sharp edge, before 4.1.
const AUTO_SMOOTH: u64 = 1 << 5;
const EDGE_SHARP: u64 = 1 << 9;
/// Longest list followed.
const MAX_LIST: usize = 1_000_000;

/// Reads a Blender document's current scene. `load` finds the images that are not packed in it.
///
/// # Errors
/// The file is not a Blender one of 2.80 or later, is damaged, or is over the size limits.
pub fn read(bytes: &[u8], load: Loader<'_>) -> Result<Scene> {
    let bytes = expanded(bytes, super::MAX_BLEND_BYTES)?;
    if !bytes.starts_with(b"BLENDER") {
        return Err(bad("this is not a Blender file"));
    }
    let file = File::read(&bytes)?;
    let mut r = Reader {
        file: &file,
        scene: Scene::default(),
        room: Room::default(),
        meshes: HashMap::new(),
        materials: HashMap::new(),
        images: HashMap::new(),
    };
    let unit = r.objects(&mut *load)?;
    let scene = r.scene.in_frame(&Frame::BLENDER.in_units_of(unit * 1000.0).to_scene())?;
    scene.check()?;
    Ok(scene)
}

/// The structures of a linked list, from its first to its last, looked up by `find`.
pub(super) fn list<'f, 'a>(head: View<'f, 'a>, layout: &str, find: impl Fn(u64) -> Result<&'f Block<'a>>) -> Result<Vec<(u64, View<'f, 'a>)>> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    let mut at = head.ptr("first")?;
    while at != 0 {
        if out.len() >= MAX_LIST || !seen.insert(at) {
            return Err(bad(format!("a list of {layout} does not end")));
        }
        let view = head.view(find(at)?.bytes, layout)?;
        out.push((at, view));
        at = view.ptr("next")?;
    }
    Ok(out)
}

/// A list whose structures are data of the same datablock as its head.
pub(super) fn own_list<'f, 'a>(head: View<'f, 'a>, layout: &str) -> Result<Vec<(u64, View<'f, 'a>)>> {
    list(head, layout, |at| head.local_block(at))
}

/// A datablock's name without the two letters of its kind.
pub(super) fn id_name(v: View<'_, '_>) -> Result<String> {
    let name = v.nested("id")?.string("name")?;
    Ok(name.get(2..).unwrap_or_default().to_string())
}

pub(super) struct Reader<'f, 'a> {
    pub file: &'f File<'a>,
    pub scene: Scene,
    /// What its meshes may still hold: the file can name one stretch of data many times.
    room: Room,
    meshes: HashMap<u64, Option<usize>>,
    materials: HashMap<u64, usize>,
    images: HashMap<u64, Option<usize>>,
}

/// What an object is read with.
struct Seen {
    layers: Vec<usize>,
    hidden: bool,
}

impl Reader<'_, '_> {
    pub fn note(&mut self, text: String) {
        if !self.scene.notes.contains(&text) {
            self.scene.notes.push(text);
        }
    }

    /// Reads the objects; gives the scene's unit in metres.
    fn objects(&mut self, load: Loader<'_>) -> Result<f64> {
        let f = self.file;
        let global = f.blocks.iter().find(|b| b.code == "GLOB").map(|b| f.view(b, "FileGlobal")).transpose()?;
        let current = global.map(|g| g.ptr("curscene")).transpose()?.unwrap_or(0);
        let scene = f.block(current).ok().or_else(|| f.blocks.iter().find(|b| b.code == "SC"));
        let mut unit = 1.0;
        let mut seen: BTreeMap<u64, Seen> = BTreeMap::new();
        if let Some(scene) = scene {
            let scene = f.view(scene, "Scene")?;
            self.scene.name = id_name(scene)?;
            let units = scene.nested("unit")?;
            let scale = f.numbers.float(units.field("scale_length")?, 0)?;
            if scale.is_finite() && scale > 0.0 && scale <= 1e9 {
                unit = scale;
            }
            if scene.has("master_collection") && scene.ptr("master_collection")? != 0 {
                let layer = global.map(|g| g.ptr("cur_view_layer")).transpose()?.unwrap_or(0);
                let (out, eyes) = view_layer(scene, layer)?;
                let master = scene.view(scene.data(scene.ptr("master_collection")?)?, "Collection")?;
                self.collection(master, None, &out, &mut seen, &mut BTreeSet::new())?;
                for eye in eyes {
                    if let Some(object) = seen.get_mut(&eye) {
                        object.hidden = true;
                    }
                }
            }
        }
        // A library of parts has no collections: then every object is meant.
        if seen.is_empty() {
            seen.extend(f.blocks.iter().filter(|b| b.code == "OB").map(|b| (b.address, Seen { layers: Vec::new(), hidden: false })));
        }
        self.nodes(&seen, load)?;
        Ok(unit)
    }

    /// Adds a collection's objects to `seen`, and the collections inside it as layers.
    fn collection(
        &mut self,
        c: View<'_, '_>,
        layer: Option<usize>,
        out: &BTreeSet<u64>,
        seen: &mut BTreeMap<u64, Seen>,
        above: &mut BTreeSet<u64>,
    ) -> Result<()> {
        let f = self.file;
        for (_, link) in own_list(c.nested("gobject")?, "CollectionObject")? {
            let object = link.ptr("ob")?;
            let entry = seen.entry(object).or_insert_with(|| Seen { layers: Vec::new(), hidden: false });
            entry.layers.extend(layer);
        }
        for (_, link) in own_list(c.nested("children")?, "CollectionChild")? {
            let at = link.ptr("collection")?;
            let Ok(block) = f.block(at) else { continue };
            // A collection may be linked in several places; inside itself it would never end.
            if self.scene.layers.len() >= limits::MAX_NODES || above.len() >= limits::MAX_DEPTH || !above.insert(at) {
                continue;
            }
            let child = f.view(block, "Collection")?;
            let hidden = child.field("flag")?.first().is_some_and(|flag| flag & 1 != 0) || out.contains(&at);
            self.scene.layers.push(Layer { name: id_name(child)?, parent: layer, visible: !hidden });
            let place = self.scene.layers.len() - 1;
            self.collection(child, Some(place), out, seen, above)?;
            above.remove(&at);
        }
        Ok(())
    }

    /// The seen objects and the ones above them, parents first.
    fn nodes(&mut self, seen: &BTreeMap<u64, Seen>, load: Loader<'_>) -> Result<()> {
        let f = self.file;
        // In the order of the file, so that a scene reads the same way every time.
        let objects: Vec<u64> = f.blocks.iter().filter(|b| b.code == "OB").map(|b| b.address).collect();
        let mut wanted: BTreeSet<u64> = BTreeSet::new();
        for &at in &objects {
            if !seen.contains_key(&at) {
                continue;
            }
            let object = f.view(f.block(at)?, "Object")?;
            let kind = object.uint("type", 2)?;
            if kind != MESH && kind != EMPTY {
                if let Some(what) = other_kind(kind) {
                    self.note(format!("{what} are not read, only meshes and empties"));
                }
                continue;
            }
            // Up to the top, whatever is there.
            let mut next = at;
            let mut steps = 0;
            while next != 0 && wanted.insert(next) {
                steps += 1;
                if steps > limits::MAX_DEPTH {
                    return Err(bad("objects are nested too deeply"));
                }
                let Ok(block) = f.block(next) else { break };
                next = f.view(block, "Object")?.ptr("parent")?;
            }
        }
        let mut place: HashMap<u64, usize> = HashMap::new();
        for &at in &objects {
            // Its parents that have no place yet, the topmost last.
            let mut chain = Vec::new();
            let mut next = at;
            while next != 0 && wanted.contains(&next) && !place.contains_key(&next) {
                if chain.contains(&next) {
                    return Err(bad("an object is its own parent"));
                }
                chain.push(next);
                next = f.view(f.block(next)?, "Object")?.ptr("parent")?;
            }
            for at in chain.into_iter().rev() {
                let object = f.view(f.block(at)?, "Object")?;
                let parent = place.get(&object.ptr("parent")?).copied();
                let node = self.node(object, parent, seen.get(&at), &mut *load)?;
                place.insert(at, self.scene.nodes.len());
                self.scene.nodes.push(node);
            }
        }
        Ok(())
    }

    fn node(&mut self, o: View<'_, '_>, parent: Option<usize>, seen: Option<&Seen>, load: Loader<'_>) -> Result<Node> {
        let name = id_name(o)?;
        let mut node = Node { parent, local: placement(o)?, ..Node::new(name.clone()) };
        if parent.is_some() && o.uint("partype", 2)? & 15 != 0 {
            self.note(format!("\"{name}\" follows a bone or a vertex of its parent: it is placed from the parent itself"));
        }
        let hidden = o.has("restrictflag") && o.field("restrictflag")?.first().is_some_and(|flag| flag & 1 != 0);
        // Hidden alone: the objects below it are shown all the same.
        node.drawn = seen.is_some_and(|s| !s.hidden) && !hidden;
        node.layers = seen.map(|s| s.layers.clone()).unwrap_or_default();
        if o.uint("type", 2)? != MESH {
            return Ok(node);
        }
        if o.nested("constraints")?.ptr("first")? != 0 {
            self.note(format!("\"{name}\" is placed without its constraints"));
        }
        let modifiers = self.modifiers(o)?;
        if !modifiers.is_empty() {
            self.note(format!("\"{name}\" is read before its modifiers ({}): apply them in Blender to bring their result", modifiers.join(", ")));
        }
        let at = o.ptr("data")?;
        let Ok(block) = self.file.block(at) else {
            self.note(format!("\"{name}\" is linked from another file, which is not read"));
            return Ok(node);
        };
        let data = self.file.view(block, "Mesh")?;
        node.mesh = match self.meshes.get(&at) {
            Some(done) => *done,
            None => {
                let mesh = self.mesh(data).map_err(|e| bad(format!("\"{name}\": {e}")))?;
                let place = mesh.map(|mesh| {
                    self.scene.meshes.push(mesh);
                    self.scene.meshes.len() - 1
                });
                self.meshes.insert(at, place);
                place
            }
        };
        node.slots = self.slots(o, data, load)?;
        Ok(node)
    }

    /// The names of the modifiers that change the shape seen.
    fn modifiers(&self, o: View<'_, '_>) -> Result<Vec<String>> {
        let mut out = Vec::new();
        for (_, m) in own_list(o.nested("modifiers")?, "ModifierData")? {
            // Shown in the viewport.
            if m.uint("mode", 4)? & 1 != 0 && out.len() < 8 {
                out.push(m.string("name")?);
            }
        }
        Ok(out)
    }

    /// The materials of an object's slots: each its own, or its mesh's.
    fn slots(&mut self, o: View<'_, '_>, mesh: View<'_, '_>, load: Loader<'_>) -> Result<Vec<Option<usize>>> {
        let numbers = self.file.numbers;
        let pointers = |v: View<'_, '_>, count: usize| -> Result<Vec<u64>> {
            let at = v.ptr("mat")?;
            if at == 0 || count == 0 {
                return Ok(Vec::new());
            }
            let bytes = v.data(at)?;
            (0..count).map(|i| numbers.uint(bytes, i * numbers.pointer, numbers.pointer)).collect()
        };
        let own = o.uint("totcol", 4)?.min(4096) as usize;
        let shared = pointers(mesh, mesh.uint("totcol", 2)?.min(4096) as usize)?;
        let own_slots = pointers(o, own)?;
        let bits = match o.ptr("matbits")? {
            0 => &[][..],
            at => o.data(at)?,
        };
        let mut out = Vec::new();
        for i in 0..own.max(shared.len()) {
            let at = if bits.get(i).is_some_and(|b| *b != 0) { own_slots.get(i) } else { shared.get(i) };
            out.push(match at {
                Some(&at) if at != 0 => self.material(at, &mut *load)?,
                _ => None,
            });
        }
        Ok(out)
    }

    fn material(&mut self, at: u64, load: Loader<'_>) -> Result<Option<usize>> {
        if let Some(done) = self.materials.get(&at) {
            return Ok(Some(*done));
        }
        let Ok(block) = self.file.block(at) else { return Ok(None) };
        let view = self.file.view(block, "Material")?;
        let material = nodes::material(self, view, load)?;
        self.scene.materials.push(material);
        self.materials.insert(at, self.scene.materials.len() - 1);
        Ok(Some(self.scene.materials.len() - 1))
    }

    /// The texture of an `Image` datablock.
    pub fn image(&mut self, at: u64, load: Loader<'_>) -> Result<Option<usize>> {
        if let Some(done) = self.images.get(&at) {
            return Ok(*done);
        }
        let Ok(block) = self.file.block(at) else { return Ok(None) };
        let image = self.file.view(block, "Image")?;
        let name = id_name(image)?;
        let path = image.string("name")?;
        let mut bytes = Vec::new();
        let packed = own_list(image.nested("packedfiles")?, "ImagePackedFile")?;
        let packed = match packed.first() {
            Some((_, first)) => first.ptr("packedfile")?,
            None => image.ptr("packedfile")?,
        };
        if packed != 0 {
            let packed = image.view(image.data(packed)?, "PackedFile")?;
            let size = packed.uint("size", 4)? as usize;
            bytes = packed.data(packed.ptr("data")?)?.get(..size).ok_or_else(|| bad("a packed image is cut short"))?.to_vec();
        } else if !path.is_empty() {
            // `//` is the folder the document is in.
            let beside = path.strip_prefix("//").unwrap_or(&path).replace('\\', "/");
            bytes = load(&beside).or_else(|_| load(last_part(&beside))).unwrap_or_default();
        }
        if bytes.is_empty() {
            self.note(format!("the image \"{name}\" was not found"));
        }
        let mut file = file_name(last_part(&path), &file_name(&name, "Texture"));
        if !file.contains('.') {
            file.push_str(image_extension(&bytes));
        }
        self.scene.textures.push(Texture { name, file, bytes: bytes.into() });
        let place = Some(self.scene.textures.len() - 1);
        self.images.insert(at, place);
        Ok(place)
    }

    /// Which of the kept corners' sides are sharp edges. Before 4.1 they are only where the mesh
    /// has Auto Smooth on, which adds the edges its faces meet at by more than an angle.
    fn sharp(&self, v: View<'_, '_>, layers: &[Layered<'_>], mesh: &Mesh, kept: &[usize], corners: usize) -> Result<Vec<bool>> {
        let auto = self.file.version < 401;
        if auto && (!v.has("flag") || v.uint("flag", 2)? & AUTO_SMOOTH == 0) {
            return Ok(Vec::new());
        }
        let named = |name: &str| layers.iter().find(|l| l.name == name);
        let edges = v.uint("totedge", 4)?.min(limits::MAX_CORNERS as u64) as usize;
        let marked: Vec<bool> = match named("sharp_edge").filter(|l| l.domain == Domain::Edge) {
            Some(l) => l.flags(edges)?,
            None if auto && v.has("medge") && v.ptr("medge")? != 0 => {
                each(v, "medge", "MEdge", edges, |e| Ok(e.has("flag") && e.uint("flag", 2)? & EDGE_SHARP != 0))?
            }
            None => Vec::new(),
        };
        let mut sharp = vec![false; mesh.corners.len()];
        if marked.contains(&true) {
            let edge_of: Vec<u32> = match named(".corner_edge") {
                Some(l) => l.ints(self.file.numbers, corners)?,
                None => each(v, "mloop", "MLoop", corners, |l| Ok(l.uint("e", 4)? as u32))?,
            };
            let is_marked = |c: usize| edge_of.get(c).and_then(|&e| marked.get(e as usize)).copied().unwrap_or(false);
            sharp = kept.iter().map(|&c| is_marked(c)).collect();
        }
        if auto && v.has("smoothresh") {
            let angle = self.file.numbers.float(v.field("smoothresh")?, 0)?;
            let flat = polygon_normals::corner_normals(&mesh.points, &mesh.starts, &mesh.corners, &[]);
            let wide = polygon_normals::sharp_sides(&mesh.starts, &mesh.corners, &flat, cad_geom::det::cos(angle));
            sharp.iter_mut().zip(wide).for_each(|(sharp, wide)| *sharp |= wide);
        }
        Ok(sharp)
    }

    fn mesh(&mut self, v: View<'_, '_>) -> Result<Option<Mesh>> {
        let count = |field: &str, max: usize| -> Result<usize> {
            let n = v.uint(field, 4)? as usize;
            if n > max { Err(bad("a mesh is too large")) } else { Ok(n) }
        };
        let points = count("totvert", limits::MAX_POINTS)?;
        let (faces, corners) = (count("totpoly", limits::MAX_CORNERS)?, count("totloop", limits::MAX_CORNERS)?);
        if points == 0 || faces == 0 || corners == 0 {
            return Ok(None);
        }
        self.room.take_shape(points, corners)?;
        let mut mesh = Mesh { name: id_name(v)?, ..Default::default() };
        let layers = attributes(v)?;
        let n = self.file.numbers;
        let named = |name: &str| layers.iter().find(|l| l.name == name);
        // Points.
        mesh.points = match named("position") {
            Some(l) => l.reals::<3>(n, points)?,
            None => each(v, "mvert", "MVert", points, |p| three(p, "co"))?,
        };
        // Faces: where each one starts, and its corners' points. Before 3.6 a face says its own.
        let mut starts: Vec<(usize, usize)> = Vec::with_capacity(faces);
        let mut old = Vec::new();
        if v.has("poly_offset_indices") && v.ptr("poly_offset_indices")? != 0 {
            let bytes = v.data(v.ptr("poly_offset_indices")?)?;
            let at = |i: usize| n.uint(bytes, i * 4, 4).map(|x| x as usize);
            for i in 0..faces {
                let (from, to) = (at(i)?, at(i + 1)?);
                starts.push((from, to.checked_sub(from).ok_or_else(|| bad("a face ends before it starts"))?));
            }
        } else {
            old = each(v, "mpoly", "MPoly", faces, |p| {
                let flag = p.field("flag")?.first().copied().unwrap_or(0);
                Ok((p.uint("loopstart", 4)? as usize, p.uint("totloop", 4)? as usize, p.uint("mat_nr", 2)? as u32, flag & 1 != 0))
            })?;
            starts.extend(old.iter().map(|p| (p.0, p.1)));
        }
        let corner_points: Vec<u32> = match named(".corner_vert") {
            Some(l) => l.ints(n, corners)?,
            None => each(v, "mloop", "MLoop", corners, |l| Ok(l.uint("v", 4)? as u32))?,
        };
        // Where each kept corner and face is in the file.
        let (kept, kept_faces);
        (mesh.starts, kept, kept_faces) = kept_faces_of(&starts, corners)?;
        mesh.corners = kept.iter().filter_map(|&c| corner_points.get(c).copied()).collect();
        // Material slots and smoothing.
        let slots: Vec<u32> = match named("material_index") {
            Some(l) => l.ints(n, faces)?,
            None => old.iter().map(|p| p.2).collect(),
        };
        if slots.iter().any(|&s| s != 0) {
            mesh.face_slots = kept_faces.iter().map(|&f| slots.get(f).copied().unwrap_or(0)).collect();
        }
        let flat = named("sharp_face").map(|l| l.flags(faces)).transpose()?;
        let smooth = |f: usize| match &flat {
            Some(flat) => !flat.get(f).copied().unwrap_or(false),
            // A file that no longer keeps this in its faces leaves the layer out when all are smooth.
            None => old.get(f).is_none_or(|p| p.3),
        };
        mesh.smooth = kept_faces.iter().map(|&f| smooth(f)).collect();
        let sharp = self.sharp(v, &layers, &mesh, &kept, corners)?;
        if sharp.contains(&true) {
            mesh.normals = polygon_normals::split_corner_normals(&mesh.points, &mesh.starts, &mesh.corners, &mesh.smooth, &sharp);
        }
        if let Some(set) = named("custom_normal") {
            // As they are, from 4.5 on; before it they were turns from the ones worked out.
            if set.kind == Kind::Vector && set.domain == Domain::Corner {
                let all: Vec<[f64; 3]> = set.reals(n, corners)?;
                let kept: Vec<[f64; 3]> = kept.iter().filter_map(|&c| all.get(c).copied()).collect();
                mesh.normals = kept.into_iter().map(cad_geom::vector::unit_or_z).collect();
            } else {
                self.note(format!("\"{}\" has normals set by hand: its smooth and flat faces are read instead", mesh.name));
            }
        }
        // Texture coordinates and colours.
        for l in &layers {
            // Layers that start with a dot are the program's own.
            if l.name.starts_with('.') || l.name.is_empty() {
                continue;
            }
            if l.holds_values() {
                self.room.take_layer(corners.max(points))?;
            }
            if l.domain == Domain::Corner
                && let Some(all) = l.coords(n, corners)?
            {
                let coords = kept.iter().filter_map(|&c| all.get(c).copied()).collect();
                mesh.uvs.push(UvLayer { name: l.name.clone(), coords });
            } else if let Some(of) = match l.domain {
                Domain::Corner => Some(corners),
                Domain::Point => Some(points),
                _ => None,
            } && let Some(all) = l.colors(n, of)?
            {
                let place = |&c: &usize| if l.domain == Domain::Corner { Some(c) } else { corner_points.get(c).map(|&p| p as usize) };
                let colors = kept.iter().filter_map(place).filter_map(|i| all.get(i).copied()).collect();
                mesh.colors.push(ColorLayer { name: l.name.clone(), colors });
            }
        }
        self.keys(v, &mut mesh)?;
        Ok(Some(mesh))
    }

    /// The mesh's shape keys, as displacements.
    fn keys(&mut self, v: View<'_, '_>, mesh: &mut Mesh) -> Result<()> {
        let f = self.file;
        let at = v.ptr("key")?;
        if at == 0 {
            return Ok(());
        }
        let key = f.view(f.block(at)?, "Key")?;
        if key.field("type")?.first() != Some(&1) {
            self.note(format!("\"{}\" has shape keys that follow time, which are not read", mesh.name));
            return Ok(());
        }
        let blocks = own_list(key.nested("block")?, "KeyBlock")?;
        for (_, k) in &blocks {
            if k.uint("totelem", 4)? as usize != mesh.points.len() {
                return Err(bad("a shape key does not match its mesh"));
            }
            self.room.take_key(mesh.points.len())?;
        }
        let places = |k: &View<'_, '_>| reals::<3>(f.numbers, k.data(k.ptr("data")?)?, 12, mesh.points.len());
        let basis = key.ptr("refkey")?;
        // Most keys follow the first, so its points are kept.
        let mut followed: Option<(usize, Vec<[f64; 3]>)> = None;
        for (at, k) in &blocks {
            if *at == basis {
                continue;
            }
            let relative = k.uint("relative", 2)? as usize;
            let from = match followed.take().filter(|(at, _)| *at == relative) {
                Some((_, points)) => points,
                None => places(&blocks.get(relative).ok_or_else(|| bad("a shape key follows one that is not there"))?.1)?,
            };
            let offsets = places(k)?
                .iter()
                .zip(&from)
                .enumerate()
                .map(|(i, (p, q))| (i as u32, affine::translated_point(*p, q.map(|v| -v))))
                .filter(|(_, d)| *d != [0.0; 3])
                .collect();
            followed = Some((relative, from));
            let muted = k.uint("flag", 2)? & 1 != 0;
            let weight = f.numbers.float(k.field("curval")?, 0)?;
            if !k.string("vgroup")?.is_empty() {
                self.note(format!("a shape key of \"{}\" is limited to a vertex group, which is not read", mesh.name));
            }
            mesh.keys.push(ShapeKey { name: k.string("name")?, offsets, weight: if muted { 0.0 } else { weight } });
        }
        Ok(())
    }
}

/// The collections a view layer leaves out or hides, and the objects hidden in it.
fn view_layer(scene: View<'_, '_>, current: u64) -> Result<(BTreeSet<u64>, Vec<u64>)> {
    let layers = own_list(scene.nested("view_layers")?, "ViewLayer")?;
    let Some((_, layer)) = layers.iter().find(|(at, _)| *at == current).or_else(|| layers.first()) else {
        return Ok((BTreeSet::new(), Vec::new()));
    };
    let mut out = BTreeSet::new();
    let mut waiting = vec![layer.nested("layer_collections")?];
    let mut steps = 0;
    while let Some(head) = waiting.pop() {
        for (_, c) in own_list(head, "LayerCollection")? {
            steps += 1;
            if steps > MAX_LIST {
                return Err(bad("a view layer does not end"));
            }
            if c.uint("flag", 2)? & LAYER_OUT != 0 {
                out.insert(c.ptr("collection")?);
            }
            waiting.push(c.nested("layer_collections")?);
        }
    }
    let mut hidden = Vec::new();
    for (_, base) in own_list(layer.nested("object_bases")?, "Base")? {
        if base.uint("flag", 2)? & BASE_HIDDEN != 0 {
            hidden.push(base.ptr("object")?);
        }
    }
    Ok((out, hidden))
}

fn other_kind(kind: u64) -> Option<&'static str> {
    Some(match kind {
        2 => "curves",
        3 => "surfaces",
        4 => "text objects",
        5 => "metaballs",
        25 => "armatures",
        27 | 30 => "curves",
        26 | 31 => "drawings",
        28 => "point clouds",
        29 => "volumes",
        // Cameras, lights, speakers and probes have no shape to miss.
        _ => return None,
    })
}

/// An object's placement in its parent: scale, then its turn, then its position, then where its
/// parent was when they were joined.
fn placement(o: View<'_, '_>) -> Result<Matrix> {
    let scale = o.floats("size", 3)?.into_iter().zip(o.floats("dscale", 3)?).map(|(a, b)| a * b).collect::<Vec<_>>();
    let place = o.floats("loc", 3)?.into_iter().zip(o.floats("dloc", 3)?).map(|(a, b)| a + b).collect::<Vec<_>>();
    let three = |v: Vec<f64>| <[f64; 3]>::try_from(v).map_err(|_| bad("a placement is cut short"));
    let quaternion = |field: &str| -> Result<Matrix> {
        let q = <[f64; 4]>::try_from(o.floats(field, 4)?).map_err(|_| bad("a placement is cut short"))?;
        Ok(trs::quaternion_matrix(q).unwrap_or(IDENTITY))
    };
    let mode = o.uint("rotmode", 2)? as u16 as i16;
    let turn = match mode {
        // About an axis by an angle.
        -1 => {
            let axis = three(o.floats("rotAxis", 3)?)?;
            let angle = o.file.numbers.float(o.field("rotAngle")?, 0)?;
            affine::rotation([0.0; 3], axis, angle).unwrap_or(IDENTITY)
        }
        1..=6 => {
            let order = [TurnOrder::Xyz, TurnOrder::Xzy, TurnOrder::Yxz, TurnOrder::Yzx, TurnOrder::Zxy, TurnOrder::Zyx]
                .get(mode as usize - 1)
                .copied()
                .unwrap_or(TurnOrder::Xyz);
            affine::concat(&trs::turns_matrix(three(o.floats("rot", 3)?)?, order), &trs::turns_matrix(three(o.floats("drot", 3)?)?, order))
        }
        _ => affine::concat(&quaternion("quat")?, &quaternion("dquat")?),
    };
    let own = affine::concat(&affine::concat(&trs::scale_matrix(three(scale)?), &turn), &affine::translation_of(three(place)?));
    if o.ptr("parent")? == 0 {
        return Ok(own);
    }
    let joined = o.floats("parentinv", 16)?;
    // Its rows are the images of the axes, as the scene's maps have them.
    let mut m = IDENTITY;
    for (row, values) in m.iter_mut().zip(joined.as_chunks::<4>().0) {
        *row = *values;
    }
    Ok(affine::concat(&own, &m))
}

fn three(v: View<'_, '_>, field: &str) -> Result<[f64; 3]> {
    v.floats(field, 3)?.try_into().map_err(|_| bad("a point is cut short"))
}

/// The faces with three corners or more, of those that have each `size` of a mesh's `corners` from
/// `from` on: where each starts among the corners kept, then which corners and faces these are.
pub(super) fn kept_faces_of(faces: &[(usize, usize)], corners: usize) -> Result<(Vec<u32>, Vec<usize>, Vec<usize>)> {
    let (mut starts, mut kept, mut kept_faces) = (vec![0], Vec::with_capacity(corners), Vec::with_capacity(faces.len()));
    for (face, &(from, size)) in faces.iter().enumerate() {
        let to = from.checked_add(size).filter(|to| *to <= corners).ok_or_else(|| bad("a face has corners that are not there"))?;
        // Each corner is one face's, or a small file could name as many as memory holds.
        if size > corners.saturating_sub(kept.len()) {
            return Err(bad("faces share their corners"));
        }
        if size >= 3 {
            kept.extend(from..to);
            kept_faces.push(face);
            starts.push(kept.len() as u32);
        }
    }
    Ok((starts, kept, kept_faces))
}

/// Each structure of an array the mesh points to.
fn each<T>(v: View<'_, '_>, field: &str, layout: &str, count: usize, read: impl Fn(View<'_, '_>) -> Result<T>) -> Result<Vec<T>> {
    let bytes = v.data(v.ptr(field)?)?;
    let size = v.file.structure(layout)?.size.max(1);
    (0..count)
        .map(|i| {
            let from = i.checked_mul(size).ok_or_else(|| bad("a mesh is too large"))?;
            read(v.view(bytes.get(from..).ok_or_else(|| bad("a mesh is cut short"))?, layout)?)
        })
        .collect()
}

/// `count` groups of numbers, each `stride` bytes after the last.
fn reals<const N: usize>(n: Numbers, bytes: &[u8], stride: usize, count: usize) -> Result<Vec<[f64; N]>> {
    if bytes.len() < count.saturating_mul(stride) {
        return Err(bad("a mesh layer is cut short"));
    }
    (0..count)
        .map(|i| {
            let mut out = [0.0; N];
            for (k, value) in out.iter_mut().enumerate() {
                *value = n.float(bytes, i * stride + k * 4)?;
            }
            Ok(out)
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Domain {
    Point,
    Edge,
    Face,
    Corner,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Bool,
    Int,
    Pair,
    Vector,
    ByteColor,
    Color,
    /// Texture coordinates as before 3.5: a pair and a flag.
    OldPair,
    Other,
}

/// A mesh layer, however the file keeps it.
struct Layered<'a> {
    name: String,
    kind: Kind,
    domain: Domain,
    bytes: &'a [u8],
    /// One value for every element.
    single: bool,
}

impl Layered<'_> {
    /// Whether it is texture coordinates or colours.
    fn holds_values(&self) -> bool {
        matches!(self.kind, Kind::Pair | Kind::OldPair | Kind::Color | Kind::ByteColor)
    }

    /// The place and spacing of `count` elements of `size` bytes, after checking that they are there.
    fn stride(&self, size: usize, count: usize) -> Result<usize> {
        let stride = if self.single { 0 } else { size };
        if self.bytes.len() < if self.single { size } else { count.saturating_mul(size) } {
            return Err(bad(format!("the mesh layer \"{}\" is cut short", self.name)));
        }
        Ok(stride)
    }

    fn reals<const N: usize>(&self, n: Numbers, count: usize) -> Result<Vec<[f64; N]>> {
        reals(n, self.bytes, self.stride(N * 4, count)?, count)
    }

    fn ints(&self, n: Numbers, count: usize) -> Result<Vec<u32>> {
        if self.kind != Kind::Int {
            return Err(bad(format!("the mesh layer \"{}\" is not of whole numbers", self.name)));
        }
        let stride = self.stride(4, count)?;
        (0..count).map(|i| n.uint(self.bytes, i * stride, 4).map(|v| v as u32)).collect()
    }

    fn flags(&self, count: usize) -> Result<Vec<bool>> {
        let stride = self.stride(1, count)?;
        Ok((0..count).map(|i| self.bytes.get(i * stride).is_some_and(|b| *b != 0)).collect())
    }

    /// Texture coordinates; `None` when the layer holds something else.
    fn coords(&self, n: Numbers, count: usize) -> Result<Option<Vec<[f64; 2]>>> {
        Ok(Some(match self.kind {
            Kind::Pair => self.reals(n, count)?,
            Kind::OldPair => reals(n, self.bytes, self.stride(12, count)?, count)?,
            _ => return Ok(None),
        }))
    }

    /// Linear colours; `None` when the layer holds something else.
    fn colors(&self, n: Numbers, count: usize) -> Result<Option<Vec<[f64; 4]>>> {
        match self.kind {
            Kind::Color => self.reals(n, count).map(Some),
            Kind::ByteColor => {
                let stride = self.stride(4, count)?;
                let color = |i: usize| match self.bytes.get(i * stride..i * stride + 4) {
                    Some(&[r, g, b, a]) => [srgb::decode8(r), srgb::decode8(g), srgb::decode8(b), f64::from(a) / 255.0],
                    _ => [1.0; 4],
                };
                Ok(Some((0..count).map(color).collect()))
            }
            _ => Ok(None),
        }
    }
}

/// Every layer of a mesh: the attributes of 5.0 and later, then the custom data before it.
fn attributes<'a>(v: View<'_, 'a>) -> Result<Vec<Layered<'a>>> {
    let mut out: Vec<Layered<'a>> = Vec::new();
    if v.has("attribute_storage") {
        let storage = v.nested("attribute_storage")?;
        let count = storage.uint("dna_attributes_num", 4)? as usize;
        if count > 4096 {
            return Err(bad("a mesh has too many layers"));
        }
        for a in array(storage, "dna_attributes", "Attribute", count)? {
            let kind = match a.uint("data_type", 2)? {
                0 => Kind::Bool,
                3 => Kind::Int,
                6 => Kind::Pair,
                7 => Kind::Vector,
                9 => Kind::ByteColor,
                10 => Kind::Color,
                _ => Kind::Other,
            };
            let domain = match a.uint("domain", 1)? {
                0 => Domain::Point,
                1 => Domain::Edge,
                2 => Domain::Face,
                3 => Domain::Corner,
                _ => continue,
            };
            let at = a.ptr("data")?;
            if at == 0 {
                continue;
            }
            let one = a.uint("storage_type", 1)? == 1;
            let holder = a.view(a.data(at)?, if one { "AttributeSingle" } else { "AttributeArray" })?;
            let single = one || holder.has("is_single") && holder.uint("is_single", 1)? != 0;
            let name = text(a.data(a.ptr("name")?)?)?;
            match holder.ptr("data")? {
                0 => {}
                at => out.push(Layered { name, kind, domain, bytes: holder.data(at)?, single }),
            }
        }
    }
    for (field, domain) in [("vdata", Domain::Point), ("edata", Domain::Edge), ("ldata", Domain::Corner), ("pdata", Domain::Face)] {
        if !v.has(field) {
            continue;
        }
        let data = v.nested(field)?;
        let count = data.uint("totlayer", 4)? as usize;
        if count > 4096 {
            return Err(bad("a mesh has too many layers"));
        }
        for l in array(data, "layers", "CustomDataLayer", count)? {
            let kind = match l.uint("type", 4)? {
                50 => Kind::Bool,
                11 => Kind::Int,
                49 => Kind::Pair,
                48 => Kind::Vector,
                17 => Kind::ByteColor,
                47 => Kind::Color,
                16 => Kind::OldPair,
                _ => Kind::Other,
            };
            let name = l.string("name")?;
            let at = l.ptr("data")?;
            if at == 0 || out.iter().any(|o| o.name == name && o.domain == domain && o.kind == kind) {
                continue;
            }
            // A kind this does not know may keep its data in a way of its own.
            if let Ok(bytes) = l.data(at) {
                out.push(Layered { name, kind, domain, bytes, single: false });
            }
        }
    }
    Ok(out)
}

/// `count` structures in the array that `field` points to.
fn array<'f, 'a>(v: View<'f, 'a>, field: &str, layout: &str, count: usize) -> Result<Vec<View<'f, 'a>>> {
    let at = v.ptr(field)?;
    if at == 0 || count == 0 {
        return Ok(Vec::new());
    }
    let bytes = v.data(at)?;
    let size = v.file.structure(layout)?.size;
    (0..count).map(|i| v.view(bytes.get(i * size..).ok_or_else(|| bad("an array is cut short"))?, layout)).collect()
}
