//! PS/2 keyboard through the 8042 controller.
//!
//! The IRQ1 handler only moves raw scancodes into a lock-free queue; decoding happens on the
//! consumer side (`input::read_key`) with a `Decoder`. On real PCs with a USB keyboard this still
//! works when the BIOS emulates a PS/2 keyboard ("USB legacy support").
//!
//! During a BIOS call the BIOS's own keyboard handler gets the keys, and they are lost to us.
//! The modifier keys are not: `bios_enter` tells the BIOS which ones are held, and `bios_leave`
//! reads back what its handler saw and queues the presses and releases we missed, so a Shift,
//! Ctrl or Alt let go during a disk read does not stay held (and Alt+Tab's list closes).

use crate::input::{Key, Named, MOD_ALT, MOD_CTRL, MOD_SHIFT, MOD_WIN};
use crate::port::{inb, outb};
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicU16, AtomicU8, AtomicUsize, Ordering};

const DATA: u16 = 0x60;
const STATUS: u16 = 0x64;
const COMMAND: u16 = 0x64;

const STATUS_OUTPUT_FULL: u8 = 1 << 0;
const STATUS_INPUT_FULL: u8 = 1 << 1;
const STATUS_AUX_DATA: u8 = 1 << 5;

const CMD_READ_CONFIG: u8 = 0x20;
const CMD_WRITE_CONFIG: u8 = 0x60;
const CMD_ENABLE_PORT1: u8 = 0xAE;

const CONFIG_PORT1_IRQ: u8 = 1 << 0;
const CONFIG_PORT1_CLOCK_DISABLED: u8 = 1 << 4;
const CONFIG_TRANSLATION: u8 = 1 << 6;

/// Sets up the controller so the keyboard raises IRQ1 with scancode set 1. The controller
/// self-test and device resets are skipped on purpose: they are not needed after the BIOS has
/// initialized the keyboard, and they confuse the PS/2 emulation of some BIOSes' USB legacy
/// support. Returns false if no controller answers.
pub fn init() -> bool {
    unsafe {
        if inb(STATUS) == 0xFF {
            return false;
        }
        drain();
        if !wait_input_empty() {
            return false;
        }
        outb(COMMAND, CMD_READ_CONFIG);
        if !wait_output_full() {
            return false;
        }
        let config = inb(DATA);
        let config = (config | CONFIG_PORT1_IRQ | CONFIG_TRANSLATION) & !CONFIG_PORT1_CLOCK_DISABLED;
        wait_input_empty();
        outb(COMMAND, CMD_WRITE_CONFIG);
        wait_input_empty();
        outb(DATA, config);
        wait_input_empty();
        outb(COMMAND, CMD_ENABLE_PORT1);
        drain();
    }
    true
}

unsafe fn drain() {
    for _ in 0..64 {
        if unsafe { inb(STATUS) } & STATUS_OUTPUT_FULL == 0 {
            break;
        }
        unsafe { inb(DATA) };
    }
}

fn wait_input_empty() -> bool {
    (0..100_000).any(|_| {
        core::hint::spin_loop();
        unsafe { inb(STATUS) & STATUS_INPUT_FULL == 0 }
    })
}

fn wait_output_full() -> bool {
    (0..100_000).any(|_| {
        core::hint::spin_loop();
        unsafe { inb(STATUS) & STATUS_OUTPUT_FULL != 0 }
    })
}

// Single-producer (IRQ1) / single-consumer (`input::pump`, under its lock) ring buffer of raw
// scancodes.
const QUEUE_SIZE: usize = 128;
static QUEUE: [AtomicU8; QUEUE_SIZE] = [const { AtomicU8::new(0) }; QUEUE_SIZE];
static HEAD: AtomicUsize = AtomicUsize::new(0); // next slot to write, only the IRQ moves it
static TAIL: AtomicUsize = AtomicUsize::new(0); // next slot to read, only the consumer moves it
/// The modifier keys as the queued scancodes leave them (`Modifiers::pack`). Only touched with
/// interrupts off: by the IRQ side (`scancode_in`) and by `bios::call` under its lock.
static MODIFIERS: AtomicU16 = AtomicU16::new(0);
const SC_C: u8 = 0x2E;

