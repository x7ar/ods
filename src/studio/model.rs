//! Figures from files: GLB, which every 3D program writes, and VRM, the same with a person in it.
//! They look at the mouse, speak with the microphone and type along, as far as the file has the parts.
use crate::lang::tr;
use serde_json::Value;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Imaging::GUID_WICPixelFormat32bppRGBA;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::*;

type V3 = [f32; 3];
/// Four columns, as in the file.
type M4 = [[f32; 4]; 4];

const SAME: M4 = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];
/// Pixels along each side of the picture.
const SIZE: u32 = 768;
/// How far away the camera is, in halves of what it sees.
const FAR: f32 = 4.5;
const MOST_VERTICES: usize = 2_000_000;
const MOST_BYTES: u64 = 400_000_000;

fn mul(a: &M4, b: &M4) -> M4 {
    std::array::from_fn(|c| std::array::from_fn(|r| (0..4).map(|k| a[k][r] * b[c][k]).sum()))
}

fn point(m: &M4, p: V3) -> V3 {
    std::array::from_fn(|r| m[0][r] * p[0] + m[1][r] * p[1] + m[2][r] * p[2] + m[3][r])
}

fn sub(a: V3, b: V3) -> V3 {
    std::array::from_fn(|i| a[i] - b[i])
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn unit<const N: usize>(a: [f32; N]) -> [f32; N] {
    let l = a.iter().map(|v| v * v).sum::<f32>().sqrt();
    if l > 1e-9 { a.map(|v| v / l) } else { a }
}

/// Moves, turns (a quaternion) and scales.
fn place(t: V3, q: [f32; 4], s: V3) -> M4 {
    let [x, y, z, w] = q;
    let turned = [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y + z * w), 2.0 * (x * z - y * w)],
        [2.0 * (x * y - z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z + x * w)],
        [2.0 * (x * z + y * w), 2.0 * (y * z - x * w), 1.0 - 2.0 * (x * x + y * y)],
    ];
    let column = |i: usize| [turned[i][0] * s[i], turned[i][1] * s[i], turned[i][2] * s[i], 0.0];
    [column(0), column(1), column(2), [t[0], t[1], t[2], 1.0]]
}

fn around(axis: V3, angle: f32) -> [f32; 4] {
    let (s, c) = (angle / 2.0).sin_cos();
    [axis[0] * s, axis[1] * s, axis[2] * s, c]
}

/// The shortest turn from one direction to another.
fn between(from: V3, to: V3) -> [f32; 4] {
    let (a, b) = (unit(from), unit(to));
    let dot: f32 = (0..3).map(|i| a[i] * b[i]).sum();
    if dot < -0.9999 {
        // Right behind: any axis across will do.
        return around(unit(cross(a, if a[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] })), std::f32::consts::PI);
    }
    let c = cross(a, b);
    unit([c[0], c[1], c[2], 1.0 + dot])
}

/// Turns what is already in its place around a point of it.
fn turn(m: &M4, about: V3, q: [f32; 4]) -> M4 {
    let mut t = place([0.0; 3], q, [1.0; 3]);
    let moved = sub(about, point(&t, about));
    t[3] = [moved[0], moved[1], moved[2], 1.0];
    mul(&t, m)
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Vertex {
    at: V3,
    normal: V3,
    uv: [f32; 2],
    color: [u8; 4],
    bones: [u16; 4],
    weights: [f32; 4],
    /// Where it goes when the mouth is open, and when the eyes are closed.
    mouth: V3,
    blink: V3,
}

struct Part {
    first: u32,
    count: u32,
    material: Material,
}

/// As the program on the graphics card reads it, and what else drawing needs.
#[repr(C)]
#[derive(Clone, Copy)]
struct Look {
    color: [f32; 4],
    glow: V3,
    cutoff: f32,
    textured: f32,
    unlit: f32,
    toon: f32,
    solid: f32,
}

#[derive(Clone, Copy)]
struct Material {
    look: Look,
    image: Option<usize>,
    blend: bool,
    both_sides: bool,
}

struct Node {
    parent: Option<usize>,
    t: V3,
    r: [f32; 4],
    s: V3,
    /// Instead of the three above.
    fixed: Option<M4>,
}

/// What moves a node: 0 its place, 1 its turn, 2 its size.
struct Channel {
    node: usize,
    what: usize,
    times: Vec<f32>,
    values: Vec<f32>,
    /// Holds each value until the next.
    steps: bool,
}

pub struct Motion {
    pub name: String,
    length: f32,
    channels: Vec<Channel>,
}

/// The nodes that move by themselves, where the file has them.
#[derive(Default)]
struct Person {
    head: Option<usize>,
    chest: Option<usize>,
    /// Upper and lower arm, left and right.
    arms: [[Option<usize>; 2]; 2],
}

pub struct Model {
    vertices: Vec<Vertex>,
    indices: Vec<u32>,
    parts: Vec<Part>,
    images: Vec<Option<(u32, u32, Vec<u8>)>>,
    nodes: Vec<Node>,
    /// Parents before their children.
    order: Vec<usize>,
    /// Nodes that vertices follow, and the matrix that comes before.
    bones: Vec<(usize, M4)>,
    pub motions: Vec<Motion>,
    person: Person,
    /// It looks away from the viewer, as older VRM files do.
    backwards: bool,
    /// The box it stands in, and how high its neck is.
    low: V3,
    high: V3,
    neck: f32,
}

/// What it does right now; the numbers mean the same as for the built-in figures.
#[derive(Clone, Copy, Default)]
pub struct Act {
    pub time: f32,
    pub mouth: f32,
    pub blink: f32,
    pub look: [f32; 2],
    pub left: f32,
    pub right: f32,
    /// How far it is turned, in radians.
    pub turned: f32,
    /// Which motion, counted from 1; 0 is the calmest there is.
    pub motion: u32,
    /// 0 all of it, 1 its upper half, 2 its face.
    pub view: u32,
}

// ---- Reading ----

struct File<'a> {
    json: &'a Value,
    data: &'a [u8],
}

fn index(v: &Value) -> Option<usize> {
    v.as_u64().map(|n| n as usize)
}

