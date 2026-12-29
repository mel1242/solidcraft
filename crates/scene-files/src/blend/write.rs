//! A [`Scene`] as a Blender document of 4.5 LTS, which every later one opens too.
//!
//! The file carries its own layouts (SDNA), so it holds only the fields it fills; Blender gives the
//! rest their defaults as it does for any older file. No startup scene, script or part of the
//! program is in it.

use std::collections::{BTreeMap, HashMap};

use cad_geom::polygon_normals;
use cad_geom::trs::{matrix_turns_xyz, quaternion_matrix};
use solidcraft_color::srgb;

use super::bad;
use crate::frame::Frame;
use crate::scene::{Names, cut, file_name};
use crate::{Channel, Error, Map, Material, Mesh, Pick, Result, Scene};

/// Lists of the scene's own data the file names by kind.
const POINT_FIELDS: usize = 53;

/// The longest name of an object, material or anything else in the file, in bytes.
const LONGEST_NAME: usize = 63;

type Fields = &'static [(&'static str, &'static str)];

/// The structures written, each after the ones inside it. The first is one Blender's own files
/// start with too, so that raw data, which names it, is taken as it is.
const LAYOUTS: &[(&str, Fields)] = &[
    ("Link", &[("Link", "*next"), ("Link", "*prev")]),
    ("ListBase", &[("void", "*first"), ("void", "*last")]),
    (
        "ID",
        &[
            ("void", "*next"),
            ("void", "*prev"),
            ("ID", "*newid"),
            ("Library", "*lib"),
            ("char", "name[66]"),
            ("short", "flag"),
            ("int", "tag"),
            ("int", "us"),
            ("char", "_pad[4]"),
        ],
    ),
    ("Library", &[("ID", "id"), ("char", "name[1024]")]),
    ("bScreen", &[("ID", "id"), ("Scene", "*scene"), ("ListBase", "areabase")]),
    ("wmWindowManager", &[("ID", "id"), ("ListBase", "windows")]),
    (
        "UnitSettings",
        &[
            ("float", "scale_length"),
            ("char", "system"),
            ("char", "system_rotation"),
            ("short", "flag"),
            ("char", "length_unit"),
            ("char", "mass_unit"),
            ("char", "time_unit"),
            ("char", "temperature_unit"),
            ("char", "_pad[4]"),
        ],
    ),
    (
        "CustomDataLayer",
        &[
            ("int", "type"),
            ("int", "offset"),
            ("int", "flag"),
            ("int", "active"),
            ("int", "active_rnd"),
            ("int", "active_clone"),
            ("int", "active_mask"),
            ("int", "uid"),
            ("char", "name[68]"),
            ("char", "_pad1[4]"),
            ("void", "*data"),
        ],
    ),
    ("CustomData", &[("CustomDataLayer", "*layers"), ("int", "typemap[53]"), ("int", "totlayer"), ("int", "maxlayer"), ("int", "totsize")]),
    (
        "Mesh",
        &[
            ("ID", "id"),
            ("Key", "*key"),
            ("Material", "**mat"),
            ("int", "totvert"),
            ("int", "totedge"),
            ("int", "totpoly"),
            ("int", "totloop"),
            ("int", "*poly_offset_indices"),
            ("CustomData", "vdata"),
            ("CustomData", "edata"),
            ("CustomData", "pdata"),
            ("CustomData", "ldata"),
            ("char", "*active_color_attribute"),
            ("char", "*default_color_attribute"),
            ("float", "size[3]"),
            ("short", "totcol"),
            ("ushort", "flag"),
        ],
    ),
    (
        "KeyBlock",
        &[
            ("KeyBlock", "*next"),
            ("KeyBlock", "*prev"),
            ("float", "pos"),
            ("float", "curval"),
            ("short", "type"),
            ("char", "_pad1[2]"),
            ("short", "relative"),
            ("short", "flag"),
            ("int", "totelem"),
            ("int", "uid"),
            ("void", "*data"),
            ("char", "name[64]"),
            ("char", "vgroup[64]"),
            ("float", "slidermin"),
            ("float", "slidermax"),
        ],
    ),
    (
        "Key",
        &[
            ("ID", "id"),
            ("KeyBlock", "*refkey"),
            ("char", "elemstr[32]"),
            ("int", "elemsize"),
            ("char", "_pad[4]"),
            ("ListBase", "block"),
            ("ID", "*from"),
            ("int", "totkey"),
            ("short", "flag"),
            ("char", "type"),
            ("char", "_pad2"),
            ("float", "ctime"),
            ("int", "uidgen"),
        ],
    ),
    (
        "Object",
        &[
            ("ID", "id"),
            ("short", "type"),
            ("short", "partype"),
            ("char", "_pad[4]"),
            ("Object", "*parent"),
            ("void", "*data"),
            ("ListBase", "modifiers"),
            ("ListBase", "constraints"),
            ("Material", "**mat"),
            ("char", "*matbits"),
            ("int", "totcol"),
            ("int", "actcol"),
            ("float", "loc[3]"),
            ("float", "dloc[3]"),
            ("float", "size[3]"),
            ("float", "dscale[3]"),
            ("float", "rot[3]"),
            ("float", "drot[3]"),
            ("float", "quat[4]"),
            ("float", "dquat[4]"),
            ("float", "rotAxis[3]"),
            ("float", "drotAxis[3]"),
            ("float", "parentinv[4][4]"),
            ("short", "trackflag"),
            ("short", "upflag"),
            ("short", "rotmode"),
            ("char", "dt"),
            ("char", "empty_drawtype"),
            ("float", "empty_drawsize"),
            ("float", "col[4]"),
            ("short", "restrictflag"),
            ("char", "_pad3[2]"),
        ],
    ),
    ("CollectionObject", &[("CollectionObject", "*next"), ("CollectionObject", "*prev"), ("Object", "*ob")]),
    ("CollectionChild", &[("CollectionChild", "*next"), ("CollectionChild", "*prev"), ("Collection", "*collection")]),
    (
        "Collection",
        &[
            ("ID", "id"),
            ("ID", "*owner_id"),
            ("ListBase", "gobject"),
            ("ListBase", "children"),
            ("uchar", "flag"),
            ("int8_t", "color_tag"),
            ("char", "_pad1[6]"),
        ],
    ),
    (
        "ViewLayer",
        &[
            ("ViewLayer", "*next"),
            ("ViewLayer", "*prev"),
            ("char", "name[64]"),
            ("short", "flag"),
            ("char", "_pad[6]"),
            ("ListBase", "object_bases"),
            ("ListBase", "layer_collections"),
        ],
    ),
    (
        "ToolSettings",
        &[("float", "vgroup_weight"), ("float", "doublimit"), ("char", "selectmode"), ("char", "_pad[3]"), ("int", "uvcalc_iterations")],
    ),
    (
        "RenderData",
        &[
            ("int", "sfra"),
            ("int", "efra"),
            ("int", "cfra"),
            ("short", "size"),
            ("short", "frs_sec"),
            ("int", "xsch"),
            ("int", "ysch"),
            ("float", "xasp"),
            ("float", "yasp"),
            ("float", "frs_sec_base"),
            ("float", "framelen"),
            ("int", "images"),
            ("int", "framapto"),
            ("char", "engine[32]"),
        ],
    ),
    (
        "Scene",
        &[
            ("ID", "id"),
            ("RenderData", "r"),
            ("UnitSettings", "unit"),
            ("ListBase", "view_layers"),
            ("Collection", "*master_collection"),
            ("ToolSettings", "*toolsettings"),
        ],
    ),
    (
        "FileGlobal",
        &[
            ("char", "subvstr[4]"),
            ("short", "subversion"),
            ("short", "minversion"),
            ("short", "minsubversion"),
            ("char", "_pad[6]"),
            ("bScreen", "*curscreen"),
            ("Scene", "*curscene"),
            ("ViewLayer", "*cur_view_layer"),
        ],
    ),
    ("ColorManagedColorspaceSettings", &[("char", "name[64]")]),
    ("PackedFile", &[("int", "size"), ("int", "seek"), ("void", "*data")]),
    (
        "ImagePackedFile",
        &[
            ("ImagePackedFile", "*next"),
            ("ImagePackedFile", "*prev"),
            ("PackedFile", "*packedfile"),
            ("int", "view"),
            ("int", "tile_number"),
            ("char", "filepath[1024]"),
        ],
    ),
    ("Stereo3dFormat", &[("short", "flag"), ("char", "display_mode"), ("char", "anaglyph_type"), ("char", "interlace_type"), ("char", "_pad[3]")]),
    (
        "ImageTile",
        &[
            ("ImageTile", "*next"),
            ("ImageTile", "*prev"),
            ("int", "tile_number"),
            ("int", "gen_x"),
            ("int", "gen_y"),
            ("short", "gen_depth"),
            ("char", "_pad[2]"),
            ("float", "gen_color[4]"),
            ("char", "label[64]"),
        ],
    ),
    (
        "Image",
        &[
            ("ID", "id"),
            ("char", "name[1024]"),
            ("short", "source"),
            ("short", "type"),
            ("short", "seam_margin"),
            ("char", "_pad2[2]"),
            ("PackedFile", "*packedfile"),
            ("ListBase", "packedfiles"),
            ("int", "gen_x"),
            ("int", "gen_y"),
            ("float", "aspx"),
            ("float", "aspy"),
            ("ColorManagedColorspaceSettings", "colorspace_settings"),
            ("ListBase", "tiles"),
            ("Stereo3dFormat", "*stereo3d_format"),
        ],
    ),
    ("bNodeSocketValueFloat", &[("int", "subtype"), ("float", "value"), ("float", "min"), ("float", "max")]),
    ("bNodeSocketValueRGBA", &[("float", "value[4]")]),
    ("bNodeSocketValueVector", &[("int", "subtype"), ("float", "value[3]"), ("float", "min"), ("float", "max")]),
    (
        "bNodeSocket",
        &[
            ("bNodeSocket", "*next"),
            ("bNodeSocket", "*prev"),
            ("char", "identifier[64]"),
            ("char", "name[64]"),
            ("short", "type"),
            ("short", "flag"),
            ("short", "limit"),
            ("short", "in_out"),
            ("char", "idname[64]"),
            ("void", "*default_value"),
        ],
    ),
    (
        "bNode",
        &[
            ("bNode", "*next"),
            ("bNode", "*prev"),
            ("ListBase", "inputs"),
            ("ListBase", "outputs"),
            ("char", "name[64]"),
            ("int", "identifier"),
            ("int", "flag"),
            ("char", "idname[64]"),
            ("short", "type"),
            ("short", "ui_order"),
            ("short", "custom1"),
            ("short", "custom2"),
            ("ID", "*id"),
            ("void", "*storage"),
            ("float", "locx"),
            ("float", "locy"),
            ("float", "width"),
            ("float", "height"),
        ],
    ),
    (
        "bNodeLink",
        &[
            ("bNodeLink", "*next"),
            ("bNodeLink", "*prev"),
            ("bNode", "*fromnode"),
            ("bNode", "*tonode"),
            ("bNodeSocket", "*fromsock"),
            ("bNodeSocket", "*tosock"),
            ("int", "flag"),
            ("int", "multi_input_socket_index"),
        ],
    ),
    (
        "bNodeTree",
        &[
            ("ID", "id"),
            ("ID", "*owner_id"),
            ("char", "idname[64]"),
            ("ListBase", "nodes"),
            ("ListBase", "links"),
            ("int", "type"),
            ("char", "_pad[4]"),
        ],
    ),
    (
        "TexMapping",
        &[
            ("float", "loc[3]"),
            ("float", "rot[3]"),
            ("float", "size[3]"),
            ("int", "flag"),
            ("char", "projx"),
            ("char", "projy"),
            ("char", "projz"),
            ("char", "mapping"),
            ("int", "type"),
            ("float", "mat[4][4]"),
            ("float", "min[3]"),
            ("float", "max[3]"),
            ("char", "_pad[4]"),
        ],
    ),
    ("NodeTexBase", &[("TexMapping", "tex_mapping")]),
    ("ImageUser", &[("int", "framenr"), ("int", "frames"), ("int", "offset"), ("int", "sfra"), ("short", "flag"), ("char", "_pad[6]")]),
    (
        "NodeTexImage",
        &[
            ("NodeTexBase", "base"),
            ("ImageUser", "iuser"),
            ("int", "color_space"),
            ("int", "projection"),
            ("float", "projection_blend"),
            ("int", "interpolation"),
            ("int", "extension"),
            ("char", "_pad[4]"),
        ],
    ),
    ("NodeShaderNormalMap", &[("int", "space"), ("char", "uv_map[64]"), ("char", "_pad[4]")]),
    ("NodeShaderUVMap", &[("char", "uv_map[64]")]),
    (
        "Material",
        &[
            ("ID", "id"),
            ("char", "surface_render_method"),
            ("char", "use_nodes"),
            ("char", "blend_method"),
            ("char", "blend_shadow"),
            ("float", "r"),
            ("float", "g"),
            ("float", "b"),
            ("float", "a"),
            ("float", "roughness"),
            ("float", "metallic"),
            ("float", "alpha_threshold"),
            ("bNodeTree", "*nodetree"),
        ],
    ),
];

