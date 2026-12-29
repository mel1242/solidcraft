//! A glTF file as a [`Scene`], with what a design has no place for: shape keys, texture coordinates
//! and images. [`crate::gltf_in`], which makes an import of such a file, reads its container,
//! buffers and triangles for both.

use std::collections::HashMap;

use ::gltf::accessor::Dimensions;
use ::gltf::mesh::Mode;
use ::gltf::{Document, Primitive, Semantic};
use cad_geom::uv_frame::UvFrame;
use cad_values::Vec3;
use serde_json::Value;
use solidcraft_scene_files::frame::Frame;
use solidcraft_scene_files::scene::{Room, Weighed, image_extension};
use solidcraft_scene_files::{Channel, ColorLayer, Map, Material, Mesh, Node, Pick, Scene, ShapeKey, Texture, UvLayer, limits};

use crate::gltf_in::{Buffers, Triangles, clean_name, node_matrix, parse_document, scene_roots, split, triangle_face_normal, triangles};
use crate::{IoError, Loader, Result};

/// A mesh's place in the scene, with the material of each of its slots.
type Placed = (usize, Vec<Option<usize>>);

struct Reader<'d, 'a, 'l> {
    doc: &'d Document,
    /// The whole document, for the looks and the extensions.
    json: Value,
    buffers: Buffers<'a, 'l>,
    scene: Scene,
    room: Room,
    weighed: Weighed,
    /// The meshes and images read, by their places in the file.
    meshes: HashMap<usize, Option<Placed>>,
    images: HashMap<usize, usize>,
    /// The bytes images may still take.
    image_bytes: usize,
}

/// Reads a `.glb` or `.gltf` file; `load` finds the files it names beside it.
///
/// # Errors
/// It is no glTF 2.0 file, shows no triangle mesh, or is over the size limits.
pub(super) fn read(bytes: &[u8], load: Loader<'_>) -> Result<Scene> {
    let (json, blob) = split(bytes)?;
    let doc = parse_document(json)?;
    let mut r = Reader {
        doc: &doc,
        json: serde_json::from_slice(json).unwrap_or_default(),
        buffers: Buffers::new(blob, load),
        scene: Scene::default(),
        room: Room::default(),
        weighed: Weighed::default(),
        meshes: HashMap::new(),
        images: HashMap::new(),
        image_bytes: limits::MAX_BYTES,
    };
    if r.json.is_null() {
        r.note("a number in the glTF file is too large to read, so its materials and images are left out".into());
    }
    r.scene.name = doc.default_scene().or_else(|| doc.scenes().next()).and_then(|s| s.name().map(clean_name)).unwrap_or_default();
    // In the order of the file, by whose numbers the meshes name them.
    for at in 0..doc.materials().len() {
        let material = r.material(at)?;
        r.scene.materials.push(material);
    }
    r.nodes()?;
    if doc.skins().len() > 0 || doc.animations().len() > 0 {
        r.note("skins and animations are not read: meshes are in their rest pose".into());
    }
    if r.scene.meshes.is_empty() {
        let why = r.scene.notes.first().map(|n| format!(": {n}")).unwrap_or_default();
        return Err(IoError::Invalid(format!("glTF has no triangle meshes{why}")));
    }
    let scene = r.scene.in_frame(&Frame::Y_UP.to_scene())?;
    scene.check()?;
    Ok(scene)
}

/// A number of the document that is there and finite, else `default`.
fn number(value: &Value, default: f64) -> f64 {
    value.as_f64().filter(|v| v.is_finite()).unwrap_or(default)
}

fn numbers<const N: usize>(value: &Value, default: [f64; N]) -> [f64; N] {
    let mut out = default;
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = number(&value[i], *slot);
    }
    out
}

fn place(value: &Value) -> Option<usize> {
    usize::try_from(value.as_u64()?).ok()
}

/// The name of a mesh's texture coordinates `at`: the format only numbers them.
fn layer_name(at: usize) -> String {
    if at == 0 { "UVMap".into() } else { format!("UVMap{}", at + 1) }
}