fn numbers<const N: usize>(v: &Value) -> Option<[f32; N]> {
    let list = v.as_array().filter(|l| l.len() == N)?;
    let out: [f32; N] = std::array::from_fn(|i| list[i].as_f64().unwrap_or(0.0) as f32);
    out.iter().all(|v| v.is_finite()).then_some(out)
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

impl File<'_> {
    fn view(&self, i: usize) -> Option<(&[u8], Option<usize>)> {
        let v = self.json["bufferViews"].get(i)?;
        // The one buffer inside the file; others would be files beside it.
        if index(&v["buffer"]) != Some(0) {
            return None;
        }
        let from = index(&v["byteOffset"]).unwrap_or(0);
        Some((self.data.get(from..from.checked_add(index(&v["byteLength"])?)?)?, index(&v["byteStride"])))
    }

    /// `count` rows of `wide` numbers.
    fn rows(&self, view: usize, from: usize, kind: u64, normal: bool, wide: usize, count: usize) -> Option<Vec<f32>> {
        let (bytes, stride) = self.view(view)?;
        let (size, most) = match kind {
            5120 => (1, 127.0),
            5121 => (1, 255.0),
            5122 => (2, 32767.0),
            5123 => (2, 65535.0),
            5125 => (4, 1.0),
            5126 => (4, 1.0),
            _ => return None,
        };
        let stride = stride.filter(|s| *s > 0).unwrap_or(size * wide);
        let mut out = Vec::with_capacity(count * wide);
        for row in 0..count {
            let row = bytes.get(from.checked_add(row * stride)?..)?.get(..size * wide)?;
            for b in row.chunks_exact(size) {
                let v = match kind {
                    5120 => b[0] as i8 as f32,
                    5121 => b[0] as f32,
                    5122 => i16::from_le_bytes([b[0], b[1]]) as f32,
                    5123 => u16::from_le_bytes([b[0], b[1]]) as f32,
                    5125 => u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32,
                    _ => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
                };
                let v = if normal { (v / most).max(-1.0) } else { v };
                out.push(if v.is_finite() { v } else { 0.0 });
            }
        }
        Some(out)
    }

    /// All numbers of an accessor, and how many belong together.
    fn numbers(&self, accessor: &Value) -> Option<(usize, Vec<f32>)> {
        let a = self.json["accessors"].get(index(accessor)?)?;
        let count = index(&a["count"]).filter(|c| *c <= MOST_VERTICES * 6)?;
        let wide = match a["type"].as_str()? {
            "SCALAR" => 1,
            "VEC2" => 2,
            "VEC3" => 3,
            "VEC4" => 4,
            "MAT4" => 16,
            _ => return None,
        };
        let (kind, normal) = (a["componentType"].as_u64()?, a["normalized"].as_bool() == Some(true));
        let mut out = match index(&a["bufferView"]) {
            Some(v) => self.rows(v, index(&a["byteOffset"]).unwrap_or(0), kind, normal, wide, count)?,
            None => vec![0.0; count * wide],
        };
        // Only some of them, as expressions of a face often are.
        if let Some(n) = index(&a["sparse"]["count"]).filter(|n| *n <= count) {
            let (at, values) = (&a["sparse"]["indices"], &a["sparse"]["values"]);
            let from = |v: &Value| index(&v["byteOffset"]).unwrap_or(0);
            let places = self.rows(index(&at["bufferView"])?, from(at), at["componentType"].as_u64()?, false, 1, n)?;
            let values = self.rows(index(&values["bufferView"])?, from(values), kind, normal, wide, n)?;
            for (p, v) in places.iter().zip(values.chunks_exact(wide)) {
                out.get_mut(*p as usize * wide..(*p as usize + 1) * wide)?.copy_from_slice(v);
            }
        }
        Some((wide, out))
    }

    fn vectors(&self, accessor: &Value, count: usize) -> Option<Vec<V3>> {
        let (3, v) = self.numbers(accessor)? else { return None };
        (v.len() == count * 3).then(|| v.as_chunks::<3>().0.to_vec())
    }

    fn image(&self, texture: &Value) -> Option<usize> {
        let t = self.json["textures"].get(index(&texture["index"])?)?;
        index(&t["source"]).or_else(|| index(&t["extensions"]["EXT_texture_webp"]["source"]))
    }

    fn material(&self, i: Option<usize>, toon: bool) -> Material {
        let m = i.and_then(|i| self.json["materials"].get(i)).unwrap_or(&Value::Null);
        let base = &m["pbrMetallicRoughness"];
        let image = self.image(&base["baseColorTexture"]);
        let unlit = m["extensions"].get("KHR_materials_unlit").is_some() && !toon;
        let mode = m["alphaMode"].as_str().unwrap_or("OPAQUE");
        // shortcut: pictures that glow, shine or make bumps are left out; at the size of a corner of
        // the screen they hardly show. Add them here and in model.hlsl if somebody misses them.
        let glow = if m.get("emissiveTexture").is_some() { None } else { numbers(&m["emissiveFactor"]) };
        Material {
            look: Look {
                color: numbers(&base["baseColorFactor"]).unwrap_or([1.0; 4]),
                glow: glow.unwrap_or_default(),
                cutoff: if mode == "MASK" { m["alphaCutoff"].as_f64().unwrap_or(0.5) as f32 } else { 0.0 },
                textured: image.is_some() as u8 as f32,
                unlit: unlit as u8 as f32,
                toon: toon as u8 as f32,
                solid: (mode == "OPAQUE") as u8 as f32,
            },
            image,
            blend: mode == "BLEND",
            both_sides: m["doubleSided"].as_bool() == Some(true),
        }
    }

    /// How much of each morph target of each mesh opens the mouth, and closes the eyes.
    fn face(&self) -> Vec<[Vec<(usize, f32)>; 2]> {
        let meshes = list(&self.json["meshes"]);
        let mut out = vec![[vec![], vec![]]; meshes.len()];
        let ext = &self.json["extensions"];
        for group in list(&ext["VRM"]["blendShapeMaster"]["blendShapeGroups"]) {
            let Some(what) = ["a", "blink"].iter().position(|n| group["presetName"].as_str() == Some(n)) else { continue };
            for b in list(&group["binds"]) {
                if let (Some(mesh), Some(i), Some(w)) = (index(&b["mesh"]), index(&b["index"]), b["weight"].as_f64())
                    && let Some(o) = out.get_mut(mesh)
                {
                    o[what].push((i, w as f32 / 100.0));
                }
            }
        }
        for (what, name) in ["aa", "blink"].iter().enumerate() {
            for b in list(&ext["VRMC_vrm"]["expressions"]["preset"][name]["morphTargetBinds"]) {
                let mesh = index(&b["node"]).and_then(|n| index(&self.json["nodes"][n]["mesh"]));
                if let (Some(mesh), Some(i), Some(w)) = (mesh, index(&b["index"]), b["weight"].as_f64())
                    && let Some(o) = out.get_mut(mesh)
                {
                    o[what].push((i, w as f32));
                }
            }
        }
        if out.iter().any(|o| o.iter().any(|w| !w.is_empty())) {
            return out;
        }
        // Without such a list the names tell. The first that is found wins, except that each eye has its own.
        const MOUTH: [&str; 7] = ["jawopen", "mouthopen", "visemeaa", "mtha", "aa", "a", "open"];
        const EYES: [&str; 6] = ["blink", "eyesclosed", "eyeclose", "eyeblinkleft", "eyeblinkright", "eyesclose"];
        for (mesh, o) in meshes.iter().zip(&mut out) {
            let names: Vec<String> = list(&mesh["extras"]["targetNames"]).iter().map(|n| plain(n.as_str().unwrap_or(""))).collect();
            let is = |n: &String, w: &str| n == w || (w.len() > 3 && n.ends_with(w));
            o[0].extend(MOUTH.iter().find_map(|w| names.iter().position(|n| is(n, w))).map(|i| (i, 1.0)));
            o[1].extend((0..names.len()).filter(|i| EYES.iter().any(|w| is(&names[*i], w))).map(|i| (i, 1.0)));
        }
        out
    }

    fn person(&self) -> Person {
        let nodes = list(&self.json["nodes"]);
        let ext = &self.json["extensions"];
        let old = list(&ext["VRM"]["humanoid"]["humanBones"]);
        let new = &ext["VRMC_vrm"]["humanoid"]["humanBones"];
        let names: Vec<String> = nodes.iter().map(|n| plain(n["name"].as_str().unwrap_or(""))).collect();
        let find = |vrm: &str, others: &[&str]| {
            let listed = old.iter().find(|b| b["bone"].as_str() == Some(vrm)).and_then(|b| index(&b["node"]));
            let listed = listed.or_else(|| index(&new[vrm]["node"])).filter(|n| *n < nodes.len());
            listed.or_else(|| others.iter().find_map(|o| names.iter().position(|n| n.ends_with(o))))
        };
        Person {
            head: find("head", &["head"]),
            chest: find("chest", &["spine1", "chest", "spine01", "spine002", "torso", "spine"]),
            arms: [
                [
                    find("leftUpperArm", &["leftarm", "leftupperarm", "upperarml", "arml", "lupperarm"]),
                    find("leftLowerArm", &["leftforearm", "leftlowerarm", "forearml", "lowerarml", "lforearm"]),
                ],
                [
                    find("rightUpperArm", &["rightarm", "rightupperarm", "upperarmr", "armr", "rupperarm"]),
                    find("rightLowerArm", &["rightforearm", "rightlowerarm", "forearmr", "lowerarmr", "rforearm"]),
                ],
            ],
        }
    }
}