/// The IRQ1 and IRQ12 handler: the keyboard and the mouse share the controller's output buffer,
/// so whichever IRQ comes reads the byte waiting and hands it to its owner.
pub fn handle_irq() {
    let status = unsafe { inb(STATUS) };
    if status & STATUS_OUTPUT_FULL == 0 {
        return;
    }
    let byte = unsafe { inb(DATA) };
    if status & STATUS_AUX_DATA != 0 {
        crate::mouse::irq_byte(byte);
    } else {
        scancode_in(byte);
    }
}

/// Reads every byte the controller still holds, as the IRQ handler would. `bios::call` runs this
/// after the trampoline: the trampoline re-initializes the 8259 (ICW1 clears its request
/// register), so a byte that arrived while the PIC was being reprogrammed has lost its IRQ. The
/// controller keeps the byte and holds its IRQ line high, and the 8259 needs a new edge, so
/// without this read the byte, and every key typed after it, would wait in the controller until
/// something else (a mouse packet) read port 0x60. Runs with interrupts off. Bounded: a status
/// of 0xFF (no controller, as in `init`) stops it at once, and a controller stuck at "full"
/// costs at most 32 reads.
pub fn poll_pending() {
    for _ in 0..32 {
        let status = unsafe { inb(STATUS) };
        if status == 0xFF || status & STATUS_OUTPUT_FULL == 0 {
            break;
        }
        handle_irq();
    }
}

/// Puts `byte` in the controller's output buffer as if the keyboard had sent it (controller
/// command 0xD2), for the self-tests.
#[cfg(feature = "qemu-test")]
pub fn inject_for_test(byte: u8) {
    unsafe {
        drain();
        wait_input_empty();
        outb(COMMAND, 0xD2);
        wait_input_empty();
        outb(DATA, byte);
    }
}

/// A scancode from the keyboard (from the IRQ, or read by the mouse set-up while it waited for
/// the controller). Runs with interrupts off.
pub fn scancode_in(scancode: u8) {
    // Ctrl-C stops the program of the task in front; Ctrl is tracked here because decoding
    // happens later (and maybe not at all, if the program never reads input).
    let mut held = Modifiers::unpack(MODIFIERS.load(Ordering::Relaxed));
    let foreground = crate::task::foreground();
    if scancode == SC_C && held.ctrl() && crate::program::is_running_in(foreground) {
        crate::task::request_break(foreground);
        return;
    }
    let head = HEAD.load(Ordering::Relaxed);
    let next = (head + 1) % QUEUE_SIZE;
    if next == TAIL.load(Ordering::Acquire) {
        return; // full: drop the key
    }
    QUEUE[head].store(scancode, Ordering::Relaxed);
    HEAD.store(next, Ordering::Release);
    // Only queued bytes count, so this stays the state the decoder will reach.
    held.feed(scancode);
    MODIFIERS.store(held.pack(), Ordering::Relaxed);
}

// --- The modifier keys across BIOS calls ---

pub const R_SHIFT: u8 = 1 << 0;
pub const L_SHIFT: u8 = 1 << 1;
pub const L_CTRL: u8 = 1 << 2;
pub const L_ALT: u8 = 1 << 3;
pub const R_CTRL: u8 = 1 << 4;
pub const R_ALT: u8 = 1 << 5;

/// Each modifier key: its bit, its make code, and whether that has the E0 prefix.
const MODIFIER_KEYS: [(u8, u8, bool); 6] = [
    (R_SHIFT, SC_RSHIFT, false),
    (L_SHIFT, SC_LSHIFT, false),
    (L_CTRL, SC_CTRL, false),
    (L_ALT, SC_ALT, false),
    (R_CTRL, SC_CTRL, true),
    (R_ALT, SC_ALT, true),
];

