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
//!
//! Only the manager knows whether a picture fits beside everything the desktop holds, so it
//! records what it made of the setting (`made`), and `theme wallpaper` on the desktop reports
//! that (`result`) rather than judging the memory itself.

use crate::heap;
use crate::picture::{self, Error};
use crate::sync::SpinLock;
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

/// Whether the picture at `path` (absolute) can be read and decoded now: the same reading and
/// memory checks as `picture::load` (the decoded pixels counted while the file is held),
/// without decoding. Returns its size. `theme wallpaper` runs it off the desktop only, and its
/// answer is the message. On the desktop the manager is the only task that reads the picture
/// (a second read at the same time could pass the same memory check), and its own result is
/// the message (`result`), as only the manager knows what fits beside the desktop's buffers.
pub fn check(path: &str) -> Result<(u32, u32), Error> {
    let header = picture::probe(path)?;
    Ok((header.width, header.height))
}

/// What the manager made of a setting: the picture shown, or why not (`None` for no picture).
struct Made {
    wallpaper: Wallpaper,
    mode: WallpaperMode,
    problem: Option<Error>,
}

/// The manager's last result; `None` while it makes a picture, and while no desktop runs.
static MADE: SpinLock<Option<Made>> = SpinLock::new(None);

/// The manager starts making the wallpaper (or the desktop starts or ends): no result yet.
pub fn forget() {
    // dropped after the lock: the old result may hold a string
    let old = MADE.lock().take();
    drop(old);
}

/// The manager made the wallpaper for this setting: `problem` is why it is not shown.
pub fn made(wallpaper: Wallpaper, mode: WallpaperMode, problem: Option<Error>) {
    let old = MADE.lock().replace(Made { wallpaper, mode, problem });
    drop(old);
}

/// What the manager made of this setting, if it has made it: `Some(None)` shown (or no
/// picture), `Some(Some(why))` the desktop is black; `None` not made yet.
pub fn result(wallpaper: Wallpaper, mode: WallpaperMode) -> Option<Option<Error>> {
    let made = MADE.lock();
    made.as_ref().filter(|m| m.wallpaper == wallpaper && m.mode == mode).map(|m| m.problem.clone())
}

/// The line that says why a wallpaper is not shown: `/x.bmp: not found; the desktop is black`.
pub fn problem(path: &str, e: &Error) -> alloc::string::String {
    alloc::format!("{path}: {e}; the desktop is black")
}

/// The menus' "Set as wallpaper": `theme wallpaper <path>` for the picture at `path` (absolute),
/// saved in `theme.cfg`. Nothing is read here: the desktop's manager reads the picture when it
/// sees the new setting, and a picture it cannot show leaves the desktop black (it says why on
/// its own screen, and `theme wallpaper` says it again).
pub fn set(path: &str) -> Result<(), alloc::string::String> {
    let mut look = crate::theme::current();
    look.set("wallpaper", &[path])?;
    crate::theme::apply(look);
    crate::theme::save().map_err(|e| alloc::format!("could not save the theme: {e}"))
}