/// The sizes of the plain types.
const PLAIN: &[(&str, usize)] = &[("char", 1), ("uchar", 1), ("int8_t", 1), ("short", 2), ("ushort", 2), ("int", 4), ("float", 4), ("void", 0)];

struct Layout {
    size: usize,
    offsets: HashMap<&'static str, (usize, usize)>,
}

/// The name of a field without its stars and sizes.
fn plain(name: &str) -> &str {
    name.trim_start_matches('*').split('[').next().unwrap_or_default()
}

struct Schema {
    types: Vec<(&'static str, usize)>,
    layouts: HashMap<&'static str, Layout>,
}

impl Schema {
    fn new() -> Result<Self> {
        let mut types = PLAIN.to_vec();
        let mut layouts = HashMap::new();
        for (name, fields) in LAYOUTS {
            let (mut size, mut offsets) = (0usize, HashMap::new());
            for (kind, field) in *fields {
                let one = if field.starts_with('*') { 8 } else { types.iter().find(|t| t.0 == *kind).ok_or_else(|| bad("layout order"))?.1 };
                let count: usize = field.split('[').skip(1).filter_map(|d| d.trim_end_matches(']').parse::<usize>().ok()).product();
                offsets.insert(plain(field), (size, one * count));
                size += one * count;
            }
            types.push((name, size));
            layouts.insert(*name, Layout { size, offsets });
        }
        // Structures only pointed to are named without a size.
        for (kind, _) in LAYOUTS.iter().flat_map(|(_, fields)| *fields) {
            if !types.iter().any(|t| t.0 == *kind) {
                types.push((kind, 0));
            }
        }
        Ok(Self { types, layouts })
    }

