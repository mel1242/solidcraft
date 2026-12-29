//! A [`Scene`] as one binary glTF 2.0 file (`.glb`), with its textures, shape keys (glTF: morph
//! targets) and every UV layer. Specification:
//! <https://registry.khronos.org/glTF/specs/2.0/glTF-2.0.html>.
//!
//! A design's own GLB export is solidcraft-io's; this one writes what a scene file holds.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use cad_geom::affine;
use serde_json::{Map as Fields, Value, json};
use solidcraft_color::srgb;

use crate::frame::Frame;
use crate::{Channel, Error, Map, Material, Mesh, Pick, Result, Scene, Split};

const FLOAT: u32 = 5126;
const UINT: u32 = 5125;
/// What a buffer view may be for.
const VERTICES: u32 = 34962;
const INDICES: u32 = 34963;

#[derive(Default)]
struct Buffers {
    bytes: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

impl Buffers {
    fn view(&mut self, bytes: &[u8]) -> usize {
        self.bytes.resize(self.bytes.len().next_multiple_of(4), 0);
        self.views.push(json!({"buffer": 0, "byteOffset": self.bytes.len(), "byteLength": bytes.len()}));
        self.bytes.extend(bytes);
        self.views.len() - 1
    }

    /// Says what a view is for.
    fn aim(&mut self, view: usize, target: u32) {
        if let Some(view) = self.views.get_mut(view) {
            view["target"] = json!(target);
        }
    }

    fn accessor(&mut self, fields: Value) -> usize {
        self.accessors.push(fields);
        self.accessors.len() - 1
    }

    /// Numbers in groups of `N`, with their range when `range`.
    fn reals<const N: usize>(&mut self, values: &[[f32; N]], range: bool) -> usize {
        let view = self.view(&bytes(values));
        self.aim(view, VERTICES);
        let kind = ["SCALAR", "VEC2", "VEC3", "VEC4"].get(N - 1).copied().unwrap_or("SCALAR");
        let mut fields = json!({"bufferView": view, "componentType": FLOAT, "count": values.len(), "type": kind});
        if range {
            let (low, high) = extent(values);
            fields["min"] = json!(low.as_slice());
            fields["max"] = json!(high.as_slice());
        }
        self.accessor(fields)
    }

