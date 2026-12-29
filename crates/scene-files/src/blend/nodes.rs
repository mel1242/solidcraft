//! What a material's node tree comes to: the numbers, colours and images that reach its surface.

use std::collections::HashMap;

use cad_geom::uv_frame::UvFrame;

use super::dna::View;
use super::read::{Reader, id_name, own_list};
use crate::{Channel, Loader, Map, Material, Pick, Result};

/// Most nodes followed from one input.
const MAX_STEPS: usize = 64;

struct Tree<'f, 'a> {
    /// By address.
    nodes: HashMap<u64, NodeView<'f, 'a>>,
    /// The output each linked input takes its value from: input → (node, output).
    links: HashMap<u64, (u64, u64)>,
}

struct NodeView<'f, 'a> {
    view: View<'f, 'a>,
    kind: String,
    inputs: Vec<(u64, View<'f, 'a>)>,
    outputs: Vec<(u64, View<'f, 'a>)>,
}

impl<'f, 'a> NodeView<'f, 'a> {
    fn input(&self, names: &[&str]) -> Result<Option<(u64, View<'f, 'a>)>> {
        for name in names {
            for (at, socket) in &self.inputs {
                if socket.string("identifier")? == *name || socket.string("name")? == *name {
                    return Ok(Some((*at, *socket)));
                }
            }
        }
        Ok(None)
    }
}

impl<'f, 'a> Tree<'f, 'a> {
    fn read(tree: View<'f, 'a>) -> Result<Self> {
        let mut nodes = HashMap::new();
        for (at, view) in own_list(tree.nested("nodes")?, "bNode")? {
            let inputs = own_list(view.nested("inputs")?, "bNodeSocket")?;
            let outputs = own_list(view.nested("outputs")?, "bNodeSocket")?;
            nodes.insert(at, NodeView { view, kind: view.string("idname")?, inputs, outputs });
        }
        let mut links = HashMap::new();
        for (_, link) in own_list(tree.nested("links")?, "bNodeLink")? {
            links.insert(link.ptr("tosock")?, (link.ptr("fromnode")?, link.ptr("fromsock")?));
        }
        Ok(Self { nodes, links })
    }

    fn from(&self, socket: u64) -> Option<(u64, &NodeView<'f, 'a>, String)> {
        let (node, output) = self.links.get(&socket)?;
        let view = self.nodes.get(node)?;
        let name = view.outputs.iter().find(|(at, _)| at == output).and_then(|(_, s)| s.string("identifier").ok()).unwrap_or_default();
        Some((*node, view, name))
    }

    /// The shader the active output shows.
    fn surface(&self) -> Result<Option<u64>> {
        // Bit 6 of a node's flag marks the output in use.
        let mut outputs: Vec<(&u64, &NodeView<'f, 'a>)> = self.nodes.iter().filter(|(_, n)| n.kind == "ShaderNodeOutputMaterial").collect();
        outputs.sort_by_key(|(at, n)| (n.view.uint("flag", 4).unwrap_or(0) & 1 << 6 == 0, **at));
        match outputs.first() {
            Some((_, node)) => Ok(node.input(&["Surface"])?.map(|(at, _)| at)),
            None => Ok(None),
        }
    }

    /// The first shader of one of `kinds` that `input` leads to, through mixes and groups' inputs.
    fn shader(&self, input: u64, kinds: &[&str]) -> Option<u64> {
        let mut waiting = vec![input];
        for _ in 0..MAX_STEPS {
            let socket = waiting.pop()?;
            let Some((at, node, _)) = self.from(socket) else { continue };
            if kinds.contains(&node.kind.as_str()) {
                return Some(at);
            }
            waiting.extend(node.inputs.iter().rev().map(|(at, _)| *at));
        }
        None
    }
}

/// The value an unlinked socket holds: one number, or several.
fn values(socket: View<'_, '_>) -> Result<Vec<f64>> {
    let at = socket.ptr("default_value")?;
    if at == 0 {
        return Ok(Vec::new());
    }
    let block = socket.local_block(at)?;
    let kind = socket.file.structs.get(block.sdna).map(|s| s.name.as_str()).unwrap_or_default();
    let view = |layout: &str| socket.view(block.bytes, layout);
    Ok(match kind {
        "bNodeSocketValueFloat" => view(kind)?.floats("value", 1)?,
        "bNodeSocketValueRGBA" => view(kind)?.floats("value", 4)?,
        "bNodeSocketValueVector" => view(kind)?.floats("value", 3)?,
        _ => Vec::new(),
    })
}

fn color(v: &[f64]) -> Option<[f64; 3]> {
    match v {
        [r, g, b, ..] => Some([*r, *g, *b]),
        [x] => Some([*x; 3]),
        _ => None,
    }
}

