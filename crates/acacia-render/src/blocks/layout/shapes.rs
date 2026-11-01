//! A state's models, by the tessellator shape the client draws its block with.

use std::f32::consts::SQRT_2;

use super::element::{DIRS, Dir, Element, Face, Model, Rotation, SIDES, Texture, Tinted, cuboid, name_of, plane, turn_model};
use super::facts;
use super::resolve::{CROSS_SHAPES, Faces};

/// What the shape is drawn from.
pub struct State<'a> {
    pub name: &'a str,
    pub props: &'a [(&'a str, &'a str)],
    /// Collision boxes, then the selection box, in blocks: min xyz, max xyz.
    pub collision: &'a [[f32; 6]],
    pub outline: Option<[f32; 6]>,
}

impl State<'_> {
    pub fn prop(&self, key: &str) -> Option<&str> {
        self.props.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
    }

    fn set(&self, key: &str) -> bool {
        matches!(self.prop(key), Some("1" | "true"))
    }
}

pub struct Ctx<'a> {
    pub shape: &'a str,
    /// Image paths per face, in [`DIRS`] order.
    pub faces: &'a Faces,
    /// Which faces take the block's tint, when it has one.
    pub tint_faces: Option<[bool; 6]>,
    /// Whether an image takes the block's tint.
    pub tints: &'a dyn Fn(&str) -> bool,
    pub has_image: &'a dyn Fn(&str) -> bool,
}

impl Ctx<'_> {
    fn tinted(&self) -> Tinted {
        self.tint_faces.map_or(Tinted::None, Tinted::Sides)
    }

    fn face(&self, dir: Dir) -> &str {
        &self.faces[dir.index()]
    }
}

type Box6 = ([f32; 3], [f32; 3]);

fn round(v: f32) -> f32 {
    let r = (v * 1e4).round() / 1e4;
    if r == 0.0 { 0.0 } else { r }
}

/// A box in blocks as an element's corners in 1/16 block, inside the block; `None` when empty.
fn element_box(b: &[f32; 6]) -> Option<Box6> {
    let from = [0, 1, 2].map(|i| round(b[i].clamp(0.0, 1.0) * 16.0));
    let to = [3, 4, 5].map(|i| round(b[i].clamp(0.0, 1.0) * 16.0));
    (0..3).all(|i| to[i] > from[i]).then_some((from, to))
}

#[derive(Clone, Copy, PartialEq)]
enum Prefer {
    Collision,
    Outline,
}

fn state_boxes(state: &State, prefer: Prefer) -> Vec<Box6> {
    let collision = (!state.collision.is_empty()).then_some(state.collision.to_vec());
    let outline = state.outline.map(|o| vec![o]);
    let chosen = match prefer {
        Prefer::Collision => collision.or(outline),
        Prefer::Outline => outline.or(collision),
    };
    chosen.unwrap_or_else(|| vec![[0.0, 0.0, 0.0, 1.0, 1.0, 1.0]]).iter().filter_map(element_box).collect()
}

fn is_full(boxes: &[Box6]) -> bool {
    boxes.len() == 1 && boxes[0].0 == [0.0; 3] && boxes[0].1 == [16.0; 3]
}

/// The texture variables of a box textured by side: each side's image, and the top's as the particle.
fn side_textures(faces: &Faces) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = DIRS.iter().map(|d| (name_of(*d).to_owned(), faces[d.index()].clone())).collect();
    out.push(("particle".into(), faces[1].clone()));
    out
}

fn cube(tint: Tinted) -> Vec<Element> {
    vec![cuboid([0.0; 3], [16.0; 3], Texture::OwnSide, true, tint)]
}

fn boxes_to_elements(boxes: &[Box6], tint: Tinted) -> Vec<Element> {
    boxes.iter().map(|(f, t)| cuboid(*f, *t, Texture::OwnSide, true, tint)).collect()
}

fn turn_x(p: [f32; 3], x: u16) -> [f32; 3] {
    turn_model(p, x, 0)
}

fn turn_y(p: [f32; 3], y: u16) -> [f32; 3] {
    turn_model(p, 0, y)
}

/// A box turned by `x` then `y`, as the corners' bounds.
fn turn_box((from, to): Box6, x: u16, y: u16) -> Box6 {
    let [a, b] = [from, to].map(|p| turn_model(p, x, y).map(round));
    ([0, 1, 2].map(|i| a[i].min(b[i])), [0, 1, 2].map(|i| a[i].max(b[i])))
}

/// A box the model's turn will take to where it is.
fn unturn_box((from, to): Box6, x: u16, y: u16) -> Box6 {
    let back = |p: [f32; 3]| turn_x(turn_y(p, (360 - y) % 360), (360 - x) % 360).map(round);
    let [a, b] = [from, to].map(back);
    ([0, 1, 2].map(|i| a[i].min(b[i])), [0, 1, 2].map(|i| a[i].max(b[i])))
}

/// The turn that takes `from` to `to`.
fn rotation_between(from: Dir, to: Dir) -> (u16, u16) {
    for x in [0, 90, 270, 180] {
        for y in [0, 90, 180, 270] {
            if from.turned(x, y) == to {
                return (x, y);
            }
        }
    }
    (0, 0)
}

/// Which way a state faces, by whichever of the facing properties it has.
fn state_facing(state: &State) -> Option<Dir> {
    if let Some(d) = state.prop("minecraft:cardinal_direction").or(state.prop("minecraft:facing_direction")) {
        return Dir::named(d);
    }
    if let Some(n) = state.prop("facing_direction").and_then(|v| v.parse::<usize>().ok()) {
        return DIRS.get(n).copied();
    }
    if let Some(n) = state.prop("direction").and_then(|v| v.parse::<usize>().ok()) {
        return [Dir::South, Dir::West, Dir::North, Dir::East].get(n).copied();
    }
    state.prop("orientation").and_then(|o| Dir::named(o.split('_').next()?))
}

/// The side a block's front image is on, when it has one.
fn base_front(faces: &Faces) -> Option<Dir> {
    if faces.iter().all(|f| *f == faces[0]) {
        return None;
    }
    let patterns: [fn(&str) -> bool; 6] = [
        |f| f.contains("front"),
        |f| f.contains("_face"),
        |f| f.contains("observer_front"),
        |f| f.contains("inner"),
        |f| f.contains("barrel_top"),
        |f| f.contains("_top_open"),
    ];
    for pattern in patterns {
        for i in [3, 2, 4, 5, 1, 0] {
            if pattern(&faces[i]) && !faces[i].contains("vertical") {
                return Some(DIRS[i]);
            }
        }
    }
    None
}

