//! AHCI driver for SATA disks: the controller mode of nearly every PC since about 2008, and of
//! QEMU's q35 machine. DMA, polled (no interrupts), one command at a time.
//!
//! The firmware may be using the controller for INT 13h. A port this driver takes keeps the
//! firmware's register values: `release` gives back a port that turned out not to be the boot
//! disk, and `lend`/`take_back` (around every INT 13h call) swap them for a port in use, so BIOS
//! disk calls keep working.

use crate::sync::SpinLock;
use crate::{paging, pci};
use alloc::alloc::{alloc_zeroed, dealloc, Layout};
use alloc::string::String;
use alloc::vec::Vec;
use core::ptr::{read_volatile, write_volatile};
use kfs::{BlockDevice, Error, SECTOR};

// HBA registers.
const CAP: u64 = 0x00;
const GHC: u64 = 0x04;
const PI: u64 = 0x0C;
const CAP2: u64 = 0x24;
const BOHC: u64 = 0x28;
const GHC_AE: u32 = 1 << 31;
const CAP_S64A: u32 = 1 << 31;
const CAP2_BOH: u32 = 1 << 0;
const BOHC_BOS: u32 = 1 << 0;
const BOHC_OOS: u32 = 1 << 1;
const HBA_SIZE: u64 = 0x1100;

// Port registers, from 0x100 + port * 0x80.
const P_CLB: u64 = 0x00;
const P_CLBU: u64 = 0x04;
const P_FB: u64 = 0x08;
const P_FBU: u64 = 0x0C;
const P_IS: u64 = 0x10;
const P_CMD: u64 = 0x18;
const P_TFD: u64 = 0x20;
const P_SIG: u64 = 0x24;
const P_SSTS: u64 = 0x28;
const P_SERR: u64 = 0x30;
const P_CI: u64 = 0x38;
const CMD_ST: u32 = 1 << 0;
const CMD_SUD: u32 = 1 << 1;
const CMD_POD: u32 = 1 << 2;
const CMD_FRE: u32 = 1 << 4;
const CMD_FR: u32 = 1 << 14;
const CMD_CR: u32 = 1 << 15;
const TFD_ERR: u32 = 1 << 0;
const TFD_DRQ: u32 = 1 << 3;
const TFD_BSY: u32 = 1 << 7;
const IS_TFES: u32 = 1 << 30;
const SIG_ATA: u32 = 0x0000_0101;

const ATA_IDENTIFY: u8 = 0xEC;
const ATA_READ_DMA_EXT: u8 = 0x25;
const ATA_WRITE_DMA_EXT: u8 = 0x35;
const ATA_FLUSH_EXT: u8 = 0xEA;

/// Sectors per command: 4 MiB, one PRDT entry.
const MAX_PER_COMMAND: usize = 8192;
/// For buffers the controller cannot reach directly.
const BOUNCE: usize = 64 * 1024;
const POLLS: u32 = 20_000_000;

// The port's page: command list (1 KiB), received FISes (256 B), one command table.
const PAGE: usize = 4096;
const FIS_AT: usize = 0x400;
const TABLE_AT: usize = 0x500;
const PRDT_AT: usize = TABLE_AT + 0x80;

/// A port's registers as the firmware left them.
#[derive(Clone, Copy)]
struct Saved {
    clb: u32,
    clbu: u32,
    fb: u32,
    fbu: u32,
    cmd: u32,
}

pub struct AhciDisk {
    /// The port's registers.
    regs: u64,
    port: u32,
    controller: String,
    /// The port's page and the bounce buffer, as kernel pointers.
    page: *mut u8,
    bounce: *mut u8,
    s64a: bool,
    sectors: u64,
    saved: Saved,
    pub model: String,
}

// The pointers are the disk's own DMA memory, only touched under the file system's lock.
unsafe impl Send for AhciDisk {}

/// The ports in use, with both sets of register values, for `lend`/`take_back`.
struct Owned {
    regs: u64,
    ours: Saved,
    theirs: Saved,
}

static OWNED: SpinLock<Vec<Owned>> = SpinLock::new(Vec::new());

fn read(at: u64) -> u32 {
    unsafe { read_volatile(at as *const u32) }
}

