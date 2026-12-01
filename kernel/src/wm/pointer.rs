//! The mouse pointer's shapes on the windowed desktop (the arrow is the one `display.rs` draws
//! outside it). `K`/`B` black, `W` white, `.` see-through; drawn at the UI scale / 100 pixels
//! per dot, by the compositor, over everything.

use super::geom::{Part, BOTTOM, LEFT, RIGHT, TOP};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shape {
    Arrow,
    /// Left-right resize.
    Horizontal,
    /// Up-down resize.
    Vertical,
    /// Top-left to bottom-right resize.
    DiagDown,
    /// Top-right to bottom-left resize.
    DiagUp,
}

const ARROW: [&[u8]; 19] = [
    b"B...........",
    b"BB..........",
    b"BWB.........",
    b"BWWB........",
    b"BWWWB.......",
    b"BWWWWB......",
    b"BWWWWWB.....",
    b"BWWWWWWB....",
    b"BWWWWWWWB...",
    b"BWWWWWWWWB..",
    b"BWWWWWWWWWB.",
    b"BWWWWWWBBBBB",
    b"BWWWBWWB....",
    b"BWWBBWWB....",
    b"BWB..BWWB...",
    b"BB...BWWB...",
    b"B.....BWWB..",
    b"......BWWB..",
    b".......BB...",
];

const HORIZONTAL: [&[u8]; 18] = [
    b"..................",
    b"..................",
    b"..................",
    b"..................",
    b".....KKK..KKK.....",
    b"....KKWK..KWKK....",
    b"...KKWWK..KWWKK...",
    b"..KKWWKKKKKKWWKK..",
    b"..KWWKKWWWWKKWWK..",
    b"..KWWKKWWWWKKWWK..",
    b"..KKWWKKKKKKWWKK..",
    b"...KKWWK..KWWKK...",
    b"....KKWK..KWKK....",
    b".....KKK..KKK.....",
    b"..................",
    b"..................",
    b"..................",
    b"..................",
];

const VERTICAL: [&[u8]; 18] = [
    b"..................",
    b"..................",
    b".......KKKK.......",
    b"......KKWWKK......",
    b".....KKWWWWKK.....",
    b"....KKWWKKWWKK....",
    b"....KWWKKKKWWK....",
    b"....KKKKWWKKKK....",
    b".......KWWK.......",
    b".......KWWK.......",
    b"....KKKKWWKKKK....",
    b"....KWWKKKKWWK....",
    b"....KKWWKKWWKK....",
    b".....KKWWWWKK.....",
    b"......KKWWKK......",
    b".......KKKK.......",
    b"..................",
    b"..................",
];

const DIAG_DOWN: [&[u8]; 18] = [
    b"..................",
    b"..................",
    b"..KKKKKKK.........",
    b"..KWWWWWK.........",
    b"..KWWWWWK.........",
    b"..KWWWWKK.........",
    b"..KWWWWWKK........",
    b"..KWWKWWWKK.......",
    b"..KKKKKWWWKK......",
    b"......KKWWWKKKKK..",
    b".......KKWWWKWWK..",
    b"........KKWWWWWK..",
    b".........KKWWWWK..",
    b".........KWWWWWK..",
    b".........KWWWWWK..",
    b".........KKKKKKK..",
    b"..................",
    b"..................",
];

const DIAG_UP: [&[u8]; 18] = [
    b"..................",
    b"..................",
    b".........KKKKKKK..",
    b".........KWWWWWK..",
    b".........KWWWWWK..",
    b".........KKWWWWK..",
    b"........KKWWWWWK..",
    b".......KKWWWKWWK..",
    b"......KKWWWKKKKK..",
    b"..KKKKKWWWKK......",
    b"..KWWKWWWKK.......",
    b"..KWWWWWKK........",
    b"..KWWWWKK.........",
    b"..KWWWWWK.........",
    b"..KWWWWWK.........",
    b"..KKKKKKK.........",
    b"..................",
    b"..................",
];

/// The rows of a shape and its hot spot (the pixel that points), in dots.
pub fn image(shape: Shape) -> (&'static [&'static [u8]], (i32, i32)) {
    match shape {
        Shape::Arrow => (&ARROW, (0, 0)),
        Shape::Horizontal => (&HORIZONTAL, (9, 9)),
        Shape::Vertical => (&VERTICAL, (9, 9)),
        Shape::DiagDown => (&DIAG_DOWN, (9, 9)),
        Shape::DiagUp => (&DIAG_UP, (9, 9)),
    }
}

/// Pixels per dot at UI scale `scale` (percent): 1 to 8.
pub fn dot(scale: u32) -> i32 {
    (scale / 100).clamp(1, 8) as i32
}

/// The box (x, y, w, h) a shape covers with its hot spot at (`x`, `y`).
pub fn bounds(shape: Shape, x: i32, y: i32, scale: u32) -> gfx::Rect {
    let (rows, (hx, hy)) = image(shape);
    let d = dot(scale);
    gfx::Rect::new(x - hx * d, y - hy * d, rows[0].len() as i32 * d, rows.len() as i32 * d)
}

/// The pointer over a window part: resize arrows on the edges and corners, else the arrow.
pub fn for_part(part: Option<Part>) -> Shape {
    match part {
        Some(Part::Edge(e)) => match e {
            e if e == LEFT | TOP || e == RIGHT | BOTTOM => Shape::DiagDown,
            e if e == RIGHT | TOP || e == LEFT | BOTTOM => Shape::DiagUp,
            e if e & (LEFT | RIGHT) != 0 => Shape::Horizontal,
            _ => Shape::Vertical,
        },
        _ => Shape::Arrow,
    }
}