/// `elements` turned so the block's front faces the way the state does; `oriented`: they already
/// stand as the state does, so they are turned back first.
fn oriented(state: &State, ctx: &Ctx, mut elements: Vec<Element>, oriented: bool) -> Model {
    let target = state_facing(state);
    let front = base_front(ctx.faces);
    let mut textures = side_textures(ctx.faces);
    let (mut x, mut y) = (0, 0);
    if let (Some(target), Some(front)) = (target, front) {
        (x, y) = rotation_between(front, target);
        let vertical = ctx.faces.iter().position(|f| f.contains("vertical"));
        if matches!(target, Dir::Up | Dir::Down)
            && let Some(vertical) = vertical
        {
            let (front_name, vertical_name) = (name_of(front), name_of(DIRS[vertical]));
            for (var, path) in textures.iter_mut() {
                if var == front_name {
                    *path = ctx.faces[vertical].clone();
                } else if var == vertical_name {
                    *path = ctx.faces[front.index()].clone();
                }
            }
        }
    } else if let Some(target) = target.filter(|_| ctx.shape == "Terracotta") {
        (x, y) = rotation_between(Dir::South, target);
    }
    if oriented && (x != 0 || y != 0) {
        for el in &mut elements {
            (el.from, el.to) = unturn_box((el.from, el.to), x, y);
        }
    }
    Model::new(elements, textures).turn(x, y)
}

fn pillar(state: &State, ctx: &Ctx) -> Model {
    let (x, y) = match state.prop("pillar_axis") {
        Some("x") => (90, 90),
        Some("z") => (90, 0),
        _ => (0, 0),
    };
    let boxes = state_boxes(state, Prefer::Collision);
    let elements = if is_full(&boxes) {
        cube(ctx.tinted())
    } else {
        boxes_to_elements(&boxes.into_iter().map(|b| unturn_box(b, x, y)).collect::<Vec<_>>(), ctx.tinted())
    };
    Model::new(elements, side_textures(ctx.faces)).turn(x, y)
}

fn box_shape(state: &State, ctx: &Ctx) -> Model {
    let boxes = state_boxes(state, Prefer::Collision);
    if is_full(&boxes) {
        return oriented(state, ctx, cube(ctx.tinted()), false);
    }
    oriented(state, ctx, boxes_to_elements(&boxes, ctx.tinted()), true)
}

fn textures(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs.iter().map(|(v, t)| ((*v).to_owned(), (*t).to_owned())).collect()
}

const Y45: fn([f32; 3]) -> Rotation = |origin| Rotation { origin, axis: 1, angle: 45.0 };

/// Two planes crossed through the block's middle, `height` tall.
fn cross_elements(texture: &str, tint: bool, height: f32) -> Vec<Element> {
    let d = 8.0 * SQRT_2;
    let uv = [0.0, 16.0 - height, 16.0, 16.0];
    let rotation = Y45([8.0, 8.0, 8.0]);
    vec![
        plane([8.0 - d, 0.0, 8.0], [8.0 + d, height, 8.0], &[Dir::North, Dir::South], texture, uv, tint).turned(rotation),
        plane([8.0, 0.0, 8.0 - d], [8.0, height, 8.0 + d], &[Dir::West, Dir::East], texture, uv, tint).turned(rotation),
    ]
}

fn cross(ctx: &Ctx) -> Model {
    let texture = ctx.face(Dir::North);
    Model::new(cross_elements("cross", (ctx.tints)(texture), 16.0), textures(&[("cross", texture), ("particle", texture)])).without_ao()
}

const FULL: [f32; 4] = [0.0, 0.0, 16.0, 16.0];

fn rows(ctx: &Ctx) -> Model {
    let texture = ctx.face(Dir::North);
    let tint = (ctx.tints)(texture);
    let (we, ns) = ([Dir::West, Dir::East], [Dir::North, Dir::South]);
    let elements = vec![
        plane([4.0, 0.0, 0.0], [4.0, 16.0, 16.0], &we, "crop", FULL, tint),
        plane([12.0, 0.0, 0.0], [12.0, 16.0, 16.0], &we, "crop", FULL, tint),
        plane([0.0, 0.0, 4.0], [16.0, 16.0, 4.0], &ns, "crop", FULL, tint),
        plane([0.0, 0.0, 12.0], [16.0, 16.0, 12.0], &ns, "crop", FULL, tint),
    ];
    Model::new(elements, textures(&[("crop", texture), ("particle", texture)])).without_ao()
}

/// A torch's stick: its window of the torch image, as tall as it is.
fn torch_element(from: [f32; 3], to: [f32; 3], rotation: Option<Rotation>, texture: &str) -> Element {
    let height = to[1] - from[1];
    let mut el = Element::new(from, to).unshaded();
    el.rotation = rotation;
    for dir in DIRS {
        let uv = match dir {
            Dir::Down => [7.0, 13.0, 9.0, 15.0],
            Dir::Up => [7.0, 6.0, 9.0, 8.0],
            _ => [7.0, 6.0, 9.0, 6.0 + height],
        };
        el.faces.push((dir, Face::new(texture).uv(uv)));
    }
    el
}

/// The bounds of turned elements.
fn bounds(elements: &[Element], x: u16, y: u16) -> Box6 {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for el in elements {
        let (from, to) = turn_box((el.from, el.to), x, y);
        for i in 0..3 {
            lo[i] = lo[i].min(from[i]);
            hi[i] = hi[i].max(to[i]);
        }
    }
    (lo, hi)
}

/// Of `candidates`, the turn that puts the elements' middle nearest the selection box's.
fn fit_rotation(elements: &[Element], outline: Option<[f32; 6]>, candidates: &[(u16, u16)]) -> (u16, u16) {
    let Some(o) = outline else { return candidates[0] };
    let want = [o[0] + o[3], o[1] + o[4], o[2] + o[5]].map(|v| v * 8.0);
    let mut best = (candidates[0], f32::INFINITY);
    for &(x, y) in candidates {
        let (lo, hi) = bounds(elements, x, y);
        let d = (0..3).map(|i| ((lo[i] + hi[i]) / 2.0 - want[i]).powi(2)).sum::<f32>().sqrt();
        if d < best.1 - 1e-6 {
            best = ((x, y), d);
        }
    }
    best.0
}

/// Of the quarter turns about y, the one that puts the elements' corners' mean nearest the selection box's middle.
fn fit_rotation_y(elements: &[Element], outline: Option<[f32; 6]>) -> u16 {
    let Some(o) = outline else { return 0 };
    let target = [(o[0] + o[3]) * 8.0, (o[2] + o[5]) * 8.0];
    let mut best = (0, f32::INFINITY);
    for y in [0, 90, 180, 270] {
        let points: Vec<[f32; 3]> = elements.iter().flat_map(|el| [el.from, el.to]).map(|p| turn_y(p, y)).collect();
        let n = points.len() as f32;
        let (cx, cz) = (points.iter().map(|p| p[0]).sum::<f32>() / n, points.iter().map(|p| p[2]).sum::<f32>() / n);
        let d = ((cx - target[0]).powi(2) + (cz - target[1]).powi(2)).sqrt();
        if d < best.1 {
            best = (y, d);
        }
    }
    best.0
}

