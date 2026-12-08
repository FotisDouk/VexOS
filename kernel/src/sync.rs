use crate::cpu;
use core::cell::UnsafeCell;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// How many spinlocks are held. There is one CPU and a task holding a lock cannot be switched
/// away from (interrupts are off), so this counts the running task's locks.
static HELD: AtomicUsize = AtomicUsize::new(0);

/// Locks held right now; must be 0 when a task gives up the CPU.
pub fn locks_held() -> usize {
    HELD.load(Ordering::Relaxed)
}

/// A spinlock that disables interrupts while held, so an interrupt handler on the same CPU can
/// never spin on a lock that the code it interrupted is holding. The previous interrupt state is
/// restored when the guard is dropped.
///
/// It also keeps the scheduler from switching tasks while a lock is held (see `task.rs`).
pub struct SpinLock<T> {
    locked: AtomicBool,
    value: UnsafeCell<T>,
}

unsafe impl<T: Send> Sync for SpinLock<T> {}

impl<T> SpinLock<T> {
    pub const fn new(value: T) -> Self {
        Self { locked: AtomicBool::new(false), value: UnsafeCell::new(value) }
    }

    pub fn lock(&self) -> SpinLockGuard<'_, T> {
        let restore_interrupts = cpu::interrupts_enabled();
        cpu::cli();
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            while self.locked.load(Ordering::Relaxed) {
                core::hint::spin_loop();
            }
        }
        HELD.fetch_add(1, Ordering::Relaxed);
        SpinLockGuard { lock: self, restore_interrupts }
    }

    /// The lock if it is free, without waiting: for interrupt handlers, which must never spin.
    pub fn try_lock(&self) -> Option<SpinLockGuard<'_, T>> {
        let restore_interrupts = cpu::interrupts_enabled();
        cpu::cli();
        if self.locked.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            if restore_interrupts {
                cpu::sti();
            }
            return None;
        }
        HELD.fetch_add(1, Ordering::Relaxed);
        Some(SpinLockGuard { lock: self, restore_interrupts })
    }

    pub unsafe fn force_unlock(&self) {
        if self.locked.swap(false, Ordering::Release) {
            HELD.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

pub struct SpinLockGuard<'a, T> {
    lock: &'a SpinLock<T>,
    restore_interrupts: bool,
}

impl<T> Deref for SpinLockGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        unsafe { &*self.lock.value.get() }
    }
}

impl<T> DerefMut for SpinLockGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        unsafe { &mut *self.lock.value.get() }
    }
}

impl<T> Drop for SpinLockGuard<'_, T> {
    fn drop(&mut self) {
        // A guard whose lock was force-unlocked (panic or crash paths) must not count twice.
        if self.lock.locked.swap(false, Ordering::Release) {
            HELD.fetch_sub(1, Ordering::Relaxed);
        }
        if self.restore_interrupts {
            cpu::sti();
        }
    }
}
