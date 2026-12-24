//! A Wavefront OBJ and MTL from a GLB: the shapes (in their rest pose), texture coordinates, normals and the base
//! colour and normal pictures. Skinning, animation and the other material settings are left out.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;

type Mat = [f32; 16];

const IDENTITY: Mat = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];

fn mul(a: &Mat, b: &Mat) -> Mat {
    // Column-major, as glTF stores them.
    let mut out = [0.0; 16];
    for col in 0..4 {
        for row in 0..4 {
            out[col * 4 + row] = (0..4).map(|k| a[k * 4 + row] * b[col * 4 + k]).sum();
        }
    }
    out
}

fn local(node: &Value) -> Mat {
    let floats = |key: &str, len: usize| -> Option<Vec<f32>> {
        let list = node[key].as_array()?;
        (list.len() == len).then(|| list.iter().map(|v| v.as_f64().unwrap_or(0.0) as f32).collect())
    };
    if let Some(matrix) = floats("matrix", 16) {
        return matrix.try_into().unwrap_or(IDENTITY);
    }
    let t = floats("translation", 3).unwrap_or(vec![0.0; 3]);
    let r = floats("rotation", 4).unwrap_or(vec![0.0, 0.0, 0.0, 1.0]);
    let s = floats("scale", 3).unwrap_or(vec![1.0; 3]);
    let (x, y, z, w) = (r[0], r[1], r[2], r[3]);
    let rot = [
        1. - 2. * (y * y + z * z),
        2. * (x * y + z * w),
        2. * (x * z - y * w),
        0.,
        2. * (x * y - z * w),
        1. - 2. * (x * x + z * z),
        2. * (y * z + x * w),
        0.,
        2. * (x * z + y * w),
        2. * (y * z - x * w),
        1. - 2. * (x * x + y * y),
        0.,
        0.,
        0.,
        0.,
        1.,
    ];
    let mut m = rot;
    for col in 0..3 {
        for row in 0..3 {
            m[col * 4 + row] *= s[col];
        }
    }
    m[12] = t[0];
    m[13] = t[1];
    m[14] = t[2];
    m
}

struct Glb {
    json: Value,
    bin: Vec<u8>,
}

fn read_glb(bytes: &[u8]) -> Result<Glb> {
    ensure!(bytes.len() >= 20 && &bytes[..4] == b"glTF", "not a GLB file");
    let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
    let (mut at, mut json, mut bin) = (12, None, Vec::new());
    while at + 8 <= bytes.len() {
        let (len, kind) = (word(at), word(at + 4));
        let chunk = bytes
            .get(at + 8..at + 8 + len)
            .context("a chunk of the GLB is cut short")?;
        match kind {
            0x4E4F_534A => json = Some(serde_json::from_slice(chunk)?),
            0x004E_4942 => bin = chunk.to_vec(),
            _ => {}
        }
        at += 8 + len;
    }
    Ok(Glb {
        json: json.context("the GLB has no JSON chunk")?,
        bin,
    })
}