fn torch(state: &State, ctx: &Ctx) -> Model {
    let texture = ctx.face(Dir::North);
    let tex = textures(&[("torch", texture), ("particle", texture)]);
    match state.prop("torch_facing_direction") {
        None | Some("top" | "unknown") => Model::new(vec![torch_element([7.0, 0.0, 7.0], [9.0, 10.0, 9.0], None, "torch")], tex).without_ao(),
        Some(_) => {
            let lean = Rotation { origin: [0.0, 3.5, 8.0], axis: 2, angle: -22.5 };
            let elements = vec![torch_element([-1.0, 3.5, 7.0], [1.0, 13.5, 9.0], Some(lean), "torch")];
            let y = fit_rotation_y(&elements, state.outline);
            Model::new(elements, tex).without_ao().turn(0, y)
        }
    }
}

const PLACEMENTS: [(u16, u16); 8] = [(0, 0), (0, 90), (180, 0), (180, 90), (90, 0), (90, 90), (90, 180), (90, 270)];

fn lever(state: &State, ctx: &Ctx) -> Model {
    let (base, handle) = (ctx.face(Dir::East), ctx.face(Dir::North));
    let on = state.set("open_bit");
    let elements = vec![
        cuboid([5.0, 0.0, 4.0], [11.0, 3.0, 12.0], Texture::All("base"), true, Tinted::None),
        torch_element([7.0, 1.0, 7.0], [9.0, 11.0, 9.0], Some(Rotation { origin: [8.0, 1.0, 8.0], axis: 0, angle: if on { -45.0 } else { 45.0 } }), "handle"),
    ];
    let direction = state.prop("lever_direction").unwrap_or("");
    let axis = if direction.ends_with("_east_west") { 90 } else { 0 };
    let candidates: Vec<(u16, u16)> = if direction.starts_with("up_") || direction.starts_with("down_") {
        PLACEMENTS.into_iter().filter(|(x, y)| *x != 90 && *y == axis).collect()
    } else {
        PLACEMENTS.into_iter().filter(|(x, _)| *x == 90).collect()
    };
    let (x, y) = fit_rotation(&elements[..1], state.outline, &candidates);
    Model::new(elements, textures(&[("base", base), ("handle", handle), ("particle", base)])).turn(x, y)
}

/// A repeater or comparator: its slab and torches at (x, z), each lit or, with `None`, as the block is.
fn diode(state: &State, ctx: &Ctx, torches: &[(f32, f32, Option<bool>)]) -> Model {
    let lit = state.name.starts_with("powered_") || state.set("output_lit_bit");
    let image = |on: bool| {
        let path = format!("textures/blocks/redstone_torch_{}", if on { "on" } else { "off" });
        if (ctx.has_image)(&path) { path } else { ctx.face(Dir::North).to_owned() }
    };
    let mut elements = vec![cuboid([0.0; 3], [16.0, 2.0, 16.0], Texture::OwnSide, true, Tinted::None)];
    for &(x, z, on) in torches {
        let texture = match on {
            None => "torch",
            Some(true) => "torch_on",
            Some(false) => "torch_off",
        };
        elements.push(torch_element([x - 1.0, 2.0, z - 1.0], [x + 1.0, 7.0, z + 1.0], None, texture));
    }
    let mut tex = side_textures(ctx.faces);
    tex.extend([("torch".into(), image(lit)), ("torch_on".into(), image(true)), ("torch_off".into(), image(false))]);
    let facing = state.prop("minecraft:cardinal_direction").map(str::to_owned).or_else(|| {
        let n = state.prop("direction").and_then(|d| d.parse::<usize>().ok()).unwrap_or(0);
        ["south", "west", "north", "east"].get(n).map(|s| (*s).to_owned())
    });
    let y = match facing.as_deref() {
        Some("east") => 90,
        Some("south") => 180,
        Some("west") => 270,
        _ => 0,
    };
    Model::new(elements, tex).turn(0, y)
}

fn lantern(state: &State, ctx: &Ctx) -> Model {
    let hanging = state.set("hanging");
    let dy = if hanging { 1.0 } else { 0.0 };
    let sides = |el: Element, side: [f32; 4], top: [f32; 4]| {
        DIRS.iter().fold(el, |el, d| el.face(*d, Face::new("lantern").uv(if matches!(d, Dir::Up | Dir::Down) { top } else { side })))
    };
    let (y0, y1, uv) = if hanging { (10.0, 16.0, [11.0, 1.0, 14.0, 7.0]) } else { (9.0, 11.0, [11.0, 10.0, 14.0, 12.0]) };
    let rotation = Y45([8.0, 8.0, 8.0]);
    let elements = vec![
        sides(Element::new([5.0, dy, 5.0], [11.0, 7.0 + dy, 11.0]), [0.0, 2.0, 6.0, 9.0], [0.0, 9.0, 6.0, 15.0]),
        sides(Element::new([6.0, 7.0 + dy, 6.0], [10.0, 9.0 + dy, 10.0]), [1.0, 0.0, 5.0, 2.0], [1.0, 10.0, 5.0, 14.0]),
        plane([6.5, y0, 8.0], [9.5, y1, 8.0], &[Dir::North, Dir::South], "lantern", uv, false).turned(rotation),
        plane([8.0, y0, 6.5], [8.0, y1, 9.5], &[Dir::West, Dir::East], "lantern", uv, false).turned(rotation),
    ];
    let texture = ctx.face(Dir::North);
    Model::new(elements, textures(&[("lantern", texture), ("particle", texture)]))
}