/// Which modifier keys a stream of scancodes leaves held, decoded the way `Decoder` does
/// (E0 2A/AA, the fake Shifts around some keys, are ignored; a Pause sequence is skipped). Pure.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Modifiers {
    /// `R_SHIFT` ... `R_ALT` bits.
    pub held: u8,
    /// The last byte was the E0 prefix.
    pub e0: bool,
    /// Bytes of a Pause sequence still to come.
    skip: u8,
}

impl Modifiers {
    fn unpack(v: u16) -> Modifiers {
        Modifiers { held: v as u8, e0: v & 0x100 != 0, skip: (v >> 9) as u8 & 7 }
    }

    fn pack(self) -> u16 {
        self.held as u16 | (self.e0 as u16) << 8 | (self.skip as u16 & 7) << 9
    }

    pub fn ctrl(&self) -> bool {
        self.held & (L_CTRL | R_CTRL) != 0
    }

    pub fn feed(&mut self, scancode: u8) {
        if self.skip > 0 {
            self.skip -= 1;
            return;
        }
        match scancode {
            PREFIX_EXTENDED => {
                self.e0 = true;
                return;
            }
            PREFIX_PAUSE => {
                self.skip = 5;
                return;
            }
            _ => {}
        }
        let e0 = core::mem::take(&mut self.e0);
        let code = scancode & !RELEASE;
        if let Some(&(bit, ..)) = MODIFIER_KEYS.iter().find(|&&(_, c, e)| c == code && e == e0) {
            if scancode & RELEASE != 0 {
                self.held &= !bit;
            } else {
                self.held |= bit;
            }
        }
    }
}

/// The BIOS data area's keyboard flags: 0x417 (bit 0 right Shift, 1 left Shift, 2 Ctrl and 3 Alt
/// on either side), 0x418 (bit 0 left Ctrl, 1 left Alt) and 0x496 (bit 1 the last byte was E0,
/// 2 right Ctrl, 3 right Alt). The BIOS's keyboard handler keeps them as keys go down and up.
const BDA_FLAGS: [usize; 3] = [0x417, 0x418, 0x496];

fn read_bda() -> [u8; 3] {
    BDA_FLAGS.map(|a| unsafe { read_volatile(a as *const u8) })
}

/// The flag bytes `flags` with `m` written into the bits of the modifier keys and the E0 flag.
/// The "Ctrl or Alt on either side" bits are cleared, so the BIOS counts only Ctrl and Alt
/// pressed during the call there, as before: keys held before the call cannot turn a Del
/// pressed during it into a Ctrl+Alt+Del restart. Pure.
pub fn to_bda(m: Modifiers, flags: [u8; 3]) -> [u8; 3] {
    let bit = |b: u8, at: u8| if m.held & b != 0 { 1u8 << at } else { 0 };
    [
        flags[0] & !0x0F | bit(R_SHIFT, 0) | bit(L_SHIFT, 1),
        flags[1] & !0x03 | bit(L_CTRL, 0) | bit(L_ALT, 1),
        flags[2] & !0x0F | (m.e0 as u8) << 1 | bit(R_CTRL, 2) | bit(R_ALT, 3),
    ]
}

/// The modifier keys and the E0 flag as the flag bytes give them. Pure.
pub fn from_bda(flags: [u8; 3]) -> Modifiers {
    let mut held = 0;
    for (b, byte, at) in [(R_SHIFT, 0, 0), (L_SHIFT, 0, 1), (L_CTRL, 1, 0), (L_ALT, 1, 1), (R_CTRL, 2, 2), (R_ALT, 2, 3)] {
        if flags[byte] >> at & 1 != 0 {
            held |= b;
        }
    }
    Modifiers { held, e0: flags[2] & 2 != 0, skip: 0 }
}

