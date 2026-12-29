//! A [`Scene`] as a binary FBX 7.4 file, in metres with Y up.
//!
//! Metres (a unit scale of 100 cm) give every object the scale 1 in Unity and Blender alike.
//! Material numbers are written the way Blender's own files have them, which is what importers
//! without a PBR standard for FBX look for.

use std::collections::{BTreeMap, HashMap};

use cad_geom::affine;
use cad_geom::trs::{matrix_turns_xyz, quaternion_matrix};
use solidcraft_color::srgb;

use super::tree::{self, CREATED, Element, FILE_ID, Value};
use crate::scene::{Names, file_name};
use crate::{Channel, Map, Material, Mesh, Pick, Result, Scene, Texture};

/// Ids stay above 32 bits so that every reader takes them for ids.
const FIRST_ID: i64 = 1 << 33;
/// FBX's clock: ticks in a second.
const SECOND: i64 = 46_186_158_000;

fn el(name: &str, values: Vec<Value>) -> Element {
    Element::new(name, values)
}

fn one(name: &str, value: impl Into<Value>) -> Element {
    el(name, vec![value.into()])
}

/// A setting of `Properties70`.
fn p(name: &str, kind: &str, label: &str, flags: &str, values: impl IntoIterator<Item = Value>) -> Element {
    el("P", [name, kind, label, flags].into_iter().map(Value::from).chain(values).collect())
}

fn number(name: &str, value: f64) -> Element {
    p(name, "Number", "", "A", [value.into()])
}

fn int(name: &str, value: i64) -> Element {
    p(name, "int", "Integer", "", [value.into()])
}

fn color(name: &str, c: [f64; 3]) -> Element {
    p(name, "Color", "", "A", c.map(Value::from))
}

fn vector(name: &str, kind: &str, v: [f64; 3]) -> Element {
    p(name, kind, "", "A", v.map(Value::from))
}

fn settings(list: Vec<Element>) -> Element {
    el("Properties70", vec![]).with(list)
}

/// The objects being written, and the links between them.
#[derive(Default)]
struct Objects {
    list: Vec<Element>,
    links: Vec<Element>,
    counts: BTreeMap<&'static str, i64>,
}

impl Objects {
    fn add(&mut self, class: &'static str, label: &str, name: &str, kind: &str, children: Vec<Element>) -> i64 {
        let id = FIRST_ID + self.list.len() as i64;
        let title = Value::Text(format!("{name}\0\u{1}{label}").into_bytes());
        self.list.push(el(class, vec![Value::Long(id), title, kind.into()]).with(children));
        *self.counts.entry(class).or_default() += 1;
        id
    }

    /// Puts `child` below `parent` (0: the scene), driving its setting `drives` when one is given.
    fn link(&mut self, child: i64, parent: i64, drives: Option<&str>) {
        let kind = if drives.is_some() { "OP" } else { "OO" };
        let ends = vec![kind.into(), Value::Long(child), Value::Long(parent)];
        self.links.push(el("C", ends.into_iter().chain(drives.map(Value::from)).collect()));
    }
}