pub(super) fn material(r: &mut Reader<'_, '_>, v: View<'_, '_>, load: Loader<'_>) -> Result<Material> {
    let mut m = Material::new(id_name(v)?);
    let number = |field: &str| v.floats(field, 1).ok().and_then(|x| x.first().copied()).filter(|x| x.is_finite());
    let tree = v.ptr("nodetree")?;
    if v.field("use_nodes")?.first() == Some(&0) || tree == 0 {
        if let (Some(red), Some(green), Some(blue)) = (number("r"), number("g"), number("b")) {
            m.color = [red, green, blue];
        }
        m.metallic = number("metallic").unwrap_or(0.0).clamp(0.0, 1.0);
        m.roughness = number("roughness").unwrap_or(0.5).clamp(0.0, 1.0);
        return Ok(m);
    }
    let tree = Tree::read(v.view(v.data(tree)?, "bNodeTree")?)?;
    let Some(surface) = tree.surface()? else { return Ok(m) };
    let known = ["ShaderNodeBsdfPrincipled", "ShaderNodeBsdfDiffuse", "ShaderNodeEmission", "ShaderNodeBsdfGlossy", "ShaderNodeBsdfAnisotropic"];
    // The full surface first, whatever it is mixed with.
    let Some(shader) = tree.shader(surface, &known[..1]).or_else(|| tree.shader(surface, &known)) else {
        r.note(format!("\"{}\" has no surface this can read, so it is grey", m.name));
        return Ok(m);
    };
    let Some(node) = tree.nodes.get(&shader) else { return Ok(m) };
    let direct = tree.from(surface).is_some_and(|(at, ..)| at == shader);
    if !direct {
        r.note(format!("\"{}\" mixes several shaders: its main one is read", m.name));
    }
    let glows = node.kind == "ShaderNodeEmission";
    let mut input = |names: &[&str], channel: Channel, load: Loader<'_>| -> Result<Option<Vec<f64>>> {
        let Some((at, socket)) = node.input(names)? else { return Ok(None) };
        let (value, map) = follow(r, &tree, at, socket, channel, &m.name, load)?;
        if let Some(map) = map {
            m.maps.insert(channel, map);
        }
        Ok(value)
    };
    let base = input(&["Base Color", "Color"], if glows { Channel::Emission } else { Channel::Color }, &mut *load)?;
    let metallic = input(&["Metallic"], Channel::Metallic, &mut *load)?;
    let roughness = input(&["Roughness"], Channel::Roughness, &mut *load)?;
    let alpha = input(&["Alpha"], Channel::Opacity, &mut *load)?;
    let light = input(&["Emission Color", "Emission"], Channel::Emission, &mut *load)?;
    input(&["Normal"], Channel::Normal, &mut *load)?;
    let one = |v: Option<Vec<f64>>| v.and_then(|v| v.first().copied()).filter(|x| x.is_finite());
    let plain = |names: &[&str]| -> Result<Option<f64>> { Ok(one(node.input(names)?.map(|(_, s)| values(s)).transpose()?)) };
    let strength = plain(&["Emission Strength", "Strength"])?.unwrap_or(1.0).max(0.0);
    if let Some(ior) = plain(&["IOR"])?.filter(|v| *v > 0.0) {
        m.ior = ior;
    }
    if let Some(share) = plain(&["Transmission Weight", "Transmission"])? {
        m.transmission = share.clamp(0.0, 1.0);
    }
    let shown = base.as_deref().and_then(color).filter(|c| c.iter().all(|v| v.is_finite()));
    if glows {
        m.color = [0.0; 3];
        m.emission = shown.unwrap_or([1.0; 3]).map(|v| v.max(0.0) * strength);
    } else {
        m.color = shown.unwrap_or(m.color).map(|v| v.clamp(0.0, 1.0));
        m.metallic = one(metallic).unwrap_or(m.metallic).clamp(0.0, 1.0);
        m.roughness = one(roughness).unwrap_or(m.roughness).clamp(0.0, 1.0);
        m.opacity = one(alpha).unwrap_or(1.0).clamp(0.0, 1.0);
        m.emission = light.as_deref().and_then(color).map_or([0.0; 3], |c| c.map(|v| (v * strength).max(0.0)));
    }
    Ok(m)
}