fn rail(state: &State, ctx: &Ctx) -> Model {
    let dir: u8 = state.prop("rail_direction").and_then(|d| d.parse().ok()).unwrap_or(0);
    let texture = ctx.face(Dir::North);
    let tex = textures(&[("rail", texture), ("particle", texture)]);
    let flat = || vec![plane([0.0, 1.0, 0.0], [16.0, 1.0, 16.0], &[Dir::Up, Dir::Down], "rail", FULL, false)];
    let quarter = |want: &dyn Fn(u16) -> bool| [0, 90, 180, 270].into_iter().find(|y| want(*y)).unwrap_or(0);
    let ascending = match dir {
        2 => Some(Dir::East),
        3 => Some(Dir::West),
        4 => Some(Dir::North),
        5 => Some(Dir::South),
        _ => None,
    };
    if let Some(towards) = ascending {
        let d = 8.0 * SQRT_2;
        let slope = plane([0.0, 9.0, 8.0 - d], [16.0, 9.0, 8.0 + d], &[Dir::Up, Dir::Down], "rail", FULL, false)
            .turned(Rotation { origin: [8.0, 9.0, 8.0], axis: 0, angle: -45.0 });
        // Turned by -45 about x, the sheet rises to the south: that end goes the way the rail climbs.
        let y = quarter(&|y| Dir::South.turned(0, y) == towards);
        return Model::new(vec![slope], tex).without_ao().turn(0, y);
    }
    let curve = match dir {
        6 => Some([Dir::South, Dir::East]),
        7 => Some([Dir::South, Dir::West]),
        8 => Some([Dir::North, Dir::West]),
        9 => Some([Dir::North, Dir::East]),
        _ => None,
    };
    let y = match curve {
        Some(want) => quarter(&|y| [Dir::South, Dir::East].iter().all(|s| want.contains(&s.turned(0, y)))),
        None if dir == 1 => 90,
        None => 0,
    };
    Model::new(flat(), tex).without_ao().turn(0, y)
}

/// Redstone dust, which no state of ours connects: the lone dot.
fn red_dust(ctx: &Ctx) -> Model {
    let cross = ctx.face(Dir::Down);
    let tint = (ctx.tints)(cross);
    let el = plane([0.0, 0.25, 0.0], [16.0, 0.25, 16.0], &[Dir::Up, Dir::Down], "cross", FULL, tint);
    Model::new(vec![el], textures(&[("cross", cross), ("line", ctx.face(Dir::Up)), ("particle", cross)])).without_ao()
}

fn flat_top(ctx: &Ctx, var: &str, y: f32) -> Model {
    let texture = ctx.face(Dir::Up);
    let el = plane([0.0, y, 0.0], [16.0, y, 16.0], &[Dir::Up, Dir::Down], var, FULL, (ctx.tints)(texture));
    Model::new(vec![el], textures(&[(var, texture), ("particle", texture)])).without_ao()
}

/// A sheet a little off a side of the block, facing both ways.
fn side_plane(dir: Dir, texture: &str, tint: bool) -> Element {
    let e = 0.8;
    let (from, to) = match dir {
        Dir::North => ([0.0, 0.0, e], [16.0, 16.0, e]),
        Dir::South => ([0.0, 0.0, 16.0 - e], [16.0, 16.0, 16.0 - e]),
        Dir::West => ([e, 0.0, 0.0], [e, 16.0, 16.0]),
        Dir::East => ([16.0 - e, 0.0, 0.0], [16.0 - e, 16.0, 16.0]),
        Dir::Down => ([0.0, e, 0.0], [16.0, e, 16.0]),
        Dir::Up => ([0.0, 16.0 - e, 0.0], [16.0, 16.0 - e, 16.0]),
    };
    cuboid(from, to, Texture::All(texture), false, if tint { Tinted::All } else { Tinted::None })
}

fn vine(state: &State, ctx: &Ctx) -> Model {
    let bits: u8 = state.prop("vine_direction_bits").and_then(|b| b.parse().ok()).unwrap_or(0);
    let texture = ctx.face(Dir::North);
    let tint = (ctx.tints)(texture);
    let mut sides: Vec<Dir> = [(Dir::South, 1), (Dir::West, 2), (Dir::North, 4), (Dir::East, 8)].into_iter().filter(|(_, b)| bits & b != 0).map(|(d, _)| d).collect();
    if sides.is_empty() {
        sides.push(Dir::Up);
    }
    Model::new(sides.into_iter().map(|d| side_plane(d, "vine", tint)).collect(), textures(&[("vine", texture), ("particle", texture)])).without_ao()
}

fn multiface(state: &State, ctx: &Ctx) -> Option<Model> {
    let bits: u8 = state.prop("multi_face_direction_bits").and_then(|b| b.parse().ok()).unwrap_or(0);
    let texture = ctx.face(Dir::North);
    let tint = (ctx.tints)(texture);
    let sides: Vec<Element> = DIRS.iter().enumerate().filter(|(i, _)| bits & (1 << i) != 0).map(|(_, d)| side_plane(*d, "face", tint)).collect();
    (!sides.is_empty()).then(|| Model::new(sides, textures(&[("face", texture), ("particle", texture)])).without_ao())
}

fn arm_y(side: Dir) -> u16 {
    match side {
        Dir::East => 90,
        Dir::South => 180,
        Dir::West => 270,
        _ => 0,
    }
}

fn connection<'a>(state: &'a State, side: Dir) -> Option<&'a str> {
    state.prop(&format!("minecraft:connection_{}", name_of(side)))
}

fn fence(state: &State, ctx: &Ctx) -> Vec<Model> {
    let tex = side_textures(ctx.faces);
    let to_elements = |boxes: &[[f32; 6]]| boxes_to_elements(&boxes.iter().filter_map(element_box).collect::<Vec<_>>(), ctx.tinted());
    let post = facts::fence(0);
    let mut out = vec![Model::new(to_elements(&post), tex.clone())];
    let arm: Vec<[f32; 6]> = facts::fence(1).into_iter().filter(|b| !post.contains(b)).collect();
    for side in SIDES {
        if connection(state, side) == Some("1") && !arm.is_empty() {
            out.push(Model::new(to_elements(&arm), tex.clone()).turn(0, arm_y(side)));
        }
    }
    out
}

/// A pane or bars: a post and a sheet to each connected side, to every side when none is.
fn pane(state: &State, ctx: &Ctx) -> Vec<Model> {
    let names: [(Dir, &str); 6] = [(Dir::Up, "edge"), (Dir::Down, "edge"), (Dir::North, "pane"), (Dir::South, "pane"), (Dir::West, "pane"), (Dir::East, "pane")];
    let tex = textures(&[("pane", ctx.face(Dir::North)), ("edge", ctx.face(Dir::Up)), ("particle", ctx.face(Dir::North))]);
    let piece = |from, to| cuboid(from, to, Texture::Sides(&names), true, Tinted::None);
    let mut out = vec![Model::new(vec![piece([7.0, 0.0, 7.0], [9.0, 16.0, 9.0])], tex.clone())];
    let connected: Vec<Dir> = SIDES.into_iter().filter(|s| connection(state, *s) == Some("1")).collect();
    for side in if connected.is_empty() { SIDES.to_vec() } else { connected } {
        out.push(Model::new(vec![piece([7.0, 0.0, 0.0], [9.0, 16.0, 7.0])], tex.clone()).turn(0, arm_y(side)));
    }
    out
}

