//! A [`Scene`] as Unity assets: an FBX model with its materials, textures and a prefab, in a
//! package to import or in a project to open.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use cad_geom::trs::Trs;
use solidcraft_color::srgb;

use super::hash::{file_id, guid};
use super::package::{self, Asset};
use super::read::from_scene;
use crate::scene::{Names, file_name};
use crate::{Channel, Error, Map, Material, Mesh, Pick, Result, Scene, fbx};

/// The Unity version a project is written for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Editor {
    #[default]
    V2022_3,
    V6000_0,
}

impl Editor {
    pub const ALL: [Self; 2] = [Self::V2022_3, Self::V6000_0];

    /// The version as Unity writes it.
    pub fn version(self) -> &'static str {
        match self {
            Self::V2022_3 => "2022.3.22f1",
            Self::V6000_0 => "6000.0.67f1",
        }
    }
}

/// The shaders the materials are written for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pipeline {
    /// The Built-in Render Pipeline's Standard shader.
    #[default]
    BuiltIn,
    /// The Universal Render Pipeline's Lit shader.
    Universal,
}

/// How a package or project is written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub editor: Editor,
    pub pipeline: Pipeline,
}

/// Unity's layers: the ones it names itself, then the ones a project may name.
const LAYERS: usize = 32;
const OWN_LAYERS: [&str; 6] = ["Default", "TransparentFX", "Ignore Raycast", "", "Water", "UI"];

const HEAD: &str = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n";

/// What is written: assets, and what could not be.
type Written = (Vec<Asset>, Vec<String>);

/// Writes a package with the scene's model, materials, textures and prefab in `Assets/<name>`.
///
/// # Errors
/// The scene is not whole or too large.
pub fn write_package(scene: &Scene, options: &Options) -> Result<(Vec<u8>, Vec<String>)> {
    let (assets, mut notes) = assets(scene, options, None)?;
    if scene.nodes.iter().any(|n| !n.layers.is_empty()) {
        notes.push("a Unity package can't bring layer names, so everything is in the Default layer: a Unity project keeps them".into());
    }
    Ok((package::write(&assets)?, notes))
}

/// The files of a project to open, by path from its folder.
///
/// # Errors
/// The scene is not whole or too large, or `options` asks for the Universal pipeline, which a
/// project must be set up for in Unity.
pub fn write_project(scene: &Scene, options: &Options) -> Result<(Vec<(String, Vec<u8>)>, Vec<String>)> {
    if options.pipeline == Pipeline::Universal {
        return Err(Error::Unsupported(
            "a new Unity project for the Universal Render Pipeline; write a package and import it into a project that uses it".into(),
        ));
    }
    let mut notes = Vec::new();
    let layers = layers(scene, &mut notes);
    let (assets, more) = assets(scene, options, Some(&layers))?;
    notes.extend(more);
    let mut files = Vec::new();
    for asset in assets {
        if let Some(meta) = asset.meta {
            files.push((format!("{}.meta", asset.path), meta));
        }
        if let Some(bytes) = asset.bytes {
            files.push((asset.path, bytes));
        }
    }
    files.push(("ProjectSettings/ProjectVersion.txt".into(), format!("m_EditorVersion: {}\n", options.editor.version()).into_bytes()));
    files.push(("ProjectSettings/TagManager.asset".into(), tags(&layers.names).into_bytes()));
    files.push(("Packages/manifest.json".into(), MANIFEST.as_bytes().to_vec()));
    Ok((files, notes))
}

/// The parts of the editor a project with models needs, which both versions have built in.
const MANIFEST: &str = r#"{
  "dependencies": {
    "com.unity.modules.animation": "1.0.0",
    "com.unity.modules.assetbundle": "1.0.0",
    "com.unity.modules.audio": "1.0.0",
    "com.unity.modules.imageconversion": "1.0.0",
    "com.unity.modules.jsonserialize": "1.0.0",
    "com.unity.modules.particlesystem": "1.0.0",
    "com.unity.modules.physics": "1.0.0",
    "com.unity.modules.ui": "1.0.0"
  }
}
"#;

