//! A mesh asset (`.asset`, class 43): its vertex and index buffers and blend shapes, in Unity's
//! frame (metres, Y up, left-handed).

use super::yaml::Yaml;
use crate::{ColorLayer, Error, Mesh, Result, ShapeKey, UvLayer, limits};

/// The vertex channels, by their place in the list.
const POSITION: usize = 0;
const NORMAL: usize = 1;
const COLOR: usize = 3;
const FIRST_UV: usize = 4;
const UVS: usize = 8;

fn bad(name: &str, why: &str) -> Error {
    Error::Invalid(format!("the Unity mesh \"{name}\" {why}"))
}

fn hex(text: &str) -> Option<Vec<u8>> {
    let digit = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let (pairs, rest) = text.as_bytes().as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    pairs.iter().map(|&[a, b]| Some(digit(a)? << 4 | digit(b)?)).collect()
}

/// A half-precision number.
fn half(bits: u16) -> f64 {
    let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
    let (exponent, fraction) = (i32::from(bits >> 10 & 0x1f), f64::from(bits & 0x3ff));
    let two = |n: i32| if n >= 0 { f64::from(1u32 << n) } else { 1.0 / f64::from(1u32 << -n) };
    match exponent {
        0 => sign * fraction * two(-24),
        31 => f64::NAN,
        _ => sign * (1.0 + fraction / 1024.0) * two(exponent - 15),
    }
}

/// Bytes of one number of a format.
fn width(format: usize) -> Option<usize> {
    Some(match format {
        0 | 10 | 11 => 4,
        1 | 4 | 5 | 8 | 9 => 2,
        2 | 3 | 6 | 7 => 1,
        _ => return None,
    })
}

fn number(bytes: &[u8], format: usize) -> Option<f64> {
    let short = || bytes.first_chunk::<2>().copied();
    let word = || bytes.first_chunk::<4>().copied();
    Some(match format {
        0 => f32::from_le_bytes(word()?).into(),
        1 => half(u16::from_le_bytes(short()?)),
        2 => f64::from(*bytes.first()?) / 255.0,
        3 => (f64::from(bytes.first()?.cast_signed()) / 127.0).max(-1.0),
        4 => f64::from(u16::from_le_bytes(short()?)) / 65535.0,
        5 => (f64::from(i16::from_le_bytes(short()?)) / 32767.0).max(-1.0),
        6 => (*bytes.first()?).into(),
        7 => bytes.first()?.cast_signed().into(),
        8 => u16::from_le_bytes(short()?).into(),
        9 => i16::from_le_bytes(short()?).into(),
        10 => u32::from_le_bytes(word()?).into(),
        _ => i32::from_le_bytes(word()?).into(),
    })
}

/// One channel's values, `N` numbers a vertex; `None` when the mesh has none.
struct Channels<'a> {
    list: Vec<(usize, usize, usize, usize)>,
    /// Each stream's start and spacing.
    streams: [(usize, usize); 4],
    data: &'a [u8],
    count: usize,
}

impl<'a> Channels<'a> {
    fn new(vertex: &Yaml, data: &'a [u8], count: usize) -> Option<Self> {
        let list: Vec<_> = vertex
            .get("m_Channels")
            .list()
            .iter()
            // The high bits of a dimension say how a shader takes it.
            .map(|c| (c.size("stream"), c.size("offset"), c.size("format"), c.size("dimension") & 0xf))
            .collect();
        let mut streams = [(0usize, 0usize); 4];
        for (stream, offset, format, dimension) in &list {
            if *dimension > 0 {
                let end = offset.checked_add(width(*format)?.checked_mul(*dimension)?)?;
                let slot = streams.get_mut(*stream)?;
                slot.1 = slot.1.max(end.next_multiple_of(4));
            }
        }
        // Streams follow one another, each at a multiple of 16.
        let mut at = 0usize;
        for slot in &mut streams {
            slot.0 = at;
            at = at.checked_add(slot.1.checked_mul(count)?)?.checked_next_multiple_of(16)?;
        }
        Some(Self { list, streams, data, count })
    }