    fn layout(&self, name: &str) -> Result<&Layout> {
        self.layouts.get(name).ok_or_else(|| bad(format!("no layout {name}")))
    }

    /// The layouts as the file's `DNA1` block.
    fn block(&self) -> Result<Vec<u8>> {
        let mut names: Vec<&str> = Vec::new();
        for (_, field) in LAYOUTS.iter().flat_map(|(_, fields)| *fields) {
            if !names.contains(field) {
                names.push(field);
            }
        }
        let mut out = b"SDNANAME".to_vec();
        let texts = |out: &mut Vec<u8>, list: &[&str]| {
            out.extend((list.len() as u32).to_le_bytes());
            for text in list {
                out.extend(text.as_bytes());
                out.push(0);
            }
            out.resize(out.len().next_multiple_of(4), 0);
        };
        texts(&mut out, &names);
        out.extend(b"TYPE");
        texts(&mut out, &self.types.iter().map(|t| t.0).collect::<Vec<_>>());
        out.extend(b"TLEN");
        out.extend(self.types.iter().flat_map(|t| (t.1 as u16).to_le_bytes()));
        out.resize(out.len().next_multiple_of(4), 0);
        out.extend(b"STRC");
        out.extend((LAYOUTS.len() as u32).to_le_bytes());
        let kind = |name: &str| self.types.iter().position(|t| t.0 == name).map(|i| i as u16).ok_or_else(|| bad("layout type"));
        for (name, fields) in LAYOUTS {
            out.extend(kind(name)?.to_le_bytes());
            out.extend((fields.len() as u16).to_le_bytes());
            for (t, field) in *fields {
                let place = names.iter().position(|n| n == field).ok_or_else(|| bad("layout field"))?;
                out.extend(kind(t)?.to_le_bytes());
                out.extend((place as u16).to_le_bytes());
            }
        }
        Ok(out)
    }
}

/// One structure being filled in. A field that is not in its layout is an error of this file.
struct Record<'s> {
    schema: &'s Schema,
    name: &'static str,
    bytes: Vec<u8>,
}

impl<'s> Record<'s> {
    fn new(schema: &'s Schema, name: &'static str) -> Result<Self> {
        Ok(Self { schema, name, bytes: vec![0; schema.layout(name)?.size] })
    }

    fn set(&mut self, field: &str, value: &[u8]) -> Result<()> {
        let missing = || bad(format!("no field {}.{field}", self.name));
        let (from, size) = *self.schema.layout(self.name)?.offsets.get(field).ok_or_else(missing)?;
        let value = value.get(..value.len().min(size)).unwrap_or_default();
        self.bytes.get_mut(from..from + value.len()).ok_or_else(missing)?.copy_from_slice(value);
        Ok(())
    }

    fn ptr(&mut self, field: &str, at: u64) -> Result<()> {
        self.set(field, &at.to_le_bytes())
    }

    fn int(&mut self, field: &str, n: usize) -> Result<()> {
        let n = u32::try_from(n).map_err(|_| Error::Limit("the scene is too large for a Blender file".into()))?;
        self.set(field, &n.to_le_bytes())
    }

    fn short(&mut self, field: &str, n: u16) -> Result<()> {
        self.set(field, &n.to_le_bytes())
    }

    fn byte(&mut self, field: &str, n: u8) -> Result<()> {
        self.set(field, &[n])
    }

    fn floats(&mut self, field: &str, values: &[f64]) -> Result<()> {
        self.set(field, &floats(values.iter().copied()))
    }

    /// A text, cut at a letter so that its end mark fits.
    fn text(&mut self, field: &str, text: &str) -> Result<()> {
        let size = self.schema.layout(self.name)?.offsets.get(field).map_or(0, |f| f.1);
        self.set(field, cut(text, size.saturating_sub(1)).as_bytes())
    }

    fn list(&mut self, field: &str, items: &[u64]) -> Result<()> {
        let ends = [items.first(), items.last()].map(|at| at.copied().unwrap_or(0).to_le_bytes());
        self.set(field, ends.as_flattened())
    }

    /// The links to the structures before and after this one in `items`.
    fn between(&mut self, items: &[u64], at: usize) -> Result<()> {
        self.ptr("next", items.get(at + 1).copied().unwrap_or(0))?;
        self.ptr("prev", at.checked_sub(1).and_then(|i| items.get(i)).copied().unwrap_or(0))
    }

    /// The `ID` at the start: the two letters of its kind and its name.
    fn id(&mut self, kind: &str, name: &str, flag: u16) -> Result<()> {
        let mut id = Record::new(self.schema, "ID")?;
        id.text("name", &format!("{kind}{name}"))?;
        id.short("flag", flag)?;
        id.int("us", 1)?;
        self.set("id", &id.bytes)
    }
}

fn floats(values: impl Iterator<Item = f64>) -> Vec<u8> {
    values.flat_map(|v| (v as f32).to_le_bytes()).collect()
}

fn ints(values: impl Iterator<Item = u32>) -> Vec<u8> {
    values.flat_map(u32::to_le_bytes).collect()
}

struct Writer<'s> {
    schema: &'s Schema,
    out: Vec<u8>,
    next: u64,
}

/// A datablock: its own structure, then the data it points to, which must follow it.
struct Datablock {
    data: Vec<u8>,
}

impl<'s> Writer<'s> {
    fn address(&mut self) -> u64 {
        self.next += 16;
        self.next
    }

    fn addresses(&mut self, count: usize) -> Vec<u64> {
        (0..count).map(|_| self.address()).collect()
    }

    fn block(&self, out: &mut Vec<u8>, code: &[u8; 4], layout: Option<&str>, at: u64, count: usize, bytes: &[u8]) -> Result<()> {
        let kind = layout.map_or(Some(0), |l| LAYOUTS.iter().position(|(name, _)| *name == l)).ok_or_else(|| bad("layout"))?;
        let too_large = || Error::Limit("the scene is too large for a Blender file".into());
        if out.len().saturating_add(bytes.len()) > super::MAX_BLEND_BYTES {
            return Err(too_large());
        }
        out.extend(code);
        out.extend(u32::try_from(bytes.len()).map_err(|_| too_large())?.to_le_bytes());
        out.extend(at.to_le_bytes());
        out.extend((kind as u32).to_le_bytes());
        out.extend(u32::try_from(count).map_err(|_| too_large())?.to_le_bytes());
        out.extend(bytes);
        Ok(())
    }

    fn data(&self, d: &mut Datablock, at: u64, record: &Record<'_>) -> Result<()> {
        self.block(&mut d.data, b"DATA", Some(record.name), at, 1, &record.bytes)
    }