/// Unity's number for each of the scene's layers, and the project's names for its numbers.
struct Layered {
    numbers: Vec<usize>,
    names: Vec<String>,
}

fn layers(scene: &Scene, notes: &mut Vec<String>) -> Layered {
    let mut names: Vec<String> = OWN_LAYERS.iter().map(|n| n.to_string()).collect();
    names.resize(LAYERS, String::new());
    let mut numbers = Vec::with_capacity(scene.layers.len());
    let mut left = Vec::new();
    for layer in &scene.layers {
        let name = layer.name.replace(['\n', '\r'], " ");
        let known = names.iter().position(|n| !n.is_empty() && *n == name);
        // The third, and the ones after Unity's own, are free.
        let free = (6..LAYERS).chain([3]).find(|&i| names.get(i).is_some_and(String::is_empty));
        let at = known.or(free);
        if let (None, Some(at)) = (known, at)
            && let Some(slot) = names.get_mut(at)
        {
            *slot = name.clone();
        }
        if at.is_none() {
            left.push(name);
        }
        numbers.push(at.unwrap_or(0));
    }
    if !left.is_empty() {
        notes.push(format!("Unity has room for 27 layers: {} are left in Default ({}, …)", left.len(), left.first().map_or("", String::as_str)));
    }
    if scene.nodes.iter().any(|n| n.layers.len() > 1) {
        notes.push("an object in several layers is written in the first: Unity keeps one".into());
    }
    Layered { numbers, names }
}

fn tags(names: &[String]) -> String {
    let mut out = format!("{HEAD}--- !u!78 &1\nTagManager:\n  serializedVersion: 2\n  tags: []\n  layers:\n");
    for name in names {
        let _ = writeln!(out, "  - {}", if name.is_empty() { String::new() } else { text(name) });
    }
    out.push_str("  m_SortingLayers:\n  - name: Default\n    uniqueID: 0\n    locked: 0\n");
    out
}

/// A text as a YAML scalar.
fn text(value: &str) -> String {
    let plain = !value.is_empty()
        && value.trim() == value
        && value.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '-' | '.' | '(' | ')' | '/'))
        && !value.starts_with(['-', '.'])
        && !matches!(value.to_ascii_lowercase().as_str(), "null" | "true" | "false" | "yes" | "no" | "on" | "off" | "y" | "n");
    if plain {
        return value.into();
    }
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_ascii() && !c.is_ascii_control() => out.push(c),
            // As Unity writes them.
            c => c.encode_utf16(&mut [0; 2]).iter().for_each(|u| {
                let _ = write!(out, "\\u{u:04X}");
            }),
        }
    }
    out.push('"');
    out
}

fn folder(path: &str) -> Asset {
    let guid = guid(path);
    let meta = format!(
        "fileFormatVersion: 2\nguid: {guid}\nfolderAsset: yes\nDefaultImporter:\n  externalObjects: {{}}\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n"
    );
    Asset { guid, path: path.into(), bytes: None, meta: Some(meta.into_bytes()) }
}

fn file(path: String, bytes: Vec<u8>, importer: &str) -> Asset {
    let guid = guid(&path);
    let meta = format!("fileFormatVersion: 2\nguid: {guid}\n{importer}  userData: \n  assetBundleName: \n  assetBundleVariant: \n");
    Asset { guid, path, bytes: Some(bytes), meta: Some(meta.into_bytes()) }
}

