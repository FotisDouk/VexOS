//! GFX: the drawing crate of the kernel-test OS, groundwork for the windowed desktop: 2D drawing and
//! a software 3D renderer. It is `no_std` + `alloc` with no dependencies, so the kernel and the
//! host tests run the same code and produce bit-identical pictures.
//!
//! * [`rect`]: [`Rect`] and [`Damage`], the fixed list of at most 32 rectangles a compositor
//!   collects (merged when close, one bounding box when there are too many).
//! * [`canvas`]: [`Canvas`] (a borrowed `0x00RRGGBB` buffer with a pitch), [`Bitmap`] (an owned
//!   one, allocated fallibly) and [`View`] (a read-only source for blits). Fills, alpha blends,
//!   lines, outlines, rounded rectangles, row-copy blits and nearest-neighbour scaled blits.
//! * [`text`]: glyph and text drawing with a [`Font`] that the caller passes in (the video BIOS's
//!   8x16 today), stretched to any cell size with the same pixel mapping `kernel/src/display.rs`
//!   uses.
//! * [`uifont`]: the desktop's UI font, pre-rasterised 1-bit strikes read in place from
//!   [`uifont::UI_FONT_DATA`] (font software under the SIL Open Font License, in `third_party/`).
//! * [`ui`]: the windowed desktop's chrome: window frames, the taskbar, the Start menu, icons, the
//!   default wallpaper and proportional text with measured widths and `...` cutting.
//! * [`fixed`]: 16.16 fixed point, the sine table (angles as fractions of a turn) and [`Vec3`].
//! * [`g3d`]: the 3D renderer ([`g3d::Renderer`]): transforms, a look-at camera, one light, near
//!   and guard-band clipping, a depth buffer, flat, smooth, wireframe and textured triangles, and
//!   the built-in shapes ([`g3d::shapes`]).
//! * [`obj`]: the `.obj` model parser: a [`obj::Model`] of meshes ready for the renderer, every
//!   error with its line number, and the memory it needs counted before loading.
//!
//! The rules, for every function:
//! * **Integer only.** No `f32`/`f64` anywhere (the kernel target is soft-float).
//! * **Never panics, whatever the input.** Coordinates and sizes are `i32` and may be negative or
//!   near `i32::MAX`/`MIN`; everything is clipped to the canvas, and arithmetic that could
//!   overflow is done in `i64` (or `i128` once per line, span or vertex). Allocation uses
//!   `try_reserve`.
//! * **Clipping.** Drawing outside the canvas is silently dropped and never touches the padding
//!   between a row's width and the pitch, or anything outside the slice.
//! * **Colours** are `0x00RRGGBB`; drawing functions keep only the low 24 bits of a colour
//!   argument. Blits copy source pixels as they are.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod canvas;
pub mod fixed;
pub mod g3d;
pub mod obj;
pub mod rect;
pub mod text;
pub mod ui;
pub mod uifont;

pub use canvas::{blend, Bitmap, Canvas, View};
pub use fixed::Vec3;
pub use rect::{Damage, Rect, DAMAGE_CAP, MERGE_SLACK};
pub use text::{text_width, Font};

#[cfg(test)]
mod tests;