    fn raw(&mut self, d: &mut Datablock, bytes: &[u8]) -> Result<u64> {
        let at = self.address();
        // Whole words, as every block is.
        let mut bytes = bytes.to_vec();
        bytes.resize(bytes.len().next_multiple_of(4), 0);
        self.block(&mut d.data, b"DATA", None, at, 1, &bytes)?;
        Ok(at)
    }

    /// Writes a datablock with the data it points to after it.
    fn put(&mut self, code: &[u8; 4], at: u64, record: &Record<'_>, d: Datablock) -> Result<()> {
        let mut out = std::mem::take(&mut self.out);
        self.block(&mut out, code, Some(record.name), at, 1, &record.bytes)?;
        out.extend(d.data);
        self.out = out;
        Ok(())
    }

    fn pointers(&mut self, d: &mut Datablock, list: &[u64]) -> Result<u64> {
        if list.is_empty() {
            return Ok(0);
        }
        self.raw(d, &list.iter().flat_map(|at| at.to_le_bytes()).collect::<Vec<_>>())
    }
}

/// Writes the scene, its images inside the file, and gives what the file could not hold.
///
/// # Errors
/// The scene is not whole ([`Scene::check`]) or too large for the format.
pub fn write(scene: &Scene) -> Result<(Vec<u8>, Vec<String>)> {
    scene.check()?;
    // Metres, Blender's own unit; its axes are the scene's.
    let (scene, mut notes) = scene.clone().in_frame(&Frame::BLENDER.from_scene())?.without_shear("Blender")?;
    let schema = Schema::new()?;
    let mut w = Writer { schema: &schema, out: b"BLENDER-v405".to_vec(), next: 0x1000 };
    let mut names = Names::up_to(LONGEST_NAME);
    let images = scene.textures.iter().enumerate().map(|(at, _)| write_image(&mut w, &scene, at)).collect::<Result<Vec<_>>>()?;
    let materials =
        scene.materials.iter().map(|m| write_material(&mut w, m, &names.unique(&m.name, "Material"), &images)).collect::<Result<Vec<_>>>()?;
    let mut names = Names::up_to(LONGEST_NAME);
    let mut meshes = Vec::with_capacity(scene.meshes.len());
    let mut mesh_slots: Vec<Vec<u64>> = Vec::with_capacity(scene.meshes.len());
    for (at, mesh) in scene.meshes.iter().enumerate() {
        // The materials of the first object that shows it; others keep their own.
        let shown = scene.nodes.iter().find(|n| n.mesh == Some(at)).map(|n| n.slots.as_slice()).unwrap_or_default();
        let slots: Vec<u64> = shown.iter().map(|s| s.and_then(|m| materials.get(m)).copied().unwrap_or(0)).collect();
        meshes.push(write_mesh(&mut w, mesh, &names.unique(&mesh.name, "Mesh"), &slots)?);
        mesh_slots.push(slots);
    }
    let mut names = Names::up_to(LONGEST_NAME);
    let objects = w.addresses(scene.nodes.len());
    for ((node, &at), reached) in scene.nodes.iter().zip(&objects).zip(scene.reached()) {
        let mut d = Datablock { data: Vec::new() };
        let mut o = Record::new(&schema, "Object")?;
        o.id("OB", &names.unique(&node.name, "Object"), 0)?;
        let parts = Scene::parts(node);
        let turn = quaternion_matrix(parts.rotation).map_or([0.0; 3], |m| matrix_turns_xyz(&m));
        o.floats("loc", &parts.translation)?;
        o.floats("rot", &turn)?;
        o.floats("size", &parts.scale)?;
        o.floats("dscale", &[1.0; 3])?;
        o.floats("quat", &parts.rotation)?;
        o.floats("dquat", &[1.0, 0.0, 0.0, 0.0])?;
        o.floats("rotAxis", &[0.0, 1.0, 0.0])?;
        o.floats("drotAxis", &[0.0, 1.0, 0.0])?;
        o.floats("parentinv", cad_geom::affine::IDENTITY.as_flattened())?;
        o.floats("col", &[1.0; 4])?;
        o.floats("empty_drawsize", &[1.0])?;
        o.byte("empty_drawtype", 2)?;
        o.byte("dt", 5)?;
        o.short("trackflag", 1)?;
        o.short("upflag", 2)?;
        o.short("rotmode", 1)?;
        // Blender hides an object alone, not what is below it.
        o.short("restrictflag", (!(reached && node.drawn)).into())?;
        o.ptr("parent", node.parent.and_then(|p| objects.get(p)).copied().unwrap_or(0))?;
        if let Some((mesh, shared)) = node.mesh.and_then(|m| Some((meshes.get(m)?, mesh_slots.get(m)?))) {
            o.short("type", 1)?;
            o.ptr("data", *mesh)?;
            let own: Vec<u64> = node.slots.iter().map(|s| s.and_then(|m| materials.get(m)).copied().unwrap_or(0)).collect();
            // Slots of its own only where another object with the same mesh has others.
            let count = own.len().max(shared.len());
            let differs: Vec<u8> = (0..count).map(|i| u8::from(own.get(i) != shared.get(i))).collect();
            let list: Vec<u64> = differs.iter().enumerate().map(|(i, d)| if *d == 1 { own.get(i).copied().unwrap_or(0) } else { 0 }).collect();
            if count > 0 {
                let at = w.pointers(&mut d, &list)?;
                o.ptr("mat", at)?;
                let at = w.raw(&mut d, &differs)?;
                o.ptr("matbits", at)?;
                o.int("totcol", count)?;
                o.int("actcol", 1)?;
            }
        }
        w.put(b"OB\0\0", at, &o, d)?;
    }
    write_scene(&mut w, &scene, &objects)?;
    let mut end = std::mem::take(&mut w.out);
    w.block(&mut end, b"DNA1", None, 0, 1, &schema.block()?)?;
    w.block(&mut end, b"ENDB", None, 0, 0, &[])?;
    notes.dedup();
    Ok((end, notes))
}

/// The render settings of a new scene in 4.5: without them a render has no size.
fn render_settings(schema: &Schema) -> Result<Record<'_>> {
    let mut render = Record::new(schema, "RenderData")?;
    for (name, value) in [("sfra", 1), ("efra", 250), ("cfra", 1), ("xsch", 1920), ("ysch", 1080), ("images", 100), ("framapto", 100)] {
        render.int(name, value)?;
    }
    render.short("size", 100)?;
    render.short("frs_sec", 24)?;
    for name in ["xasp", "yasp", "frs_sec_base", "framelen"] {
        render.floats(name, &[1.0])?;
    }
    render.set("engine", b"BLENDER_EEVEE_NEXT")?;
    Ok(render)
}