/// Only the letters and digits of a name, small.
fn plain(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

impl Model {
    fn load(path: &Path) -> std::result::Result<Model, String> {
        let size = std::fs::metadata(path).map_err(|_| tr("ما لقيت الملف. ممكن إنه انتقل أو انحذف."))?.len();
        if size > MOST_BYTES {
            return Err(tr("الملف كبير مرة. خله أقل من 400 ميجا.").into());
        }
        Model::read(&std::fs::read(path).map_err(|e| e.to_string())?)
    }

    fn read(bytes: &[u8]) -> std::result::Result<Model, String> {
        let bad = || tr("الملف مو GLB أو VRM سليم.").to_string();
        let number = |at: usize| bytes.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
        if bytes.get(..4) != Some(b"glTF") || number(4) != Some(2) {
            return Err(bad());
        }
        let long = number(12).ok_or_else(bad)?;
        let json: Value = bytes.get(20..20 + long).and_then(|j| serde_json::from_slice(j).ok()).ok_or_else(bad)?;
        let (start, rest) = (28 + long, number(20 + long).unwrap_or(0));
        let file = File { json: &json, data: bytes.get(start..bytes.len().min(start + rest)).unwrap_or(&[]) };
        let packed = |e: &Value| matches!(e.as_str(), Some("KHR_draco_mesh_compression" | "EXT_meshopt_compression"));
        if list(&json["extensionsRequired"]).iter().any(packed) {
            return Err(tr("الملف مضغوط (Draco). صدّره مرة ثانية بدون ضغط.").into());
        }
        let mut m = Model::build(&file).ok_or_else(bad)?;
        if m.parts.is_empty() {
            return Err(tr("ما فيه شكل بهذا الملف.").into());
        }
        // For the pictures; a second time does no harm.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let used = |i: usize| m.parts.iter().any(|p| p.material.image == Some(i));
        let picture = |(i, v): (usize, &Value)| {
            let bytes = index(&v["bufferView"]).and_then(|b| file.view(b)).filter(|_| used(i))?.0;
            // More detail than this would not be seen at the size of a figure.
            crate::ui::pictures::decode(bytes, 1024, &GUID_WICPixelFormat32bppRGBA).ok()
        };
        m.images = list(&json["images"]).iter().enumerate().map(picture).collect();
        for p in &mut m.parts {
            if p.material.image.is_some_and(|i| m.images.get(i).is_none_or(Option::is_none)) {
                (p.material.image, p.material.look.textured) = (None, 0.0);
            }
        }
        m.measure();
        Ok(m)
    }

    fn build(f: &File) -> Option<Model> {
        let from = list(&f.json["nodes"]);
        let mut nodes: Vec<Node> = from
            .iter()
            .map(|n| Node {
                parent: None,
                t: numbers(&n["translation"]).unwrap_or_default(),
                r: numbers(&n["rotation"]).map_or([0.0, 0.0, 0.0, 1.0], unit),
                s: numbers(&n["scale"]).unwrap_or([1.0; 3]),
                fixed: numbers::<16>(&n["matrix"]).map(|m| std::array::from_fn(|c| std::array::from_fn(|r| m[c * 4 + r]))),
            })
            .collect();
        // From the scene's own nodes down; nothing is visited twice, whatever the file says.
        let (scene, mut order, mut seen) = (index(&f.json["scene"]).unwrap_or(0), vec![], vec![false; nodes.len()]);
        let mut next: Vec<(usize, Option<usize>)> =
            list(&f.json["scenes"][scene]["nodes"]).iter().filter_map(index).map(|n| (n, None)).collect();
        while let Some((n, parent)) = next.pop() {
            if seen.get(n) != Some(&false) {
                continue;
            }
            (seen[n], nodes[n].parent) = (true, parent);
            order.push(n);
            next.extend(list(&from[n]["children"]).iter().filter_map(index).map(|c| (c, Some(n))));
        }

        let ext = &f.json["extensions"];
        let vrm = ext.get("VRM").is_some() || ext.get("VRMC_vrm").is_some();
        let face = f.face();
        let (mut vertices, mut indices, mut parts, mut bones) = (Vec::<Vertex>::new(), Vec::<u32>::new(), vec![], vec![]);
        for &n in &order {
            let Some(mesh) = index(&from[n]["mesh"]) else { continue };
            let first_bone = bones.len();
            match index(&from[n]["skin"]).and_then(|s| f.json["skins"].get(s)) {
                Some(skin) => {
                    let before = f.numbers(&skin["inverseBindMatrices"]).filter(|b| b.0 == 16).map(|b| b.1).unwrap_or_default();
                    for (i, j) in list(&skin["joints"]).iter().enumerate() {
                        let joint = index(j).filter(|j| *j < nodes.len())?;
                        let m = before.get(i * 16..i * 16 + 16);
                        bones.push((joint, m.map_or(SAME, |m| std::array::from_fn(|c| std::array::from_fn(|r| m[c * 4 + r])))));
                    }
                }
                // Everything follows its own node.
                None => bones.push((n, SAME)),
            }
            let count = bones.len() - first_bone;
            if bones.len() > u16::MAX as usize || count == 0 {
                return None;
            }
            for p in list(&f.json["meshes"][mesh]["primitives"]) {
                if !matches!(index(&p["mode"]), None | Some(4)) {
                    continue;
                }
                let has = &p["attributes"];
                let Some((3, at)) = f.numbers(&has["POSITION"]) else { continue };
                let at = at.as_chunks::<3>().0;
                if vertices.len() + at.len() > MOST_VERTICES {
                    return None;
                }
                let base = vertices.len() as u32;
                let start = indices.len();
                match f.numbers(&p["indices"]) {
                    Some((1, list)) => indices.extend(list.iter().map(|i| base + *i as u32)),
                    _ => indices.extend((0..at.len() as u32).map(|i| base + i)),
                }
                indices.truncate(start + (indices.len() - start) / 3 * 3);
                if indices[start..].iter().any(|i| *i >= base + at.len() as u32) {
                    return None;
                }
                let of =
                    |name: &str, wide: usize| f.numbers(&has[name]).filter(|a| a.0 == wide && a.1.len() == at.len() * wide).map(|a| a.1);
                let normals = f.vectors(&has["NORMAL"], at.len()).unwrap_or_else(|| smooth(at, &indices[start..], base));
                let texture = &f.json["materials"][index(&p["material"]).unwrap_or(usize::MAX)]["pbrMetallicRoughness"]["baseColorTexture"];
                let uv = of(&format!("TEXCOORD_{}", index(&texture["texCoord"]).unwrap_or(0)), 2);
                let moved = &texture["extensions"]["KHR_texture_transform"];
                let (shift, times) = (numbers(&moved["offset"]).unwrap_or([0.0; 2]), numbers(&moved["scale"]).unwrap_or([1.0; 2]));
                let color = of("COLOR_0", 4).or_else(|| Some(of("COLOR_0", 3)?.chunks(3).flat_map(|c| [c[0], c[1], c[2], 1.0]).collect()));
                let (joints, weights) = (of("JOINTS_0", 4), of("WEIGHTS_0", 4));
                let morph = |what: usize| {
                    let mut sum = vec![[0.0; 3]; at.len()];
                    for (i, w) in &face[mesh][what] {
                        if let Some(d) = f.vectors(&p["targets"][*i]["POSITION"], at.len()) {
                            sum.iter_mut().zip(&d).for_each(|(s, d)| (0..3).for_each(|k| s[k] += d[k] * w));
                        }
                    }
                    sum
                };
                let (mouth, blink) = (morph(0), morph(1));
                for i in 0..at.len() {
                    let (bones, weights) = match (&joints, &weights) {
                        (Some(j), Some(w)) => {
                            let w: [f32; 4] = std::array::from_fn(|k| w[i * 4 + k].max(0.0));
                            let all: f32 = w.iter().sum();
                            let w = if all > 0.0 { w.map(|v| v / all) } else { [1.0, 0.0, 0.0, 0.0] };
                            (std::array::from_fn(|k| (first_bone + (j[i * 4 + k] as usize).min(count - 1)) as u16), w)
                        }
                        _ => ([first_bone as u16; 4], [1.0, 0.0, 0.0, 0.0]),
                    };
                    let uv = uv.as_ref().map_or([0.0; 2], |u| std::array::from_fn(|k| u[i * 2 + k] * times[k] + shift[k]));
                    let color = color.as_ref().map_or([255; 4], |c| std::array::from_fn(|k| (c[i * 4 + k].clamp(0.0, 1.0) * 255.0) as u8));
                    vertices.push(Vertex { at: at[i], normal: normals[i], uv, color, bones, weights, mouth: mouth[i], blink: blink[i] });
                }
                let material = f.material(index(&p["material"]), vrm);
                parts.push(Part { first: start as u32, count: (indices.len() - start) as u32, material });
            }
        }
        // What can be looked through comes last.
        parts.sort_by_key(|p| p.material.blend);

        let motion = |a: &Value| {
            let channels: Vec<Channel> = list(&a["channels"])
                .iter()
                .filter_map(|c| {
                    let (node, sampler) =
                        (index(&c["target"]["node"]).filter(|n| *n < nodes.len())?, a["samplers"].get(index(&c["sampler"])?)?);
                    let what = ["translation", "rotation", "scale"].iter().position(|w| c["target"]["path"].as_str() == Some(w))?;
                    let (times, mut values) = (f.numbers(&sampler["input"])?.1, f.numbers(&sampler["output"])?.1);
                    let wide = if what == 1 { 4 } else { 3 };
                    if sampler["interpolation"].as_str() == Some("CUBICSPLINE") {
                        // Between its points straight lines are close enough.
                        values = values.chunks_exact(wide * 3).flat_map(|v| v[wide..wide * 2].to_vec()).collect();
                    }
                    let steps = sampler["interpolation"].as_str() == Some("STEP");
                    (!times.is_empty() && values.len() == times.len() * wide).then_some(Channel { node, what, times, values, steps })
                })
                .collect();
            let length = channels.iter().filter_map(|c| c.times.last()).fold(0.0, |a: f32, b| a.max(*b));
            (!channels.is_empty()).then(|| Motion { name: a["name"].as_str().unwrap_or("").into(), length, channels })
        };
        let motions = list(&f.json["animations"]).iter().filter_map(motion).collect();
        let (low, high) = ([0.0; 3], [0.0; 3]);
        let backwards = ext.get("VRM").is_some();
        Some(Model {
            vertices,
            indices,
            parts,
            images: vec![],
            nodes,
            order,
            bones,
            motions,
            person: f.person(),
            backwards,
            low,
            high,
            neck: 0.0,
        })
    }

    /// Finds the box it stands in, as it stands.
    fn measure(&mut self) {
        let act = Act::default();
        // Who faces the viewer has their left arm on the viewer's right.
        if let [[Some(left), _], [Some(right), _]] = self.person.arms {
            self.backwards = false;
            let world = self.stand(&act);
            self.backwards = world[left][3][0] < world[right][3][0];
        }
        let (matrices, head) = self.pose(&act);
        let (mut low, mut high) = ([f32::MAX; 3], [f32::MIN; 3]);
        for v in &self.vertices {
            let mut p = [0.0; 3];
            for (b, w) in v.bones.iter().zip(v.weights).filter(|b| b.1 > 0.0) {
                let q = point(&matrices[*b as usize], v.at);
                (0..3).for_each(|k| p[k] += q[k] * w);
            }
            (0..3).for_each(|k| (low[k], high[k]) = (low[k].min(p[k]), high[k].max(p[k])));
        }
        (self.low, self.high) = (low, high);
        // Without a head the upper fifth has to do.
        self.neck = head.map_or(high[1] - (high[1] - low[1]) * 0.2, |h| h[1]).clamp(low[1], high[1]);
    }

    /// The matrix of every bone, and where the head is.
    fn pose(&self, a: &Act) -> (Vec<M4>, Option<V3>) {
        let world = self.stand(a);
        let head = self.person.head.map(|h| [world[h][3][0], world[h][3][1], world[h][3][2]]);
        (self.bones.iter().map(|(n, before)| mul(&world[*n], before)).collect(), head)
    }

    /// Where every node is.
    fn stand(&self, a: &Act) -> Vec<M4> {
        let mut local: Vec<(V3, [f32; 4], V3)> = self.nodes.iter().map(|n| (n.t, n.r, n.s)).collect();
        let calm = || self.motions.iter().find(|m| m.name.to_lowercase().contains("idle")).or(self.motions.first());
        let motion = (a.motion as usize).checked_sub(1).and_then(|i| self.motions.get(i)).or_else(calm);
        for c in motion.iter().flat_map(|m| &m.channels) {
            let time = a.time % motion.map_or(1.0, |m| m.length.max(0.01));
            let i = c.times.partition_point(|t| *t <= time).saturating_sub(1);
            let j = (i + 1).min(c.times.len() - 1);
            let gap = c.times[j] - c.times[i];
            let t = if c.steps || gap <= 0.0 { 0.0 } else { ((time - c.times[i]) / gap).clamp(0.0, 1.0) };
            let l = &mut local[c.node];
            if c.what == 1 {
                let (p, q) = (&c.values[i * 4..i * 4 + 4], &c.values[j * 4..j * 4 + 4]);
                // The same turn can be written with either sign; take the near one.
                let sign = if p.iter().zip(q).map(|(p, q)| p * q).sum::<f32>() < 0.0 { -1.0 } else { 1.0 };
                l.1 = unit(std::array::from_fn(|k| p[k] + (q[k] * sign - p[k]) * t));
            } else {
                let v = std::array::from_fn(|k| c.values[i * 3 + k] + (c.values[j * 3 + k] - c.values[i * 3 + k]) * t);
                if c.what == 0 { l.0 = v } else { l.2 = v }
            }
        }
        // Everything is turned to the viewer first, so directions below mean what the viewer sees.
        let root = place([0.0; 3], around([0.0, 1.0, 0.0], if self.backwards { std::f32::consts::PI } else { 0.0 }), [1.0; 3]);
        let mut world = vec![SAME; self.nodes.len()];
        let still = motion.is_none();
        let p = &self.person;
        let nod = a.mouth * 0.05;
        for &n in &self.order {
            let (t, r, s) = local[n];
            let mine = self.nodes[n].fixed.unwrap_or_else(|| place(t, r, s));
            let mut m = mul(self.nodes[n].parent.map_or(&root, |p| &world[p]), &mine);
            let at = [m[3][0], m[3][1], m[3][2]];
            if p.head == Some(n) {
                m = turn(&m, at, around([1.0, 0.0, 0.0], nod - a.look[1] * 0.3));
                m = turn(&m, at, around([0.0, 1.0, 0.0], a.look[0] * 0.5));
            }
            if still && p.chest == Some(n) {
                m = turn(&m, at, around([1.0, 0.0, 0.0], 0.015 * (a.time * 2.1).sin()));
                m = turn(&m, at, around([0.0, 0.0, 1.0], 0.012 * (a.time * 1.3).sin()));
            }
            // Files come with their arms stretched out. They go down, with the hands over the keys.
            // Their left is the right of the picture.
            for (side, down) in [(0, a.right), (1, a.left)] {
                let [upper, lower] = p.arms[side];
                let out = if side == 0 { 1.0 } else { -1.0 };
                let (Some(upper), Some(lower), true) = (upper, lower, still) else { continue };
                let to = |child: usize| {
                    let c = local[child].0;
                    sub(point(&m, self.nodes[child].fixed.map_or(c, |f| [f[3][0], f[3][1], f[3][2]])), at)
                };
                if n == upper && self.nodes[lower].parent == Some(upper) {
                    m = turn(&m, at, between(to(lower), [0.32 * out, -1.0, 0.12]));
                } else if n == lower
                    && let Some(hand) = self.order.iter().copied().find(|c| self.nodes[*c].parent == Some(lower))
                {
                    m = turn(&m, at, between(to(hand), [-0.35 * out, -0.12 - 0.35 * down, 1.0]));
                }
            }
            world[n] = m;
        }
        world
    }

    /// The middle of what the camera sees, and half of its height.
    fn view(&self, view: u32) -> (V3, f32) {
        let (l, h) = (self.low, self.high);
        let middle: V3 = std::array::from_fn(|k| (l[k] + h[k]) / 2.0);
        let tall = (h[1] - l[1]).max(1e-6);
        let (low, high) = match view {
            1 => (h[1] - tall * 0.52, h[1] + tall * 0.03),
            2 => (self.neck - (h[1] - self.neck) * 0.35, h[1] + (h[1] - self.neck) * 0.15),
            // All of it also has to fit sideways, whichever way it is turned.
            _ => {
                let half = (tall / 2.0).max((h[0] - l[0]).hypot(h[2] - l[2]) / 2.0) * 1.08;
                (middle[1] - half, middle[1] + half)
            }
        };
        ([middle[0], (low + high) / 2.0, middle[2]], ((high - low) / 2.0).max(1e-6))
    }
}

// ---- One file, however many show it ----

/// The file while it is being read, and what became of it.
pub type Slot = OnceLock<std::result::Result<Model, String>>;

/// Reads the file on a thread of its own; everybody who shows it shares it.
pub fn open(path: &str) -> Arc<Slot> {
    static ALL: Mutex<Vec<(String, Weak<Slot>)>> = Mutex::new(Vec::new());
    let mut all = ALL.lock().unwrap();
    all.retain(|s| s.1.strong_count() > 0);
    if let Some(s) = all.iter().find(|s| s.0 == path).and_then(|s| s.1.upgrade()) {
        return s;
    }
    let slot = Arc::new(Slot::new());
    all.push((path.into(), Arc::downgrade(&slot)));
    let (to, path) = (slot.clone(), path.to_string());
    std::thread::spawn(move || {
        let made = Model::load(Path::new(&path));
        if let Err(e) = &made {
            crate::log(&format!("{path}: {e}"));
        }
        let _ = to.set(made);
    });
    slot
}

fn smooth(at: &[V3], indices: &[u32], base: u32) -> Vec<V3> {
    let mut out = vec![[0.0; 3]; at.len()];
    for t in indices.as_chunks::<3>().0 {
        let [a, b, c] = t.map(|i| (i - base) as usize);
        let n = cross(sub(at[b], at[a]), sub(at[c], at[a]));
        [a, b, c].iter().for_each(|i| (0..3).for_each(|k| out[*i][k] += n[k]));
    }
    out.into_iter().map(unit).collect()
}

// ---- Drawing ----

#[repr(C)]
struct Frame {
    middle: V3,
    scale: f32,
    /// Sine and cosine of how far it is turned.
    turned: [f32; 2],
    mouth: f32,
    blink: f32,
    /// How much of the lower edge fades away.
    fades: f32,
    hop: f32,
    far: f32,
    rest: f32,
}

/// A model on the graphics card, and the picture it is drawn on.
pub struct Body {
    context: ID3D11DeviceContext,
    pub texture: ID3D11Texture2D,
    smooth: ID3D11Texture2D,
    target: ID3D11RenderTargetView,
    depth: ID3D11DepthStencilView,
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    layout: ID3D11InputLayout,
    vertices: ID3D11Buffer,
    indices: ID3D11Buffer,
    frame: ID3D11Buffer,
    look: ID3D11Buffer,
    bones: ID3D11Buffer,
    bones_view: ID3D11ShaderResourceView,
    images: Vec<Option<ID3D11ShaderResourceView>>,
    sampler: ID3D11SamplerState,
    /// Which sides are drawn: only the front, or both.
    sides: [ID3D11RasterizerState; 2],
    blend: ID3D11BlendState,
    /// Something to look through does not hide what is behind it.
    through: ID3D11DepthStencilState,
}

const VERTEX: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/model_vertex"));
const PIXEL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/model_pixel"));

fn made<T>(out: Option<T>) -> Result<T> {
    out.ok_or_else(|| windows::Win32::Foundation::E_FAIL.into())
}

impl Body {
    pub fn new(device: &ID3D11Device, m: &Model) -> Result<Body> {
        unsafe {
            let buffer =
                |bytes: usize, bind: D3D11_BIND_FLAG, data: Option<*const std::ffi::c_void>, stride: usize| -> Result<ID3D11Buffer> {
                    let desc = D3D11_BUFFER_DESC {
                        ByteWidth: bytes as u32,
                        Usage: D3D11_USAGE_DEFAULT,
                        BindFlags: bind.0 as u32,
                        MiscFlags: if stride > 0 { D3D11_RESOURCE_MISC_BUFFER_STRUCTURED.0 as u32 } else { 0 },
                        StructureByteStride: stride as u32,
                        ..Default::default()
                    };
                    let data = data.map(|d| D3D11_SUBRESOURCE_DATA { pSysMem: d, ..Default::default() });
                    let mut out = None;
                    device.CreateBuffer(&desc, data.as_ref().map(|d| d as *const _), Some(&mut out))?;
                    made(out)
                };
            let texture = |format, bind: D3D11_BIND_FLAG, samples| -> Result<ID3D11Texture2D> {
                let desc = D3D11_TEXTURE2D_DESC {
                    Width: SIZE,
                    Height: SIZE,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: format,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: samples, Quality: 0 },
                    BindFlags: bind.0 as u32,
                    ..Default::default()
                };
                let mut out = None;
                device.CreateTexture2D(&desc, None, Some(&mut out))?;
                made(out)
            };
            let context = device.GetImmediateContext()?;
            let picture = |p: &Option<(u32, u32, Vec<u8>)>| {
                let (w, h, pixels) = p.as_ref()?;
                let desc = D3D11_TEXTURE2D_DESC {
                    Width: *w,
                    Height: *h,
                    MipLevels: 0,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
                    MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32,
                    ..Default::default()
                };
                let (mut t, mut view) = (None, None);
                device.CreateTexture2D(&desc, None, Some(&mut t)).ok()?;
                let t = t?;
                device.CreateShaderResourceView(&t, None, Some(&mut view)).ok()?;
                context.UpdateSubresource(&t, 0, None, pixels.as_ptr() as _, w * 4, 0);
                context.GenerateMips(view.as_ref()?);
                view
            };
            let lock = context.cast::<ID3D11Multithread>().ok();
            if let Some(l) = &lock {
                l.Enter();
            }
            let images = m.images.iter().map(picture).collect();
            if let Some(l) = &lock {
                l.Leave();
            }
            let (mut vertex, mut pixel, mut layout, mut target, mut depth) = (None, None, None, None, None);
            device.CreateVertexShader(VERTEX, None, Some(&mut vertex))?;
            device.CreatePixelShader(PIXEL, None, Some(&mut pixel))?;
            let part = |name: PCSTR, n: u32, format, at: usize| D3D11_INPUT_ELEMENT_DESC {
                SemanticName: name,
                SemanticIndex: n,
                Format: format,
                AlignedByteOffset: at as u32,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                ..Default::default()
            };
            use std::mem::offset_of as at;
            let parts = [
                part(s!("POSITION"), 0, DXGI_FORMAT_R32G32B32_FLOAT, at!(Vertex, at)),
                part(s!("NORMAL"), 0, DXGI_FORMAT_R32G32B32_FLOAT, at!(Vertex, normal)),
                part(s!("TEXCOORD"), 0, DXGI_FORMAT_R32G32_FLOAT, at!(Vertex, uv)),
                part(s!("COLOR"), 0, DXGI_FORMAT_R8G8B8A8_UNORM, at!(Vertex, color)),
                part(s!("BLENDINDICES"), 0, DXGI_FORMAT_R16G16B16A16_UINT, at!(Vertex, bones)),
                part(s!("BLENDWEIGHT"), 0, DXGI_FORMAT_R32G32B32A32_FLOAT, at!(Vertex, weights)),
                part(s!("TEXCOORD"), 1, DXGI_FORMAT_R32G32B32_FLOAT, at!(Vertex, mouth)),
                part(s!("TEXCOORD"), 2, DXGI_FORMAT_R32G32B32_FLOAT, at!(Vertex, blink)),
            ];
            device.CreateInputLayout(&parts, VERTEX, Some(&mut layout))?;
            let smooth = texture(DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET, 4)?;
            device.CreateRenderTargetView(&smooth, None, Some(&mut target))?;
            device.CreateDepthStencilView(&texture(DXGI_FORMAT_D32_FLOAT, D3D11_BIND_DEPTH_STENCIL, 4)?, None, Some(&mut depth))?;
            let bones = buffer(m.bones.len() * size_of::<M4>(), D3D11_BIND_SHADER_RESOURCE, None, size_of::<M4>())?;
            let (mut bones_view, mut sampler, mut blend, mut through) = (None, None, None, None);
            device.CreateShaderResourceView(&bones, None, Some(&mut bones_view))?;
            let desc = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_ANISOTROPIC,
                AddressU: D3D11_TEXTURE_ADDRESS_WRAP,
                AddressV: D3D11_TEXTURE_ADDRESS_WRAP,
                AddressW: D3D11_TEXTURE_ADDRESS_WRAP,
                MaxAnisotropy: 4,
                MaxLOD: f32::MAX,
                ..Default::default()
            };
            device.CreateSamplerState(&desc, Some(&mut sampler))?;
            let side = |cull| -> Result<ID3D11RasterizerState> {
                let desc = D3D11_RASTERIZER_DESC {
                    FillMode: D3D11_FILL_SOLID,
                    CullMode: cull,
                    FrontCounterClockwise: true.into(),
                    DepthClipEnable: true.into(),
                    MultisampleEnable: true.into(),
                    ..Default::default()
                };
                let mut out = None;
                device.CreateRasterizerState(&desc, Some(&mut out))?;
                made(out)
            };
            let mut desc = D3D11_BLEND_DESC::default();
            desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_ONE,
                DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            device.CreateBlendState(&desc, Some(&mut blend))?;
            let desc = D3D11_DEPTH_STENCIL_DESC {
                DepthEnable: true.into(),
                DepthWriteMask: D3D11_DEPTH_WRITE_MASK_ZERO,
                DepthFunc: D3D11_COMPARISON_LESS_EQUAL,
                ..Default::default()
            };
            device.CreateDepthStencilState(&desc, Some(&mut through))?;
            Ok(Body {
                texture: texture(DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE, 1)?,
                smooth,
                target: made(target)?,
                depth: made(depth)?,
                vertex: made(vertex)?,
                pixel: made(pixel)?,
                layout: made(layout)?,
                vertices: buffer(size_of_val(&m.vertices[..]), D3D11_BIND_VERTEX_BUFFER, Some(m.vertices.as_ptr() as _), 0)?,
                indices: buffer(size_of_val(&m.indices[..]), D3D11_BIND_INDEX_BUFFER, Some(m.indices.as_ptr() as _), 0)?,
                frame: buffer(size_of::<Frame>(), D3D11_BIND_CONSTANT_BUFFER, None, 0)?,
                look: buffer(size_of::<Look>(), D3D11_BIND_CONSTANT_BUFFER, None, 0)?,
                bones,
                bones_view: made(bones_view)?,
                images,
                sampler: made(sampler)?,
                sides: [side(D3D11_CULL_BACK)?, side(D3D11_CULL_NONE)?],
                blend: made(blend)?,
                through: made(through)?,
                context,
            })
        }
    }

    pub fn draw(&self, m: &Model, a: &Act) {
        let (bones, _) = m.pose(a);
        let (middle, half) = m.view(a.view);
        // What has no head to turn turns as a whole, and hops a little when somebody speaks.
        let alone = m.person.head.is_none();
        let turned = a.turned + if alone { a.look[0] * 0.3 } else { 0.0 };
        let frame = Frame {
            middle,
            scale: 1.0 / half,
            turned: turned.sin_cos().into(),
            mouth: a.mouth,
            blink: a.blink,
            fades: if a.view == 0 { 0.0 } else { 0.14 },
            hop: if alone { a.mouth * 0.05 } else { 0.0 },
            far: FAR,
            rest: 0.0,
        };
        let c = &self.context;
        unsafe {
            // The encoder uses the same device from other threads.
            let lock = c.cast::<ID3D11Multithread>().ok();
            if let Some(l) = &lock {
                l.Enter();
            }
            c.UpdateSubresource(&self.frame, 0, None, &frame as *const Frame as _, 0, 0);
            c.UpdateSubresource(&self.bones, 0, None, bones.as_ptr() as _, 0, 0);
            c.ClearRenderTargetView(&self.target, &[0.0; 4]);
            c.ClearDepthStencilView(&self.depth, D3D11_CLEAR_DEPTH.0, 1.0, 0);
            let area = D3D11_VIEWPORT { Width: SIZE as f32, Height: SIZE as f32, MaxDepth: 1.0, ..Default::default() };
            c.RSSetViewports(Some(&[area]));
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.IASetInputLayout(&self.layout);
            c.IASetVertexBuffers(0, 1, Some(&Some(self.vertices.clone())), Some(&(size_of::<Vertex>() as u32)), Some(&0));
            c.IASetIndexBuffer(&self.indices, DXGI_FORMAT_R32_UINT, 0);
            c.VSSetShader(&self.vertex, None);
            c.VSSetConstantBuffers(0, Some(&[Some(self.frame.clone())]));
            c.VSSetShaderResources(0, Some(&[Some(self.bones_view.clone())]));
            c.PSSetShader(&self.pixel, None);
            c.PSSetConstantBuffers(0, Some(&[Some(self.frame.clone()), Some(self.look.clone())]));
            c.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            c.OMSetRenderTargets(Some(&[Some(self.target.clone())]), &self.depth);
            for p in &m.parts {
                c.UpdateSubresource(&self.look, 0, None, &p.material.look as *const Look as _, 0, 0);
                c.PSSetShaderResources(0, Some(&[p.material.image.and_then(|i| self.images.get(i).cloned().flatten())]));
                c.RSSetState(&self.sides[p.material.both_sides as usize]);
                if p.material.blend {
                    c.OMSetBlendState(&self.blend, None, u32::MAX);
                    c.OMSetDepthStencilState(&self.through, 0);
                }
                c.DrawIndexed(p.count, p.first, 0);
            }
            // The other figures rely on what a new device begins with.
            c.OMSetRenderTargets(None, None);
            c.OMSetBlendState(None, None, u32::MAX);
            c.OMSetDepthStencilState(None, 0);
            c.RSSetState(None);
            c.IASetInputLayout(None);
            c.VSSetShaderResources(0, Some(&[None]));
            c.PSSetShaderResources(0, Some(&[None]));
            c.ResolveSubresource(&self.texture, 0, &self.smooth, 0, DXGI_FORMAT_B8G8R8A8_UNORM);
            if let Some(l) = &lock {
                l.Leave();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file with this content.
    fn glb(json: &str, data: &[u8]) -> Vec<u8> {
        let mut j = json.as_bytes().to_vec();
        j.resize(j.len().next_multiple_of(4), b' ');
        let word = |n: usize| (n as u32).to_le_bytes();
        let all = [&word(28 + j.len() + data.len())[..], &word(j.len()), b"JSON", &j, &word(data.len()), b"BIN\0", data].concat();
        [&b"glTF"[..], &word(2), &all].concat()
    }

    fn close(a: V3, b: V3) -> bool {
        (0..3).all(|i| (a[i] - b[i]).abs() < 1e-4)
    }

    /// One triangle, two units above its node, that opens its mouth to the right.
    const ONE: &str = r#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[0]}],
        "nodes":[{"translation":[0,2,0],"children":[1]},{"name":"Bip.Head","mesh":0,"scale":[2,2,2]}],
        "meshes":[{"extras":{"targetNames":["jawOpen"]},"primitives":[{"attributes":{"POSITION":0},"targets":[{"POSITION":1}]}]}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"},
            {"componentType":5126,"count":3,"type":"VEC3","sparse":{"count":1,
                "indices":{"bufferView":1,"componentType":5121},"values":{"bufferView":1,"byteOffset":4}}}],
        "bufferViews":[{"buffer":0,"byteLength":36},{"buffer":0,"byteOffset":36,"byteLength":16}],"buffers":[{"byteLength":52}]}"#;

    fn data() -> Vec<u8> {
        let floats = |f: &[f32]| f.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
        [floats(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]), vec![2, 0, 0, 0], floats(&[0.5, 0.0, 0.0])].concat()
    }

    #[test]
    fn reads_shape_place_and_mouth() {
        let m = Model::read(&glb(ONE, &data())).unwrap();
        assert_eq!((m.vertices.len(), m.indices.clone(), m.person.head), (3, vec![0, 1, 2], Some(1)));
        assert_eq!((m.vertices[1].mouth, m.vertices[2].mouth), ([0.0; 3], [0.5, 0.0, 0.0]));
        assert!(close(m.low, [0.0, 2.0, 0.0]) && close(m.high, [2.0, 4.0, 0.0]));
        // The normal was missing and points to where the corners go round against the clock.
        assert!(close(m.vertices[0].normal, [0.0, 0.0, 1.0]));
    }

    #[test]
    fn broken_files_are_refused() {
        let (good, data) = (glb(ONE, &data()), data());
        let longer = ONE.replace("\"count\":3", "\"count\":4000000");
        let far = ONE.replace("\"buffer\":0,\"byteLength\":36", "\"buffer\":0,\"byteOffset\":99999999999,\"byteLength\":36");
        let round = ONE.replace("\"mesh\":0,", "\"mesh\":0,\"children\":[0],");
        for bad in [&b""[..], b"glTF", &good[..60], &glb("{}", &data), &glb(&longer, &data), &glb(&far, &data), &glb(ONE, &data[..20])] {
            assert!(Model::read(bad).is_err());
        }
        assert!(Model::read(&glb(&round, &data)).is_ok());
        assert!(
            Model::read(&glb(&ONE.replace("\"asset\"", "\"extensionsRequired\":[\"KHR_draco_mesh_compression\"],\"asset\""), &data))
                .is_err()
        );
    }

    #[test]
    fn people_look_at_the_viewer() {
        // Their left arm is on the left of the picture, so the file shows their back.
        let arms = r#""nodes":[0,2,3]}],"nodes":[{"children":[1]},{"mesh":0},{"name":"LeftArm","translation":[-1,0,0]},{"name":"RightArm","translation":[1,0,0]}],"meshes""#;
        let from = ONE.find("\"nodes\"").unwrap()..ONE.find("\"meshes\"").unwrap() + 8;
        let mut json = ONE.to_string();
        json.replace_range(from, arms);
        assert!(Model::read(&glb(&json, &data())).unwrap().backwards);
        assert!(
            !Model::read(&glb(&json.replace("LeftArm", "x").replace("RightArm", "LeftArm").replace("\"x\"", "\"RightArm\""), &data()))
                .unwrap()
                .backwards
        );
    }

    #[test]
    fn turns_go_the_right_way() {
        let q = between([1.0, 0.0, 0.0], [0.0, -1.0, 0.0]);
        assert!(close(point(&place([0.0; 3], q, [1.0; 3]), [1.0, 0.0, 0.0]), [0.0, -1.0, 0.0]));
        let back = between([0.0, 0.0, 1.0], [0.0, 0.0, -1.0]);
        assert!(close(point(&place([0.0; 3], back, [1.0; 3]), [0.0, 0.0, 1.0]), [0.0, 0.0, -1.0]));
        // Around a point, that point stays.
        assert!(close(point(&turn(&SAME, [3.0, 1.0, 0.0], q), [3.0, 1.0, 0.0]), [3.0, 1.0, 0.0]));
    }

    /// Draws the triangle and looks whether it is there, in its place.
    #[test]
    fn appears_on_its_picture() {
        unsafe {
            let (mut d, mut c) = (None, None);
            let none = windows::Win32::Foundation::HMODULE::default();
            let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;
            D3D11CreateDevice(None, D3D_DRIVER_TYPE_WARP, none, flags, None, D3D11_SDK_VERSION, Some(&mut d), None, Some(&mut c)).unwrap();
            let (d, c) = (d.unwrap(), c.unwrap());
            let m = Model::read(&glb(ONE, &data())).unwrap();
            let b = Body::new(&d, &m).unwrap();
            b.draw(&m, &Act::default());
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            b.texture.GetDesc(&mut desc);
            (desc.Usage, desc.BindFlags, desc.CPUAccessFlags) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32);
            let (mut copy, mut map) = (None, D3D11_MAPPED_SUBRESOURCE::default());
            d.CreateTexture2D(&desc, None, Some(&mut copy)).unwrap();
            let copy = copy.unwrap();
            c.CopyResource(&copy, &b.texture);
            c.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut map)).unwrap();
            let at = |x: usize, y: usize| *(map.pData as *const u8).add(y * map.RowPitch as usize + x * 4 + 3);
            // The corner with the right angle is at the lower left, so the upper right is empty.
            let size = SIZE as usize;
            assert_eq!((at(size * 2 / 5, size * 3 / 5), at(size * 4 / 5, size / 5)), (255, 0));
        }
    }
}
