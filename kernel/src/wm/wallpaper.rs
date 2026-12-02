//! The windowed desktop's picture (D-019): `theme wallpaper <file.bmp>`, placed by
//! `theme wallpaper.mode`. Without one the desktop is black (the palette's black).
//!
//! The picture is read, decoded and scaled once, into a buffer of the screen's size: the memory
//! the desktop's start check already counts for a wallpaper (`run::needs`, design section 9).
//! The file is freed after decoding and the decoded picture after scaling, so the most held at
//! once is file + picture, then picture + screen. Every allocation is checked first
//! (`picture::fits`); one that does not fit is refused with a message and the desktop stays
//! black. `ui.rs` makes it again when the setting or the screen size changes, and drops it when
//! the desktop ends.

use crate::heap;
use crate::picture::{self, Error};
use crate::theme::{Wallpaper, WallpaperMode};
use alloc::vec::Vec;
use bmp::Image;
use gfx::ui::wallpaper;
use gfx::View;

/// A picture placed on the screen, at the screen's size.
pub struct Prepared {
    pub pixels: Vec<u32>,
    pub width: usize,
    pub height: usize,
}

/// What a wallpaper is made from: the setting, the black around it, the screen's size in pixels.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Key {
    pub wallpaper: Wallpaper,
    pub mode: WallpaperMode,
    pub black: u32,
    pub width: usize,
    pub height: usize,
}

/// Places `image` on a `width` x `height` screen by `mode`, with `bg` where it does not reach,
/// in a new buffer. `fits(bytes)` says whether an allocation may be made (`picture::fits`; the
/// self-tests pass smaller budgets).
pub fn scale(image: &Image, mode: WallpaperMode, width: usize, height: usize, bg: u32, fits: impl Fn(usize) -> bool) -> Result<Prepared, Error> {
    let len = width.saturating_mul(height);
    let bytes = len.saturating_mul(4);
    // the buffer, and the column table `render` makes
    let columns = width.saturating_mul(wallpaper::COLUMN_BYTES);
    if !fits(bytes.saturating_add(columns)) {
        return Err(Error::Memory(bytes));
    }
    let mut pixels = heap::try_vec(len, 0u32).ok_or(Error::Memory(bytes))?;
    let (w, h) = (image.width as usize, image.height as usize);
    let view = View::new(&image.pixels, w, h, w).ok_or(Error::Bmp(bmp::Error::NotBmp))?;
    if !wallpaper::render(mode, &view, width, height, bg, &mut pixels) {
        return Err(Error::Memory(columns));
    }
    Ok(Prepared { pixels, width, height })
}

/// Reads, decodes and places the picture at `path` (absolute) for a `width` x `height` screen.
pub fn prepare(path: &str, mode: WallpaperMode, width: usize, height: usize, bg: u32) -> Result<Prepared, Error> {
    let image = picture::load(path)?;
    scale(&image, mode, width, height, bg, picture::fits)
}

/// Whether the picture at `path` (absolute) can be the wallpaper on a `width` x `height` screen
/// (0 x 0 when the desktop's size is not known yet): it is read and its header checked, and the
/// memory for the decoded picture and the screen-sized copy is counted. Returns the picture's
/// size. `theme wallpaper` uses it to say at once why a picture would leave the desktop black.
pub fn check(path: &str, width: usize, height: usize) -> Result<(u32, u32), Error> {
    let header = picture::probe(path)?;
    let decoded = header.pixel_bytes() as usize;
    if !picture::fits(decoded) {
        return Err(Error::Memory(decoded));
    }
    let screen = width.saturating_mul(height).saturating_mul(4);
    if !picture::fits(screen) {
        return Err(Error::Memory(screen));
    }
    Ok((header.width, header.height))
}

/// The line that says why a wallpaper is not shown: `/x.bmp: not found; the desktop is black`.
pub fn problem(path: &str, e: &Error) -> alloc::string::String {
    alloc::format!("{path}: {e}; the desktop is black")
}