fn wall(state: &State, ctx: &Ctx) -> Vec<Model> {
    let tex = side_textures(ctx.faces);
    let mut out = Vec::new();
    for side in SIDES {
        let kind = state.prop(&format!("wall_connection_type_{}", name_of(side))).unwrap_or("none");
        if kind == "none" {
            continue;
        }
        let height = if kind == "tall" { 16.0 } else { 14.0 };
        out.push(Model::new(vec![cuboid([5.0, 0.0, 0.0], [11.0, height, 8.0], Texture::OwnSide, true, Tinted::None)], tex.clone()).turn(0, arm_y(side)));
    }
    if state.prop("wall_post_bit") != Some("0") || out.is_empty() {
        out.insert(0, Model::new(vec![cuboid([4.0, 0.0, 4.0], [12.0, 16.0, 12.0], Texture::OwnSide, true, Tinted::None)], tex));
    }
    out
}

fn fence_gate(state: &State, ctx: &Ctx) -> Model {
    let down = if state.set("in_wall_bit") { 3.0 } else { 0.0 };
    let b = |from: [f32; 3], to: [f32; 3]| cuboid([from[0], from[1] - down, from[2]], [to[0], to[1] - down, to[2]], Texture::All("gate"), true, Tinted::None);
    let mut elements = vec![b([0.0, 5.0, 7.0], [2.0, 16.0, 9.0]), b([14.0, 5.0, 7.0], [16.0, 16.0, 9.0])];
    if state.set("open_bit") {
        elements.extend([
            b([0.0, 6.0, 13.0], [2.0, 15.0, 15.0]),
            b([14.0, 6.0, 13.0], [16.0, 15.0, 15.0]),
            b([0.0, 6.0, 9.0], [2.0, 9.0, 13.0]),
            b([0.0, 12.0, 9.0], [2.0, 15.0, 13.0]),
            b([14.0, 6.0, 9.0], [16.0, 9.0, 13.0]),
            b([14.0, 12.0, 9.0], [16.0, 15.0, 13.0]),
        ]);
    } else {
        elements.extend([
            b([6.0, 6.0, 7.0], [8.0, 15.0, 9.0]),
            b([8.0, 6.0, 7.0], [10.0, 15.0, 9.0]),
            b([2.0, 6.0, 7.0], [6.0, 9.0, 9.0]),
            b([2.0, 12.0, 7.0], [6.0, 15.0, 9.0]),
            b([10.0, 6.0, 7.0], [14.0, 9.0, 9.0]),
            b([10.0, 12.0, 7.0], [14.0, 15.0, 9.0]),
        ]);
    }
    let y = match facing_of(state).as_deref() {
        Some("west") => 90,
        Some("north") => 180,
        Some("east") => 270,
        _ => 0,
    };
    let texture = ctx.face(Dir::North);
    Model::new(elements, textures(&[("gate", texture), ("particle", texture)])).turn(0, y)
}

/// `minecraft:cardinal_direction`, else the old `direction` (0 south, 1 west, 2 north, 3 east).
fn facing_of(state: &State) -> Option<String> {
    state.prop("minecraft:cardinal_direction").map(str::to_owned).or_else(|| {
        let n = state.prop("direction").and_then(|d| d.parse::<usize>().ok()).unwrap_or(0);
        ["south", "west", "north", "east"].get(n).map(|s| (*s).to_owned())
    })
}

fn facing_y(state: &State) -> u16 {
    match facing_of(state).as_deref() {
        Some("east") => 90,
        Some("south") => 180,
        Some("west") => 270,
        _ => 0,
    }
}

/// A face's texture window and its quarter turns.
type TurnedUv = ([f32; 4], u16);

/// A door half: a slab 3 thick turned to its facing, a quarter further about its hinge when open.
fn door(state: &State, ctx: &Ctx) -> Model {
    let upper = state.set("upper_block_bit");
    let right = state.set("door_hinge_bit");
    let open = state.set("open_bit");
    // north, south, west, east, then down and up with their turns.
    let (sides, down, up): ([[f32; 4]; 4], TurnedUv, TurnedUv) = match (right, open) {
        (false, false) => ([[3.0, 0.0, 0.0, 16.0], [0.0, 0.0, 3.0, 16.0], [0.0, 0.0, 16.0, 16.0], [16.0, 0.0, 0.0, 16.0]], ([16.0, 13.0, 0.0, 16.0], 90), ([0.0, 3.0, 16.0, 0.0], 90)),
        (false, true) => ([[0.0, 0.0, 3.0, 16.0], [0.0, 0.0, 3.0, 16.0], [16.0, 0.0, 0.0, 16.0], [0.0, 0.0, 16.0, 16.0]], ([0.0, 16.0, 16.0, 13.0], 90), ([0.0, 3.0, 16.0, 0.0], 270)),
        (true, false) => ([[3.0, 0.0, 0.0, 16.0], [0.0, 0.0, 3.0, 16.0], [16.0, 0.0, 0.0, 16.0], [0.0, 0.0, 16.0, 16.0]], ([0.0, 13.0, 16.0, 16.0], 90), ([0.0, 0.0, 16.0, 3.0], 270)),
        (true, true) => ([[3.0, 0.0, 0.0, 16.0], [3.0, 0.0, 0.0, 16.0], [0.0, 0.0, 16.0, 16.0], [16.0, 0.0, 0.0, 16.0]], ([16.0, 16.0, 0.0, 13.0], 90), ([0.0, 0.0, 16.0, 3.0], 90)),
    };
    let mut el = Element::new([0.0; 3], [3.0, 16.0, 16.0]);
    for (side, uv) in [Dir::North, Dir::South, Dir::West, Dir::East].into_iter().zip(sides) {
        el.faces.push((side, Face { cull: (side != Dir::East).then_some(side), ..Face::new("door").uv(uv) }));
    }
    let (end, (uv, turn)) = if upper { (Dir::Up, up) } else { (Dir::Down, down) };
    el.faces.push((end, Face { rotation: turn, cull: Some(end), ..Face::new("door").uv(uv) }));
    let facing = match state.prop("minecraft:cardinal_direction") {
        Some(c) => match c {
            "south" => "east",
            "west" => "south",
            "north" => "west",
            _ => "north",
        },
        None => ["east", "south", "west", "north"].get(state.prop("direction").and_then(|d| d.parse::<usize>().ok()).unwrap_or(0)).copied().unwrap_or("east"),
    };
    let base = match facing {
        "south" => 90,
        "west" => 180,
        "north" => 270,
        _ => 0,
    };
    let y = (base + if open { if right { 270 } else { 90 } } else { 0 }) % 360;
    let texture = ctx.face(Dir::North);
    Model::new(vec![el], textures(&[("door", texture), ("particle", texture)])).without_ao().turn(0, y)
}

