//! The window, drawing and 3D system calls of `.vex` programs (0x20-0x46; the ABI is section 8 of
//! `CLAUDE/reference/desktop-remake-design.md`, the user's reference `disk/docs/syscalls.txt`).
//!
//! A program has at most one window, whose handle is always 1. What it draws goes into a back
//! buffer of its own (`Back`, kept per task slot and touched only by that task); `win_present`
//! copies it into the window's front buffer (`wm::progwin`), which the desktop shows. Outside the
//! windowed desktop `win_open` fails, and with it every other call (no handle): all return -1.
//! Nothing here panics on bad arguments: a bad pointer, size or handle is -1.

use crate::program::{bytes, bytes_mut};
use crate::task::{self, MAX_TASKS};
use crate::wm::progwin;
use crate::{heap, picture, pit};
use alloc::vec::Vec;
use gfx::fixed::{Vec3, ONE};
use gfx::g3d::{self, Camera, Light, Mesh, Renderer, Transform, Vertex};
use gfx::{Bitmap, Rect, View};

const ERR: u64 = u64::MAX;
/// The handle of a program's window.
const HANDLE: u64 = 1;

pub const WIN_OPEN: u64 = 0x20;
pub const WIN_CLOSE: u64 = 0x21;
pub const WIN_TITLE: u64 = 0x22;
pub const WIN_INFO: u64 = 0x23;
pub const WIN_EVENT: u64 = 0x24;
pub const WIN_PRESENT: u64 = 0x25;
pub const WIN_BUFFER: u64 = 0x26;
pub const GFX_CLEAR: u64 = 0x30;
pub const GFX_PIXEL: u64 = 0x31;
pub const GFX_RECT: u64 = 0x32;
pub const GFX_LINE: u64 = 0x33;
pub const GFX_TEXT: u64 = 0x34;
pub const GFX_BLIT: u64 = 0x35;
pub const G3D_CLEAR_DEPTH: u64 = 0x40;
pub const G3D_CAMERA: u64 = 0x41;
pub const G3D_LIGHT: u64 = 0x42;
pub const G3D_MESH: u64 = 0x43;
pub const G3D_TRIANGLE: u64 = 0x44;
pub const SIN: u64 = 0x45;
pub const COS: u64 = 0x46;

/// Whether `number` is one of this module's calls.
pub fn is_call(number: u64) -> bool {
    matches!(number, 0x20..=0x26 | 0x30..=0x35 | 0x40..=0x46)
}

/// The most bytes of a title or a string a call reads.
const MAX_TEXT: u64 = 4096;
/// A pointer-sized argument must lie below 4 GiB, as every call's (see `program::buffer`).
const LIMIT: u64 = 1 << 32;

/// A program's drawing state.
struct Back {
    serial: u32,
    bitmap: Bitmap,
    renderer: Renderer,
}

static mut BACKS: [Option<Back>; MAX_TASKS] = [const { None }; MAX_TASKS];

#[allow(static_mut_refs)]
fn back_of(slot: usize) -> Option<&'static mut Option<Back>> {
    unsafe { BACKS.get_mut(slot) }
}

/// The program's drawing state, if its window is open.
fn open_back(slot: usize) -> Option<&'static mut Back> {
    let back = back_of(slot)?.as_mut()?;
    progwin::is_open(slot, back.serial).then_some(back)
}

/// The program in task `slot` ended (or its task did): its drawing state goes.
pub fn forget(slot: usize) {
    if let Some(b) = back_of(slot) {
        *b = None;
    }
}

fn rect_of(v: u64, whole: Rect) -> Rect {
    if v == 0 {
        whole
    } else {
        Rect::new((v & 0xFFFF) as i32, ((v >> 16) & 0xFFFF) as i32, ((v >> 32) & 0xFFFF) as i32, ((v >> 48) & 0xFFFF) as i32)
    }
}

fn xy(v: u64) -> (i32, i32) {
    ((v & 0xFFFF) as u16 as i16 as i32, ((v >> 16) & 0xFFFF) as u16 as i16 as i32)
}