fn assets(scene: &Scene, options: &Options, layers: Option<&Layered>) -> Result<Written> {
    scene.check()?;
    let title = file_name(&scene.name, "SolidCraft");
    let base = format!("Assets/{title}");
    let (mut scene, baked) = scene.clone().without_shear()?;
    let mut notes: Vec<String> =
        baked.iter().map(|n| format!("\"{n}\" is skewed, which Unity can't place: it is written at the top with its shape as seen")).collect();
    // Unity finds a model's parts by name, so each has one of its own; a mesh is known by the
    // first object that shows it.
    let mut names = Names::default();
    for node in &mut scene.nodes {
        node.name = names.unique(&node.name.replace('/', "_"), "Object");
    }
    let owners: Vec<Option<String>> =
        (0..scene.meshes.len()).map(|m| scene.nodes.iter().find(|n| n.mesh == Some(m)).map(|n| n.name.clone())).collect();
    for (mesh, owner) in scene.meshes.iter_mut().zip(owners) {
        mesh.name = owner.unwrap_or_else(|| names.unique(&mesh.name, "Mesh"));
    }
    let mut names = Names::default();
    for material in &mut scene.materials {
        material.name = file_name(&names.unique(&file_name(&material.name, "Material"), "Material"), "Material");
    }
    let mut out = vec![folder(&base)];
    if !scene.textures.is_empty() {
        out.push(folder(&format!("{base}/Textures")));
    }
    if !scene.materials.is_empty() {
        out.push(folder(&format!("{base}/Materials")));
    }
    let textures = write_textures(&scene, &base, &mut out);
    let mut materials = Vec::with_capacity(scene.materials.len());
    for material in &scene.materials {
        let path = format!("{base}/Materials/{}.mat", material.name);
        let importer = "NativeFormatImporter:\n  externalObjects: {}\n  mainObjectFileID: 2100000\n";
        let asset = file(path, write_material(material, &textures, options.pipeline, &mut notes).into_bytes(), importer);
        materials.push(asset.guid.clone());
        out.push(asset);
    }
    // The images are assets of their own, so the model file leaves them out.
    let mut model = scene.clone();
    model.textures.clear();
    model.materials.iter_mut().for_each(|m| m.maps.clear());
    model.layers.clear();
    model.nodes.iter_mut().for_each(|n| n.layers.clear());
    let (bytes, more) = fbx::write(&model)?;
    notes.extend(more);
    let model = file(format!("{base}/{title}.fbx"), bytes, &importer(&scene, &materials));
    let model_guid = model.guid.clone();
    out.push(model);
    let importer = "PrefabImporter:\n  externalObjects: {}\n";
    out.push(file(format!("{base}/{title}.prefab"), prefab(&scene, &title, &model_guid, &materials, layers)?.into_bytes(), importer));
    Ok((out, notes))
}

/// The image files, and the GUID of each texture (`None` when its image is missing).
fn write_textures(scene: &Scene, base: &str, out: &mut Vec<Asset>) -> Vec<Option<String>> {
    let mut names = Names::default();
    let mut guids = Vec::with_capacity(scene.textures.len());
    for (at, texture) in scene.textures.iter().enumerate() {
        if texture.bytes.is_empty() {
            guids.push(None);
            continue;
        }
        let used = |channels: &[Channel]| scene.materials.iter().flat_map(|m| &m.maps).any(|(c, map)| map.texture == at && channels.contains(c));
        let normal = used(&[Channel::Normal]);
        let color = used(&[Channel::Color, Channel::Emission])
            || !(normal || used(&[Channel::Metallic, Channel::Roughness, Channel::Occlusion, Channel::Opacity]));
        let whole = file_name(&texture.file, "Texture.png");
        let (stem, extension) = whole.rsplit_once('.').unwrap_or((&whole, "png"));
        let path = format!("{base}/Textures/{}.{extension}", names.unique(stem, "Texture"));
        let importer = format!(
            "TextureImporter:\n  serializedVersion: 12\n  externalObjects: {{}}\n  mipmaps:\n    enableMipMap: 1\n    sRGBTexture: {}\n  bumpmap:\n    convertToNormalMap: 0\n  isReadable: 0\n  textureType: {}\n  textureShape: 1\n  alphaUsage: 1\n  alphaIsTransparency: 0\n",
            u8::from(color),
            u8::from(normal)
        );
        let asset = file(path, texture.bytes.to_vec(), &importer);
        guids.push(Some(asset.guid.clone()));
        out.push(asset);
    }
    guids
}