/// The scancodes that bring the decoder from `told` (what the BIOS was told before a call) to
/// `seen` (what its handler left after it), in order: if the BIOS saw any key, the first byte it
/// took completed an E0 of ours, which E0 AA (a fake Shift release, ignored) closes for us; then
/// each modifier key that went down or up; then an E0 the BIOS read last, whose next byte comes
/// to us. Nothing if the BIOS saw no modifier key. Pure.
pub fn fixups(told: Modifiers, seen: Modifiers, mut emit: impl FnMut(u8)) {
    if told.held == seen.held && told.e0 == seen.e0 {
        return;
    }
    if told.e0 {
        emit(0xAA);
    }
    for &(bit, code, e0) in &MODIFIER_KEYS {
        let now = seen.held & bit != 0;
        if (told.held & bit != 0) != now {
            if e0 {
                emit(PREFIX_EXTENDED);
            }
            emit(if now { code } else { code | RELEASE });
        }
    }
    if seen.e0 {
        emit(PREFIX_EXTENDED);
    }
}

/// Before a BIOS call (interrupts off): tells the BIOS which modifier keys are held, as the
/// queued scancodes leave them. Returns what it told, for `bios_leave`.
pub fn bios_enter() -> Modifiers {
    let m = Modifiers::unpack(MODIFIERS.load(Ordering::Relaxed));
    let flags = to_bda(m, read_bda());
    for (a, v) in BDA_FLAGS.iter().zip(flags) {
        unsafe { write_volatile(*a as *mut u8, v) };
    }
    from_bda(flags)
}

/// After a BIOS call (interrupts off, before `poll_pending`): queues the modifier presses and
/// releases the BIOS's handler got during the call.
pub fn bios_leave(told: Modifiers) {
    fixups(told, from_bda(read_bda()), scancode_in);
}

pub fn pop_scancode() -> Option<u8> {
    let tail = TAIL.load(Ordering::Relaxed);
    if tail == HEAD.load(Ordering::Acquire) {
        return None;
    }
    let scancode = QUEUE[tail].load(Ordering::Relaxed);
    TAIL.store((tail + 1) % QUEUE_SIZE, Ordering::Release);
    Some(scancode)
}

pub fn has_scancode() -> bool {
    TAIL.load(Ordering::Relaxed) != HEAD.load(Ordering::Acquire)
}

// Scancode set 1, US layout, indexed by make code. 0 = no character.
const NORMAL: &[u8; 0x3A] =
    b"\0\x1b1234567890-=\x08\tqwertyuiop[]\n\0asdfghjkl;'`\0\\zxcvbnm,./\0*\0 ";
const SHIFTED: &[u8; 0x3A] =
    b"\0\x1b!@#$%^&*()_+\x08\tQWERTYUIOP{}\n\0ASDFGHJKL:\"~\0|ZXCVBNM<>?\0*\0 ";
/// Keypad 0x47..=0x53 with Num Lock on.
const KEYPAD: &[u8; 13] = b"789-456+1230.";

const SC_ESCAPE: u8 = 0x01;
const SC_BACKSPACE: u8 = 0x0E;
const SC_ENTER: u8 = 0x1C;
const SC_CTRL: u8 = 0x1D;
const SC_LSHIFT: u8 = 0x2A;
const SC_RSHIFT: u8 = 0x36;
const SC_ALT: u8 = 0x38;
const SC_CAPS_LOCK: u8 = 0x3A;
const SC_NUM_LOCK: u8 = 0x45;
const SC_KEYPAD_FIRST: u8 = 0x47;
const SC_KEYPAD_LAST: u8 = 0x53;
const SC_UP: u8 = 0x48;
const SC_LEFT: u8 = 0x4B;
const SC_RIGHT: u8 = 0x4D;
const SC_DOWN: u8 = 0x50;
const SC_HOME: u8 = 0x47;
const SC_PAGE_UP: u8 = 0x49;
const SC_PAGE_DOWN: u8 = 0x51;
const SC_END: u8 = 0x4F;
const SC_DELETE: u8 = 0x53;
const SC_INSERT: u8 = 0x52;
const SC_KEYPAD_SLASH: u8 = 0x35;
const SC_LWIN: u8 = 0x5B; // extended
const SC_RWIN: u8 = 0x5C; // extended
const SC_MENU: u8 = 0x5D; // extended

