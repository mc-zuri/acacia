//! Block models as Java's model format describes them (boxes of faces in 1/16 block, turned by a
//! quarter-turn `x` then `y`), which is how Bedrock blocks are laid out here, baked to corners and
//! texels.

/// Face directions in the order the layout lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dir {
    Down,
    Up,
    North,
    South,
    West,
    East,
}

pub const DIRS: [Dir; 6] = [Dir::Down, Dir::Up, Dir::North, Dir::South, Dir::West, Dir::East];
pub const SIDES: [Dir; 4] = [Dir::North, Dir::East, Dir::South, Dir::West];

impl Dir {
    pub fn index(self) -> usize {
        self as usize
    }

    pub fn vec(self) -> [f32; 3] {
        match self {
            Dir::Down => [0.0, -1.0, 0.0],
            Dir::Up => [0.0, 1.0, 0.0],
            Dir::North => [0.0, 0.0, -1.0],
            Dir::South => [0.0, 0.0, 1.0],
            Dir::West => [-1.0, 0.0, 0.0],
            Dir::East => [1.0, 0.0, 0.0],
        }
    }

    /// The axis it runs along: 0 x, 1 y, 2 z.
    pub fn axis(self) -> usize {
        match self {
            Dir::West | Dir::East => 0,
            Dir::Down | Dir::Up => 1,
            Dir::North | Dir::South => 2,
        }
    }

    /// Index in [`crate::assets::FACE_NAMES`]: east, west, up, down, south, north.
    pub fn face(self) -> u8 {
        match self {
            Dir::East => 0,
            Dir::West => 1,
            Dir::Up => 2,
            Dir::Down => 3,
            Dir::South => 4,
            Dir::North => 5,
        }
    }

    pub fn named(name: &str) -> Option<Dir> {
        Some(match name {
            "down" => Dir::Down,
            "up" => Dir::Up,
            "north" => Dir::North,
            "south" => Dir::South,
            "west" => Dir::West,
            "east" => Dir::East,
            _ => return None,
        })
    }

    /// The direction a vector points along most.
    pub fn nearest(v: [f32; 3]) -> Option<Dir> {
        let mut best = (None, 0.0);
        for d in DIRS {
            let along = dot(v, d.vec());
            if along > best.1 {
                best = (Some(d), along);
            }
        }
        best.0
    }

    /// After a model's `x` then `y` quarter turns.
    pub fn turned(self, x: u16, y: u16) -> Dir {
        let v = turn_model(self.vec().map(|c| c + 8.0), x, y).map(|c| c - 8.0);
        Dir::nearest(v).unwrap_or(self)
    }
}

pub fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// One face of an element: the texture variable it reads, its window of that texture (`None`: the
/// window its place on the block gives), quarter turns of the texture, the side whose neighbour
/// hides it, and whether it takes the block's tint.
#[derive(Debug, Clone, PartialEq)]
pub struct Face {
    pub texture: String,
    pub uv: Option<[f32; 4]>,
    pub rotation: u16,
    pub cull: Option<Dir>,
    pub tint: bool,
}

impl Face {
    pub fn new(texture: &str) -> Face {
        Face { texture: texture.to_owned(), uv: None, rotation: 0, cull: None, tint: false }
    }

    pub fn uv(self, uv: [f32; 4]) -> Face {
        Face { uv: Some(uv), ..self }
    }
}

/// A turn of an element about `origin`, `angle` degrees about an axis (0 x, 1 y, 2 z).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rotation {
    pub origin: [f32; 3],
    pub axis: usize,
    pub angle: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    pub from: [f32; 3],
    pub to: [f32; 3],
    pub rotation: Option<Rotation>,
    /// Shaded by the way its faces face; `false` draws them at full brightness.
    pub shade: bool,
    pub faces: Vec<(Dir, Face)>,
}

impl Element {
    pub fn new(from: [f32; 3], to: [f32; 3]) -> Element {
        Element { from, to, rotation: None, shade: true, faces: Vec::new() }
    }

    pub fn face(mut self, dir: Dir, face: Face) -> Element {
        self.faces.push((dir, face));
        self
    }

    pub fn turned(self, rotation: Rotation) -> Element {
        Element { rotation: Some(rotation), ..self }
    }

    pub fn unshaded(self) -> Element {
        Element { shade: false, ..self }
    }
}

/// What a texture variable of a face names: the face's own direction, one name for all, or a name per direction.
#[derive(Debug, Clone, Copy)]
pub enum Texture<'a> {
    OwnSide,
    All(&'a str),
    Sides(&'a [(Dir, &'a str)]),
}

/// Which faces of a box take the tint.
#[derive(Debug, Clone, Copy)]
pub enum Tinted {
    None,
    All,
    Sides([bool; 6]),
}