    /// Displacements of the few vertices that move. Where none does, the first is said to move by
    /// nothing: many readers refuse an accessor that names no data at all.
    fn moved(&mut self, count: usize, moved: &[(u32, [f32; 3])]) -> usize {
        let moved = if moved.is_empty() { &[(0, [0.0; 3])] } else { moved };
        let offsets: Vec<[f32; 3]> = moved.iter().map(|m| m.1).collect();
        let (mut low, mut high) = extent(&offsets);
        if moved.len() < count {
            (low, high) = (low.map(|v| v.min(0.0)), high.map(|v| v.max(0.0)));
        }
        let places: Vec<u8> = moved.iter().flat_map(|m| m.0.to_le_bytes()).collect();
        let (places, values) = (self.view(&places), self.view(&bytes(&offsets)));
        self.accessor(json!({
            "componentType": FLOAT, "count": count, "type": "VEC3", "min": low, "max": high,
            "sparse": {
                "count": moved.len(),
                "indices": {"bufferView": places, "componentType": UINT},
                "values": {"bufferView": values},
            },
        }))
    }
}

fn bytes<const N: usize>(values: &[[f32; N]]) -> Vec<u8> {
    values.as_flattened().iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn extent<const N: usize>(values: &[[f32; N]]) -> ([f32; N], [f32; N]) {
    let (mut low, mut high) = ([f32::MAX; N], [f32::MIN; N]);
    for value in values {
        for ((v, low), high) in value.iter().zip(&mut low).zip(&mut high) {
            *low = low.min(*v);
            *high = high.max(*v);
        }
    }
    (low, high)
}

/// Which way is up in the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Up {
    /// Y, as glTF has it.
    Y,
    /// Z, as the scene has it: for a reader that is told so.
    Z,
}

/// Writes the scene. `split` cuts a face with more than three corners into triangles.
///
/// # Errors
/// The scene is not whole ([`Scene::check`]), holds no mesh, or is too large for the format.
pub fn write(scene: &Scene, split: Split<'_>, up: Up) -> Result<(Vec<u8>, Vec<String>)> {
    scene.check()?;
    let frame = match up {
        Up::Y => Frame::Y_UP,
        Up::Z => Frame::BLENDER,
    };
    // The format has no layers, so what one hides says so itself.
    let scene = scene.clone().hidden_without_layers().in_frame(&frame.from_scene())?;
    let mut notes = Vec::new();
    let mut buffers = Buffers::default();
    let (images, textures) = images(&scene, &mut buffers, &mut notes);
    let mut used = Vec::new();
    let mut looks = Looks::of(&scene);
    // A mesh holds its materials here, so one shown with others is written again.
    let mut meshes: Vec<Value> = Vec::new();
    let mut places: HashMap<(usize, Vec<Option<usize>>), usize> = HashMap::new();
    let mut nodes = Vec::with_capacity(scene.nodes.len());
    let mut children: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut roots = Vec::new();
    let parents: BTreeSet<usize> = scene.nodes.iter().filter_map(|n| n.parent).collect();
    // The nodes added below others, whose places come after all of the scene's.
    let mut alone: Vec<Fields<String, Value>> = Vec::new();
    for (i, node) in scene.nodes.iter().enumerate() {
        match node.parent {
            Some(parent) => children.entry(parent).or_default().push(i),
            None => roots.push(i),
        }
        let mut fields = Fields::new();
        fields.insert("name".into(), json!(node.name));
        if node.local != affine::IDENTITY {
            fields.insert("matrix".into(), json!(node.local.as_flattened()));
        }
        let mut hide = |fields: &mut Fields<String, Value>| {
            fields.insert("extensions".into(), json!({"KHR_node_visibility": {"visible": false}}));
            used.push("KHR_node_visibility");
        };
        // A mesh of no faces has nothing to write, and the format takes no empty mesh.
        if let Some(mesh) = node.mesh.and_then(|m| scene.meshes.get(m)).filter(|m| m.face_count() > 0) {
            let key = (node.mesh.unwrap_or(0), node.slots.clone());
            let next = meshes.len();
            let at = *places.entry(key).or_insert(next);
            if at == next {
                let materials: Vec<Option<usize>> =
                    node.slots.iter().map(|slot| slot.and_then(|m| Some(looks.place(m, scene.materials.get(m)?, mesh)))).collect();
                meshes.push(write_mesh(mesh, &materials, split, &mut buffers));
            }
            // A hidden object hides what is below it, so a mesh that is hidden alone gets one.
            if node.visible && !node.drawn && parents.contains(&i) {
                let mut own = Fields::from_iter([("name".to_string(), json!(node.name)), ("mesh".to_string(), json!(at))]);
                hide(&mut own);
                children.entry(i).or_default().push(scene.nodes.len() + alone.len());
                alone.push(own);
            } else {
                fields.insert("mesh".into(), json!(at));
                if !node.drawn {
                    hide(&mut fields);
                }
            }
        }
        if !node.visible {
            hide(&mut fields);
        }
        nodes.push(fields);
    }
    nodes.extend(alone);
    if meshes.is_empty() {
        return Err(Error::Invalid("there is no mesh to write".into()));
    }
    for (parent, list) in children {
        if let Some(node) = nodes.get_mut(parent) {
            node.insert("children".into(), json!(list));
        }
    }
    let materials = looks.list.iter().filter_map(|(m, layers)| Some((scene.materials.get(*m)?, layers)));
    let materials: Vec<Value> = materials.map(|(m, layers)| write_material(m, layers, &textures, &mut used, &mut notes)).collect();
    // One written for several meshes says what it lost once.
    let mut said = BTreeSet::new();
    notes.retain(|note| said.insert(note.clone()));
    let mut document = json!({
        "asset": {"version": "2.0", "generator": concat!("SolidCraft ", env!("CARGO_PKG_VERSION"))},
        "scene": 0,
        "scenes": [{"name": scene.name, "nodes": roots}],
        "nodes": nodes,
        "meshes": meshes,
        "accessors": buffers.accessors,
        "bufferViews": buffers.views,
        "buffers": [{"byteLength": buffers.bytes.len()}],
    });
    // A list with nothing in it may not be written.
    for (name, list) in [("materials", materials), ("images", images)] {
        if !list.is_empty() {
            document[name] = json!(list);
        }
    }
    let drawn: Vec<Value> = textures.iter().flatten().enumerate().map(|(i, _)| json!({"source": i})).collect();
    if !drawn.is_empty() {
        document["textures"] = json!(drawn);
    }
    used.sort_unstable();
    used.dedup();
    if !used.is_empty() {
        document["extensionsUsed"] = json!(used);
    }
    Ok((container(document.to_string().into_bytes(), buffers.bytes)?, notes))
}

fn container(mut json: Vec<u8>, mut bin: Vec<u8>) -> Result<Vec<u8>> {
    json.resize(json.len().next_multiple_of(4), b' ');
    bin.resize(bin.len().next_multiple_of(4), 0);
    let size = |n: usize| u32::try_from(n).map(u32::to_le_bytes).map_err(|_| Error::Limit("the GLB file would be over 4 GB".into()));
    let mut out = b"glTF".to_vec();
    out.extend(2u32.to_le_bytes());
    out.extend(size(28 + json.len() + bin.len())?);
    for (kind, chunk) in [(b"JSON", json), (b"BIN\0", bin)] {
        out.extend(size(chunk.len())?);
        out.extend(kind);
        out.extend(chunk);
    }
    Ok(out)
}

/// The image files the format takes, and each texture's place among them.
fn images(scene: &Scene, buffers: &mut Buffers, notes: &mut Vec<String>) -> (Vec<Value>, Vec<Option<usize>>) {
    let mut images = Vec::new();
    let places = scene
        .textures
        .iter()
        .map(|t| {
            let kind = match &*t.bytes {
                [0x89, b'P', b'N', b'G', ..] => "image/png",
                [0xff, 0xd8, ..] => "image/jpeg",
                [] => return None,
                _ => {
                    notes.push(format!("the image \"{}\" is left out: GLB holds PNG and JPEG images", t.file));
                    return None;
                }
            };
            let view = buffers.view(&t.bytes);
            images.push(json!({"name": t.name, "mimeType": kind, "bufferView": view}));
            Some(images.len() - 1)
        })
        .collect();
    (images, places)
}

/// The materials to write. Here one names a UV layer by its place in a mesh, so one is written
/// again for a mesh that has the layer at another place.
struct Looks {
    /// Each one's material, with the place of the layer each of its maps uses.
    list: Vec<(usize, Vec<usize>)>,
    places: HashMap<(usize, Vec<usize>), usize>,
}

impl Looks {
    /// Every material once, as the first object to show it needs it.
    fn of(scene: &Scene) -> Self {
        let mut first: Vec<Option<&Mesh>> = vec![None; scene.materials.len()];
        for node in &scene.nodes {
            for slot in node.slots.iter().flatten() {
                if let Some(first) = first.get_mut(*slot) {
                    *first = first.or_else(|| node.mesh.and_then(|m| scene.meshes.get(m)));
                }
            }
        }
        let mut out = Self { list: Vec::new(), places: HashMap::new() };
        let none = Mesh::default();
        for ((at, material), mesh) in scene.materials.iter().enumerate().zip(first) {
            out.place(at, material, mesh.unwrap_or(&none));
        }
        out
    }