/// What one primitive of a mesh holds, by its vertices.
struct Part {
    points: Vec<[f64; 3]>,
    tris: Vec<[u32; 3]>,
    normals: Option<Vec<[f64; 3]>>,
    uvs: Vec<Vec<[f64; 2]>>,
    colors: Option<Vec<[f64; 4]>>,
    /// How far each shape key moves each vertex; empty for one that moves none here.
    keys: Vec<Vec<[f64; 3]>>,
    material: Option<usize>,
}

impl Reader<'_, '_, '_> {
    fn note(&mut self, text: String) {
        if !self.scene.notes.contains(&text) {
            self.scene.notes.push(text);
        }
    }

    /// What the document says of item `at` of a list, which is read once.
    fn taken(&mut self, list: &str, at: usize) -> Value {
        self.json.get_mut(list).and_then(|l| l.get_mut(at)).map(Value::take).unwrap_or_default()
    }

    /// The nodes of the scene shown, each after its parent.
    fn nodes(&mut self) -> Result<()> {
        let mut waiting: Vec<(usize, Option<usize>)> = scene_roots(self.doc).into_iter().rev().map(|root| (root, None)).collect();
        let mut seen = vec![false; self.doc.nodes().len()];
        while let Some((at, parent)) = waiting.pop() {
            let Some(from) = self.doc.nodes().nth(at) else { continue };
            // The format's nodes make a tree; a file whose don't is read once round.
            match seen.get_mut(at) {
                Some(seen) if !*seen => *seen = true,
                _ => continue,
            }
            let name = from.name().or_else(|| from.mesh().and_then(|m| m.name())).map(clean_name).filter(|n| !n.is_empty());
            let mut node = Node { parent, local: node_matrix(&from), ..Node::new(name.unwrap_or_else(|| "Object".into())) };
            node.visible = self.json["nodes"][at]["extensions"]["KHR_node_visibility"]["visible"] != Value::Bool(false);
            if let Some(mesh) = from.mesh()
                && let Some((mesh, slots)) = self.mesh(&mesh, &node.name)?
            {
                let weights: Vec<f64> = from.weights().unwrap_or_default().iter().map(|w| f64::from(*w)).collect();
                node.mesh = Some(self.weighed.place(&mut self.scene.meshes, &mut self.room, mesh, &weights)?);
                node.slots = slots;
            }
            let next = Some(self.scene.nodes.len());
            self.scene.nodes.push(node);
            let from = waiting.len();
            waiting.extend(self.doc.nodes().nth(at).into_iter().flat_map(|n| n.children().map(|c| c.index()).collect::<Vec<_>>()).map(|c| (c, next)));
            waiting.get_mut(from..).unwrap_or_default().reverse();
        }
        Ok(())
    }

    /// The mesh with all its primitives, read once; `None` when none of them has a triangle.
    fn mesh(&mut self, from: &::gltf::Mesh<'_>, user: &str) -> Result<Option<Placed>> {
        if let Some(done) = self.meshes.get(&from.index()) {
            return Ok(done.clone());
        }
        let name = from.name().map(clean_name).filter(|n| !n.is_empty()).unwrap_or_else(|| user.to_string());
        let mut parts = Vec::new();
        for (k, primitive) in from.primitives().enumerate() {
            if !matches!(primitive.mode(), Mode::Triangles | Mode::TriangleStrip | Mode::TriangleFan) {
                self.note("points and lines are not read, only triangles".into());
                continue;
            }
            match self.part(&primitive)? {
                Ok(part) if part.tris.is_empty() => {}
                Ok(part) => parts.push(part),
                Err(why) => self.note(format!("part {k} of the mesh \"{name}\" is left out: {why}")),
            }
        }
        let placed = if parts.is_empty() {
            None
        } else {
            let names = from.extras().as_ref().and_then(|e| serde_json::from_str::<Value>(e.get()).ok()).unwrap_or_default();
            let weights: Vec<f64> = from.weights().unwrap_or_default().iter().map(|w| f64::from(*w)).collect();
            let (mesh, slots) = self.joined(name, parts, &names["targetNames"], &weights)?;
            self.scene.meshes.push(mesh);
            Some((self.scene.meshes.len() - 1, slots))
        };
        self.meshes.insert(from.index(), placed.clone());
        Ok(placed)
    }

    /// What a primitive holds, or why it can't be read. An error is one of the whole file.
    fn part(&mut self, primitive: &Primitive<'_>) -> Result<std::result::Result<Part, String>> {
        let Some(positions) = primitive.get(&Semantic::Positions) else { return Ok(Err("it has no positions".into())) };
        let count = positions.count();
        // Room for all of it, by what its accessors say, before any of it is read.
        let corners = primitive.indices().map_or(count, |i| i.count());
        self.room.take_shape(count, if primitive.mode() == Mode::Triangles { corners } else { corners.saturating_mul(3) })?;
        for _ in primitive.morph_targets() {
            self.room.take_key(count)?;
        }
        Ok(self.vertices(primitive, &positions))
    }

    fn vertices(&mut self, primitive: &Primitive<'_>, positions: &::gltf::Accessor<'_>) -> std::result::Result<Part, String> {
        let count = positions.count();
        let buffers = &mut self.buffers;
        let mut read = |accessor: &::gltf::Accessor<'_>, dims: Dimensions| {
            if accessor.count() != count {
                return Err(format!("accessor {} is for another number of vertices", accessor.index()));
            }
            buffers.accessor(accessor, dims)
        };
        fn grouped<const N: usize>(values: &[f64]) -> Vec<[f64; N]> {
            values.as_chunks::<N>().0.to_vec()
        }
        let points = grouped(&read(positions, Dimensions::Vec3)?);
        let normals = primitive.get(&Semantic::Normals).map(|a| read(&a, Dimensions::Vec3)).transpose()?;
        let mut uvs = Vec::new();
        while let Some(layer) = primitive.get(&Semantic::TexCoords(uvs.len() as u32)) {
            // V runs down in the file.
            uvs.push(read(&layer, Dimensions::Vec2)?.as_chunks::<2>().0.iter().map(|&[u, v]| [u, 1.0 - v]).collect());
        }
        let colors = match primitive.get(&Semantic::Colors(0)) {
            Some(a) if a.dimensions() == Dimensions::Vec3 => {
                Some(read(&a, Dimensions::Vec3)?.as_chunks::<3>().0.iter().map(|&[r, g, b]| [r, g, b, 1.0]).collect())
            }
            Some(a) => Some(grouped(&read(&a, Dimensions::Vec4)?)),
            None => None,
        };
        let mut keys = Vec::new();
        for target in primitive.morph_targets() {
            keys.push(target.positions().map(|a| read(&a, Dimensions::Vec3)).transpose()?.map(|v| grouped(&v)).unwrap_or_default());
        }
        let Triangles { tris, degenerate, stray_indices } = triangles(&mut self.buffers, primitive, count)?;
        if degenerate + stray_indices > 0 {
            self.note("triangles with a repeated corner, and indices after the last whole triangle, are left out".into());
        }
        let normals = normals.map(|n| grouped(&n));
        Ok(Part { points, tris, normals, uvs, colors, keys, material: primitive.material().index() })
    }

    /// One mesh of its primitives, a slot for each of their materials. `names` and `weights` are
    /// its shape keys'.
    fn joined(&mut self, name: String, parts: Vec<Part>, names: &Value, weights: &[f64]) -> Result<(Mesh, Vec<Option<usize>>)> {
        let count = |of: fn(&Part) -> usize| parts.iter().map(of).max().unwrap_or(0);
        let (layers, keys) = (count(|p| p.uvs.len()), count(|p| p.keys.len()));
        let corners: usize = parts.iter().map(|p| p.tris.len() * 3).sum();
        let colored = parts.iter().any(|p| p.colors.is_some());
        // A layer of one primitive covers the others too.
        self.room.take_layer(corners.saturating_mul(layers + usize::from(colored)))?;
        let mut mesh = Mesh { name, starts: vec![0], ..Default::default() };
        mesh.uvs = (0..layers).map(|at| UvLayer { name: layer_name(at), coords: Vec::with_capacity(corners) }).collect();
        mesh.keys = (0..keys)
            .map(|at| {
                let name = names[at].as_str().map(clean_name).filter(|n| !n.is_empty()).unwrap_or_else(|| format!("Key {}", at + 1));
                ShapeKey { name, offsets: Vec::new(), weight: weights.get(at).copied().unwrap_or(0.0) }
            })
            .collect();
        let shaded = parts.iter().any(|p| p.normals.is_some());
        let (mut slots, mut colors): (Vec<Option<usize>>, Vec<[f64; 4]>) = (Vec::new(), Vec::new());
        for part in parts {
            let from = mesh.points.len() as u32;
            let slot = slots.iter().position(|s| *s == part.material).unwrap_or_else(|| {
                slots.push(part.material);
                slots.len() - 1
            });
            let positions: Vec<Vec3> =
                if shaded && part.normals.is_none() { part.points.iter().map(|&[x, y, z]| Vec3::new(x, y, z)).collect() } else { Vec::new() };
            for triangle in &part.tris {
                mesh.corners.extend(triangle.map(|v| from + v));
                mesh.starts.push(mesh.corners.len() as u32);
                mesh.face_slots.push(slot as u32);
                // Without normals of its own a primitive is flat.
                mesh.smooth.push(part.normals.is_some());
                if !positions.is_empty() {
                    let n = triangle_face_normal(&positions, *triangle);
                    mesh.normals.extend([[n.x, n.y, n.z]; 3]);
                }
            }
            let vertices = || part.tris.iter().flatten().map(|v| *v as usize);
            if let Some(normals) = &part.normals {
                mesh.normals.extend(vertices().map(|v| cad_geom::vector::unit_or_z(normals.get(v).copied().unwrap_or_default())));
            }
            for (at, layer) in mesh.uvs.iter_mut().enumerate() {
                let coords = part.uvs.get(at);
                layer.coords.extend(vertices().map(|v| coords.and_then(|c| c.get(v)).copied().unwrap_or_default()));
            }
            if colored {
                colors.extend(vertices().map(|v| part.colors.as_ref().and_then(|c| c.get(v)).copied().unwrap_or([1.0; 4])));
            }
            for (key, moves) in mesh.keys.iter_mut().zip(&part.keys) {
                key.offsets.extend(moves.iter().enumerate().filter(|(_, d)| **d != [0.0; 3]).map(|(v, d)| (from + v as u32, *d)));
            }
            mesh.points.extend(part.points);
        }
        if colored {
            mesh.colors.push(ColorLayer { name: "Color".into(), colors });
        }
        if slots.len() < 2 {
            mesh.face_slots.clear();
        }
        Ok((mesh.welded(), slots))
    }

    fn material(&mut self, at: usize) -> Result<Material> {
        let m = self.taken("materials", at);
        let (pbr, more) = (&m["pbrMetallicRoughness"], &m["extensions"]);
        let mut out = Material::new(m["name"].as_str().map(clean_name).filter(|n| !n.is_empty()).unwrap_or_else(|| "Material".into()));
        let [r, g, b, a] = numbers(&pbr["baseColorFactor"], [1.0; 4]).map(|v| v.clamp(0.0, 1.0));
        out.color = [r, g, b];
        let (blend, mask) = (m["alphaMode"] == "BLEND", m["alphaMode"] == "MASK");
        out.opacity = if blend { a } else { 1.0 };
        out.metallic = number(&pbr["metallicFactor"], 1.0).clamp(0.0, 1.0);
        out.roughness = number(&pbr["roughnessFactor"], 1.0).clamp(0.0, 1.0);
        out.ior = number(&more["KHR_materials_ior"]["ior"], 1.5).max(1.0);
        out.transmission = number(&more["KHR_materials_transmission"]["transmissionFactor"], 0.0).clamp(0.0, 1.0);
        let strength = number(&more["KHR_materials_emissive_strength"]["emissiveStrength"], 1.0).max(0.0);
        out.emission = numbers(&m["emissiveFactor"], [0.0; 3]).map(|v| v.max(0.0) * strength);
        let mut tinted = false;
        if let Some(map) = self.map(&pbr["baseColorTexture"])? {
            tinted |= out.color != [1.0; 3];
            if blend || mask {
                out.maps.insert(Channel::Opacity, Map { pick: Pick::Alpha, ..map.clone() });
            }
            out.maps.insert(Channel::Color, map);
        }
        if let Some(map) = self.map(&pbr["metallicRoughnessTexture"])? {
            // Each number times what the image says: one that is 0 needs no image.
            for (channel, pick, share) in [(Channel::Metallic, Pick::Blue, out.metallic), (Channel::Roughness, Pick::Green, out.roughness)] {
                tinted |= share != 0.0 && share != 1.0;
                if share > 0.0 {
                    out.maps.insert(channel, Map { pick, ..map.clone() });
                }
            }
        }
        if let Some(map) = self.map(&m["normalTexture"])? {
            out.maps.insert(Channel::Normal, Map { strength: number(&m["normalTexture"]["scale"], 1.0), ..map });
        }
        if let Some(map) = self.map(&m["occlusionTexture"])? {
            out.maps.insert(Channel::Occlusion, Map { pick: Pick::Red, ..map });
        }
        if let Some(map) = self.map(&m["emissiveTexture"])? {
            out.maps.insert(Channel::Emission, map);
        }
        if tinted {
            self.note(format!("\"{}\" changes its images by a colour or a number, which is left out", out.name));
        }
        Ok(out)
    }

    /// An image put on a material, by what the material says of it.
    fn map(&mut self, info: &Value) -> Result<Option<Map>> {
        let Some(texture) = place(&info["index"]) else { return Ok(None) };
        let texture = &self.json["textures"][texture];
        let source = place(&texture["source"]).or_else(|| place(&texture["extensions"]["EXT_texture_webp"]["source"]));
        let Some(image) = source.filter(|at| *at < self.doc.images().len()) else {
            self.note("an image of a kind that is not read is left out".into());
            return Ok(None);
        };
        let mut map = Map::new(self.image(image)?);
        let moved = &info["extensions"]["KHR_texture_transform"];
        map.uv = place(&moved["texCoord"]).or_else(|| place(&info["texCoord"])).filter(|at| *at > 0).map(layer_name);
        if moved.is_object() {
            // V runs down in the file, and a turn is one from V up towards U.
            let there = UvFrame {
                scale: numbers(&moved["scale"], [1.0; 2]),
                turn: -number(&moved["rotation"], 0.0),
                offset: numbers(&moved["offset"], [0.0; 2]),
            };
            map.place(Some(there.flipped()).filter(UvFrame::is_finite).unwrap_or(UvFrame::IDENTITY));
        }
        Ok(Some(map))
    }

    /// The texture of the file's image `at`, without its bytes when they can't be found.
    fn image(&mut self, at: usize) -> Result<usize> {
        if let Some(done) = self.images.get(&at) {
            return Ok(*done);
        }
        let image = self.taken("images", at);
        let uri = image["uri"].as_str();
        let view = place(&image["bufferView"]).and_then(|v| self.doc.views().nth(v));
        let too_large = || IoError::Invalid("the images of the glTF file are too large".into());
        let bytes = match (uri, view) {
            (Some(uri), _) => self.buffers.file(uri),
            (None, Some(view)) if view.length() > self.image_bytes => return Err(too_large()),
            (None, Some(view)) => self.buffers.view(&view).map(<[u8]>::to_vec),
            (None, None) => Err("it names no data".into()),
        };
        let path = uri.filter(|uri| !uri.starts_with("data:")).unwrap_or_default();
        let file = path.rsplit(['/', '\\']).next().unwrap_or_default();
        let name = image["name"].as_str().map(clean_name).filter(|n| !n.is_empty());
        let name =
            name.or_else(|| file.rsplit_once('.').map(|(stem, _)| clean_name(stem))).filter(|n| !n.is_empty()).unwrap_or_else(|| "Image".into());
        let bytes = bytes.unwrap_or_else(|why| {
            self.note(format!("the image \"{name}\" was not found: {why}"));
            Vec::new()
        });
        self.image_bytes = self.image_bytes.checked_sub(bytes.len()).ok_or_else(too_large)?;
        let file = if file.contains('.') { file.to_string() } else { format!("{name}{}", image_extension(&bytes)) };
        self.scene.textures.push(Texture { name, file, bytes: bytes.into() });
        self.images.insert(at, self.scene.textures.len() - 1);
        Ok(self.scene.textures.len() - 1)
    }
}