const PREFIX_EXTENDED: u8 = 0xE0;
const PREFIX_PAUSE: u8 = 0xE1;
const RELEASE: u8 = 0x80;

/// Turns scancode set 1 bytes into keys, tracking modifier and lock state.
pub struct Decoder {
    extended: bool,
    skip: u8,
    shift_left: bool,
    shift_right: bool,
    ctrl_left: bool,
    ctrl_right: bool,
    alt_left: bool,
    /// Right Alt (AltGr) is an Alt key too.
    alt_right: bool,
    caps_lock: bool,
    num_lock: bool,
    win_left: bool,
    win_right: bool,
    /// The Win key went down with no other key since (so its release is a key of its own).
    win_alone: bool,
}

impl Decoder {
    pub const fn new() -> Self {
        Self {
            extended: false,
            skip: 0,
            shift_left: false,
            shift_right: false,
            ctrl_left: false,
            ctrl_right: false,
            alt_left: false,
            alt_right: false,
            caps_lock: false,
            num_lock: true,
            win_left: false,
            win_right: false,
            win_alone: false,
        }
    }

    /// True while an Alt key is held down (the task switcher stays open until it is let go).
    pub fn alt_held(&self) -> bool {
        self.alt_left || self.alt_right
    }

    fn ctrl(&self) -> bool {
        self.ctrl_left || self.ctrl_right
    }

    fn win(&self) -> bool {
        self.win_left || self.win_right
    }

    /// The modifiers held now, as `MOD_*` bits.
    fn mods(&self) -> u8 {
        let mut mods = 0;
        if self.shift_left || self.shift_right {
            mods |= MOD_SHIFT;
        }
        if self.ctrl() {
            mods |= MOD_CTRL;
        }
        if self.alt_held() {
            mods |= MOD_ALT;
        }
        if self.win() {
            mods |= MOD_WIN;
        }
        mods
    }

    /// `plain` if no Ctrl, Alt or Win is held, otherwise a `Combo` of `key` with the modifiers.
    fn chord_or(&self, key: Named, plain: Key) -> Key {
        let mods = self.mods();
        if mods & (MOD_CTRL | MOD_ALT | MOD_WIN) != 0 {
            Key::Combo { key, mods }
        } else {
            plain
        }
    }

    /// The Win key went down or up. Win alone (no key pressed while it was held) gives a
    /// `Combo` of `Win` on its release.
    fn win_key(&mut self, left: bool, released: bool) -> Option<Key> {
        if released {
            if left {
                self.win_left = false;
            } else {
                self.win_right = false;
            }
            if !self.win() && core::mem::take(&mut self.win_alone) {
                return Some(Key::Combo { key: Named::Win, mods: self.mods() });
            }
        } else {
            if !self.win() {
                self.win_alone = true;
            }
            if left {
                self.win_left = true;
            } else {
                self.win_right = true;
            }
        }
        None
    }