/// A model's import settings: its materials are the assets beside it, and its meshes keep the ids
/// the prefab names.
fn importer(scene: &Scene, materials: &[String]) -> String {
    let mut out = String::from("ModelImporter:\n  serializedVersion: 22200\n");
    if scene.meshes.is_empty() {
        out.push_str("  internalIDToNameTable: []\n");
    } else {
        out.push_str("  internalIDToNameTable:\n");
        for mesh in &scene.meshes {
            let _ = writeln!(out, "  - first:\n      43: {}\n    second: {}", file_id("Mesh", &mesh.name, 0), text(&mesh.name));
        }
    }
    if materials.is_empty() {
        out.push_str("  externalObjects: {}\n");
    } else {
        out.push_str("  externalObjects:\n");
        for (material, guid) in scene.materials.iter().zip(materials) {
            let _ = writeln!(
                out,
                "  - first:\n      type: UnityEngine:Material\n      assembly: UnityEngine.CoreModule\n      name: {}\n    second: {{fileID: 2100000, guid: {guid}, type: 2}}",
                text(&material.name)
            );
        }
    }
    out.push_str(concat!(
        "  materials:\n    materialImportMode: 2\n    materialName: 0\n    materialSearch: 1\n    materialLocation: 1\n",
        "  meshes:\n    globalScale: 1\n    meshCompression: 0\n    isReadable: 1\n    importBlendShapes: 1\n    importCameras: 0\n    importLights: 0\n",
        "    keepQuads: 0\n    weldVertices: 1\n    bakeAxisConversion: 0\n    preserveHierarchy: 0\n    useFileUnits: 1\n    useFileScale: 1\n",
        "  tangentSpace:\n    normalImportMode: 0\n    tangentImportMode: 3\n",
        "  importAnimation: 0\n  animationType: 0\n",
    ));
    out
}