fn ladder(state: &State, ctx: &Ctx) -> Option<Model> {
    let boxes = if state.collision.is_empty() { Vec::new() } else { state_boxes(state, Prefer::Collision) };
    let (from, to) = *boxes.first()?;
    let size = [0, 1, 2].map(|i| to[i] - from[i]);
    let axis = (0..3).min_by(|a, b| size[*a].total_cmp(&size[*b])).unwrap_or(0);
    let at = if from[axis] == 0.0 { 0.8 } else { 15.2 };
    let (mut f, mut t) = (from, to);
    (f[axis], t[axis]) = (at, at);
    let texture = ctx.face(Dir::North);
    Some(Model::new(vec![cuboid(f, t, Texture::All("ladder"), false, Tinted::None)], textures(&[("ladder", texture), ("particle", texture)])).without_ao())
}

fn piston(state: &State, ctx: &Ctx) -> Model {
    let [bottom, inner, side] = [&ctx.faces[0], &ctx.faces[1], &ctx.faces[2]];
    let sticky = state.name.contains("sticky");
    let image = |path: &str, or: &str| if (ctx.has_image)(path) { path.to_owned() } else { or.to_owned() };
    let normal = image("textures/blocks/piston_top_normal", inner);
    let head = if sticky { image("textures/blocks/piston_top_sticky", &normal) } else { normal.clone() };
    let around = |el: Element, uv: [f32; 4], cull: bool| SIDES.iter().fold(el, |el, d| el.face(*d, Face { cull: cull.then_some(*d), ..Face::new("side").uv(uv) }));
    let base = around(Element::new([0.0; 3], [16.0, 12.0, 16.0]), [0.0, 4.0, 16.0, 16.0], true)
        .face(Dir::Down, Face { cull: Some(Dir::Down), ..Face::new("bottom") })
        .face(Dir::Up, Face::new("inner"));
    let top = around(Element::new([0.0, 12.0, 0.0], [16.0; 3]), [0.0, 0.0, 16.0, 4.0], true)
        .face(Dir::Up, Face { cull: Some(Dir::Up), ..Face::new("head") })
        .face(Dir::Down, Face::new("plate"));
    let facing = ["down", "up", "south", "north", "east", "west"].get(state.prop("facing_direction").and_then(|f| f.parse::<usize>().ok()).unwrap_or(1)).copied().unwrap_or("up");
    let (x, y) = rotation_between(Dir::Up, Dir::named(facing).unwrap_or(Dir::Up));
    let tex = textures(&[("bottom", bottom), ("inner", inner), ("side", side), ("head", &head), ("plate", &normal), ("particle", side)]);
    Model::new(vec![base, top], tex).without_ao().turn(x, y)
}

fn sheet(from: [f32; 3], to: [f32; 3], faces: &[(Dir, &str, [f32; 4], u16)]) -> Element {
    let mut el = Element::new(from, to).unshaded();
    for (dir, texture, uv, rotation) in faces {
        el.faces.push((*dir, Face { rotation: *rotation, ..Face::new(texture).uv(*uv) }));
    }
    el
}

fn stem_planes(from: [f32; 3], to: [f32; 3], uv: [f32; 4], [x, z]: [f32; 2]) -> Vec<Element> {
    [45.0, -45.0].map(|angle| plane(from, to, &[Dir::North, Dir::South], "stem", uv, false).turned(Rotation { origin: [x, 8.0, z], axis: 1, angle })).into()
}

fn big_dripleaf(state: &State, ctx: &Ctx) -> Model {
    let [side, tip, stem, top] = [0, 1, 2, 3].map(|i| ctx.faces[i].as_str());
    let tex = textures(&[("side", side), ("tip", tip), ("stem", stem), ("top", top), ("particle", top)]);
    let y = facing_y(state);
    if !state.set("big_dripleaf_head") {
        return Model::new(stem_planes([5.0, 0.0, 12.0], [11.0, 16.0, 12.0], [3.0, 0.0, 14.0, 16.0], [8.0, 12.0]), tex).without_ao().turn(0, y);
    }
    let mut leaf = vec![
        sheet([0.0, 15.0, 0.0], [16.0, 15.0, 16.0], &[(Dir::Up, "top", [0.0, 0.0, 16.0, 16.0], 0), (Dir::Down, "top", [0.0, 16.0, 16.0, 0.0], 0)]),
        sheet([0.0, 11.0, 0.0], [16.0, 15.0, 0.0], &[(Dir::North, "tip", [0.0, 0.0, 16.0, 4.0], 0), (Dir::South, "tip", [16.0, 0.0, 0.0, 4.0], 0)]),
        sheet([0.0, 11.0, 0.0], [0.0, 15.0, 16.0], &[(Dir::West, "side", [0.0, 0.0, 16.0, 4.0], 0), (Dir::East, "side", [16.0, 0.0, 0.0, 4.0], 0)]),
        sheet([16.0, 11.0, 0.0], [16.0, 15.0, 16.0], &[(Dir::West, "side", [0.0, 0.0, 16.0, 4.0], 0), (Dir::East, "side", [16.0, 0.0, 0.0, 4.0], 0)]),
    ];
    let angle = match state.prop("big_dripleaf_tilt") {
        Some("partial_tilt") => Some(-22.5),
        Some("full_tilt") => Some(-45.0),
        _ => None,
    };
    if let Some(angle) = angle {
        for el in &mut leaf {
            el.rotation = Some(Rotation { origin: [8.0, 15.0, 16.0], axis: 0, angle });
        }
    }
    leaf.extend(stem_planes([5.0, 0.0, 12.0], [11.0, 15.0, 12.0], [3.0, 0.0, 14.0, 16.0], [8.0, 12.0]));
    Model::new(leaf, tex).without_ao().turn(0, y)
}