/// The collections, the scene and what the file opens on.
fn write_scene(w: &mut Writer<'_>, scene: &Scene, objects: &[u64]) -> Result<()> {
    let schema = w.schema;
    let layers = w.addresses(scene.layers.len());
    let mut names = Names::up_to(LONGEST_NAME);
    let fill = |w: &mut Writer<'_>, c: &mut Record<'_>, d: &mut Datablock, members: &[u64], children: &[u64]| -> Result<()> {
        for (field, layout, points, items) in
            [("gobject", "CollectionObject", "ob", members), ("children", "CollectionChild", "collection", children)]
        {
            let links = w.addresses(items.len());
            for (i, (item, at)) in items.iter().zip(&links).enumerate() {
                let mut link = Record::new(schema, layout)?;
                link.between(&links, i)?;
                link.ptr(points, *item)?;
                w.data(d, *at, &link)?;
            }
            c.list(field, &links)?;
        }
        c.set("color_tag", &(-1i8).to_le_bytes())
    };
    let inside = |of: Option<usize>| -> Vec<u64> { scene.layers.iter().zip(&layers).filter(|(l, _)| l.parent == of).map(|(_, at)| *at).collect() };
    let mut members: BTreeMap<Option<usize>, Vec<u64>> = BTreeMap::new();
    for (node, at) in scene.nodes.iter().zip(objects) {
        if node.layers.is_empty() {
            members.entry(None).or_default().push(*at);
        }
        for layer in &node.layers {
            let list = members.entry(Some(*layer)).or_default();
            if list.last() != Some(at) {
                list.push(*at);
            }
        }
    }
    let none = Vec::new();
    for (i, (layer, &at)) in scene.layers.iter().zip(&layers).enumerate() {
        let mut d = Datablock { data: Vec::new() };
        let mut c = Record::new(schema, "Collection")?;
        c.id("GR", &names.unique(&layer.name, "Collection"), 0)?;
        c.byte("flag", (!layer.visible).into())?;
        fill(w, &mut c, &mut d, members.get(&Some(i)).unwrap_or(&none), &inside(Some(i)))?;
        w.put(b"GR\0\0", at, &c, d)?;
    }
    /// The flag of a datablock inside another one.
    const EMBEDDED: u16 = 1024;
    let (scene_at, master_at, layer_at, tools_at) = (w.address(), w.address(), w.address(), w.address());
    let mut d = Datablock { data: Vec::new() };
    let mut layer = Record::new(schema, "ViewLayer")?;
    layer.text("name", "ViewLayer")?;
    layer.short("flag", 1)?;
    w.data(&mut d, layer_at, &layer)?;
    let mut tools = Record::new(schema, "ToolSettings")?;
    tools.floats("vgroup_weight", &[1.0])?;
    tools.floats("doublimit", &[0.001])?;
    tools.byte("selectmode", 1)?;
    tools.int("uvcalc_iterations", 10)?;
    w.data(&mut d, tools_at, &tools)?;
    let mut inner = Datablock { data: Vec::new() };
    let mut master = Record::new(schema, "Collection")?;
    master.id("GR", "Scene Collection", EMBEDDED)?;
    master.ptr("owner_id", scene_at)?;
    fill(w, &mut master, &mut inner, members.get(&None).unwrap_or(&none), &inside(None))?;
    w.data(&mut d, master_at, &master)?;
    d.data.extend(inner.data);
    let mut s = Record::new(schema, "Scene")?;
    s.id("SC", if scene.name.trim().is_empty() { "Scene" } else { &scene.name }, 0)?;
    let mut unit = Record::new(schema, "UnitSettings")?;
    unit.floats("scale_length", &[1.0])?;
    unit.byte("system", 1)?;
    // Sizes are shown in millimetres.
    unit.byte("length_unit", 6)?;
    s.set("unit", &unit.bytes)?;
    s.set("r", &render_settings(schema)?.bytes)?;
    s.list("view_layers", &[layer_at])?;
    s.ptr("master_collection", master_at)?;
    s.ptr("toolsettings", tools_at)?;
    w.put(b"SC\0\0", scene_at, &s, d)?;
    let mut global = Record::new(schema, "FileGlobal")?;
    // The first 4.5, so that every one of them brings the file up to its own.
    global.set("subvstr", b"   0")?;
    global.short("minversion", 306)?;
    global.short("minsubversion", 13)?;
    global.ptr("curscene", scene_at)?;
    global.ptr("cur_view_layer", layer_at)?;
    w.put(b"GLOB", 0, &global, Datablock { data: Vec::new() })?;
    let wm_at = w.address();
    let mut wm = Record::new(schema, "wmWindowManager")?;
    wm.id("WM", "WinMan", 0)?;
    w.put(b"WM\0\0", wm_at, &wm, Datablock { data: Vec::new() })
}

fn write_image(w: &mut Writer<'_>, scene: &Scene, at: usize) -> Result<u64> {
    let schema = w.schema;
    let texture = scene.textures.get(at).ok_or_else(|| bad("no texture"))?;
    let place = w.address();
    let mut d = Datablock { data: Vec::new() };
    let path = format!("//{}", file_name(&texture.file, "Texture.png"));
    let mut image = Record::new(schema, "Image")?;
    let number = if at == 0 { String::new() } else { format!(".{at:03}") };
    // Two images may share a name in other programs, not here.
    let taken = scene.textures.iter().take(at).any(|t| t.name.eq_ignore_ascii_case(&texture.name));
    image.id("IM", &if taken { format!("{}{number}", texture.name) } else { texture.name.clone() }, 0)?;
    image.text("name", &path)?;
    image.short("source", 1)?;
    image.short("seam_margin", 8)?;
    image.floats("aspx", &[1.0])?;
    image.floats("aspy", &[1.0])?;
    // Colours are sRGB; every other channel's numbers are taken as they are.
    let colored =
        scene.materials.iter().flat_map(|m| &m.maps).any(|(channel, map)| map.texture == at && matches!(channel, Channel::Color | Channel::Emission));
    let used = scene.materials.iter().flat_map(|m| m.maps.values()).any(|map| map.texture == at);
    let mut space = Record::new(schema, "ColorManagedColorspaceSettings")?;
    space.text("name", if colored || !used { "sRGB" } else { "Non-Color" })?;
    image.set("colorspace_settings", &space.bytes)?;
    image.int("gen_x", 1024)?;
    image.int("gen_y", 1024)?;
    // An image is made of tiles, one unless it says otherwise; the program counts on both.
    let (tile_at, stereo_at) = (w.address(), w.address());
    let mut tile = Record::new(schema, "ImageTile")?;
    tile.int("tile_number", 1001)?;
    tile.int("gen_x", 1024)?;
    tile.int("gen_y", 1024)?;
    tile.short("gen_depth", 24)?;
    tile.floats("gen_color", &[0.0, 0.0, 0.0, 1.0])?;
    w.data(&mut d, tile_at, &tile)?;
    w.data(&mut d, stereo_at, &Record::new(schema, "Stereo3dFormat")?)?;
    image.list("tiles", &[tile_at])?;
    image.ptr("stereo3d_format", stereo_at)?;
    if !texture.bytes.is_empty() {
        let (file_at, entry_at) = (w.address(), w.address());
        let mut entry = Record::new(schema, "ImagePackedFile")?;
        entry.ptr("packedfile", file_at)?;
        entry.int("tile_number", 1001)?;
        entry.text("filepath", &path)?;
        w.data(&mut d, entry_at, &entry)?;
        let bytes = w.raw(&mut d, &texture.bytes)?;
        let mut file = Record::new(schema, "PackedFile")?;
        file.int("size", texture.bytes.len())?;
        file.ptr("data", bytes)?;
        w.data(&mut d, file_at, &file)?;
        image.list("packedfiles", &[entry_at])?;
    }
    w.put(b"IM\0\0", place, &image, d)?;
    Ok(place)
}

/// Normals this far apart (one degree) at an edge make it sharp.
const SHARP_COSINE: f64 = 0.999_847_695_156_391_3;