/// Writes the scene, its images inside the file, and gives what the file could not hold.
///
/// # Errors
/// The scene is not whole ([`Scene::check`]) or too large for the format.
pub fn write(scene: &Scene) -> Result<(Vec<u8>, Vec<String>)> {
    scene.check()?;
    // Millimetres with Z up to metres with Y up.
    let change = affine::from_axes([[0.001, 0.0, 0.0], [0.0, 0.0, -0.001], [0.0, 0.001, 0.0]], [0.0; 3]);
    let (scene, baked) = scene.clone().in_frame(&change)?.without_shear()?;
    let mut notes: Vec<String> =
        baked.iter().map(|n| format!("\"{n}\" is skewed, which FBX can't place: it is written at the top with its shape as seen")).collect();
    let mut out = Objects::default();
    let images = videos(&scene.textures, &mut out);
    let mut materials = Vec::with_capacity(scene.materials.len());
    for material in &scene.materials {
        materials.push(write_material(material, &images, &mut out, &mut notes));
    }
    let meshes: Vec<i64> = scene.meshes.iter().map(|mesh| write_mesh(mesh, &mut out)).collect();
    let mut nodes: Vec<i64> = Vec::with_capacity(scene.nodes.len());
    for node in &scene.nodes {
        let parts = Scene::parts(node);
        let turn = quaternion_matrix(parts.rotation).map_or([0.0; 3], |m| matrix_turns_xyz(&m)).map(f64::to_degrees);
        let list = vec![
            p("InheritType", "enum", "", "", [1i64.into()]),
            int("DefaultAttributeIndex", 0),
            vector("Lcl Translation", "Lcl Translation", parts.translation),
            vector("Lcl Rotation", "Lcl Rotation", turn),
            vector("Lcl Scaling", "Lcl Scaling", parts.scale),
            p("Visibility", "Visibility", "", "A", [f64::from(u8::from(node.visible)).into()]),
        ];
        let kind = if node.mesh.is_some() { "Mesh" } else { "Null" };
        let body = vec![one("Version", 232), settings(list), one("Shading", Value::Flag(true)), one("Culling", "CullingOff")];
        let id = out.add("Model", "Model", &node.name, kind, body);
        out.link(id, node.parent.and_then(|at| nodes.get(at)).copied().unwrap_or(0), None);
        if let Some(mesh) = node.mesh.and_then(|m| meshes.get(m)) {
            out.link(*mesh, id, None);
            for slot in &node.slots {
                match slot.and_then(|m| materials.get(m)) {
                    Some(material) => out.link(*material, id, None),
                    // Faces name a material by its place among the object's, so a gap needs one.
                    None => {
                        let material = write_material(&Material::new("Material"), &images, &mut out, &mut notes);
                        out.link(material, id, None);
                    }
                }
            }
        } else {
            let attribute = out.add("NodeAttribute", "NodeAttribute", &node.name, "Null", vec![one("TypeFlags", "Null")]);
            out.link(attribute, id, None);
        }
        nodes.push(id);
    }
    // An object is in one display layer at most.
    let mut several = false;
    for (at, layer) in scene.layers.iter().enumerate() {
        let flag = |name: &str, on: bool| p(name, "bool", "", "", [Value::Int(on.into())]);
        let list = vec![flag("Show", layer.visible), flag("Freeze", false), flag("LODBox", false)];
        let id = out.add("CollectionExclusive", "DisplayLayer", &layer.name, "DisplayLayer", vec![settings(list)]);
        for (node, model) in scene.nodes.iter().zip(&nodes) {
            several |= node.layers.len() > 1;
            if node.layers.first() == Some(&at) {
                out.link(*model, id, None);
            }
        }
    }
    if several {
        notes.push("an object in several layers is written in the first: FBX keeps one".into());
    }
    if scene.layers.iter().any(|l| l.parent.is_some()) {
        notes.push("layers inside layers are written side by side".into());
    }
    Ok((tree::write(&file(&scene.name, out))?, notes))
}