fn small_dripleaf(state: &State, ctx: &Ctx) -> Model {
    let [side, top, stem_top, stem_bottom] = [0, 1, 2, 3].map(|i| ctx.faces[i].as_str());
    let upper = state.set("upper_block_bit");
    let tex = textures(&[("side", side), ("top", top), ("stem", if upper { stem_top } else { stem_bottom }), ("particle", top)]);
    let y = facing_y(state);
    if !upper {
        return Model::new(stem_planes([4.5, 0.0, 8.0], [11.5, 16.0, 8.0], [5.0, 0.0, 12.0, 16.0], [8.0, 8.0]), tex).without_ao().turn(0, y);
    }
    let edges = |from, to| sheet(from, to, &SIDES.map(|d| (d, "side", [0.0, 0.0, 8.0, 1.0], 0)));
    let mut elements = vec![
        sheet([8.0, 3.0, 8.0], [15.0, 3.0, 15.0], &[(Dir::Down, "top", [8.0, 0.0, 0.0, 8.0], 0), (Dir::Up, "top", [8.0, 8.0, 0.0, 0.0], 0)]),
        sheet([1.0, 8.02, 1.0], [8.0, 8.02, 8.0], &[(Dir::Down, "top", [0.0, 8.0, 8.0, 0.0], 0), (Dir::Up, "top", [0.0, 0.0, 8.0, 8.0], 0)]),
        sheet([1.0, 12.02, 8.0], [8.0, 12.02, 15.0], &[(Dir::Down, "top", [8.0, 0.0, 0.0, 8.0], 270), (Dir::Up, "top", [0.0, 0.0, 8.0, 8.0], 270)]),
        edges([8.0, 2.0, 8.0], [15.0, 3.0, 15.0]),
        edges([1.0, 7.02, 1.0], [8.0, 8.02, 8.0]),
        edges([1.0, 11.02, 8.0], [8.0, 12.02, 15.0]),
    ];
    elements.extend(stem_planes([4.5, 0.0, 8.0], [11.5, 14.0, 8.0], [4.0, 0.0, 12.0, 14.0], [8.0, 8.0]));
    Model::new(elements, tex).without_ao().turn(0, y)
}

fn azalea(ctx: &Ctx) -> Model {
    let plant = ctx.faces.iter().find(|f| f.ends_with("/azalea_plant") || f.ends_with(":azalea_plant") || *f == "azalea_plant").unwrap_or(&ctx.faces[0]);
    let tex = textures(&[("top", &ctx.faces[1]), ("side", &ctx.faces[2]), ("plant", plant), ("particle", &ctx.faces[1])]);
    let (side, back) = ([0.0, 0.0, 16.0, 11.0], [16.0, 0.0, 0.0, 11.0]);
    let mut elements = vec![
        sheet([0.0, 16.0, 0.0], [16.0, 16.0, 16.0], &[(Dir::Up, "top", [0.0, 0.0, 16.0, 16.0], 0), (Dir::Down, "top", [0.0, 16.0, 16.0, 0.0], 0)]),
        sheet([0.0, 5.0, 0.0], [16.0, 16.0, 0.0], &[(Dir::North, "side", side, 0), (Dir::South, "side", back, 0)]),
        sheet([0.0, 5.0, 16.0], [16.0, 16.0, 16.0], &[(Dir::South, "side", side, 0), (Dir::North, "side", back, 0)]),
        sheet([0.0, 5.0, 0.0], [0.0, 16.0, 16.0], &[(Dir::West, "side", side, 0), (Dir::East, "side", back, 0)]),
        sheet([16.0, 5.0, 0.0], [16.0, 16.0, 16.0], &[(Dir::East, "side", side, 0), (Dir::West, "side", back, 0)]),
    ];
    elements.extend(cross_elements("plant", false, 15.9));
    Model::new(elements, tex).without_ao()
}

fn beacon(ctx: &Ctx) -> Model {
    let [base, core, shell] = [&ctx.faces[0], &ctx.faces[1], &ctx.faces[2]];
    let elements = vec![
        cuboid([0.0; 3], [16.0; 3], Texture::All("shell"), true, Tinted::None),
        cuboid([2.0, 0.1, 2.0], [14.0, 3.0, 14.0], Texture::All("base"), false, Tinted::None),
        cuboid([3.0, 3.0, 3.0], [13.0, 14.0, 13.0], Texture::All("core"), false, Tinted::None),
    ];
    Model::new(elements, textures(&[("shell", shell), ("base", base), ("core", core), ("particle", core)]))
}

const SEA_PICKLES: [&[[f32; 3]]; 4] = [
    &[[6.0, 6.0, 6.0]],
    &[[3.0, 3.0, 6.0], [8.0, 8.0, 4.0]],
    &[[6.0, 9.0, 6.0], [2.0, 2.0, 4.0], [8.0, 4.0, 6.0]],
    &[[2.0, 2.0, 6.0], [9.0, 10.0, 4.0], [9.0, 2.0, 6.0], [2.0, 8.0, 7.0]],
];

fn sea_pickle(state: &State, ctx: &Ctx) -> Model {
    let alive = !state.set("dead_bit");
    let count: usize = state.prop("cluster_count").and_then(|c| c.parse().ok()).unwrap_or(0);
    let mut elements = Vec::new();
    for &[x, z, h] in SEA_PICKLES.get(count).copied().unwrap_or(SEA_PICKLES[0]) {
        elements.push(sheet(
            [x, 0.0, z],
            [x + 4.0, h, z + 4.0],
            &[
                (Dir::Down, "pickle", [8.0, 1.0, 12.0, 5.0], 0),
                (Dir::Up, "pickle", [4.0, 1.0, 8.0, 5.0], 0),
                (Dir::North, "pickle", [4.0, 5.0, 8.0, 5.0 + h], 0),
                (Dir::South, "pickle", [0.0, 5.0, 4.0, 5.0 + h], 0),
                (Dir::West, "pickle", [8.0, 5.0, 12.0, 5.0 + h], 0),
                (Dir::East, "pickle", [12.0, 5.0, 16.0, 5.0 + h], 0),
            ],
        ));
        if !alive {
            continue;
        }
        elements.extend([
            sheet([x, h - 0.05, z], [x + 4.0, h - 0.05, z + 4.0], &[(Dir::Up, "pickle", [8.0, 1.0, 12.0, 5.0], 0)]),
            sheet([x + 1.5, h - 0.8, z + 2.0], [x + 2.5, h + 2.7, z + 2.0], &[(Dir::North, "pickle", [1.0, 0.0, 3.0, 5.0], 0), (Dir::South, "pickle", [3.0, 0.0, 1.0, 5.0], 0)]),
            sheet([x + 2.0, h - 0.8, z + 1.5], [x + 2.0, h + 2.7, z + 2.5], &[(Dir::West, "pickle", [13.0, 0.0, 15.0, 5.0], 0), (Dir::East, "pickle", [15.0, 0.0, 13.0, 5.0], 0)]),
        ]);
    }
    let texture = ctx.face(Dir::North);
    Model::new(elements, textures(&[("pickle", texture), ("particle", texture)]))
}

fn pointed_dripstone(state: &State, ctx: &Ctx) -> Model {
    let index = match state.prop("dripstone_thickness") {
        Some("frustum") => 0,
        Some("middle") => 3,
        Some("base") => 1,
        Some("merge") => 4,
        _ => 2,
    };
    let texture = &ctx.faces[index];
    Model::new(cross_elements("cross", false, 16.0), textures(&[("cross", texture), ("particle", texture)])).without_ao()
}