/// A box with a face to every side its thickness allows: a flat box has only the two across its
/// thin axis. Faces on the block's edge are hidden by a neighbour there when `cull`.
pub fn cuboid(from: [f32; 3], to: [f32; 3], texture: Texture, cull: bool, tint: Tinted) -> Element {
    let size = [0, 1, 2].map(|i| to[i] - from[i]);
    let flat = size.iter().position(|s| *s == 0.0);
    let mut el = Element::new(from, to);
    for dir in DIRS {
        let axis = dir.axis();
        if flat.is_some_and(|f| f != axis) {
            continue;
        }
        let name = match texture {
            Texture::OwnSide => name_of(dir).to_owned(),
            Texture::All(name) => name.to_owned(),
            Texture::Sides(names) => names.iter().find(|(d, _)| *d == dir).map_or_else(|| name_of(dir).to_owned(), |(_, n)| (*n).to_owned()),
        };
        let mut face = Face::new(&name);
        let on_edge = if matches!(dir, Dir::Down | Dir::North | Dir::West) { from[axis] == 0.0 } else { to[axis] == 16.0 };
        if cull && on_edge && flat.is_none() {
            face.cull = Some(dir);
        }
        face.tint = match tint {
            Tinted::None => false,
            Tinted::All => true,
            Tinted::Sides(sides) => sides[dir.index()],
        };
        el.faces.push((dir, face));
    }
    el
}

/// A sheet without thickness: the faces named, each reading `uv` of `texture`, drawn unshaded.
pub fn plane(from: [f32; 3], to: [f32; 3], faces: &[Dir], texture: &str, uv: [f32; 4], tint: bool) -> Element {
    let mut el = Element::new(from, to).unshaded();
    for dir in faces {
        el.faces.push((*dir, Face { tint, ..Face::new(texture).uv(uv) }));
    }
    el
}

pub fn name_of(dir: Dir) -> &'static str {
    match dir {
        Dir::Down => "down",
        Dir::Up => "up",
        Dir::North => "north",
        Dir::South => "south",
        Dir::West => "west",
        Dir::East => "east",
    }
}

/// A model: its elements, what their texture variables name, its quarter turns and whether its
/// faces darken towards their neighbours.
#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    pub elements: Vec<Element>,
    pub textures: Vec<(String, String)>,
    pub x: u16,
    pub y: u16,
    pub ao: bool,
}

impl Model {
    pub fn new(elements: Vec<Element>, textures: Vec<(String, String)>) -> Model {
        Model { elements, textures, x: 0, y: 0, ao: true }
    }

    pub fn turn(self, x: u16, y: u16) -> Model {
        Model { x, y, ..self }
    }

    pub fn without_ao(self) -> Model {
        Model { ao: false, ..self }
    }

    pub fn texture(&self, variable: &str) -> Option<&str> {
        self.textures.iter().find(|(v, _)| v == variable).map(|(_, t)| t.as_str())
    }
}

/// One baked face: corners counter-clockwise from outside and the texels at each.
#[derive(Debug, Clone, PartialEq)]
pub struct Baked {
    pub corners: [[f32; 3]; 4],
    pub uv: [[f32; 2]; 4],
    pub texture: String,
    pub tint: bool,
    /// The way it is shaded as; `None` at full brightness.
    pub shade: Option<Dir>,
    pub cull: Option<Dir>,
    pub ao: bool,
}

/// The window a face covers when the texture lies on the block unturned.
fn default_uv(dir: Dir, [x0, y0, z0]: [f32; 3], [x1, y1, z1]: [f32; 3]) -> [f32; 4] {
    match dir {
        Dir::Down => [x0, 16.0 - z1, x1, 16.0 - z0],
        Dir::Up => [x0, z0, x1, z1],
        Dir::North => [16.0 - x1, 16.0 - y1, 16.0 - x0, 16.0 - y0],
        Dir::South => [x0, 16.0 - y1, x1, 16.0 - y0],
        Dir::West => [z0, 16.0 - y1, z1, 16.0 - y0],
        Dir::East => [16.0 - z1, 16.0 - y1, 16.0 - z0, 16.0 - y0],
    }
}

/// A face's corners in the order its texture window is read: counter-clockwise from outside,
/// starting at the window's first corner.
fn corners(dir: Dir, [x0, y0, z0]: [f32; 3], [x1, y1, z1]: [f32; 3]) -> [[f32; 3]; 4] {
    match dir {
        Dir::Down => [[x0, y0, z1], [x0, y0, z0], [x1, y0, z0], [x1, y0, z1]],
        Dir::Up => [[x0, y1, z0], [x0, y1, z1], [x1, y1, z1], [x1, y1, z0]],
        Dir::North => [[x1, y1, z0], [x1, y0, z0], [x0, y0, z0], [x0, y1, z0]],
        Dir::South => [[x0, y1, z1], [x0, y0, z1], [x1, y0, z1], [x1, y1, z1]],
        Dir::West => [[x0, y1, z0], [x0, y0, z0], [x0, y0, z1], [x0, y1, z1]],
        Dir::East => [[x1, y1, z1], [x1, y0, z1], [x1, y0, z0], [x1, y1, z0]],
    }
}

