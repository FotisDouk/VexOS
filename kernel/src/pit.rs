//! PIT channel 0 as the system tick.

use crate::port::{inb, outb};
use crate::task;
use core::sync::atomic::{AtomicU64, Ordering};

const PIT_FREQUENCY: u64 = 1_193_182;
pub const TICK_HZ: u64 = 100;

const CHANNEL0: u16 = 0x40;
const COMMAND: u16 = 0x43;
/// Channel 0, lobyte/hibyte access, mode 3 (square wave), binary.
const MODE_CHANNEL0_SQUARE: u8 = 0x36;

/// Channel 0 reload value for `TICK_HZ`.
pub const DIVISOR: u16 = (PIT_FREQUENCY / TICK_HZ) as u16;

static TICKS: AtomicU64 = AtomicU64::new(0);

pub fn init() {
    let divisor = DIVISOR;
    unsafe {
        outb(COMMAND, MODE_CHANNEL0_SQUARE);
        outb(CHANNEL0, divisor as u8);
        outb(CHANNEL0, (divisor >> 8) as u8);
    }
}

/// Channel 0's current count. In mode 3 it counts down by 2 per clock from `DIVISOR`, twice
/// per tick.
fn count() -> u16 {
    let restore = crate::cpu::interrupts_enabled();
    crate::cpu::cli();
    let value = unsafe {
        outb(COMMAND, 0x00); // latch channel 0
        let low = inb(CHANNEL0) as u16;
        (inb(CHANNEL0) as u16) << 8 | low
    };
    if restore {
        crate::cpu::sti();
    }
    value
}

/// Waits at least `us` microseconds by counting PIT clocks, so it also works with interrupts off
/// (where `ticks` stands still). For short waits in drivers; it does not let other tasks run.
pub fn delay_us(us: u64) {
    // In half clocks: the count goes down by 2 per clock.
    let target = us * PIT_FREQUENCY * 2 / 1_000_000;
    let mut elapsed = 0u64;
    let mut last = count();
    while elapsed < target {
        let now = count();
        let down = if now <= last { last - now } else { last + DIVISOR - now };
        elapsed += down as u64;
        last = now;
        core::hint::spin_loop();
    }
}

/// Called from the IRQ0 handler.
pub fn tick() {
    TICKS.fetch_add(1, Ordering::Relaxed);
}

pub fn ticks() -> u64 {
    TICKS.load(Ordering::Relaxed)
}

pub fn uptime_ms() -> u64 {
    ticks() * 1000 / TICK_HZ
}

/// Sleeps for at least `ms` milliseconds (rounded up to whole ticks), letting other tasks run.
/// Returns early if the task gets a Ctrl-C (for its program) or is asked to close.
pub fn sleep_ms(ms: u64) {
    let wait = ms.saturating_mul(TICK_HZ).div_ceil(1000);
    // +1: the current tick is already partly over.
    let target = ticks().saturating_add(wait).saturating_add(1);
    let me = task::current();
    while ticks() < target {
        if task::break_pending(me) || task::close_requested(me) {
            return;
        }
        task::sleep_until(target);
    }
}