    pub fn feed(&mut self, scancode: u8) -> Option<Key> {
        if self.skip > 0 {
            self.skip -= 1;
            return None;
        }
        match scancode {
            PREFIX_EXTENDED => {
                self.extended = true;
                return None;
            }
            PREFIX_PAUSE => {
                // Pause sends E1 1D 45 E1 9D C5 and has no release.
                self.skip = 5;
                return None;
            }
            _ => {}
        }
        let extended = core::mem::take(&mut self.extended);
        let released = scancode & RELEASE != 0;
        let code = scancode & !RELEASE;

        // Any key but a modifier pressed while Win is held makes that Win press no Win alone.
        let modifier = matches!(code, SC_LSHIFT | SC_RSHIFT | SC_CTRL | SC_ALT | SC_CAPS_LOCK | SC_NUM_LOCK)
            || (extended && matches!(code, SC_LWIN | SC_RWIN));
        if !released && !modifier {
            self.win_alone = false;
        }

        match code {
            SC_LSHIFT | SC_RSHIFT if extended => return None, // fake shifts around PrtSc etc.
            SC_LSHIFT => self.shift_left = !released,
            SC_RSHIFT => self.shift_right = !released,
            SC_CTRL if extended => self.ctrl_right = !released,
            SC_CTRL => self.ctrl_left = !released,
            SC_ALT if extended => self.alt_right = !released,
            SC_ALT => self.alt_left = !released,
            SC_LWIN | SC_RWIN if extended => return self.win_key(code == SC_LWIN, released),
            SC_MENU if extended && !released => {
                return Some(Key::Combo { key: Named::Menu, mods: self.mods() });
            }
            SC_CAPS_LOCK if !released => self.caps_lock = !self.caps_lock,
            SC_NUM_LOCK if !released => self.num_lock = !self.num_lock,
            _ if released => {}
            _ if extended => return self.extended_key(code),
            _ => return self.normal_key(code),
        }
        None
    }

    fn extended_key(&self, code: u8) -> Option<Key> {
        let (key, plain) = match code {
            SC_UP => (Named::Up, Key::Up),
            SC_DOWN => (Named::Down, Key::Down),
            SC_LEFT => (Named::Left, Key::Left),
            SC_RIGHT => (Named::Right, Key::Right),
            SC_HOME => (Named::Home, Key::Home),
            SC_END => (Named::End, Key::End),
            SC_DELETE => (Named::Delete, Key::Delete),
            SC_INSERT => (Named::Insert, Key::Insert),
            SC_PAGE_UP => (Named::PageUp, Key::PageUp),
            SC_PAGE_DOWN => (Named::PageDown, Key::PageDown),
            SC_ENTER => return Some(Key::Enter),
            SC_KEYPAD_SLASH => return Some(Key::Char(b'/')),
            _ => return None,
        };
        Some(self.chord_or(key, plain))
    }

    fn normal_key(&self, code: u8) -> Option<Key> {
        match code {
            SC_ESCAPE => return Some(self.chord_or(Named::Escape, Key::Escape)),
            SC_BACKSPACE => return Some(Key::Backspace),
            SC_ENTER => return Some(Key::Enter),
            SC_KEYPAD_FIRST..=SC_KEYPAD_LAST => {
                return if self.num_lock {
                    Some(Key::Char(KEYPAD[(code - SC_KEYPAD_FIRST) as usize]))
                } else {
                    self.extended_key(code)
                };
            }
            // F1-F10 (0x3B-0x44), F11 and F12: always a combo, with whatever is held.
            0x3B..=0x44 => return Some(Key::Combo { key: Named::F(code - 0x3A), mods: self.mods() }),
            0x57 | 0x58 => return Some(Key::Combo { key: Named::F(code - 0x4C), mods: self.mods() }),
            _ => {}
        }
        let normal = *NORMAL.get(code as usize)?;
        if normal == 0 {
            return None;
        }
        if normal == b'\t' {
            // Alt+Tab stays Alt(Tab) for the desktop's task switcher.
            return Some(match self.mods() {
                0 => Key::Char(b'\t'),
                MOD_ALT => Key::Alt(b'\t'),
                mods => Key::Combo { key: Named::Tab, mods },
            });
        }
        // Win first: nothing used Win before, so Win+Ctrl+D and Win+Alt+X keep every modifier.
        if self.win() {
            return Some(Key::Combo { key: Named::Char(normal), mods: self.mods() });
        }
        if self.alt_held() {
            return Some(Key::Alt(normal));
        }
        if self.ctrl() && normal.is_ascii_lowercase() {
            return Some(Key::Ctrl(normal));
        }
        let shift = self.shift_left || self.shift_right;
        let use_shifted = if normal.is_ascii_lowercase() { shift != self.caps_lock } else { shift };
        Some(Key::Char(if use_shifted { SHIFTED[code as usize] } else { normal }))
    }
}