    /// The place of the material `at` for a mesh.
    fn place(&mut self, at: usize, material: &Material, mesh: &Mesh) -> usize {
        let layer = |map: &Map| map.uv.as_ref().and_then(|name| mesh.uvs.iter().position(|l| l.name == *name)).unwrap_or(0);
        let key = (at, material.maps.values().map(layer).collect::<Vec<_>>());
        let next = self.list.len();
        *self.places.entry(key).or_insert_with_key(|key| {
            self.list.push(key.clone());
            next
        })
    }
}

fn write_mesh(mesh: &Mesh, slots: &[Option<usize>], split: Split<'_>, buffers: &mut Buffers) -> Value {
    let normals = mesh.shown_normals();
    // The vertices of each slot: corners that agree in all they hold are one.
    let mut parts: BTreeMap<u32, (Vec<usize>, Vec<u32>)> = BTreeMap::new();
    let mut known: HashMap<(u32, Vec<u32>), u32> = HashMap::new();
    let bits = |v: f64| (v as f32 + 0.0).to_bits();
    for (f, face) in mesh.faces().enumerate() {
        let slot = mesh.slot(f);
        let (corners, triangles) = parts.entry(slot).or_default();
        let mut place = |corner: usize| {
            let mut key = vec![mesh.corners.get(corner).copied().unwrap_or(0)];
            key.extend(normals.get(corner).into_iter().flatten().map(|v| bits(*v)));
            key.extend(mesh.uvs.iter().filter_map(|l| l.coords.get(corner)).flatten().map(|v| bits(*v)));
            key.extend(mesh.colors.iter().take(1).filter_map(|l| l.colors.get(corner)).flatten().map(|v| bits(*v)));
            let next = corners.len() as u32;
            *known.entry((slot, key)).or_insert_with(|| {
                corners.push(corner);
                next
            })
        };
        for triangle in split_face(mesh, &face, split) {
            triangles.extend(triangle.map(|k| place(face.start + k)));
        }
    }
    let mut primitives = Vec::new();
    for (slot, (corners, triangles)) in &parts {
        let pick = |values: &[[f64; 3]]| -> Vec<[f32; 3]> { corners.iter().filter_map(|&c| values.get(c)).map(|v| v.map(|x| x as f32)).collect() };
        let points: Vec<[f32; 3]> =
            corners.iter().filter_map(|&c| mesh.points.get(*mesh.corners.get(c)? as usize)).map(|p| p.map(|x| x as f32)).collect();
        let mut attributes = Fields::new();
        attributes.insert("POSITION".into(), json!(buffers.reals(&points, true)));
        attributes.insert("NORMAL".into(), json!(buffers.reals(&pick(&normals), false)));
        for (i, l) in mesh.uvs.iter().enumerate() {
            // V runs down here.
            let coords: Vec<[f32; 2]> = corners.iter().filter_map(|&c| l.coords.get(c)).map(|[u, v]| [*u as f32, (1.0 - v) as f32]).collect();
            attributes.insert(format!("TEXCOORD_{i}"), json!(buffers.reals(&coords, false)));
        }
        if let Some(l) = mesh.colors.first() {
            let colors: Vec<[f32; 4]> = corners.iter().filter_map(|&c| l.colors.get(c)).map(|c| c.map(|v| v.clamp(0.0, 1.0) as f32)).collect();
            attributes.insert("COLOR_0".into(), json!(buffers.reals(&colors, false)));
        }
        let view = buffers.view(&triangles.iter().flat_map(|i| i.to_le_bytes()).collect::<Vec<_>>());
        buffers.aim(view, INDICES);
        let indices = buffers.accessor(json!({"bufferView": view, "componentType": UINT, "count": triangles.len(), "type": "SCALAR"}));
        let mut part = json!({"attributes": attributes, "indices": indices});
        if let Some(material) = slots.get(*slot as usize).copied().flatten() {
            part["material"] = json!(material);
        }
        if !mesh.keys.is_empty() {
            let mut at_point: HashMap<u32, Vec<u32>> = HashMap::new();
            for (vertex, &corner) in corners.iter().enumerate() {
                at_point.entry(mesh.corners.get(corner).copied().unwrap_or(0)).or_default().push(vertex as u32);
            }
            let targets: Vec<Value> = mesh
                .keys
                .iter()
                .map(|key| {
                    let mut moved: Vec<(u32, [f32; 3])> =
                        key.offsets.iter().flat_map(|(p, o)| at_point.get(p).into_iter().flatten().map(|v| (*v, o.map(|x| x as f32)))).collect();
                    moved.sort_by_key(|m| m.0);
                    json!({"POSITION": buffers.moved(corners.len(), &moved)})
                })
                .collect();
            part["targets"] = json!(targets);
        }
        primitives.push(part);
    }
    let mut out = json!({"name": mesh.name, "primitives": primitives});
    if !mesh.keys.is_empty() {
        out["weights"] = json!(mesh.keys.iter().map(|k| k.weight).collect::<Vec<_>>());
        out["extras"] = json!({"targetNames": mesh.keys.iter().map(|k| k.name.as_str()).collect::<Vec<_>>()});
    }
    out
}

/// A face's triangles, as places among its corners.
pub(crate) fn split_face(mesh: &Mesh, face: &std::ops::Range<usize>, split: Split<'_>) -> Vec<[usize; 3]> {
    let count = face.len();
    if count > 3 {
        let points: Vec<[f64; 3]> = mesh.face_points(face.clone()).collect();
        if let Some(triangles) = split(&points) {
            return triangles.into_iter().filter(|t| t.iter().all(|&k| k < count)).collect();
        }
    }
    (2..count).map(|k| [0, k - 1, k]).collect()
}

/// `layers` has the place of the UV layer each of the material's maps uses.
fn write_material(m: &Material, layers: &[usize], textures: &[Option<usize>], used: &mut Vec<&'static str>, notes: &mut Vec<String>) -> Value {
    let layers: BTreeMap<Channel, usize> = m.maps.keys().copied().zip(layers.iter().copied()).collect();
    let mut shown = |channel: Channel| -> Option<Value> {
        let map = m.maps.get(&channel)?;
        let index = textures.get(map.texture).copied().flatten()?;
        let mut fields = json!({"index": index, "texCoord": layers.get(&channel).copied().unwrap_or(0)});
        if !map.is_plain() {
            // V runs down here, and a turn is one from V up towards U.
            let there = map.frame().flipped();
            fields["extensions"] = json!({"KHR_texture_transform": {
                "offset": there.offset, "rotation": -there.turn, "scale": there.scale,
            }});
            used.push("KHR_texture_transform");
        }
        Some(fields)
    };
    let mut pbr = Fields::new();
    let color = shown(Channel::Color);
    let [r, g, b] = if color.is_some() { [1.0; 3] } else { m.color };
    pbr.insert("baseColorFactor".into(), json!([r, g, b, m.opacity]));
    pbr.extend(color.map(|t| ("baseColorTexture".to_string(), t)));
    // Green is how rough and blue how metallic, in one image.
    let (metal, rough) = (m.maps.get(&Channel::Metallic), m.maps.get(&Channel::Roughness));
    let packed = match (metal, rough) {
        (None, None) => false,
        (metal, rough) => {
            let one = metal.is_none_or(|t| t.pick == Pick::Blue && !t.invert) && rough.is_none_or(|t| t.pick == Pick::Green && !t.invert);
            let same = metal.zip(rough).is_none_or(|(a, b)| a.texture == b.texture);
            if !(one && same) {
                notes.push(format!(
                    "the metallic and roughness images of \"{}\" are left out: glTF takes both from one image (green roughness, blue metallic)",
                    m.name
                ));
            }
            one && same
        }
    };
    let image = if packed { shown(if rough.is_some() { Channel::Roughness } else { Channel::Metallic }) } else { None };
    let factor = |own: f64, map: Option<&Map>| if image.is_some() && map.is_some() { 1.0 } else { own };
    pbr.insert("metallicFactor".into(), json!(factor(m.metallic, metal)));
    pbr.insert("roughnessFactor".into(), json!(factor(m.roughness, rough)));
    pbr.extend(image.map(|t| ("metallicRoughnessTexture".to_string(), t)));
    let mut out = json!({"name": m.name, "pbrMetallicRoughness": pbr});
    if let Some(mut t) = shown(Channel::Normal) {
        t["scale"] = json!(m.maps.get(&Channel::Normal).map_or(1.0, |t| t.strength));
        out["normalTexture"] = t;
    }
    if let Some(t) = shown(Channel::Occlusion) {
        out["occlusionTexture"] = t;
    }
    let mut light = m.emission;
    if let Some(t) = shown(Channel::Emission) {
        out["emissiveTexture"] = t;
        if light == [0.0; 3] {
            light = [1.0; 3];
        }
    }
    let strength = light.iter().copied().fold(0.0, f64::max);
    let mut extensions = Fields::new();
    if strength > 0.0 {
        let over = strength.max(1.0);
        out["emissiveFactor"] = json!(light.map(|v| v / over));
        if strength > 1.0 {
            extensions.insert("KHR_materials_emissive_strength".into(), json!({"emissiveStrength": strength}));
            used.push("KHR_materials_emissive_strength");
        }
    }
    if m.transmission > 0.0 {
        extensions.insert("KHR_materials_transmission".into(), json!({"transmissionFactor": m.transmission}));
        used.push("KHR_materials_transmission");
    }
    if m.ior != 1.5 && m.ior >= 1.0 {
        extensions.insert("KHR_materials_ior".into(), json!({"ior": m.ior}));
        used.push("KHR_materials_ior");
    }
    if !extensions.is_empty() {
        out["extensions"] = json!(extensions);
    }
    // Its opacity is the alpha of its colour image.
    let clear = m.maps.get(&Channel::Opacity);
    let kept = clear.zip(m.maps.get(&Channel::Color)).is_some_and(|(a, color)| *a == Map { pick: Pick::Alpha, ..color.clone() });
    if clear.is_some() && !kept {
        notes.push(format!("the opacity image of \"{}\" is left out: glTF takes it from the alpha of the colour image", m.name));
    }
    if m.opacity < 1.0 || kept {
        out["alphaMode"] = json!("BLEND");
    }
    out
}

/// A colour as OBJ's material library and other plain formats show it.
pub(crate) fn shown_color(c: [f64; 3]) -> [f64; 3] {
    c.map(|v| srgb::encode(v.clamp(0.0, 1.0)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::sample;

    fn document(bytes: &[u8]) -> (Value, Vec<u8>) {
        let size = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        assert_eq!((&bytes[..4], size(4), size(8)), (&b"glTF"[..], 2, bytes.len()));
        let json = 20 + size(12);
        (serde_json::from_slice(&bytes[20..json]).unwrap(), bytes[json + 8..].to_vec())
    }

    /// The box is two primitives of six triangles, its keys sparse targets that move the three
    /// vertices at their point.
    #[test]
    fn a_scene_is_written_with_its_materials_images_and_shape_keys() {
        let (bytes, notes) = write(&sample(), &|_| None, Up::Y).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        let (doc, bin) = document(&bytes);
        assert_eq!(doc["buffers"][0]["byteLength"].as_u64().unwrap() as usize, bin.len());
        assert_eq!((doc["nodes"].as_array().unwrap().len(), doc["scenes"][0]["nodes"].clone()), (4, json!([0, 2])));
        let cube = &doc["meshes"][0];
        assert_eq!(cube["extras"]["targetNames"], json!(["Smile", "Blink"]));
        assert_eq!(cube["weights"], json!([0.25, 0.0]));
        let mut moved = 0;
        for part in cube["primitives"].as_array().unwrap() {
            let accessor = |v: &Value| doc["accessors"][v.as_u64().unwrap() as usize].clone();
            assert_eq!(accessor(&part["indices"])["count"], 18);
            // Four vertices a face: each corner has its own normal and coordinates.
            assert_eq!(accessor(&part["attributes"]["POSITION"])["count"], 12);
            assert!(part["attributes"]["TEXCOORD_1"].is_u64() && part["attributes"]["COLOR_0"].is_u64());
            let target = accessor(&part["targets"][0]["POSITION"]);
            if target["min"] != target["max"] {
                moved += target["sparse"]["count"].as_u64().unwrap();
            }
        }
        assert_eq!(moved, 3);
        // Every accessor names its data, those of keys that move nothing in a primitive too.
        assert!(doc["accessors"].as_array().unwrap().iter().all(|a| a["bufferView"].is_u64() || a["sparse"].is_object()));
        let red = &doc["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"]["extensions"]["KHR_texture_transform"];
        // V' = 4 v + 0.5 upwards is 4 v - 3.5 downwards.
        assert_eq!((red["scale"].clone(), red["offset"].clone()), (json!([2.0, 4.0]), json!([0.25, -3.5])));
        assert_eq!(doc["materials"][2]["alphaMode"], "BLEND");
        assert_eq!(doc["materials"][2]["emissiveFactor"], json!([0.0, 1.0, 0.5]));
        assert_eq!(doc["images"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn faces_are_split_as_asked_and_an_empty_scene_is_refused() {
        let count = |split: Split<'_>| {
            let doc = document(&write(&sample(), split, Up::Y).unwrap().0).0;
            doc["accessors"].as_array().unwrap().iter().filter(|a| a["type"] == "SCALAR").map(|a| a["count"].as_u64().unwrap()).sum::<u64>()
        };
        // 12 triangles of the box, 3 + 5 of the pyramid; one for each square when asked so.
        assert_eq!(count(&|_| None), 60);
        assert_eq!(count(&|p| (p.len() == 4).then(|| vec![[0, 1, 2]])), 42);
        let mut empty = sample();
        empty.nodes.iter_mut().for_each(|n| n.mesh = None);
        assert!(write(&empty, &|_| None, Up::Y).is_err());
    }

    /// A material whose image lies on a layer that two meshes have at different places.
    #[test]
    fn an_image_lies_on_the_layer_it_names_in_each_mesh() {
        let mut scene = sample();
        scene.materials[0].maps.get_mut(&Channel::Color).unwrap().uv = Some("Lightmap".into());
        let mut other = scene.meshes[0].clone();
        other.uvs.reverse();
        scene.meshes.push(other);
        scene.nodes.push(crate::Node { mesh: Some(2), slots: vec![Some(0), Some(1)], ..crate::Node::new("Other") });
        let (bytes, notes) = write(&scene, &|_| None, Up::Y).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        let doc = document(&bytes).0;
        let layer = |mesh: usize| {
            let material = doc["meshes"][mesh]["primitives"][0]["material"].as_u64().unwrap() as usize;
            let material = &doc["materials"][material];
            (material["name"].clone(), material["pbrMetallicRoughness"]["baseColorTexture"]["texCoord"].clone())
        };
        assert_eq!((layer(0), layer(2)), ((json!("Red"), json!(1)), (json!("Red"), json!(0))));
        assert_eq!(doc["materials"].as_array().unwrap().len(), 4, "the others are written once");
    }

    #[test]
    fn an_opacity_image_is_the_colour_images_alpha_or_said_to_be_lost() {
        let mut scene = sample();
        let alpha = Map { pick: Pick::Alpha, ..scene.materials[0].maps[&Channel::Color].clone() };
        scene.materials[0].maps.insert(Channel::Opacity, alpha.clone());
        scene.materials[1].maps.insert(Channel::Opacity, alpha);
        let (bytes, notes) = write(&scene, &|_| None, Up::Y).unwrap();
        assert!(notes.len() == 1 && notes[0].contains("the opacity image of \"Steel\" is left out"), "{notes:?}");
        let doc = document(&bytes).0;
        assert_eq!([0, 1].map(|m| doc["materials"][m]["alphaMode"].clone()), [json!("BLEND"), Value::Null]);
    }

    /// A hidden object hides what is below it here, so one that hides its own mesh only has the mesh
    /// on an object of its own.
    #[test]
    fn hidden_objects_and_empty_meshes_are_written_as_the_format_has_them() {
        let (mut scene, seen) = crate::tests::hiding();
        scene.meshes.push(Mesh::default());
        scene.nodes.push(crate::Node { mesh: Some(1), ..crate::Node::new("Empty") });
        let doc = document(&write(&scene, &|_| None, Up::Y).unwrap().0).0;
        assert_eq!(doc["meshes"].as_array().unwrap().len(), 1);
        let nodes = doc["nodes"].as_array().unwrap();
        let above = |at: usize| nodes.iter().position(|n| n["children"].as_array().is_some_and(|c| c.contains(&json!(at))));
        let shown = |at: usize| std::iter::successors(Some(at), |at| above(*at)).all(|at| nodes[at]["extensions"].is_null());
        for (name, seen) in seen {
            let at = nodes.iter().position(|n| n["name"] == name && n["mesh"].is_u64()).unwrap();
            assert_eq!(shown(at), seen, "{name}");
        }
        assert_eq!(nodes.len(), scene.nodes.len() + 2, "Undrawn and Filed have objects below them");
    }
}