impl Glb {
    /// Accessor `index` as rows of floats (integers converted as they are).
    fn floats(&self, index: usize) -> Result<Vec<Vec<f32>>> {
        let accessor = &self.json["accessors"][index];
        let count = accessor["count"].as_u64().context("accessor without a count")? as usize;
        let width = match accessor["type"].as_str() {
            Some("SCALAR") => 1,
            Some("VEC2") => 2,
            Some("VEC3") => 3,
            Some("VEC4") => 4,
            other => bail!("accessor type {other:?} is not read"),
        };
        let kind = accessor["componentType"].as_u64().unwrap_or(0);
        let size = match kind {
            5120 | 5121 => 1,
            5122 | 5123 => 2,
            5125 | 5126 => 4,
            other => bail!("component type {other} is not read"),
        };
        let Some(view) = accessor["bufferView"].as_u64() else {
            return Ok(vec![vec![0.0; width]; count]);
        };
        let view = &self.json["bufferViews"][view as usize];
        let start =
            view["byteOffset"].as_u64().unwrap_or(0) as usize + accessor["byteOffset"].as_u64().unwrap_or(0) as usize;
        let stride = view["byteStride"]
            .as_u64()
            .map_or(width * size, |stride| stride as usize);
        let mut rows = Vec::with_capacity(count);
        for item in 0..count {
            let mut row = Vec::with_capacity(width);
            for part in 0..width {
                let at = start + item * stride + part * size;
                let raw = self
                    .bin
                    .get(at..at + size)
                    .context("an accessor reaches past the data")?;
                row.push(match kind {
                    5120 => raw[0] as i8 as f32,
                    5121 => raw[0] as f32,
                    5122 => i16::from_le_bytes([raw[0], raw[1]]) as f32,
                    5123 => u16::from_le_bytes([raw[0], raw[1]]) as f32,
                    5125 => u32::from_le_bytes(raw.try_into().unwrap()) as f32,
                    _ => f32::from_le_bytes(raw.try_into().unwrap()),
                });
            }
            rows.push(row);
        }
        Ok(rows)
    }

    fn indices(&self, index: usize) -> Result<Vec<u32>> {
        let accessor = &self.json["accessors"][index];
        if accessor["componentType"].as_u64() == Some(5125) {
            // Read as u32 directly: f32 loses precision above 2^24.
            let view =
                &self.json["bufferViews"][accessor["bufferView"].as_u64().context("indices without data")? as usize];
            let start = view["byteOffset"].as_u64().unwrap_or(0) as usize
                + accessor["byteOffset"].as_u64().unwrap_or(0) as usize;
            let count = accessor["count"].as_u64().unwrap_or(0) as usize;
            let raw = self
                .bin
                .get(start..start + count * 4)
                .context("indices reach past the data")?;
            return Ok(raw.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect());
        }
        Ok(self.floats(index)?.into_iter().map(|row| row[0] as u32).collect())
    }
}

