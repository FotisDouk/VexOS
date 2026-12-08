//! PCI configuration space (mechanism 1, ports 0xCF8/0xCFC) and the list of devices.
//!
//! `scan` walks bus 0 and every bus behind a PCI-to-PCI bridge once, at boot; `devices` returns
//! that list. Drivers (AHCI, xHCI, display) find their device by class and read its BARs here.

use crate::port::{inl, outl};
use crate::sync::SpinLock;
use alloc::vec::Vec;

const CONFIG_ADDRESS: u16 = 0xCF8;
const CONFIG_DATA: u16 = 0xCFC;

/// Command register bits.
const CMD_MEMORY: u16 = 1 << 1;
const CMD_BUS_MASTER: u16 = 1 << 2;

#[derive(Clone, Copy, Debug)]
pub struct Device {
    pub bus: u8,
    pub slot: u8,
    pub func: u8,
    pub vendor: u16,
    pub id: u16,
    pub class: u8,
    pub subclass: u8,
    pub prog_if: u8,
}

static DEVICES: SpinLock<Vec<Device>> = SpinLock::new(Vec::new());
/// Config space accesses are two port writes/reads: one at a time.
static CONFIG: SpinLock<()> = SpinLock::new(());

fn address(bus: u8, slot: u8, func: u8, offset: u8) -> u32 {
    0x8000_0000 | (bus as u32) << 16 | (slot as u32) << 11 | (func as u32) << 8 | (offset as u32 & 0xFC)
}

pub fn read32(bus: u8, slot: u8, func: u8, offset: u8) -> u32 {
    let _lock = CONFIG.lock();
    unsafe {
        outl(CONFIG_ADDRESS, address(bus, slot, func, offset));
        inl(CONFIG_DATA)
    }
}

pub fn write32(bus: u8, slot: u8, func: u8, offset: u8, value: u32) {
    let _lock = CONFIG.lock();
    unsafe {
        outl(CONFIG_ADDRESS, address(bus, slot, func, offset));
        outl(CONFIG_DATA, value);
    }
}

impl Device {
    pub fn read32(&self, offset: u8) -> u32 {
        read32(self.bus, self.slot, self.func, offset)
    }

    pub fn write32(&self, offset: u8, value: u32) {
        write32(self.bus, self.slot, self.func, offset, value)
    }

    /// The memory address a BAR points at (64-bit BARs read in full), or `None` for an I/O
    /// BAR or an empty one.
    pub fn memory_bar(&self, index: u8) -> Option<u64> {
        let offset = 0x10 + index * 4;
        let low = self.read32(offset);
        if low & 1 != 0 {
            return None;
        }
        let mut base = (low & !0xF) as u64;
        if (low >> 1) & 3 == 2 {
            base |= (self.read32(offset + 4) as u64) << 32;
        }
        (base != 0).then_some(base)
    }

    /// The I/O port a BAR points at, if it is an I/O BAR.
    pub fn io_bar(&self, index: u8) -> Option<u16> {
        let low = self.read32(0x10 + index * 4);
        (low & 1 != 0 && low & !3 != 0).then_some((low & !3) as u16)
    }

    /// Lets the device answer memory accesses and do DMA.
    pub fn enable(&self) {
        let reg = self.read32(0x04);
        self.write32(0x04, reg | (CMD_MEMORY | CMD_BUS_MASTER) as u32);
    }

    pub fn name(&self) -> alloc::string::String {
        alloc::format!("{:02x}:{:02x}.{}", self.bus, self.slot, self.func)
    }
}

fn scan_bus(bus: u8, found: &mut Vec<Device>, depth: u32) {
    for slot in 0..32 {
        let functions = if read32(bus, slot, 0, 0x0C) >> 16 & 0x80 != 0 { 8 } else { 1 };
        for func in 0..functions {
            let id = read32(bus, slot, func, 0);
            if id & 0xFFFF == 0xFFFF {
                continue;
            }
            let class = read32(bus, slot, func, 0x08);
            let device = Device {
                bus,
                slot,
                func,
                vendor: id as u16,
                id: (id >> 16) as u16,
                class: (class >> 24) as u8,
                subclass: (class >> 16) as u8,
                prog_if: (class >> 8) as u8,
            };
            found.push(device);
            // A PCI-to-PCI bridge: its secondary bus.
            let header = read32(bus, slot, func, 0x0C) >> 16 & 0x7F;
            if header == 1 && depth < 8 {
                let secondary = (read32(bus, slot, func, 0x18) >> 8) as u8;
                if secondary > bus {
                    scan_bus(secondary, found, depth + 1);
                }
            }
        }
    }
}

/// Finds every PCI device. Once, at boot.
pub fn scan() {
    let mut found = Vec::new();
    // No PCI at all: the address register does not keep what is written.
    unsafe { outl(CONFIG_ADDRESS, 0x8000_0000) };
    if unsafe { inl(CONFIG_ADDRESS) } != 0x8000_0000 {
        return;
    }
    scan_bus(0, &mut found, 0);
    *DEVICES.lock() = found;
}

pub fn devices() -> Vec<Device> {
    DEVICES.lock().clone()
}

/// The devices of one class and subclass (and programming interface, if given).
pub fn find(class: u8, subclass: u8, prog_if: Option<u8>) -> Vec<Device> {
    DEVICES
        .lock()
        .iter()
        .filter(|d| d.class == class && d.subclass == subclass && prog_if.is_none_or(|p| d.prog_if == p))
        .copied()
        .collect()
}