/// What an input shows: its own value, and the image linked to it if any. A texture leaves the
/// value it covers as it is.
fn follow(
    r: &mut Reader<'_, '_>,
    tree: &Tree<'_, '_>,
    socket: u64,
    view: View<'_, '_>,
    channel: Channel,
    material: &str,
    load: Loader<'_>,
) -> Result<(Option<Vec<f64>>, Option<Map>)> {
    let own = values(view)?;
    let own = (!own.is_empty()).then_some(own);
    let (mut at, mut pick, mut invert, mut strength) = (socket, Pick::Color, false, 1.0);
    for _ in 0..MAX_STEPS {
        let Some((_, node, output)) = tree.from(at) else { return Ok((own, None)) };
        let next = match node.kind.as_str() {
            "ShaderNodeTexImage" => {
                let image = node.view.ptr("id")?;
                if image == 0 {
                    return Ok((own, None));
                }
                let Some(texture) = r.image(image, load)? else { return Ok((own, None)) };
                let mut map = Map { pick: if output == "Alpha" { Pick::Alpha } else { pick }, invert, strength, ..Map::new(texture) };
                if let Some((vector, _)) = node.input(&["Vector"])? {
                    coordinates(r, tree, vector, &mut map, material)?;
                }
                return Ok((own, Some(map)));
            }
            "ShaderNodeRGB" | "ShaderNodeValue" => {
                let value = node.outputs.first().map(|(_, s)| values(*s)).transpose()?;
                return Ok((value.or(own), None));
            }
            "ShaderNodeNormalMap" | "ShaderNodeBump" => {
                strength = node.input(&["Strength"])?.map(|(_, s)| values(s)).transpose()?.and_then(|v| v.first().copied()).unwrap_or(1.0);
                if node.kind == "ShaderNodeBump" {
                    r.note(format!("\"{material}\" has a height map for bumps, which is not read"));
                    return Ok((own, None));
                }
                node.input(&["Color"])?
            }
            "ShaderNodeSeparateColor" | "ShaderNodeSeparateRGB" => {
                pick = match output.as_str() {
                    "Red" | "R" => Pick::Red,
                    "Green" | "G" => Pick::Green,
                    _ => Pick::Blue,
                };
                node.input(&["Color", "Image"])?
            }
            "ShaderNodeInvert" => {
                // How much of it is turned over: a part of it is a mix of both, which no map says.
                let factor = node.input(&["Fac", "Factor"])?;
                let linked = factor.is_some_and(|(at, _)| tree.links.contains_key(&at));
                let share = factor.map(|(_, s)| values(s)).transpose()?.and_then(|v| v.first().copied()).unwrap_or(1.0);
                if linked || (share > 0.0 && share < 1.0) {
                    r.note(format!("a texture of \"{material}\" is inverted in part, which is not read: it is inverted by half or more, or not"));
                }
                invert ^= share >= 0.5;
                node.input(&["Color"])?
            }
            "NodeReroute" => node.inputs.first().copied(),
            // Whatever else changes the colour on the way is left out.
            _ => {
                let linked = node.inputs.iter().filter(|(at, s)| tree.links.contains_key(at) && s.uint("type", 2).is_ok_and(|t| t == 0 || t == 2));
                let linked = linked.max_by_key(|(_, s)| s.uint("type", 2).unwrap_or(0)).copied();
                r.note(format!("nodes that change a texture of \"{material}\" are left out ({})", node.view.string("name")?));
                linked
            }
        };
        match next {
            Some((input, _)) if tree.links.contains_key(&input) => at = input,
            Some((_, view)) if matches!(channel, Channel::Color | Channel::Emission) => {
                let value = values(view)?;
                return Ok((if value.is_empty() { own } else { Some(value) }, None));
            }
            _ => return Ok((own, None)),
        }
    }
    Ok((own, None))
}

/// How a texture's coordinates are made: the UV layer, and the mapping on the way.
fn coordinates(r: &mut Reader<'_, '_>, tree: &Tree<'_, '_>, input: u64, map: &mut Map, material: &str) -> Result<()> {
    let mut at = input;
    let mut mapped = false;
    for _ in 0..MAX_STEPS {
        let Some((_, node, output)) = tree.from(at) else { return Ok(()) };
        at = match node.kind.as_str() {
            "ShaderNodeMapping" if !mapped => {
                mapped = true;
                let vector = |name: &str| -> Result<Option<[f64; 3]>> {
                    Ok(node.input(&[name])?.map(|(_, s)| values(s)).transpose()?.as_deref().and_then(color))
                };
                let (place, turn, size) = (vector("Location")?, vector("Rotation")?, vector("Scale")?);
                let (place, turn, size) = (place.unwrap_or([0.0; 3]), turn.unwrap_or([0.0; 3]), size.unwrap_or([1.0; 3]));
                // Kind 0 places a point; kind 1 a texture, the other way round.
                let frame = UvFrame { scale: [size[0], size[1]], turn: turn[2], offset: [place[0], place[1]] };
                match node.view.uint("custom1", 2)? {
                    0 => map.place(frame),
                    1 if let Some(back) = frame.inverse() => map.place(back),
                    _ => r.note(format!("a texture of \"{material}\" is placed in a way that is not read")),
                }
                node.input(&["Vector"])?.map_or(0, |(at, _)| at)
            }
            "ShaderNodeUVMap" => {
                let storage = node.view.ptr("storage")?;
                if storage != 0 {
                    let name = node.view.view(node.view.data(storage)?, "NodeShaderUVMap")?.string("uv_map")?;
                    map.uv = Some(name).filter(|n| !n.is_empty());
                }
                return Ok(());
            }
            "NodeReroute" => node.inputs.first().map_or(0, |(at, _)| *at),
            "ShaderNodeTexCoord" if output == "UV" => return Ok(()),
            _ => {
                r.note(format!("a texture of \"{material}\" is not placed by texture coordinates"));
                return Ok(());
            }
        };
    }
    Ok(())
}