fn write_mesh(w: &mut Writer<'_>, mesh: &Mesh, name: &str, slots: &[u64]) -> Result<u64> {
    let schema = w.schema;
    let at = w.address();
    let mut d = Datablock { data: Vec::new() };
    let mut m = Record::new(schema, "Mesh")?;
    m.id("ME", name, 0)?;
    // The edges, each named by its corners' points, lower first.
    let mut edges: BTreeMap<(u32, u32), u32> = BTreeMap::new();
    let mut sides = Vec::with_capacity(mesh.corners.len());
    for face in mesh.faces() {
        let corners = mesh.corners.get(face).unwrap_or_default();
        for (&a, &b) in corners.iter().zip(corners.iter().cycle().skip(1)) {
            sides.push((a.min(b), a.max(b)));
            edges.insert((a.min(b), a.max(b)), 0);
        }
    }
    for (i, place) in edges.values_mut().enumerate() {
        *place = i as u32;
    }
    m.int("totvert", mesh.points.len())?;
    m.int("totedge", edges.len())?;
    m.int("totpoly", mesh.face_count())?;
    m.int("totloop", mesh.corners.len())?;
    m.floats("size", &[1.0; 3])?;
    let starts = w.raw(&mut d, &ints(mesh.starts.iter().copied()))?;
    m.ptr("poly_offset_indices", starts)?;
    let faces = mesh.face_count();
    let (bool_kind, int_kind, pair_kind, vector_kind, color_kind) = (50, 11, 49, 48, 17);
    let points = vec![(vector_kind, "position".to_string(), floats(mesh.points.iter().flatten().copied()))];
    let mut pairs = vec![(46, ".edge_verts".to_string(), ints(edges.keys().flat_map(|(a, b)| [*a, *b])))];
    // The faces keep their own shading where the mesh's normals part: Blender works normals out
    // from its smooth faces and sharp edges.
    if !mesh.normals.is_empty() {
        let mut sharp = vec![0u8; edges.len()];
        let breaks = polygon_normals::sharp_sides(&mesh.starts, &mesh.corners, &mesh.normals, SHARP_COSINE);
        for side in sides.iter().zip(breaks).filter_map(|(side, sharp)| sharp.then_some(side)) {
            if let Some(flag) = edges.get(side).and_then(|&e| sharp.get_mut(e as usize)) {
                *flag = 1;
            }
        }
        if sharp.contains(&1) {
            pairs.push((bool_kind, "sharp_edge".into(), sharp));
        }
    }
    let flat: Vec<u8> = (0..faces).map(|f| u8::from(!mesh.smooth.get(f).copied().unwrap_or(false))).collect();
    let mut by_face = vec![(bool_kind, "sharp_face".to_string(), flat)];
    if !mesh.face_slots.is_empty() {
        by_face.push((int_kind, "material_index".into(), ints(mesh.face_slots.iter().copied())));
    }
    let mut by_corner = vec![
        (int_kind, ".corner_vert".to_string(), ints(mesh.corners.iter().copied())),
        (int_kind, ".corner_edge".to_string(), ints(sides.iter().filter_map(|s| edges.get(s).copied()))),
    ];
    if !mesh.normals.is_empty() {
        // The normals themselves, which 4.5 shows as they are.
        by_corner.push((vector_kind, "custom_normal".into(), floats(mesh.normals.iter().flatten().copied())));
    }
    // A layer's name is its own in the mesh.
    let mut names = Names::up_to(LONGEST_NAME);
    by_corner.extend(mesh.uvs.iter().map(|l| (pair_kind, names.unique(&l.name, "UVMap"), floats(l.coords.iter().flatten().copied()))));
    let colors: Vec<(i32, String, Vec<u8>)> = mesh
        .colors
        .iter()
        .map(|l| {
            let byte = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            let bytes = l.colors.iter().flat_map(|&[r, g, b, a]| [srgb::encode8(r), srgb::encode8(g), srgb::encode8(b), byte(a)]).collect();
            (color_kind, names.unique(&l.name, "Color"), bytes)
        })
        .collect();
    if let Some((_, name, _)) = colors.first() {
        let text: Vec<u8> = name.bytes().chain([0]).collect();
        let (active, default) = (w.raw(&mut d, &text)?, w.raw(&mut d, &text)?);
        m.ptr("active_color_attribute", active)?;
        m.ptr("default_color_attribute", default)?;
    }
    by_corner.extend(colors);
    for (field, layers) in [("vdata", points), ("edata", pairs), ("pdata", by_face), ("ldata", by_corner)] {
        let mut all = Vec::new();
        let mut first_of = [-1i32; POINT_FIELDS];
        for (i, (kind, name, bytes)) in layers.iter().enumerate() {
            let data = w.raw(&mut d, bytes)?;
            let mut layer = Record::new(schema, "CustomDataLayer")?;
            layer.set("type", &kind.to_le_bytes())?;
            layer.text("name", name)?;
            layer.ptr("data", data)?;
            all.extend(layer.bytes);
            if let Some(slot) = usize::try_from(*kind).ok().and_then(|k| first_of.get_mut(k)).filter(|s| **s < 0) {
                *slot = i as i32;
            }
        }
        let place = w.address();
        w.block(&mut d.data, b"DATA", Some("CustomDataLayer"), place, layers.len(), &all)?;
        let mut data = Record::new(schema, "CustomData")?;
        data.ptr("layers", place)?;
        data.set("typemap", first_of.map(i32::to_le_bytes).as_flattened())?;
        data.int("totlayer", layers.len())?;
        data.int("maxlayer", layers.len())?;
        m.set(field, &data.bytes)?;
    }
    if !slots.is_empty() {
        let list = w.pointers(&mut d, slots)?;
        m.ptr("mat", list)?;
        m.short("totcol", slots.len().min(i16::MAX as usize) as u16)?;
    }
    let key = if mesh.keys.is_empty() { 0 } else { w.address() };
    m.ptr("key", key)?;
    w.put(b"ME\0\0", at, &m, d)?;
    if key != 0 {
        write_keys(w, mesh, at, key)?;
    }
    Ok(at)
}

fn write_keys(w: &mut Writer<'_>, mesh: &Mesh, mesh_at: u64, at: u64) -> Result<()> {
    let schema = w.schema;
    let mut d = Datablock { data: Vec::new() };
    let blocks = w.addresses(mesh.keys.len() + 1);
    let mut names = Names::up_to(LONGEST_NAME);
    let basis = crate::ShapeKey { name: "Basis".into(), ..Default::default() };
    for (i, (key, &place)) in std::iter::once(&basis).chain(&mesh.keys).zip(&blocks).enumerate() {
        let mut points = mesh.points.clone();
        for (at, offset) in &key.offsets {
            if let Some(p) = points.get_mut(*at as usize) {
                *p = cad_geom::affine::translated_point(*p, *offset);
            }
        }
        let data = w.raw(&mut d, &floats(points.into_iter().flatten()))?;
        let mut k = Record::new(schema, "KeyBlock")?;
        k.between(&blocks, i)?;
        k.floats("pos", &[i as f64 * 0.1])?;
        k.floats("curval", &[key.weight])?;
        k.floats("slidermin", &[key.weight.min(0.0)])?;
        k.floats("slidermax", &[key.weight.max(1.0)])?;
        k.int("totelem", mesh.points.len())?;
        k.int("uid", i + 1)?;
        k.ptr("data", data)?;
        k.text("name", &names.unique(&key.name, "Key"))?;
        w.data(&mut d, place, &k)?;
    }
    let mut key = Record::new(schema, "Key")?;
    key.id("KE", "Key", 0)?;
    key.list("block", &blocks)?;
    key.ptr("refkey", blocks.first().copied().unwrap_or(0))?;
    key.ptr("from", mesh_at)?;
    key.int("totkey", blocks.len())?;
    key.int("elemsize", 12)?;
    // How one element is made: three numbers of kind 4.
    key.set("elemstr", &[3, 4])?;
    key.byte("type", 1)?;
    key.int("uidgen", blocks.len() + 1)?;
    w.put(b"KE\0\0", at, &key, d)
}