/// The file's top elements around its objects.
fn file(name: &str, objects: Objects) -> Vec<Element> {
    let creator = concat!("SolidCraft ", env!("CARGO_PKG_VERSION"));
    let stamp = [("Version", 1000), ("Year", 1970), ("Month", 1), ("Day", 1), ("Hour", 10), ("Minute", 0), ("Second", 0), ("Millisecond", 0)];
    let time = |name: &str, at: i64| p(name, "KTime", "Time", "", [Value::Long(at)]);
    let global = vec![
        int("UpAxis", 1),
        int("UpAxisSign", 1),
        int("FrontAxis", 2),
        int("FrontAxisSign", 1),
        int("CoordAxis", 0),
        int("CoordAxisSign", 1),
        int("OriginalUpAxis", -1),
        int("OriginalUpAxisSign", 1),
        p("UnitScaleFactor", "double", "Number", "", [100.0.into()]),
        p("OriginalUnitScaleFactor", "double", "Number", "", [100.0.into()]),
        p("AmbientColor", "ColorRGB", "Color", "", [0.0; 3].map(Value::from)),
        p("DefaultCamera", "KString", "", "", ["Producer Perspective".into()]),
        p("TimeMode", "enum", "", "", [11i64.into()]),
        time("TimeSpanStart", 0),
        time("TimeSpanStop", SECOND),
        p("CustomFrameRate", "double", "Number", "", [24.0.into()]),
    ];
    let total: i64 = objects.counts.values().sum::<i64>() + 1;
    let types = std::iter::once(("GlobalSettings", 1)).chain(objects.counts.iter().map(|(k, n)| (*k, *n)));
    let types = types.map(|(class, count)| one("ObjectType", class).with([one("Count", count)]));
    vec![
        el("FBXHeaderExtension", vec![]).with([
            one("FBXHeaderVersion", 1003),
            one("FBXVersion", 7400),
            one("EncryptionType", 0),
            el("CreationTimeStamp", vec![]).with(stamp.map(|(name, n)| one(name, n))),
            one("Creator", creator),
        ]),
        one("FileId", Value::Raw(FILE_ID.to_vec())),
        one("CreationTime", CREATED),
        one("Creator", creator),
        el("GlobalSettings", vec![]).with([one("Version", 1000), settings(global)]),
        el("Documents", vec![]).with([
            one("Count", 1),
            el("Document", vec![Value::Long(FIRST_ID - 1), name.into(), "Scene".into()]).with([
                settings(vec![p("SourceObject", "object", "", "", []), p("ActiveAnimStackName", "KString", "", "", ["".into()])]),
                one("RootNode", Value::Long(0)),
            ]),
        ]),
        el("References", vec![]),
        el("Definitions", vec![]).with([one("Version", 100), one("Count", total)]).with(types),
        el("Objects", vec![]).with(objects.list),
        el("Connections", vec![]).with(objects.links),
        el("Takes", vec![]).with([one("Current", "")]),
    ]
}

/// Numbered values, each written once and named by its place.
fn indexed<const N: usize>(values: &[[f64; N]]) -> (Vec<f64>, Vec<i64>) {
    let mut places: HashMap<[u64; N], i64> = HashMap::new();
    let mut table = Vec::new();
    let mut indices = Vec::with_capacity(values.len());
    for value in values {
        // Zero has two signs and one meaning.
        let next = places.len() as i64;
        let at = *places.entry(value.map(|v| (v + 0.0).to_bits())).or_insert_with(|| {
            table.extend(value);
            next
        });
        indices.push(at);
    }
    (table, indices)
}