fn write_material(m: &Material, textures: &[Option<String>], pipeline: Pipeline, notes: &mut Vec<String>) -> String {
    let universal = pipeline == Pipeline::Universal;
    let image = |channel: Channel| -> Option<(&Map, &str)> {
        let map = m.maps.get(&channel)?;
        Some((map, textures.get(map.texture)?.as_deref()?))
    };
    let color = image(Channel::Color);
    let clear = m.opacity < 1.0 || image(Channel::Opacity).is_some();
    let mut keywords = Vec::new();
    let mut images: BTreeMap<&str, (&Map, &str)> = BTreeMap::new();
    if let Some(found) = color {
        images.insert("_MainTex", found);
        images.insert("_BaseMap", found);
    }
    if let Some(found) = image(Channel::Normal) {
        images.insert("_BumpMap", found);
        keywords.push("_NORMALMAP");
    }
    if let Some(found) = image(Channel::Emission) {
        images.insert("_EmissionMap", found);
    }
    if let Some(found) = image(Channel::Occlusion) {
        images.insert("_OcclusionMap", found);
        if universal {
            keywords.push("_OCCLUSIONMAP");
        }
    }
    // Unity reads how metallic from red and how smooth from alpha, of one image.
    let metal = image(Channel::Metallic).filter(|(map, _)| matches!(map.pick, Pick::Red | Pick::Color) && !map.invert);
    let rough = image(Channel::Roughness);
    let packed = metal.zip(rough).is_some_and(|((a, _), (b, _))| a.texture == b.texture && b.pick == Pick::Alpha && b.invert);
    if let Some(found) = metal.filter(|_| packed || rough.is_none()) {
        images.insert("_MetallicGlossMap", found);
        keywords.push(if universal { "_METALLICSPECGLOSSMAP" } else { "_METALLICGLOSSMAP" });
    }
    if (image(Channel::Metallic).is_some() || rough.is_some()) && !images.contains_key("_MetallicGlossMap") {
        notes.push(format!(
            "the metallic and roughness images of \"{}\" are left out: Unity takes both from one image (red metallic, alpha smoothness)",
            m.name
        ));
    }
    if image(Channel::Opacity).is_some_and(|(map, _)| map.pick != Pick::Alpha || color.is_none_or(|(c, _)| c.texture != map.texture)) {
        notes.push(format!("the opacity image of \"{}\" is left out: Unity takes it from the colour image's alpha", m.name));
    }
    let glows = m.emission.iter().any(|v| *v > 0.0) || images.contains_key("_EmissionMap");
    if glows {
        keywords.push("_EMISSION");
    }
    if clear {
        keywords.push(if universal { "_SURFACE_TYPE_TRANSPARENT" } else { "_ALPHABLEND_ON" });
    }
    // An image takes the place of the colour it covers.
    let shown = if color.is_some() { [1.0; 3] } else { m.color.map(srgb::encode) };
    let light = if images.contains_key("_EmissionMap") && m.emission == [0.0; 3] { [1.0; 3] } else { m.emission };
    let smooth = 1.0 - m.roughness;
    let shader = if universal {
        "{fileID: 4800000, guid: 933532a4fcc9baf4fa0491de14d08ed7, type: 3}"
    } else {
        "{fileID: 46, guid: 0000000000000000f000000000000000, type: 0}"
    };
    let mut out = format!(
        "{HEAD}--- !u!21 &2100000\nMaterial:\n  serializedVersion: 8\n  m_ObjectHideFlags: 0\n  m_CorrespondingSourceObject: {{fileID: 0}}\n  m_PrefabInstance: {{fileID: 0}}\n  m_PrefabAsset: {{fileID: 0}}\n  m_Name: {}\n  m_Shader: {shader}\n  m_Parent: {{fileID: 0}}\n  m_ModifiedSerializedProperties: 0\n",
        text(&m.name)
    );
    if keywords.is_empty() {
        out.push_str("  m_ValidKeywords: []\n");
    } else {
        out.push_str("  m_ValidKeywords:\n");
        for k in &keywords {
            let _ = writeln!(out, "  - {k}");
        }
    }
    let _ = write!(
        out,
        "  m_InvalidKeywords: []\n  m_LightmapFlags: {}\n  m_EnableInstancingVariants: 0\n  m_DoubleSidedGI: 0\n  m_CustomRenderQueue: {}\n  stringTagMap:{}\n  disabledShaderPasses: []\n  m_LockedProperties: \n  m_SavedProperties:\n    serializedVersion: 3\n",
        if glows { 2 } else { 4 },
        if clear { 3000 } else { -1 },
        if clear { "\n    RenderType: Transparent" } else { " {}" }
    );
    out.push_str(if images.is_empty() { "    m_TexEnvs: []\n" } else { "    m_TexEnvs:\n" });
    for (name, (map, guid)) in &images {
        let _ = writeln!(
            out,
            "    - {name}:\n        m_Texture: {{fileID: 2800000, guid: {guid}, type: 3}}\n        m_Scale: {{x: {}, y: {}}}\n        m_Offset: {{x: {}, y: {}}}",
            map.scale[0], map.scale[1], map.offset[0], map.offset[1]
        );
    }
    if images.values().any(|(map, _)| map.turn != 0.0) {
        notes.push(format!("a texture of \"{}\" is turned, which Unity's materials can't say", m.name));
    }
    let bump = m.maps.get(&Channel::Normal).map_or(1.0, |t| t.strength);
    let on = f64::from(u8::from(clear));
    let floats = [
        ("_BumpScale", bump),
        ("_Cutoff", 0.5),
        ("_DstBlend", if clear { 10.0 } else { 0.0 }),
        ("_GlossMapScale", smooth),
        ("_Glossiness", smooth),
        ("_Metallic", m.metallic),
        ("_Mode", 2.0 * on),
        ("_Smoothness", smooth),
        ("_SrcBlend", if clear { 5.0 } else { 1.0 }),
        ("_Surface", on),
        ("_ZWrite", 1.0 - on),
    ];
    out.push_str("    m_Ints: []\n    m_Floats:\n");
    for (name, value) in floats {
        let _ = writeln!(out, "    - {name}: {value}");
    }
    let [r, g, b] = shown;
    let base = format!("{{r: {r}, g: {g}, b: {b}, a: {}}}", m.opacity);
    let _ = write!(
        out,
        "    m_Colors:\n    - _BaseColor: {base}\n    - _Color: {base}\n    - _EmissionColor: {{r: {}, g: {}, b: {}, a: 1}}\n  m_BuildTextureStacks: []\n",
        light[0], light[1], light[2]
    );
    out
}