    fn read<const N: usize>(&self, channel: usize, fill: f64) -> Option<Vec<[f64; N]>> {
        let &(stream, offset, format, dimension) = self.list.get(channel).filter(|c| c.3 > 0)?;
        let &(start, stride) = self.streams.get(stream)?;
        let size = width(format)?;
        (0..self.count)
            .map(|v| {
                let mut out = [fill; N];
                for (k, value) in out.iter_mut().enumerate().take(dimension) {
                    let at = start.checked_add(v.checked_mul(stride)?)?.checked_add(offset + k * size)?;
                    *value = number(self.data.get(at..at + size)?, format)?;
                }
                Some(out)
            })
            .collect()
    }
}

/// The mesh of an asset's fields.
pub(super) fn read(fields: &Yaml) -> Result<Mesh> {
    let name = fields.get("m_Name").text().to_string();
    let vertex = fields.get("m_VertexData");
    let count = vertex.size("m_VertexCount");
    if count > limits::MAX_POINTS {
        return Err(bad(&name, "is too large"));
    }
    if fields.size("m_MeshCompression") != 0 {
        return Err(Error::Unsupported(format!("the compressed Unity mesh \"{name}\"; turn its Mesh Compression off")));
    }
    if !fields.get("m_StreamData").get("path").text().is_empty() {
        return Err(Error::Unsupported(format!("the Unity mesh \"{name}\", whose data is in another file")));
    }
    let data = hex(vertex.get("_typelessdata").text()).ok_or_else(|| bad(&name, "has data that can't be read"))?;
    let channels = Channels::new(vertex, &data, count).ok_or_else(|| bad(&name, "has vertex data of an unknown kind"))?;
    let points = channels.read::<3>(POSITION, 0.0).ok_or_else(|| bad(&name, "has no positions"))?;
    let indices = hex(fields.get("m_IndexBuffer").text()).ok_or_else(|| bad(&name, "has an index buffer that can't be read"))?;
    let wide = fields.size("m_IndexFormat") == 1;
    let index = |at: usize| -> Option<u32> {
        if wide {
            Some(u32::from_le_bytes(*indices.get(at.checked_mul(4)?..)?.first_chunk()?))
        } else {
            Some(u16::from_le_bytes(*indices.get(at.checked_mul(2)?..)?.first_chunk()?).into())
        }
    };
    let mut mesh = Mesh { name: name.clone(), points, starts: vec![0], ..Default::default() };
    let mut slots = Vec::new();
    for (slot, part) in fields.get("m_SubMeshes").list().iter().enumerate() {
        let sides = match part.size("topology") {
            0 => 3,
            2 => 4,
            // Lines, points and strips have no faces of their own.
            _ => continue,
        };
        let first = part.size("firstByte") / if wide { 4 } else { 2 };
        let base = part.size("baseVertex") as u32;
        for face in 0..part.size("indexCount") / sides {
            let corners: Option<Vec<u32>> =
                (0..sides).map(|k| index(first.checked_add(face * sides + k)?)?.checked_add(base).filter(|v| (*v as usize) < count)).collect();
            mesh.corners.extend(corners.ok_or_else(|| bad(&name, "names a vertex that is not there"))?);
            mesh.starts.push(mesh.corners.len() as u32);
            slots.push(slot as u32);
        }
    }
    if mesh.corners.is_empty() {
        return Err(bad(&name, "has no faces"));
    }
    if slots.iter().any(|&s| s != 0) {
        mesh.face_slots = slots;
    }
    fn at_corners<T: Copy>(mesh: &Mesh, values: &[T]) -> Vec<T> {
        mesh.corners.iter().filter_map(|&v| values.get(v as usize).copied()).collect()
    }
    if let Some(normals) = channels.read::<3>(NORMAL, 0.0) {
        mesh.normals =
            at_corners(&mesh, &normals).into_iter().map(|n| cad_geom::vector::length_and_unit(n).map_or([0.0, 0.0, 1.0], |(_, unit)| unit)).collect();
        mesh.smooth = vec![true; mesh.face_count()];
    }
    // Vertex colours are used as they are, which for a colour means sRGB.
    if let Some(colors) = channels.read::<4>(COLOR, 1.0) {
        let linear = |[r, g, b, a]: [f64; 4]| [r, g, b].map(solidcraft_color::srgb::decode).into_iter().chain([a]).collect::<Vec<_>>();
        let colors: Vec<[f64; 4]> = colors.into_iter().filter_map(|c| linear(c).try_into().ok()).collect();
        mesh.colors.push(ColorLayer { name: "Color".into(), colors: at_corners(&mesh, &colors) });
    }
    for uv in 0..UVS {
        if let Some(coords) = channels.read::<2>(FIRST_UV + uv, 0.0) {
            let name = if uv == 0 { "UVMap".to_string() } else { format!("UVMap{}", uv + 1) };
            mesh.uvs.push(UvLayer { name, coords: at_corners(&mesh, &coords) });
        }
    }
    keys(fields.get("m_Shapes"), &mut mesh);
    Ok(weld(mesh))
}