fn write_mesh(mesh: &Mesh, out: &mut Objects) -> i64 {
    let mut ends: Vec<i64> = mesh.corners.iter().map(|&p| i64::from(p)).collect();
    for face in mesh.faces() {
        if let Some(last) = face.end.checked_sub(1).and_then(|e| ends.get_mut(e)) {
            *last = !*last;
        }
    }
    let head = |kind: &str, at: usize, version: i64, name: &str, by: &str, how: &str| {
        el(kind, vec![(at as i64).into()]).with([
            one("Version", version),
            one("Name", name),
            one("MappingInformationType", by),
            one("ReferenceInformationType", how),
        ])
    };
    let mut body = vec![
        settings(vec![]),
        one("GeometryVersion", 124),
        one("Vertices", mesh.points.as_flattened().to_vec()),
        one("PolygonVertexIndex", ends),
        head("LayerElementNormal", 0, 101, "", "ByPolygonVertex", "Direct").with([one("Normals", mesh.shown_normals().as_flattened().to_vec())]),
    ];
    let mut kinds: Vec<Vec<(&str, usize)>> = vec![vec![("LayerElementNormal", 0)]];
    let mut place = |kind: &'static str, at: usize| {
        if kinds.len() <= at {
            kinds.resize(at + 1, Vec::new());
        }
        if let Some(layer) = kinds.get_mut(at) {
            layer.push((kind, at));
        }
    };
    for (at, layer) in mesh.uvs.iter().enumerate() {
        let (table, indices) = indexed(&layer.coords);
        body.push(head("LayerElementUV", at, 101, &layer.name, "ByPolygonVertex", "IndexToDirect").with([one("UV", table), one("UVIndex", indices)]));
        place("LayerElementUV", at);
    }
    for (at, layer) in mesh.colors.iter().enumerate() {
        let shown: Vec<[f64; 4]> = layer.colors.iter().map(|&[r, g, b, a]| [srgb::encode(r), srgb::encode(g), srgb::encode(b), a]).collect();
        let (table, indices) = indexed(&shown);
        body.push(
            head("LayerElementColor", at, 101, &layer.name, "ByPolygonVertex", "IndexToDirect")
                .with([one("Colors", table), one("ColorIndex", indices)]),
        );
        place("LayerElementColor", at);
    }
    let faces = mesh.face_count();
    let smooth: Vec<i64> = (0..faces).map(|f| mesh.smooth.get(f).copied().unwrap_or(false).into()).collect();
    body.push(head("LayerElementSmoothing", 0, 102, "", "ByPolygon", "Direct").with([one("Smoothing", smooth)]));
    place("LayerElementSmoothing", 0);
    let (by, slots) =
        if mesh.face_slots.is_empty() { ("AllSame", vec![0]) } else { ("ByPolygon", mesh.face_slots.iter().map(|&s| i64::from(s)).collect()) };
    body.push(head("LayerElementMaterial", 0, 101, "", by, "IndexToDirect").with([one("Materials", slots)]));
    place("LayerElementMaterial", 0);
    for (at, layer) in kinds.iter().enumerate() {
        body.push(
            el("Layer", vec![(at as i64).into()])
                .with([one("Version", 100)])
                .with(layer.iter().map(|(kind, index)| el("LayerElement", vec![]).with([one("Type", *kind), one("TypedIndex", *index as i64)]))),
        );
    }
    let id = out.add("Geometry", "Geometry", &mesh.name, "Mesh", body);
    if !mesh.keys.is_empty() {
        let deformer = out.add("Deformer", "Deformer", &mesh.name, "BlendShape", vec![one("Version", 100)]);
        out.link(deformer, id, None);
        let mut names = Names::default();
        for key in &mesh.keys {
            let name = names.unique(&key.name, "Shape");
            let percent = key.weight * 100.0;
            let channel = vec![
                one("Version", 100),
                one("DeformPercent", percent),
                one("FullWeights", vec![100.0]),
                settings(vec![number("DeformPercent", percent)]),
            ];
            let channel = out.add("Deformer", "SubDeformer", &name, "BlendShapeChannel", channel);
            out.link(channel, deformer, None);
            // A key that moves nothing keeps its place in the list with one point that stays.
            let still = [(0, [0.0; 3])];
            let offsets = if key.offsets.is_empty() { &still[..] } else { &key.offsets };
            let shape = vec![
                one("Version", 100),
                one("Indexes", offsets.iter().map(|(p, _)| i64::from(*p)).collect::<Vec<_>>()),
                one("Vertices", offsets.iter().flat_map(|(_, o)| *o).collect::<Vec<f64>>()),
                one("Normals", vec![0.0; offsets.len() * 3]),
            ];
            let shape = out.add("Geometry", "Geometry", &name, "Shape", shape);
            out.link(shape, channel, None);
        }
    }
    id
}

/// Each image's object and file name.
fn videos(textures: &[Texture], out: &mut Objects) -> Vec<(i64, String)> {
    let mut names = Names::default();
    textures
        .iter()
        .map(|t| {
            let file = names.unique(&file_name(&t.file, "Texture.png"), "Texture.png");
            let body = vec![
                one("Type", "Clip"),
                settings(vec![p("Path", "KString", "XRefUrl", "", [file.as_str().into()])]),
                one("UseMipMap", 0),
                one("Filename", file.as_str()),
                one("RelativeFilename", file.as_str()),
            ];
            let content = (!t.bytes.is_empty()).then(|| one("Content", Value::Raw(t.bytes.to_vec())));
            (out.add("Video", "Video", &t.name, "Clip", body.into_iter().chain(content).collect()), file)
        })
        .collect()
}

