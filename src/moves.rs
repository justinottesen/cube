use std::fmt;

/// A face of the cube, in the conventional URFDLB order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Face {
    U,
    R,
    F,
    D,
    L,
    B,
}

impl Face {
    pub const ALL: [Face; 6] = [Face::U, Face::R, Face::F, Face::D, Face::L, Face::B];

    pub fn letter(self) -> char {
        b"URFDLB"[self as usize] as char
    }

    pub fn opposite(self) -> Face {
        Face::ALL[(self as usize + 3) % 6]
    }

    /// Whether the two turn about the same axis: the same face or opposite
    /// ones. Turns of such faces can be made in either order.
    pub fn same_axis(self, other: Face) -> bool {
        self == other || self.opposite() == other
    }
}

/// A quarter turn of one face. Smart cubes report nothing coarser: a half turn
/// arrives as two of these.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Move {
    pub face: Face,
    /// Counter-clockwise when looking at the face.
    pub prime: bool,
}

impl Move {
    pub const fn new(face: Face, prime: bool) -> Self {
        Self { face, prime }
    }
}

impl Move {
    /// Reads `R` or `R'`.
    pub fn parse(text: &str) -> Option<Self> {
        let mut letters = text.chars();
        let letter = letters.next()?;
        let face = Face::ALL.into_iter().find(|face| face.letter() == letter)?;
        match letters.as_str() {
            "" => Some(Self::new(face, false)),
            "'" => Some(Self::new(face, true)),
            _ => None,
        }
    }
}

impl fmt::Display for Move {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = [self.face.letter() as u8, b'\''];
        // `pad` keeps width/alignment working: format!("{:<2}", mv).
        f.pad(std::str::from_utf8(&text[..1 + self.prime as usize]).unwrap())
    }
}