/// Writes `<glb without .glb>.obj` and `.mtl` beside `glb`; returns the OBJ's path.
pub fn write_obj(glb: &Path) -> Result<PathBuf> {
    let file = read_glb(&std::fs::read(glb)?)?;
    let json = &file.json;
    let stem = glb
        .file_stem()
        .context("the GLB has no name")?
        .to_string_lossy()
        .into_owned();
    let folder = glb.parent().context("the GLB has no folder")?;
    let (obj_path, mtl_path) = (folder.join(format!("{stem}.obj")), folder.join(format!("{stem}.mtl")));

    // World matrix of every node that has a mesh. A skinned mesh is in its rest pose already.
    let nodes = json["nodes"].as_array().cloned().unwrap_or_default();
    let mut placed: Vec<(usize, Mat)> = Vec::new();
    let mut todo: Vec<(usize, Mat)> =
        match json["scenes"][json["scene"].as_u64().unwrap_or(0) as usize]["nodes"].as_array() {
            Some(roots) => roots
                .iter()
                .filter_map(Value::as_u64)
                .map(|n| (n as usize, IDENTITY))
                .collect(),
            None => (0..nodes.len()).map(|n| (n, IDENTITY)).collect(),
        };
    let mut seen = vec![false; nodes.len()];
    while let Some((index, parent)) = todo.pop() {
        let Some(node) = nodes.get(index) else { continue };
        if std::mem::replace(&mut seen[index], true) {
            continue;
        }
        let world = mul(&parent, &local(node));
        if let Some(mesh) = node["mesh"].as_u64() {
            placed.push((mesh as usize, if node.get("skin").is_some() { IDENTITY } else { world }));
        }
        for child in node["children"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_u64)
        {
            todo.push((child as usize, world));
        }
    }
    placed.reverse();

    let mut obj = format!("# from {stem}.glb by gta6-extract\nmtllib {stem}.mtl\n");
    let (mut base_v, mut base_t, mut base_n) = (1usize, 1usize, 1usize);
    for (mesh_index, world) in placed {
        let mesh = &json["meshes"][mesh_index];
        let mesh_name = mesh["name"].as_str().map_or(format!("mesh{mesh_index}"), str::to_owned);
        for (part, primitive) in mesh["primitives"].as_array().into_iter().flatten().enumerate() {
            if primitive["mode"].as_u64().unwrap_or(4) != 4 {
                continue;
            }
            let attribute = |name: &str| primitive["attributes"][name].as_u64().map(|a| a as usize);
            let Some(position) = attribute("POSITION") else {
                continue;
            };
            let positions = file.floats(position)?;
            let uvs = attribute("TEXCOORD_0").map(|a| file.floats(a)).transpose()?;
            let normals = attribute("NORMAL").map(|a| file.floats(a)).transpose()?;
            let indices = match primitive["indices"].as_u64() {
                Some(a) => file.indices(a as usize)?,
                None => (0..positions.len() as u32).collect(),
            };
            writeln!(obj, "o {}_{part}", mesh_name.replace(char::is_whitespace, "_"))?;
            for p in &positions {
                let v = [p[0], p[1], p[2]];
                let x = world[0] * v[0] + world[4] * v[1] + world[8] * v[2] + world[12];
                let y = world[1] * v[0] + world[5] * v[1] + world[9] * v[2] + world[13];
                let z = world[2] * v[0] + world[6] * v[1] + world[10] * v[2] + world[14];
                writeln!(obj, "v {x} {y} {z}")?;
            }
            for uv in uvs.iter().flatten() {
                // OBJ counts texture rows from the bottom.
                writeln!(obj, "vt {} {}", uv[0], 1.0 - uv[1])?;
            }
            for n in normals.iter().flatten() {
                let x = world[0] * n[0] + world[4] * n[1] + world[8] * n[2];
                let y = world[1] * n[0] + world[5] * n[1] + world[9] * n[2];
                let z = world[2] * n[0] + world[6] * n[1] + world[10] * n[2];
                let length = (x * x + y * y + z * z).sqrt().max(1e-12);
                writeln!(obj, "vn {} {} {}", x / length, y / length, z / length)?;
            }
            if let Some(material) = primitive["material"].as_u64() {
                writeln!(obj, "usemtl material{material}")?;
            }
            let corner = |i: u32| {
                let (v, t, n) = (base_v + i as usize, base_t + i as usize, base_n + i as usize);
                match (uvs.is_some(), normals.is_some()) {
                    (true, true) => format!("{v}/{t}/{n}"),
                    (true, false) => format!("{v}/{t}"),
                    (false, true) => format!("{v}//{n}"),
                    (false, false) => format!("{v}"),
                }
            };
            for face in indices.as_chunks::<3>().0 {
                if face.iter().any(|&i| i as usize >= positions.len()) {
                    bail!("a face of {mesh_name} names a vertex it does not have");
                }
                writeln!(obj, "f {} {} {}", corner(face[0]), corner(face[1]), corner(face[2]))?;
            }
            base_v += positions.len();
            base_t += uvs.as_ref().map_or(0, Vec::len);
            base_n += normals.as_ref().map_or(0, Vec::len);
        }
    }

    let mut mtl = String::from("# from the GLB's materials: base colour and normal pictures only\n");
    for (index, material) in json["materials"].as_array().into_iter().flatten().enumerate() {
        writeln!(mtl, "\nnewmtl material{index}")?;
        let pbr = &material["pbrMetallicRoughness"];
        let colour: Vec<f64> = pbr["baseColorFactor"]
            .as_array()
            .map_or(vec![1.0; 4], |c| c.iter().map(|v| v.as_f64().unwrap_or(1.0)).collect());
        writeln!(mtl, "Kd {} {} {}", colour[0], colour[1], colour[2])?;
        if colour.get(3).is_some_and(|alpha| *alpha < 1.0) {
            writeln!(mtl, "d {}", colour[3])?;
        }
        let picture = |texture: &Value, tag: &str| -> Result<Option<String>> {
            let Some(texture) = texture["index"].as_u64() else {
                return Ok(None);
            };
            let Some(image) = json["textures"][texture as usize]["source"].as_u64() else {
                return Ok(None);
            };
            let image_json = &json["images"][image as usize];
            if let Some(uri) = image_json["uri"].as_str().filter(|uri| !uri.starts_with("data:")) {
                return Ok(Some(uri.replace("%20", " ")));
            }
            // A picture stored inside the GLB is written beside it.
            let Some(view) = image_json["bufferView"].as_u64() else {
                return Ok(None);
            };
            let view = &json["bufferViews"][view as usize];
            let start = view["byteOffset"].as_u64().unwrap_or(0) as usize;
            let length = view["byteLength"].as_u64().unwrap_or(0) as usize;
            let bytes = file
                .bin
                .get(start..start + length)
                .context("a picture reaches past the data")?;
            let ending = if image_json["mimeType"].as_str() == Some("image/jpeg") {
                "jpg"
            } else {
                "png"
            };
            let name = format!("{stem}_{tag}{image}.{ending}");
            std::fs::write(folder.join(&name), bytes)?;
            Ok(Some(name))
        };
        if let Some(name) = picture(&pbr["baseColorTexture"], "colour")? {
            writeln!(mtl, "map_Kd {name}")?;
        }
        if let Some(name) = picture(&material["normalTexture"], "normal")? {
            writeln!(mtl, "norm {name}\nmap_Bump {name}")?;
        }
    }
    std::fs::write(&obj_path, obj)?;
    std::fs::write(&mtl_path, mtl)?;
    Ok(obj_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A GLB with one triangle, made here: no game data.
    fn triangle() -> Vec<u8> {
        let mut bin = Vec::new();
        for v in [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
            bin.extend(v.to_le_bytes());
        }
        for i in [0u16, 1, 2, 0] {
            bin.extend(i.to_le_bytes());
        }
        let json = serde_json::json!({
            "asset": {"version": "2.0"},
            "scene": 0, "scenes": [{"nodes": [0]}],
            "nodes": [{"mesh": 0, "translation": [0.0, 0.0, 2.0]}],
            "meshes": [{"name": "tri", "primitives": [{"attributes": {"POSITION": 0}, "indices": 1, "material": 0}]}],
            "materials": [{"pbrMetallicRoughness": {"baseColorFactor": [1.0, 0.5, 0.25, 1.0]}}],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3"},
                {"bufferView": 1, "componentType": 5123, "count": 3, "type": "SCALAR"}
            ],
            "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 36}, {"buffer": 0, "byteOffset": 36, "byteLength": 6}],
            "buffers": [{"byteLength": bin.len()}]
        });
        let mut text = serde_json::to_vec(&json).unwrap();
        while !text.len().is_multiple_of(4) {
            text.push(b' ');
        }
        let total = 12 + 8 + text.len() + 8 + bin.len();
        let mut out = Vec::new();
        out.extend(b"glTF");
        out.extend(2u32.to_le_bytes());
        out.extend((total as u32).to_le_bytes());
        out.extend((text.len() as u32).to_le_bytes());
        out.extend(0x4E4F_534Au32.to_le_bytes());
        out.extend(text);
        out.extend((bin.len() as u32).to_le_bytes());
        out.extend(0x004E_4942u32.to_le_bytes());
        out.extend(bin);
        out
    }

    #[test]
    fn writes_a_triangle() {
        let dir = std::env::temp_dir().join(format!("gta6-extract-obj-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let glb = dir.join("tri.glb");
        std::fs::write(&glb, triangle()).unwrap();
        let obj = std::fs::read_to_string(write_obj(&glb).unwrap()).unwrap();
        assert!(obj.contains("v 1 0 2\n"), "{obj}");
        assert!(obj.contains("f 1 2 3\n"), "{obj}");
        let mtl = std::fs::read_to_string(dir.join("tri.mtl")).unwrap();
        assert!(mtl.contains("Kd 1 0.5 0.25"), "{mtl}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn refuses_what_is_not_a_glb() {
        assert!(read_glb(b"not a model at all").is_err());
    }
}