/// A point turned by an element's rotation.
fn turn_element(p: [f32; 3], r: &Rotation) -> [f32; 3] {
    let (s, c) = r.angle.to_radians().sin_cos();
    let d = [0, 1, 2].map(|i| p[i] - r.origin[i]);
    let t = match r.axis {
        0 => [d[0], c * d[1] - s * d[2], s * d[1] + c * d[2]],
        1 => [c * d[0] + s * d[2], d[1], -s * d[0] + c * d[2]],
        _ => [c * d[0] - s * d[1], s * d[0] + c * d[1], d[2]],
    };
    [0, 1, 2].map(|i| t[i] + r.origin[i])
}

/// Exact quarter turns: (sine, cosine).
fn quarter(degrees: u16) -> (f32, f32) {
    [(0.0, 1.0), (1.0, 0.0), (0.0, -1.0), (-1.0, 0.0)][usize::from(degrees / 90 % 4)]
}

/// A point turned by a model's `x` then `y` about the block's centre: x 90 takes up to north, y 90 north to east.
pub fn turn_model(mut p: [f32; 3], x: u16, y: u16) -> [f32; 3] {
    let ((sx, cx), (sy, cy)) = (quarter(x), quarter(y));
    let (dy, dz) = (p[1] - 8.0, p[2] - 8.0);
    (p[1], p[2]) = (8.0 + cx * dy + sx * dz, 8.0 - sx * dy + cx * dz);
    let (dx, dz) = (p[0] - 8.0, p[2] - 8.0);
    (p[0], p[2]) = (8.0 + cy * dx - sy * dz, 8.0 + sy * dx + cy * dz);
    p
}

/// The model's faces, placed and turned, each naming the texture its variable resolves to; faces
/// whose variable names nothing are left out.
pub fn bake(model: &Model) -> Vec<Baked> {
    let mut out = Vec::new();
    for el in &model.elements {
        for (dir, face) in &el.faces {
            let Some(texture) = model.texture(&face.texture) else { continue };
            let [u0, v0, u1, v1] = face.uv.unwrap_or_else(|| default_uv(*dir, el.from, el.to));
            let window = [[u0, v0], [u0, v1], [u1, v1], [u1, v0]];
            let shift = usize::from(face.rotation / 90 % 4);
            let uv = std::array::from_fn(|i| window[(i + shift) % 4]);
            let mut at = corners(*dir, el.from, el.to);
            if let Some(r) = &el.rotation {
                at = at.map(|p| turn_element(p, r));
            }
            at = at.map(|p| turn_model(p, model.x, model.y));
            let facing = Dir::nearest(normal(at[0], at[1], at[3]));
            out.push(Baked {
                corners: at,
                uv,
                texture: texture.to_owned(),
                tint: face.tint,
                shade: if el.shade { facing } else { None },
                cull: face.cull.map(|c| c.turned(model.x, model.y)),
                ao: model.ao,
            });
        }
    }
    out
}

pub fn normal(c0: [f32; 3], c1: [f32; 3], c3: [f32; 3]) -> [f32; 3] {
    let (a, b) = ([0, 1, 2].map(|i| c1[i] - c0[i]), [0, 1, 2].map(|i| c3[i] - c0[i]));
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_turns_up_to_north_and_north_to_east() {
        assert_eq!(Dir::Up.turned(90, 0), Dir::North);
        assert_eq!(Dir::North.turned(0, 90), Dir::East);
        assert_eq!(Dir::Up.turned(90, 90), Dir::East);
    }

    #[test]
    fn a_cube_face_reads_its_window_from_the_corner_its_place_gives() {
        let model = Model::new(vec![cuboid([0.0; 3], [16.0; 3], Texture::All("all"), true, Tinted::None)], vec![("all".into(), "t".into())]);
        let faces = bake(&model);
        assert_eq!(faces.len(), 6);
        let up = faces.iter().find(|f| f.cull == Some(Dir::Up)).unwrap();
        assert_eq!((up.corners[0], up.uv[0]), ([0.0, 16.0, 0.0], [0.0, 0.0]));
        assert_eq!(Dir::nearest(normal(up.corners[0], up.corners[1], up.corners[3])), Some(Dir::Up));
        // Turned a quarter about y, the up face keeps its corner's texel but its place moves.
        let turned = bake(&model.clone().turn(0, 90));
        let up = turned.iter().find(|f| f.cull == Some(Dir::Up)).unwrap();
        assert_eq!((up.corners[0], up.uv[0]), ([16.0, 16.0, 0.0], [0.0, 0.0]));
        let east = turned.iter().find(|f| f.cull == Some(Dir::East)).unwrap();
        assert_eq!(east.shade, Some(Dir::East));
    }
}