fn write_material(m: &Material, images: &[(i64, String)], out: &mut Objects, notes: &mut Vec<String>) -> i64 {
    // How bright the light is, and its colour at full brightness.
    let strength = m.emission.iter().copied().fold(0.0, f64::max);
    let light = if strength > 0.0 { m.emission.map(|v| v / strength) } else { [0.0; 3] };
    let shine = (1.0 - m.roughness) * (1.0 - m.roughness) * 100.0;
    let bump = m.maps.get(&Channel::Normal).map_or(1.0, |map| map.strength);
    let list = vec![
        p("ShadingModel", "KString", "", "", ["Phong".into()]),
        color("EmissiveColor", light),
        number("EmissiveFactor", strength),
        color("AmbientColor", [0.0; 3]),
        number("AmbientFactor", 0.0),
        color("DiffuseColor", m.color),
        number("DiffuseFactor", 1.0),
        color("TransparentColor", [1.0; 3]),
        number("TransparencyFactor", 1.0 - m.opacity),
        number("Opacity", m.opacity),
        number("BumpFactor", bump),
        color("SpecularColor", [1.0; 3]),
        number("SpecularFactor", 0.25),
        number("Shininess", shine),
        number("ShininessExponent", shine),
        color("ReflectionColor", [1.0; 3]),
        number("ReflectionFactor", m.metallic),
    ];
    let body = vec![one("Version", 102), one("ShadingModel", "Phong"), one("MultiLayer", 0), settings(list)];
    let id = out.add("Material", "Material", &m.name, "", body);
    for (channel, map) in &m.maps {
        let drives = match channel {
            Channel::Color => "DiffuseColor",
            Channel::Opacity => "TransparencyFactor",
            Channel::Metallic => "ReflectionFactor",
            Channel::Roughness => "ShininessExponent",
            Channel::Normal => "NormalMap",
            Channel::Emission => "EmissiveColor",
            Channel::Occlusion => "AmbientFactor",
        };
        let alpha = *channel == Channel::Opacity && map.pick == Pick::Alpha;
        if map.invert || !(map.pick == Pick::Color || alpha) {
            notes.push(format!("a texture of \"{}\" holds several values in one image, which FBX can't say: check it in the other program", m.name));
        }
        if let Some((video, file)) = images.get(map.texture) {
            let texture = write_texture(map, file, out);
            out.link(*video, texture, None);
            out.link(texture, id, Some(drives));
        }
    }
    id
}

fn write_texture(map: &Map, file: &str, out: &mut Objects) -> i64 {
    // The file places the texture on the coordinates, so its size is one over the repeats.
    let size = map.scale.map(|s| if s == 0.0 { 1.0 } else { 1.0 / s });
    let list = vec![
        p("CurrentTextureBlendMode", "enum", "", "", [0i64.into()]),
        p("UVSet", "KString", "", "", [map.uv.as_deref().unwrap_or("default").into()]),
        p("UseMaterial", "bool", "", "", [1i64.into()]),
        vector("Translation", "Vector", [map.offset[0], map.offset[1], 0.0]),
        vector("Rotation", "Vector", [0.0, 0.0, map.turn.to_degrees()]),
        vector("Scaling", "Vector", [size[0], size[1], 1.0]),
    ];
    let title = |label: &str| Value::Text(format!("{file}\0\u{1}{label}").into_bytes());
    let body = vec![
        one("Type", "TextureVideoClip"),
        one("Version", 202),
        one("TextureName", title("Texture")),
        settings(list),
        one("Media", title("Video")),
        one("FileName", file),
        one("RelativeFilename", file),
        el("ModelUVTranslation", vec![map.offset[0].into(), map.offset[1].into()]),
        el("ModelUVScaling", vec![size[0].into(), size[1].into()]),
        one("Texture_Alpha_Source", if map.pick == Pick::Alpha { "Alpha_Black" } else { "None" }),
        el("Cropping", vec![0i64.into(); 4]),
    ];
    out.add("Texture", "Texture", file, "", body)
}