fn keys(shapes: &Yaml, mesh: &mut Mesh) {
    let moved = shapes.get("vertices").list();
    let frames = shapes.get("shapes").list();
    for channel in shapes.get("channels").list() {
        // The last frame is the shape at full weight.
        let last = (channel.size("frameIndex") + channel.size("frameCount")).checked_sub(1);
        let Some(frame) = last.and_then(|i| frames.get(i)) else { continue };
        let first = frame.size("firstVertex");
        let end = first.saturating_add(frame.size("vertexCount")).min(moved.len());
        let offsets = moved
            .get(first..end)
            .unwrap_or_default()
            .iter()
            .map(|v| (v.size("index") as u32, v.get("vertex").reals(["x", "y", "z"], 0.0)))
            .filter(|(at, offset)| (*at as usize) < mesh.points.len() && *offset != [0.0; 3])
            .collect();
        mesh.keys.push(ShapeKey { name: channel.get("name").text().to_string(), offsets, weight: 0.0 });
    }
}

/// Unity gives each corner with its own normal or texture coordinate its own vertex; those at one
/// place that move together are one point again, so that the surface is closed.
fn weld(mut mesh: Mesh) -> Mesh {
    use std::collections::HashMap;
    let bits = |p: [f64; 3]| p.map(|v| (v + 0.0).to_bits());
    let mut moves: Vec<Vec<(usize, [u64; 3])>> = vec![Vec::new(); mesh.points.len()];
    for (k, key) in mesh.keys.iter().enumerate() {
        for (at, offset) in &key.offsets {
            if let Some(list) = moves.get_mut(*at as usize) {
                list.push((k, bits(*offset)));
            }
        }
    }
    let mut places: HashMap<([u64; 3], Vec<(usize, [u64; 3])>), u32> = HashMap::new();
    let mut points = Vec::new();
    let to: Vec<u32> = mesh
        .points
        .iter()
        .zip(moves)
        .map(|(p, moves)| {
            let next = points.len() as u32;
            *places.entry((bits(*p), moves)).or_insert_with(|| {
                points.push(*p);
                next
            })
        })
        .collect();
    let place = |at: u32| to.get(at as usize).copied().unwrap_or(0);
    for corner in &mut mesh.corners {
        *corner = place(*corner);
    }
    for key in &mut mesh.keys {
        for (at, _) in &mut key.offsets {
            *at = place(*at);
        }
        key.offsets.sort_by_key(|(at, _)| *at);
        key.offsets.dedup_by_key(|(at, _)| *at);
    }
    mesh.points = points;
    mesh
}