fn fallback(state: &State, ctx: &Ctx) -> Option<Model> {
    if !state.collision.is_empty() {
        return Some(box_shape(state, ctx));
    }
    let (from, to) = element_box(&state.outline?).unwrap_or(([0.0; 3], [16.0; 3]));
    if to[1] - from[1] <= 3.2 {
        return Some(Model::new(vec![cuboid(from, to, Texture::OwnSide, true, ctx.tinted())], side_textures(ctx.faces)));
    }
    Some(cross(ctx))
}

/// Shapes drawn from their boxes, turned to their facing.
const BOX_SHAPES: &[&str] = &[
    "BlockHalf", "Stairs", "Trapdoor", "Cactus", "Cauldron", "Hopper", "Anvil", "EndRod", "LightningRod", "Candle", "CandleCake", "Bell",
    "Grindstone", "Lectern", "Campfire", "Composter", "PortalFrame", "BrewingStand", "Skull", "ShulkerBox", "Sign", "Lever",
    "TripwireHook", "Repeater", "Comparator", "Cocoa", "Bamboo", "TurtleEgg", "SnifferEgg", "DriedGhast", "HeavyCore", "Vault",
    "ChiseledBookshelf", "Shelf", "CrystalCluster", "Conduit", "DragonEgg", "StoneCutter", "SculkSensor", "CalibratedSculkSensor",
    "SculkShrieker", "FlowerPot", "ItemFrame", "GlowItemFrame", "BlockActorRendererOnly", "ChemistryTable", "FacingBlock", "Terracotta",
    "CommandBlock", "EndPortal", "EndGateway", "SlimeBlock", "HoneyBlock", "DriedKelpBlock", "MangroveRoot", "ChorusPlant", "ChorusFlower",
    "CartographyTable", "ElementBlock", "FrogSpawn", "Tripwire", "Bed", "Chest",
];

/// The model is two full-height planes crossed through the block's middle, unturned: what the
/// mesher draws as a cross.
pub fn is_cross(model: &Model) -> bool {
    let crossed = |el: &Element| el.rotation == Some(Y45([8.0, 8.0, 8.0])) && el.from[1] == 0.0 && el.to[1] == 16.0;
    model.x == 0 && model.y == 0 && model.elements.len() == 2 && model.elements.iter().all(crossed)
}

/// The state's models; empty when it draws nothing.
pub fn generate(state: &State, ctx: &Ctx) -> Vec<Model> {
    let one = |m: Model| vec![m];
    match ctx.shape {
        "Invisible" | "StructureVoid" | "CameraFacingSprite" | "ClientRequestPlaceholder" => Vec::new(),
        "Block" => {
            let prefer = if state.collision.is_empty() { Prefer::Outline } else { Prefer::Collision };
            let boxes = state_boxes(state, prefer);
            if !is_full(&boxes) {
                one(oriented(state, ctx, boxes_to_elements(&boxes, ctx.tinted()), true))
            } else if state.prop("pillar_axis").is_some() {
                one(pillar(state, ctx))
            } else {
                one(oriented(state, ctx, cube(ctx.tinted()), false))
            }
        }
        "Tree" | "Chain" | "BambooBlock" => one(pillar(state, ctx)),
        // Drawn as the whole block its textures cut out, not its legs and platform.
        "Scaffolding" => one(Model::new(cube(ctx.tinted()), side_textures(ctx.faces))),
        "TopSnow" => one(Model::new(boxes_to_elements(&state_boxes(state, Prefer::Outline), ctx.tinted()), side_textures(ctx.faces))),
        "Door" => one(door(state, ctx)),
        "Ladder" => ladder(state, ctx).into_iter().collect(),
        s if CROSS_SHAPES.contains(&s) => one(cross(ctx)),
        "DoublesidedRows" => one(rows(ctx)),
        "Torch" => one(torch(state, ctx)),
        "Lever" => one(lever(state, ctx)),
        "Repeater" => {
            let delay: f32 = state.prop("repeater_delay").and_then(|d| d.parse().ok()).unwrap_or(0.0);
            one(diode(state, ctx, &[(8.0, 3.0, None), (8.0, 7.0 + 2.0 * delay, None)]))
        }
        "Comparator" => one(diode(state, ctx, &[(4.0, 11.0, None), (12.0, 11.0, None), (8.0, 2.0, Some(state.set("output_subtract_bit")))])),
        "Lantern" => one(lantern(state, ctx)),
        "Rail" => one(rail(state, ctx)),
        "RedDust" => one(red_dust(ctx)),
        "Lilypad" => one(flat_top(ctx, "pad", 0.25)),
        "FlowerBed" | "PaleMossCarpet" => one(flat_top(ctx, "top", 1.0)),
        "Vine" => one(vine(state, ctx)),
        "MultifaceBlock" => multiface(state, ctx).into_iter().collect(),
        "Fence" => fence(state, ctx),
        "DoubleSideFence" | "MetalBars" => pane(state, ctx),
        "Wall" => wall(state, ctx),
        "FenceGate" => one(fence_gate(state, ctx)),
        "BigDripleaf" => one(big_dripleaf(state, ctx)),
        "SmallDripleaf" => one(small_dripleaf(state, ctx)),
        "Azalea" => one(azalea(ctx)),
        "Beacon" => one(beacon(ctx)),
        "SeaPickle" => one(sea_pickle(state, ctx)),
        "Piston" => one(piston(state, ctx)),
        "PointedDripstone" => one(pointed_dripstone(state, ctx)),
        s if BOX_SHAPES.contains(&s) => one(box_shape(state, ctx)),
        _ => fallback(state, ctx).into_iter().collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::layout::element::bake;

    #[test]
    fn a_rail_climbs_the_way_its_direction_says() {
        let faces: Vec<String> = std::array::from_fn::<_, 6, _>(|_| "rail".to_owned()).to_vec();
        let faces: Faces = faces.try_into().unwrap();
        let never = |_: &str| false;
        let ctx = Ctx { shape: "Rail", faces: &faces, tint_faces: None, tints: &never, has_image: &never };
        // 2 rises east, 3 west, 4 north, 5 south: the high edge is a block up on that side.
        for (direction, high) in [("2", [16.0, f32::NAN]), ("3", [0.0, f32::NAN]), ("4", [f32::NAN, 0.0]), ("5", [f32::NAN, 16.0])] {
            let props = [("rail_direction", direction)];
            let state = State { name: "rail", props: &props, collision: &[], outline: None };
            let up = bake(&rail(&state, &ctx)).into_iter().next().unwrap();
            let top: Vec<[f32; 3]> = up.corners.iter().filter(|c| c[1] > 16.5).copied().collect();
            assert_eq!(top.len(), 2, "{direction}");
            let (axis, want) = if high[0].is_nan() { (2, high[1]) } else { (0, high[0]) };
            assert!(top.iter().all(|c| (c[axis] - want).abs() < 1e-3), "{direction}: {top:?}");
        }
    }
}