fn word(b: &[u8], at: usize) -> i32 {
    i32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// Handles a call of this module. `None`: the program must stop (Ctrl-C or a close request while
/// it waited for an event). Otherwise the value for rax.
pub fn call(number: u64, args: [u64; 6]) -> Option<u64> {
    let slot = task::current();
    let [a, b, c, d, e, f] = args;
    let r = match number {
        WIN_OPEN => open(slot, a, b, c, d),
        WIN_CLOSE => close(slot, a),
        WIN_TITLE => with_window(slot, a, |back| {
            let text = bytes(b, c.min(MAX_TEXT + 1)).filter(|_| c <= MAX_TEXT)?;
            progwin::set_title(slot, back.serial, text).then_some(0)
        }),
        WIN_INFO => with_window(slot, a, |back| {
            let ((w, h), flags) = progwin::info(slot, back.serial)?;
            let stale = (back.bitmap.width(), back.bitmap.height()) != (w, h);
            Some((w as u64 & 0xFFFF) | (h as u64 & 0xFFFF) << 16 | ((flags as u64 & 7) | (stale as u64) << 3) << 32)
        }),
        WIN_EVENT => return event(slot, a, b, c),
        WIN_PRESENT => with_window(slot, a, |back| {
            let (w, h) = (back.bitmap.width(), back.bitmap.height());
            let r = rect_of(b, Rect::new(0, 0, w as i32, h as i32));
            progwin::present(slot, back.serial, back.bitmap.pixels(), w, h, r).then_some(0)
        }),
        WIN_BUFFER => with_window(slot, a, buffer),
        GFX_CLEAR => with_window(slot, a, |back| {
            let mut cv = back.bitmap.canvas();
            let all = cv.bounds();
            cv.fill_rect(all, b as u32 & 0xFF_FFFF);
            Some(0)
        }),
        GFX_PIXEL => with_window(slot, a, |back| {
            let (x, y) = xy(b);
            back.bitmap.canvas().set_pixel(x, y, c as u32 & 0xFF_FFFF);
            Some(0)
        }),
        GFX_RECT => with_window(slot, a, |back| {
            let mut cv = back.bitmap.canvas();
            let all = cv.bounds();
            cv.fill_rect(rect_of(b, all), c as u32 & 0xFF_FFFF);
            Some(0)
        }),
        GFX_LINE => with_window(slot, a, |back| {
            let ((x0, y0), (x1, y1)) = (xy(b), xy(c));
            back.bitmap.canvas().line(x0, y0, x1, y1, d as u32 & 0xFF_FFFF);
            Some(0)
        }),
        GFX_TEXT => with_window(slot, a, |back| text(back, b, c, d, e, f)),
        GFX_BLIT => with_window(slot, a, |back| blit(back, b, c, d)),
        G3D_CLEAR_DEPTH => with_window(slot, a, |back| {
            back.renderer.clear_depth();
            Some(0)
        }),
        G3D_CAMERA => with_window(slot, a, |back| {
            let rec = bytes(b, 36)?;
            let v = |i: usize| word(rec, 4 * i);
            back.renderer.set_camera(Camera {
                pos: Vec3::new(v(0), v(1), v(2)),
                target: Vec3::new(v(3), v(4), v(5)),
                fov: v(6),
                near: v(7),
                far: v(8),
            });
            Some(0)
        }),
        G3D_LIGHT => with_window(slot, a, |back| {
            let rec = bytes(b, 20)?;
            let v = |i: usize| word(rec, 4 * i);
            back.renderer.set_light(Light { dir: Vec3::new(v(0), v(1), v(2)), ambient: v(3), diffuse: v(4) });
            Some(0)
        }),
        G3D_MESH => with_window(slot, a, |back| mesh(back, b)),
        G3D_TRIANGLE => with_window(slot, a, |back| triangle(back, b, c)),
        SIN => Some(gfx::fixed::sin(a as i32) as i64 as u64),
        COS => Some(gfx::fixed::cos(a as i32) as i64 as u64),
        _ => None,
    };
    Some(r.unwrap_or(ERR))
}

/// Runs `f` on the drawing state if `handle` is the program's open window.
fn with_window(slot: usize, handle: u64, f: impl FnOnce(&mut Back) -> Option<u64>) -> Option<u64> {
    if handle != HANDLE {
        return None;
    }
    f(open_back(slot)?)
}

fn open(slot: usize, title: u64, len: u64, size: u64, flags: u64) -> Option<u64> {
    let (w, h) = ((size & 0xFFFF) as usize, ((size >> 16) & 0xFFFF) as usize);
    if w == 0 || h == 0 || w > progwin::MAX_SIDE || h > progwin::MAX_SIDE || len > progwin::TITLE_MAX as u64 {
        return None;
    }
    let title = bytes(title, len)?;
    if !crate::wm::is_running() {
        return None;
    }
    // A window not closed yet still has its state: the program must close it first.
    if open_back(slot).is_some() {
        return None;
    }
    let n = w * h;
    // two buffers (back and front) and the depth buffer if it draws in 3D: all leave the reserve
    if !picture::fits(n.checked_mul(8)?) {
        return None;
    }
    let bitmap = Bitmap::try_new(w, h, 0)?;
    let mut front = heap::try_with_capacity::<u32>(n)?;
    front.resize(n, 0);
    let serial = progwin::open(slot, task::id_of(slot), title, (w, h), flags & 1 == 0, front).ok()?;
    *back_of(slot)? = Some(Back { serial, bitmap, renderer: Renderer::new() });
    Some(HANDLE)
}

fn close(slot: usize, handle: u64) -> Option<u64> {
    if handle != HANDLE || back_of(slot)?.is_none() {
        return None;
    }
    progwin::close(slot);
    *back_of(slot)? = None;
    Some(0)
}

/// `win_event`: the next event into `rec`, waiting up to `timeout` ms (0: no wait, -1: forever).
fn event(slot: usize, handle: u64, rec: u64, timeout: u64) -> Option<u64> {
    if handle != HANDLE {
        return Some(ERR);
    }
    let Some(out) = bytes_mut(rec, 16) else { return Some(ERR) };
    let serial = match back_of(slot).and_then(|b| b.as_ref()) {
        Some(b) => b.serial,
        None => return Some(ERR),
    };
    let start = pit::uptime_ms();
    loop {
        match progwin::next_event(slot, serial) {
            Err(()) => return Some(ERR),
            Ok(Some(ev)) => {
                out.copy_from_slice(&ev.bytes());
                return Some(ev.kind as u64);
            }
            Ok(None) => {}
        }
        if timeout == 0 || (timeout != ERR && pit::uptime_ms().saturating_sub(start) >= timeout) {
            return Some(0);
        }
        if task::take_break(slot) || task::close_requested(slot) {
            return None;
        }
        pit::sleep_ms(5);
    }
}

/// `win_buffer`: the back buffer, made the size of the client first.
fn buffer(back: &mut Back) -> Option<u64> {
    let slot = task::current();
    let ((w, h), _) = progwin::info(slot, back.serial)?;
    if w > 0 && h > 0 && (back.bitmap.width(), back.bitmap.height()) != (w, h) {
        if !picture::fits(w.checked_mul(h)?.checked_mul(8)?) {
            return None;
        }
        back.bitmap = Bitmap::try_new(w, h, 0)?;
        back.renderer.free();
    }
    let p = back.bitmap.pixels().as_ptr() as u64;
    (p + back.bitmap.pixels().len() as u64 * 4 <= LIMIT).then_some(p)
}

fn text(back: &mut Back, pos: u64, ptr: u64, len: u64, colors: u64, scale: u64) -> Option<u64> {
    if len > MAX_TEXT || !(1..=8).contains(&scale) {
        return None;
    }
    let s = bytes(ptr, len)?;
    let font = crate::display::font()?;
    let font = gfx::text::Font::new(8, 16, &font)?;
    let (x, y) = xy(pos);
    let fg = colors as u32 & 0xFF_FFFF;
    let bg_word = (colors >> 32) as u32;
    let bg = (bg_word >> 24 == 0).then_some(bg_word & 0xFF_FFFF);
    let k = scale as i32;
    gfx::text::text(&mut back.bitmap.canvas(), &font, x, y, s, 8 * k, 16 * k, fg, bg);
    Some(0)
}

/// `gfx_blit(handle, src, pitch, rect)`: the `rect.w` x `rect.h` pixels at `src` (rows `pitch`
/// pixels apart) go to the rectangle's corner.
fn blit(back: &mut Back, src: u64, pitch: u64, rect: u64) -> Option<u64> {
    let r = rect_of(rect, Rect::EMPTY);
    if r.w <= 0 || r.h <= 0 || src % 4 != 0 || pitch < r.w as u64 || pitch > 1 << 16 {
        return None;
    }
    let (w, h) = (r.w as u64, r.h as u64);
    let n = pitch.checked_mul(h - 1)?.checked_add(w)?;
    let raw = bytes(src, n.checked_mul(4)?)?;
    // (aligned: checked above; the bytes are the program's own memory)
    let pixels = unsafe { core::slice::from_raw_parts(raw.as_ptr() as *const u32, n as usize) };
    let view = View::new(pixels, w as usize, h as usize, pitch as usize)?;
    back.bitmap.canvas().blit(&view, Rect::new(0, 0, r.w, r.h), r.x, r.y);
    Some(0)
}

/// Reads `n` vertices of 16 bytes (x y z rgb) or 28 (and a normal) from the program.
fn vertices(ptr: u64, n: usize, normals: bool) -> Option<Vec<Vertex>> {
    if n > g3d::MAX_VERTICES {
        return None;
    }
    let size = if normals { 28 } else { 16 };
    let raw = bytes(ptr, (n as u64).checked_mul(size as u64)?)?;
    if !picture::fits(n.checked_mul(core::mem::size_of::<Vertex>() + 8)?) {
        return None;
    }
    let mut out = heap::try_with_capacity::<Vertex>(n)?;
    for rec in raw.chunks_exact(size) {
        let v = |i: usize| word(rec, 4 * i);
        let mut vx = Vertex::new(Vec3::new(v(0), v(1), v(2)), v(3) as u32 & 0xFF_FFFF);
        if normals {
            vx.normal = Vec3::new(v(4), v(5), v(6));
        }
        out.push(vx);
    }
    Some(out)
}

/// `g3d_mesh`: the 64-byte record of the ABI.
fn mesh(back: &mut Back, rec: u64) -> Option<u64> {
    let r = bytes(rec, 64)?;
    let rd64 = |at: usize| u64::from_le_bytes(r[at..at + 8].try_into().unwrap_or([0; 8]));
    let (vptr, vn, flags) = (rd64(0), word(r, 8) as u32 as usize, word(r, 12) as u32);
    let (iptr, inum) = (rd64(16), word(r, 24) as u32 as usize);
    let verts = vertices(vptr, vn, flags & g3d::NORMALS != 0)?;
    let indices = if iptr == 0 || inum == 0 {
        None
    } else {
        if inum > g3d::MAX_INDICES || !picture::fits(inum.checked_mul(8)?) {
            return None;
        }
        let raw = bytes(iptr, (inum as u64).checked_mul(4)?)?;
        let mut v = heap::try_with_capacity::<u32>(inum)?;
        v.extend(raw.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])));
        Some(v)
    };
    let xf = Transform {
        rot: Vec3::new(word(r, 32), word(r, 36), word(r, 40)),
        scale: word(r, 44),
        pos: Vec3::new(word(r, 48), word(r, 52), word(r, 56)),
    };
    let m = Mesh { vertices: &verts, indices: indices.as_deref() };
    let mut canvas = back.bitmap.canvas();
    back.renderer.draw_mesh(&mut canvas, &m, &xf, flags & 0xF, None).ok().map(|n| n as u64)
}

fn triangle(back: &mut Back, ptr: u64, flags: u64) -> Option<u64> {
    let tri = vertices(ptr, 3, false)?;
    let tri: [Vertex; 3] = [tri[0], tri[1], tri[2]];
    let mut canvas = back.bitmap.canvas();
    back.renderer.draw_triangle(&mut canvas, &tri, flags as u32 & 0x7, None).ok().map(|n| n as u64)
}

/// Pure checks of the argument handling that need no window.
pub fn check_args() {
    assert_eq!(xy(0xFFFF_0005), (5, -1));
    assert_eq!(rect_of(0, Rect::new(0, 0, 9, 9)), Rect::new(0, 0, 9, 9));
    assert_eq!(rect_of(1 | 2 << 16 | 3 << 32 | 4 << 48, Rect::EMPTY), Rect::new(1, 2, 3, 4));
    assert!(is_call(0x26) && !is_call(0x27) && is_call(0x46) && !is_call(0x47) && !is_call(0x2F));
    let _ = ONE;
}