/// A prefab with an object for each node, showing the model's meshes.
fn prefab(scene: &Scene, title: &str, model: &str, materials: &[String], layers: Option<&Layered>) -> Result<String> {
    let scene = scene.clone().in_frame(&from_scene())?;
    // Ids from what they stand for, so that a change to one object leaves the others'.
    let id = |kind: &str, name: &str| -> i64 { (file_id(kind, &format!("{title}/{name}"), 0) & i64::MAX) | 1 << 40 };
    let own = "  m_ObjectHideFlags: 0\n  m_CorrespondingSourceObject: {fileID: 0}\n  m_PrefabInstance: {fileID: 0}\n  m_PrefabAsset: {fileID: 0}\n";
    // The names are the nodes' own; the root's has a sign no node's has.
    let root = "/".to_string();
    let name_of = |at: Option<usize>| at.and_then(|i| scene.nodes.get(i)).map_or(root.clone(), |n| n.name.clone());
    let mut children: BTreeMap<String, Vec<i64>> = BTreeMap::new();
    for node in &scene.nodes {
        children.entry(name_of(node.parent)).or_default().push(id("Transform", &node.name));
    }
    let mut out = String::from(HEAD);
    let mut object = |name: &str, shown: &str, parent: i64, place: &Trs, layer: usize, active: bool, parts: &[(i64, String)]| {
        let (game, transform) = (id("GameObject", name), id("Transform", name));
        let _ = write!(out, "--- !u!1 &{game}\nGameObject:\n{own}  serializedVersion: 6\n  m_Component:\n  - component: {{fileID: {transform}}}\n");
        for (part, _) in parts {
            let _ = writeln!(out, "  - component: {{fileID: {part}}}");
        }
        let _ = write!(
            out,
            "  m_Layer: {layer}\n  m_Name: {}\n  m_TagString: Untagged\n  m_Icon: {{fileID: 0}}\n  m_NavMeshLayer: 0\n  m_StaticEditorFlags: 0\n  m_IsActive: {}\n",
            text(shown),
            u8::from(active)
        );
        let ([w, x, y, z], [px, py, pz], [sx, sy, sz]) = (place.rotation, place.translation, place.scale);
        let _ = write!(
            out,
            "--- !u!4 &{transform}\nTransform:\n{own}  m_GameObject: {{fileID: {game}}}\n  serializedVersion: 2\n  m_LocalRotation: {{x: {x}, y: {y}, z: {z}, w: {w}}}\n  m_LocalPosition: {{x: {px}, y: {py}, z: {pz}}}\n  m_LocalScale: {{x: {sx}, y: {sy}, z: {sz}}}\n  m_ConstrainProportionsScale: 0\n"
        );
        match children.get(name) {
            Some(list) => {
                out.push_str("  m_Children:\n");
                for child in list {
                    let _ = writeln!(out, "  - {{fileID: {child}}}");
                }
            }
            None => out.push_str("  m_Children: []\n"),
        }
        let _ = writeln!(out, "  m_Father: {{fileID: {parent}}}\n  m_LocalEulerAnglesHint: {{x: 0, y: 0, z: 0}}");
        for (_, part) in parts {
            out.push_str(part);
        }
    };
    object(&root, title, 0, &Trs::IDENTITY, 0, true, &[]);
    for node in &scene.nodes {
        let mut parts = Vec::new();
        if let Some(mesh) = node.mesh.and_then(|m| scene.meshes.get(m)) {
            let game = id("GameObject", &node.name);
            let shape = format!("{{fileID: {}, guid: {model}, type: 3}}", file_id("Mesh", &mesh.name, 0));
            // One material for each slot its faces name.
            let count = mesh.face_slots.iter().max().map_or(1, |s| *s as usize + 1).min(limits(node.slots.len()));
            let mut list = String::new();
            for slot in 0..count {
                match node.slots.get(slot).copied().flatten().and_then(|m| materials.get(m)) {
                    Some(guid) => {
                        let _ = writeln!(list, "  - {{fileID: 2100000, guid: {guid}, type: 2}}");
                    }
                    None => list.push_str("  - {fileID: 10303, guid: 0000000000000000f000000000000000, type: 0}\n"),
                }
            }
            let seen = "  m_Enabled: 1\n  m_CastShadows: 1\n  m_ReceiveShadows: 1\n  m_DynamicOccludee: 1\n  m_LightProbeUsage: 1\n  m_ReflectionProbeUsage: 1\n  m_RenderingLayerMask: 1\n";
            if mesh.keys.is_empty() {
                let (filter, renderer) = (id("MeshFilter", &node.name), id("MeshRenderer", &node.name));
                parts.push((filter, format!("--- !u!33 &{filter}\nMeshFilter:\n{own}  m_GameObject: {{fileID: {game}}}\n  m_Mesh: {shape}\n")));
                parts.push((
                    renderer,
                    format!("--- !u!23 &{renderer}\nMeshRenderer:\n{own}  m_GameObject: {{fileID: {game}}}\n{seen}  m_Materials:\n{list}"),
                ));
            } else {
                let renderer = id("SkinnedMeshRenderer", &node.name);
                let weights: String = mesh.keys.iter().map(|k| format!("  - {}\n", k.weight * 100.0)).collect();
                let (center, half) = extent(mesh);
                let [cx, cy, cz] = center;
                let [hx, hy, hz] = half;
                parts.push((
                    renderer,
                    format!(
                        "--- !u!137 &{renderer}\nSkinnedMeshRenderer:\n{own}  m_GameObject: {{fileID: {game}}}\n{seen}  m_Materials:\n{list}  serializedVersion: 2\n  m_Quality: 0\n  m_UpdateWhenOffscreen: 0\n  m_SkinnedMotionVectors: 1\n  m_Mesh: {shape}\n  m_Bones: []\n  m_BlendShapeWeights:\n{weights}  m_RootBone: {{fileID: 0}}\n  m_AABB:\n    m_Center: {{x: {cx}, y: {cy}, z: {cz}}}\n    m_Extent: {{x: {hx}, y: {hy}, z: {hz}}}\n  m_DirtyAABB: 0\n"
                    ),
                ));
            }
        }
        let layer = layers.and_then(|l| l.numbers.get(*node.layers.first()?).copied()).unwrap_or(0);
        object(&node.name, &node.name, id("Transform", &name_of(node.parent)), &Scene::parts(node), layer, node.visible, &parts);
    }
    Ok(out)
}

/// Most materials on one object: its slots, and one without any.
fn limits(slots: usize) -> usize {
    slots.max(1)
}

/// The middle and half size of a mesh's box, over every shape key at full weight.
fn extent(mesh: &Mesh) -> ([f64; 3], [f64; 3]) {
    let (mut low, mut high) = ([f64::MAX; 3], [f64::MIN; 3]);
    let posed = mesh.keys.iter().map(|key| mesh.posed(|k| f64::from(u8::from(std::ptr::eq(k, key)))));
    for point in std::iter::once(mesh.points.clone()).chain(posed).flatten() {
        for ((v, low), high) in point.iter().zip(&mut low).zip(&mut high) {
            *low = low.min(*v);
            *high = high.max(*v);
        }
    }
    if mesh.points.is_empty() {
        return ([0.0; 3], [0.0; 3]);
    }
    let (mut center, mut half) = ([0.0; 3], [0.0; 3]);
    for (((c, h), low), high) in center.iter_mut().zip(&mut half).zip(low).zip(high) {
        *c = (low + high) / 2.0;
        *h = (high - low) / 2.0;
    }
    (center, half)
}