fn write(at: u64, value: u32) {
    unsafe { write_volatile(at as *mut u32, value) }
}

fn wait(mut done: impl FnMut() -> bool) -> bool {
    for _ in 0..POLLS {
        if done() {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

fn stop(regs: u64) -> bool {
    let cmd = read(regs + P_CMD);
    write(regs + P_CMD, cmd & !CMD_ST);
    if !wait(|| read(regs + P_CMD) & CMD_CR == 0) {
        return false;
    }
    write(regs + P_CMD, read(regs + P_CMD) & !CMD_FRE);
    wait(|| read(regs + P_CMD) & CMD_FR == 0)
}

fn load(regs: u64, s: Saved) {
    write(regs + P_CLB, s.clb);
    write(regs + P_CLBU, s.clbu);
    write(regs + P_FB, s.fb);
    write(regs + P_FBU, s.fbu);
}

/// Stops the port, points it at `to`, and starts it again as `to.cmd` says.
fn switch(regs: u64, to: Saved) {
    if !stop(regs) {
        return;
    }
    load(regs, to);
    write(regs + P_SERR, u32::MAX);
    write(regs + P_IS, u32::MAX);
    if to.cmd & CMD_FRE != 0 {
        write(regs + P_CMD, read(regs + P_CMD) | CMD_FRE);
    }
    if to.cmd & CMD_ST != 0 {
        wait(|| read(regs + P_TFD) & (TFD_BSY | TFD_DRQ) == 0);
        write(regs + P_CMD, read(regs + P_CMD) | CMD_ST);
    }
}

/// Before an INT 13h call: the firmware's own values back in every port in use.
pub fn lend() {
    for o in OWNED.lock().iter() {
        switch(o.regs, o.theirs);
    }
}

/// After an INT 13h call.
pub fn take_back() {
    for o in OWNED.lock().iter() {
        switch(o.regs, o.ours);
    }
}

const PAGE_LAYOUT: Layout = match Layout::from_size_align(PAGE, PAGE) {
    Ok(l) => l,
    Err(_) => panic!(),
};
const BOUNCE_LAYOUT: Layout = match Layout::from_size_align(BOUNCE, PAGE) {
    Ok(l) => l,
    Err(_) => panic!(),
};

fn phys(ptr: *const u8) -> u64 {
    paging::virt_to_phys(ptr as u64)
}

impl AhciDisk {
    pub fn name(&self) -> String {
        alloc::format!("ahci {} port {}", self.controller, self.port)
    }

    /// Whether the controller can reach `[ptr, ptr + len)` directly: physically contiguous
    /// memory (not a program's window), word-aligned, below 4 GiB unless it has 64-bit DMA.
    fn reachable(&self, ptr: *const u8, len: usize) -> bool {
        let start = ptr as u64;
        let end = start + len as u64;
        !(paging::in_window(start) || paging::in_window(end - 1) || start < crate::program::PROGRAM_BASE && end > crate::program::PROGRAM_BASE)
            && start & 1 == 0
            && (self.s64a || phys(ptr) + len as u64 <= 1 << 32)
    }

    /// Runs one command on slot 0 and waits for it. `data` is the buffer's physical address and
    /// length in bytes, if it moves data.
    fn run(&mut self, command: u8, lba: u64, count: u16, data: Option<(u64, usize)>, write_data: bool) -> kfs::Result<()> {
        let regs = self.regs;
        if !wait(|| read(regs + P_TFD) & (TFD_BSY | TFD_DRQ) == 0) {
            return Err(Error::Io);
        }
        unsafe {
            let page = self.page;
            core::ptr::write_bytes(page.add(TABLE_AT), 0, 0x90);
            let fis = page.add(TABLE_AT);
            let bytes = [
                0x27, // register, host to device
                0x80, // a command
                command,
                0,
                lba as u8,
                (lba >> 8) as u8,
                (lba >> 16) as u8,
                1 << 6, // LBA mode
                (lba >> 24) as u8,
                (lba >> 32) as u8,
                (lba >> 40) as u8,
                0,
                count as u8,
                (count >> 8) as u8,
            ];
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), fis, bytes.len());
            let prdtl = if let Some((addr, len)) = data {
                let prd = page.add(PRDT_AT) as *mut u32;
                write_volatile(prd, addr as u32);
                write_volatile(prd.add(1), (addr >> 32) as u32);
                write_volatile(prd.add(3), (len - 1) as u32);
                1
            } else {
                0
            };
            let header = page as *mut u32;
            let table = phys(page) + TABLE_AT as u64;
            write_volatile(header, 5 | (write_data as u32) << 6 | prdtl << 16);
            write_volatile(header.add(1), 0);
            write_volatile(header.add(2), table as u32);
            write_volatile(header.add(3), (table >> 32) as u32);
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        write(regs + P_IS, u32::MAX);
        write(regs + P_CI, 1);
        let mut failed = false;
        let done = wait(|| {
            failed = read(regs + P_IS) & IS_TFES != 0;
            failed || read(regs + P_CI) & 1 == 0
        });
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        if !done || failed || read(regs + P_TFD) & TFD_ERR != 0 {
            return Err(Error::Io);
        }
        Ok(())
    }

    /// Moves `buf` (whole sectors, at most `MAX_PER_COMMAND`) from or to the disk at `lba`.
    fn transfer(&mut self, lba: u64, buf: *mut u8, len: usize, write_data: bool) -> kfs::Result<()> {
        let count = (len / SECTOR) as u16;
        let command = if write_data { ATA_WRITE_DMA_EXT } else { ATA_READ_DMA_EXT };
        if self.reachable(buf, len) {
            return self.run(command, lba, count, Some((phys(buf), len)), write_data);
        }
        // Through the bounce buffer, a piece at a time.
        let per = BOUNCE / SECTOR;
        for (i, offset) in (0..len).step_by(BOUNCE).enumerate() {
            let n = (len - offset).min(BOUNCE);
            let at = lba + (i * per) as u64;
            unsafe {
                if write_data {
                    core::ptr::copy_nonoverlapping(buf.add(offset), self.bounce, n);
                }
                self.run(command, at, (n / SECTOR) as u16, Some((phys(self.bounce), n)), write_data)?;
                if !write_data {
                    core::ptr::copy_nonoverlapping(self.bounce, buf.add(offset), n);
                }
            }
        }
        Ok(())
    }

    /// Gives the port back to the firmware and frees the driver's memory.
    pub fn release(self) {
        OWNED.lock().retain(|o| o.regs != self.regs);
        switch(self.regs, self.saved);
        // `Drop` frees the memory.
    }

    /// Keeps the port: from now on INT 13h calls borrow it (`lend`).
    pub fn keep(&self) {
        let ours = Saved {
            clb: phys(self.page) as u32,
            clbu: (phys(self.page) >> 32) as u32,
            fb: (phys(self.page) + FIS_AT as u64) as u32,
            fbu: ((phys(self.page) + FIS_AT as u64) >> 32) as u32,
            cmd: CMD_FRE | CMD_ST,
        };
        OWNED.lock().push(Owned { regs: self.regs, ours, theirs: self.saved });
    }
}

impl Drop for AhciDisk {
    fn drop(&mut self) {
        unsafe {
            dealloc(self.page, PAGE_LAYOUT);
            dealloc(self.bounce, BOUNCE_LAYOUT);
        }
    }
}

impl BlockDevice for AhciDisk {
    fn sector_count(&self) -> u64 {
        self.sectors
    }

    fn read(&mut self, lba: u64, buf: &mut [u8]) -> kfs::Result<()> {
        for (i, chunk) in buf.chunks_mut(MAX_PER_COMMAND * SECTOR).enumerate() {
            let len = chunk.len();
            self.transfer(lba + (i * MAX_PER_COMMAND) as u64, chunk.as_mut_ptr(), len, false)?;
        }
        Ok(())
    }

    fn write(&mut self, lba: u64, buf: &[u8]) -> kfs::Result<()> {
        for (i, chunk) in buf.chunks(MAX_PER_COMMAND * SECTOR).enumerate() {
            let len = chunk.len();
            self.transfer(lba + (i * MAX_PER_COMMAND) as u64, chunk.as_ptr() as *mut u8, len, true)?;
        }
        self.run(ATA_FLUSH_EXT, 0, 0, None, false)
    }
}

/// Takes a port with an ATA disk on it: our command list, then IDENTIFY. `None` (and the port
/// as it was) if anything fails.
fn open(regs: u64, port: u32, controller: &str, s64a: bool) -> Option<AhciDisk> {
    let saved = Saved {
        clb: read(regs + P_CLB),
        clbu: read(regs + P_CLBU),
        fb: read(regs + P_FB),
        fbu: read(regs + P_FBU),
        cmd: read(regs + P_CMD),
    };
    let page = unsafe { alloc_zeroed(PAGE_LAYOUT) };
    if page.is_null() {
        return None;
    }
    let bounce = unsafe { alloc_zeroed(BOUNCE_LAYOUT) };
    if bounce.is_null() {
        unsafe { dealloc(page, PAGE_LAYOUT) };
        return None;
    }
    let mut disk = AhciDisk {
        regs,
        port,
        controller: String::from(controller),
        page,
        bounce,
        s64a,
        sectors: 0,
        saved,
        model: String::new(),
    };
    // Without 64-bit DMA the driver's own memory must be below 4 GiB.
    if !s64a && (phys(page) >= 1 << 32 || phys(bounce) + BOUNCE as u64 > 1 << 32) {
        return None;
    }
    if !stop(regs) {
        return None;
    }
    let ours = Saved {
        clb: phys(page) as u32,
        clbu: (phys(page) >> 32) as u32,
        fb: (phys(page) + FIS_AT as u64) as u32,
        fbu: ((phys(page) + FIS_AT as u64) >> 32) as u32,
        cmd: CMD_FRE | CMD_ST,
    };
    // Spun up and powered on, if the firmware had not.
    write(regs + P_CMD, read(regs + P_CMD) | CMD_SUD | CMD_POD);
    switch(regs, ours);
    if read(regs + P_CMD) & CMD_ST == 0 {
        disk.release();
        return None;
    }
    let bounce_phys = phys(disk.bounce);
    if disk.run(ATA_IDENTIFY, 0, 0, Some((bounce_phys, SECTOR)), false).is_err() {
        disk.release();
        return None;
    }
    let id = unsafe { core::slice::from_raw_parts(disk.bounce as *const u16, 256) };
    let lba48 = id[83] & (1 << 10) != 0;
    disk.sectors = if lba48 {
        id[100] as u64 | (id[101] as u64) << 16 | (id[102] as u64) << 32 | (id[103] as u64) << 48
    } else {
        id[60] as u64 | (id[61] as u64) << 16
    };
    let mut model = String::new();
    for w in &id[27..47] {
        for b in [(w >> 8) as u8, *w as u8] {
            model.push(if b.is_ascii_graphic() || b == b' ' { b as char } else { '?' });
        }
    }
    disk.model = String::from(model.trim());
    if disk.sectors == 0 {
        disk.release();
        return None;
    }
    Some(disk)
}

/// Finds the SATA disks on every AHCI controller. The ports are taken: `release` the ones that
/// are not used, `keep` the one that is.
pub fn probe() -> Vec<AhciDisk> {
    let mut disks = Vec::new();
    for dev in pci::find(0x01, 0x06, Some(0x01)) {
        let Some(abar) = dev.memory_bar(5) else { continue };
        if abar + HBA_SIZE > 1 << 32 {
            continue;
        }
        dev.enable();
        paging::set_uncached(abar, HBA_SIZE);
        // Take the controller from the firmware, if it asks to be told.
        if read(abar + CAP2) & CAP2_BOH != 0 {
            write(abar + BOHC, read(abar + BOHC) | BOHC_OOS);
            wait(|| read(abar + BOHC) & BOHC_BOS == 0);
        }
        write(abar + GHC, read(abar + GHC) | GHC_AE);
        let s64a = read(abar + CAP) & CAP_S64A != 0;
        let implemented = read(abar + PI);
        for port in 0..32 {
            if implemented & (1 << port) == 0 {
                continue;
            }
            let regs = abar + 0x100 + port as u64 * 0x80;
            // A device is there and talking, and it is a disk (not a CD drive).
            if read(regs + P_SSTS) & 0xF != 3 || read(regs + P_SIG) != SIG_ATA {
                continue;
            }
            if let Some(disk) = open(regs, port, &dev.name(), s64a) {
                disks.push(disk);
            }
        }
    }
    disks
}