/// A node's flag: its options are shown, and its values are set. Without the second a node starts
/// over with a new one's.
const NODE: usize = 1 << 1 | 1 << 16;

/// What a node's socket holds.
enum Held {
    Number(f64),
    Color([f64; 3]),
    Vector([f64; 3]),
    Shader,
}

/// A node being written, with the addresses of its sockets by name.
struct NodeAt {
    at: u64,
    sockets: HashMap<(&'static str, bool), u64>,
}

/// A material's nodes and links as they are made.
struct Graph<'w, 's> {
    w: &'w mut Writer<'s>,
    nodes: Vec<(u64, Record<'s>, Datablock)>,
    links: Vec<[u64; 4]>,
}

impl<'s> Graph<'_, 's> {
    /// A node with its inputs and outputs; `extra` fills in what is its own.
    fn node(
        &mut self,
        kind: (&'static str, u16, &str),
        place: (f64, f64),
        inputs: &[(&'static str, Held)],
        outputs: &[(&'static str, Held)],
        extra: impl FnOnce(&mut Writer<'s>, &mut Record<'s>, &mut Datablock) -> Result<()>,
    ) -> Result<NodeAt> {
        let schema = self.w.schema;
        let mut d = Datablock { data: Vec::new() };
        let at = self.w.address();
        let mut n = Record::new(schema, "bNode")?;
        let (idname, code, name) = kind;
        let count = self.nodes.len();
        n.text("name", &if count == 0 { name.to_string() } else { format!("{name}.{count:03}") })?;
        n.int("identifier", count + 1)?;
        n.text("idname", idname)?;
        n.short("type", code)?;
        n.short("ui_order", count as u16)?;
        n.floats("locx", &[place.0])?;
        n.floats("locy", &[place.1])?;
        n.floats("width", &[240.0])?;
        n.floats("height", &[100.0])?;
        n.int("flag", NODE)?;
        let mut sockets = HashMap::new();
        for (field, list, out) in [("inputs", inputs, false), ("outputs", outputs, true)] {
            let places = self.w.addresses(list.len());
            for (i, ((name, held), &at)) in list.iter().zip(&places).enumerate() {
                let mut s = Record::new(schema, "bNodeSocket")?;
                s.between(&places, i)?;
                s.text("identifier", name)?;
                s.text("name", name)?;
                s.short("limit", if out { 4095 } else { 1 })?;
                s.short("in_out", if out { 2 } else { 1 })?;
                let (code, idname, value) = match held {
                    Held::Number(v) => {
                        let mut value = Record::new(schema, "bNodeSocketValueFloat")?;
                        value.floats("value", &[*v])?;
                        value.floats("min", &[-f64::from(f32::MAX)])?;
                        value.floats("max", &[f64::from(f32::MAX)])?;
                        (0, "NodeSocketFloat", Some(value))
                    }
                    Held::Vector(v) => {
                        let mut value = Record::new(schema, "bNodeSocketValueVector")?;
                        value.floats("value", v)?;
                        value.floats("min", &[-f64::from(f32::MAX)])?;
                        value.floats("max", &[f64::from(f32::MAX)])?;
                        (1, "NodeSocketVector", Some(value))
                    }
                    Held::Color([r, g, b]) => {
                        let mut value = Record::new(schema, "bNodeSocketValueRGBA")?;
                        value.floats("value", &[*r, *g, *b, 1.0])?;
                        (2, "NodeSocketColor", Some(value))
                    }
                    Held::Shader => (3, "NodeSocketShader", None),
                };
                s.short("type", code)?;
                s.text("idname", idname)?;
                if let Some(value) = value {
                    let place = self.w.address();
                    s.ptr("default_value", place)?;
                    self.w.data(&mut d, place, &value)?;
                }
                self.w.data(&mut d, at, &s)?;
                sockets.insert((*name, out), at);
            }
            n.list(field, &places)?;
        }
        extra(self.w, &mut n, &mut d)?;
        self.nodes.push((at, n, d));
        Ok(NodeAt { at, sockets })
    }

    fn link(&mut self, from: &NodeAt, output: &'static str, to: &NodeAt, input: &'static str) {
        if let (Some(a), Some(b)) = (from.sockets.get(&(output, true)), to.sockets.get(&(input, false))) {
            self.links.push([from.at, to.at, *a, *b]);
        }
    }

    /// The nodes that show `map`, from its coordinates to the socket that gives its value.
    fn texture(&mut self, map: &Map, image: u64, row: f64) -> Result<(NodeAt, &'static str)> {
        let texture = self.node(
            ("ShaderNodeTexImage", 143, "Image Texture"),
            (-700.0, row),
            &[("Vector", Held::Vector([0.0; 3]))],
            &[("Color", Held::Color([0.0; 3])), ("Alpha", Held::Number(0.0))],
            |w, n, d| {
                n.ptr("id", image)?;
                let place = w.address();
                let mut mapping = Record::new(w.schema, "TexMapping")?;
                mapping.floats("size", &[1.0; 3])?;
                mapping.floats("max", &[1.0; 3])?;
                mapping.floats("mat", cad_geom::affine::IDENTITY.as_flattened())?;
                for (field, axis) in [("projx", 1), ("projy", 2), ("projz", 3)] {
                    mapping.byte(field, axis)?;
                }
                let mut base = Record::new(w.schema, "NodeTexBase")?;
                base.set("tex_mapping", &mapping.bytes)?;
                let mut storage = Record::new(w.schema, "NodeTexImage")?;
                storage.set("base", &base.bytes)?;
                w.data(d, place, &storage)?;
                n.ptr("storage", place)
            },
        )?;
        let coordinates = if map.uv.is_some() || !map.is_plain() {
            let name = map.uv.clone().unwrap_or_default();
            Some(self.node(("ShaderNodeUVMap", 187, "UV Map"), (-1200.0, row), &[], &[("UV", Held::Vector([0.0; 3]))], |w, n, d| {
                let place = w.address();
                let mut storage = Record::new(w.schema, "NodeShaderUVMap")?;
                storage.text("uv_map", &name)?;
                w.data(d, place, &storage)?;
                n.ptr("storage", place)
            })?)
        } else {
            None
        };
        if let Some(from) = coordinates {
            if map.is_plain() {
                self.link(&from, "UV", &texture, "Vector");
            } else {
                let mapping = self.node(
                    ("ShaderNodeMapping", 109, "Mapping"),
                    (-950.0, row),
                    &[
                        ("Vector", Held::Vector([0.0; 3])),
                        ("Location", Held::Vector([map.offset[0], map.offset[1], 0.0])),
                        ("Rotation", Held::Vector([0.0, 0.0, map.turn])),
                        ("Scale", Held::Vector([map.scale[0], map.scale[1], 1.0])),
                    ],
                    &[("Vector", Held::Vector([0.0; 3]))],
                    |_, _, _| Ok(()),
                )?;
                self.link(&from, "UV", &mapping, "Vector");
                self.link(&mapping, "Vector", &texture, "Vector");
            }
        }
        let picked = match map.pick {
            Pick::Color => (texture, "Color"),
            Pick::Alpha => (texture, "Alpha"),
            Pick::Red | Pick::Green | Pick::Blue => {
                let parts = self.node(
                    ("ShaderNodeSeparateColor", 712, "Separate Color"),
                    (-400.0, row),
                    &[("Color", Held::Color([0.8; 3]))],
                    &[("Red", Held::Number(0.0)), ("Green", Held::Number(0.0)), ("Blue", Held::Number(0.0))],
                    |_, _, _| Ok(()),
                )?;
                self.link(&texture, "Color", &parts, "Color");
                (
                    parts,
                    if map.pick == Pick::Red {
                        "Red"
                    } else if map.pick == Pick::Green {
                        "Green"
                    } else {
                        "Blue"
                    },
                )
            }
        };
        if !map.invert {
            return Ok(picked);
        }
        let invert = self.node(
            ("ShaderNodeInvert", 119, "Invert Color"),
            (-200.0, row),
            &[("Fac", Held::Number(1.0)), ("Color", Held::Color([0.0; 3]))],
            &[("Color", Held::Color([0.0; 3]))],
            |_, _, _| Ok(()),
        )?;
        self.link(&picked.0, picked.1, &invert, "Color");
        Ok((invert, "Color"))
    }
}

fn write_material(w: &mut Writer<'_>, m: &Material, name: &str, images: &[u64]) -> Result<u64> {
    let schema = w.schema;
    let (at, tree_at) = (w.address(), w.address());
    let mut record = Record::new(schema, "Material")?;
    record.id("MA", name, 0)?;
    record.floats("r", &[m.color[0]])?;
    record.floats("g", &[m.color[1]])?;
    record.floats("b", &[m.color[2]])?;
    record.floats("a", &[1.0])?;
    record.floats("roughness", &[m.roughness])?;
    record.floats("metallic", &[m.metallic])?;
    record.floats("alpha_threshold", &[0.5])?;
    record.byte("use_nodes", 1)?;
    if m.opacity < 1.0 {
        // Seen through, in both ways the program has of saying so.
        record.byte("surface_render_method", 1)?;
        record.byte("blend_method", 5)?;
    }
    record.ptr("nodetree", tree_at)?;
    let mut g = Graph { w, nodes: Vec::new(), links: Vec::new() };
    let strength = m.emission.iter().copied().fold(0.0, f64::max);
    let light = if strength > 0.0 { m.emission.map(|v| v / strength) } else { [1.0; 3] };
    let shader = g.node(
        ("ShaderNodeBsdfPrincipled", 193, "Principled BSDF"),
        (10.0, 300.0),
        &[
            ("Base Color", Held::Color(m.color)),
            ("Metallic", Held::Number(m.metallic)),
            ("Roughness", Held::Number(m.roughness)),
            ("IOR", Held::Number(m.ior)),
            ("Alpha", Held::Number(m.opacity)),
            ("Transmission Weight", Held::Number(m.transmission)),
            ("Normal", Held::Vector([0.0; 3])),
            ("Specular IOR Level", Held::Number(0.5)),
            ("Emission Color", Held::Color(light)),
            ("Emission Strength", Held::Number(strength)),
        ],
        &[("BSDF", Held::Shader)],
        // Its light scattering models, as a new node has them.
        |_, n, _| {
            n.short("custom1", 4)?;
            n.short("custom2", 4)
        },
    )?;
    let output = g.node(
        ("ShaderNodeOutputMaterial", 124, "Material Output"),
        (300.0, 300.0),
        &[("Surface", Held::Shader), ("Volume", Held::Shader), ("Displacement", Held::Vector([0.0; 3]))],
        &[],
        // The output in use.
        |_, n, _| n.int("flag", NODE | 1 << 6),
    )?;
    g.link(&shader, "BSDF", &output, "Surface");
    for (row, (channel, map)) in m.maps.iter().enumerate() {
        let Some(&image) = images.get(map.texture) else { continue };
        let input = match channel {
            Channel::Color => "Base Color",
            Channel::Opacity => "Alpha",
            Channel::Metallic => "Metallic",
            Channel::Roughness => "Roughness",
            Channel::Normal => "Normal",
            Channel::Emission => "Emission Color",
            // The surface has no input for it.
            Channel::Occlusion => continue,
        };
        let (from, socket) = g.texture(map, image, 300.0 - 300.0 * row as f64)?;
        if *channel == Channel::Normal {
            let uv = map.uv.clone().unwrap_or_default();
            let bend = g.node(
                ("ShaderNodeNormalMap", 175, "Normal Map"),
                (-200.0, 300.0 - 300.0 * row as f64),
                &[("Strength", Held::Number(map.strength)), ("Color", Held::Color([0.5, 0.5, 1.0]))],
                &[("Normal", Held::Vector([0.0; 3]))],
                |w, n, d| {
                    let place = w.address();
                    let mut storage = Record::new(w.schema, "NodeShaderNormalMap")?;
                    storage.text("uv_map", &uv)?;
                    w.data(d, place, &storage)?;
                    n.ptr("storage", place)
                },
            )?;
            g.link(&from, socket, &bend, "Color");
            g.link(&bend, "Normal", &shader, "Normal");
        } else {
            g.link(&from, socket, &shader, input);
        }
    }
    let Graph { w, nodes, links } = g;
    let mut d = Datablock { data: Vec::new() };
    let mut tree = Record::new(schema, "bNodeTree")?;
    tree.id("NT", "Shader Nodetree", 1024)?;
    tree.ptr("owner_id", at)?;
    tree.text("idname", "ShaderNodeTree")?;
    let places: Vec<u64> = nodes.iter().map(|n| n.0).collect();
    let link_places = w.addresses(links.len());
    tree.list("nodes", &places)?;
    tree.list("links", &link_places)?;
    w.data(&mut d, tree_at, &tree)?;
    for (i, (at, mut node, data)) in nodes.into_iter().enumerate() {
        node.between(&places, i)?;
        w.data(&mut d, at, &node)?;
        d.data.extend(data.data);
    }
    for (i, ([from, to, output, input], &at)) in links.iter().zip(&link_places).enumerate() {
        let mut link = Record::new(schema, "bNodeLink")?;
        link.between(&link_places, i)?;
        link.ptr("fromnode", *from)?;
        link.ptr("tonode", *to)?;
        link.ptr("fromsock", *output)?;
        link.ptr("tosock", *input)?;
        // Valid.
        link.int("flag", 2)?;
        w.data(&mut d, at, &link)?;
    }
    w.put(b"MA\0\0", at, &record, d)?;
    Ok(at)
}
