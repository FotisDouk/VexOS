//! USB through xHCI controllers (USB 3, and the USB 2 and 1 devices on the same ports):
//! keyboards and mice (HID boot protocol) and USB sticks and disks (mass storage, bulk-only
//! transport, SCSI commands).
//!
//! Polled, no interrupts. The timer tick (`tick`, from the IRQ, which only ever `try_lock`s)
//! reads the event rings: a keyboard report becomes PS/2 set 1 scancodes for
//! `keyboard::scancode_in`, so Ctrl-C and the key decoder work as for a PS/2 keyboard (USB
//! keyboards do not repeat keys by themselves: the tick does it), and a mouse report becomes a
//! PS/2 packet for `mouse`. Commands and disk transfers run under the lock with interrupts off
//! and read the event ring themselves while they wait, handing keyboard and mouse reports on.
//!
//! Taking a controller from the firmware ends its USB legacy support: the BIOS no longer sees
//! USB keyboards or USB disks (INT 13h). So a USB stick the PC booted from has to be read by
//! this driver (`fs::adopt_usb` moves the boot disk to it). Holding Shift while the PC starts,
//! or `usb off` (`/system/usb.cfg`), leaves USB to the firmware.
//!
//! Not supported yet: hubs (devices behind one are listed as not used), USB 1/2-only controllers
//! (UHCI, OHCI, EHCI: left to the firmware), UAS-only disks, sound and video devices. A device
//! plugged in later is set up when input is next read (`service`); one pulled out is dropped.

use crate::sync::SpinLock;
use crate::{fs, keyboard, mouse, paging, pci, pit};
use alloc::alloc::{alloc_zeroed, dealloc, Layout};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write as _;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{fence, AtomicBool, AtomicU32, Ordering};
use kfs::{BlockDevice, Error, SECTOR};

pub const CONFIG_PATH: &str = "/system/usb.cfg";

// Capability registers.
const CAP_HCSPARAMS1: u64 = 0x04;
const CAP_HCSPARAMS2: u64 = 0x08;
const CAP_HCCPARAMS1: u64 = 0x10;
const CAP_DBOFF: u64 = 0x14;
const CAP_RTSOFF: u64 = 0x18;
// Operational registers.
const OP_USBCMD: u64 = 0x00;
const OP_USBSTS: u64 = 0x04;
const OP_PAGESIZE: u64 = 0x08;
const OP_CRCR: u64 = 0x18;
const OP_DCBAAP: u64 = 0x30;
const OP_CONFIG: u64 = 0x38;
const OP_PORTS: u64 = 0x400;
const CMD_RUN: u32 = 1 << 0;
const CMD_RESET: u32 = 1 << 1;
const STS_HALTED: u32 = 1 << 0;
const STS_NOT_READY: u32 = 1 << 11;
// PORTSC.
const PORT_CONNECTED: u32 = 1 << 0;
const PORT_ENABLED: u32 = 1 << 1;
const PORT_RESET: u32 = 1 << 4;
const PORT_POWER: u32 = 1 << 9;
const PORT_CHANGES: u32 = 0x7F << 17;
const PORT_WARM_RESET_CHANGE: u32 = 1 << 19;
const PORT_RESET_CHANGE: u32 = 1 << 21;
const PORT_WARM_RESET: u32 = 1 << 31;
/// The PORTSC bits written back as they are; every "write 1 to clear" bit is written as 0.
const PORT_KEEP: u32 = PORT_POWER | (3 << 14) | (7 << 25);
// Interrupter 0 in the runtime registers.
const IR0_IMAN: u64 = 0x20;
const IR0_IMOD: u64 = 0x24;
const IR0_ERSTSZ: u64 = 0x28;
const IR0_ERSTBA: u64 = 0x30;
const IR0_ERDP: u64 = 0x38;
const ERDP_BUSY: u64 = 1 << 3;

// TRB types and bits.
const TRB_NORMAL: u32 = 1;
const TRB_SETUP: u32 = 2;
const TRB_DATA: u32 = 3;
const TRB_STATUS: u32 = 4;
const TRB_LINK: u32 = 6;
const TRB_ENABLE_SLOT: u32 = 9;
const TRB_DISABLE_SLOT: u32 = 10;
const TRB_ADDRESS_DEVICE: u32 = 11;
const TRB_CONFIGURE_ENDPOINT: u32 = 12;
const TRB_EVALUATE_CONTEXT: u32 = 13;
const TRB_RESET_ENDPOINT: u32 = 14;
const TRB_SET_DEQUEUE: u32 = 16;
const TRB_TRANSFER_EVENT: u32 = 32;
const TRB_COMMAND_EVENT: u32 = 33;
const TRB_PORT_EVENT: u32 = 34;
const TRB_TOGGLE_CYCLE: u32 = 1 << 1;
const TRB_ISP: u32 = 1 << 2;
const TRB_IOC: u32 = 1 << 5;
const TRB_IDT: u32 = 1 << 6;
const TRB_DIR_IN: u32 = 1 << 16;
// Completion codes.
const CC_SUCCESS: u8 = 1;
const CC_STALL: u8 = 6;
const CC_SHORT: u8 = 13;

// Endpoint types (endpoint context).
const EP_BULK_OUT: u32 = 2;
const EP_CONTROL: u32 = 4;
const EP_BULK_IN: u32 = 6;
const EP_INTERRUPT_IN: u32 = 7;

const PAGE: usize = 4096;
/// TRBs in a ring: one page, the last one the link back to the start.
const RING_TRBS: usize = PAGE / 16;
/// A disk transfer goes through a 64 KiB buffer (a TRB may not cross a 64 KiB boundary).
const BOUNCE: usize = 64 * 1024;
const SECTORS_PER_COMMAND: usize = BOUNCE / SECTOR;
/// Keys repeat after 500 ms, 30 times a second (in ticks of 10 ms).
const REPEAT_DELAY: u64 = 50;
const REPEAT_EVERY: u64 = 3;

static CONTROLLERS: SpinLock<Vec<Controller>> = SpinLock::new(Vec::new());
/// Some controller is ours: the tick has work.
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// A port changed: `service` looks for new and removed devices.
static RESCAN: AtomicBool = AtomicBool::new(false);
static NEXT_ID: AtomicU32 = AtomicU32::new(1);
/// What `init` did, for `usb` and the boot screen.
static STATE: SpinLock<Option<String>> = SpinLock::new(None);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fail {
    Timeout,
    Code(u8),
    NoMemory,
    Bad(&'static str),
}

impl Fail {
    fn text(self) -> String {
        match self {
            Fail::Timeout => String::from("did not answer"),
            Fail::Code(CC_STALL) => String::from("refused a request (stall)"),
            Fail::Code(code) => alloc::format!("error (completion code {code})"),
            Fail::NoMemory => String::from("not enough memory"),
            Fail::Bad(text) => String::from(text),
        }
    }
}

type Result<T> = core::result::Result<T, Fail>;

fn rd(at: u64) -> u32 {
    unsafe { read_volatile(at as *const u32) }
}

fn wr(at: u64, value: u32) {
    unsafe { write_volatile(at as *mut u32, value) }
}

fn wr64(at: u64, value: u64) {
    wr(at, value as u32);
    wr(at + 4, (value >> 32) as u32);
}

/// Polls `done` for up to `ms` milliseconds.
fn wait_ms(ms: u64, mut done: impl FnMut() -> bool) -> bool {
    for _ in 0..ms * 10 {
        if done() {
            return true;
        }
        pit::delay_us(100);
    }
    done()
}

// ---- memory the controller reads and writes ----

/// Zeroed, physically contiguous memory, with its physical address.
struct Dma {
    virt: *mut u8,
    phys: u64,
    layout: Layout,
}

unsafe impl Send for Dma {}

impl Dma {
    fn new(size: usize, align: usize, below_4g: bool) -> Result<Dma> {
        let layout = Layout::from_size_align(size, align).map_err(|_| Fail::NoMemory)?;
        let virt = unsafe { alloc_zeroed(layout) };
        if virt.is_null() {
            return Err(Fail::NoMemory);
        }
        let phys = paging::virt_to_phys(virt as u64);
        if below_4g && phys + size as u64 > 1 << 32 {
            unsafe { dealloc(virt, layout) };
            return Err(Fail::NoMemory);
        }
        Ok(Dma { virt, phys, layout })
    }

    fn page(below_4g: bool) -> Result<Dma> {
        Dma::new(PAGE, PAGE, below_4g)
    }

    fn r32(&self, offset: usize) -> u32 {
        unsafe { read_volatile(self.virt.add(offset) as *const u32) }
    }

    fn w32(&self, offset: usize, value: u32) {
        unsafe { write_volatile(self.virt.add(offset) as *mut u32, value) }
    }

    fn w64(&self, offset: usize, value: u64) {
        self.w32(offset, value as u32);
        self.w32(offset + 4, (value >> 32) as u32);
    }

    fn bytes(&self, len: usize) -> &[u8] {
        unsafe { core::slice::from_raw_parts(self.virt, len.min(self.layout.size())) }
    }

    fn bytes_mut(&mut self, len: usize) -> &mut [u8] {
        unsafe { core::slice::from_raw_parts_mut(self.virt, len.min(self.layout.size())) }
    }

}

impl Drop for Dma {
    fn drop(&mut self) {
        unsafe { dealloc(self.virt, self.layout) };
    }
}

/// A command or transfer ring: we produce, the controller consumes.
struct Ring {
    mem: Dma,
    enqueue: usize,
    cycle: u32,
}

impl Ring {
    fn new(below_4g: bool) -> Result<Ring> {
        Ok(Ring { mem: Dma::page(below_4g)?, enqueue: 0, cycle: 1 })
    }

    /// Adds a TRB; returns its physical address (what its event points at).
    fn push(&mut self, param: u64, status: u32, control: u32) -> u64 {
        let at = self.enqueue * 16;
        self.mem.w64(at, param);
        self.mem.w32(at + 8, status);
        fence(Ordering::SeqCst);
        self.mem.w32(at + 12, control | self.cycle);
        let trb = self.mem.phys + at as u64;
        self.enqueue += 1;
        if self.enqueue == RING_TRBS - 1 {
            let at = self.enqueue * 16;
            self.mem.w64(at, self.mem.phys);
            self.mem.w32(at + 8, 0);
            fence(Ordering::SeqCst);
            self.mem.w32(at + 12, TRB_LINK << 10 | TRB_TOGGLE_CYCLE | self.cycle);
            self.cycle ^= 1;
            self.enqueue = 0;
        }
        trb
    }

    /// Where the controller should go on from (for Set TR Dequeue Pointer), with the cycle bit.
    fn next(&self) -> u64 {
        self.mem.phys + (self.enqueue * 16) as u64 | self.cycle as u64
    }
}

#[derive(Clone, Copy)]
struct Event {
    param: u64,
    status: u32,
    control: u32,
}

/// The event ring: the controller produces, we consume.
struct Events {
    mem: Dma,
    table: Dma,
    dequeue: usize,
    cycle: u32,
}

impl Events {
    fn next(&mut self) -> Option<Event> {
        let at = self.dequeue * 16;
        let control = self.mem.r32(at + 12);
        if control & 1 != self.cycle {
            return None;
        }
        fence(Ordering::Acquire);
        let event = Event {
            param: self.mem.r32(at) as u64 | (self.mem.r32(at + 4) as u64) << 32,
            status: self.mem.r32(at + 8),
            control,
        };
        self.dequeue += 1;
        if self.dequeue == RING_TRBS {
            self.dequeue = 0;
            self.cycle ^= 1;
        }
        Some(event)
    }
}

/// A finished transfer TRB that nobody waits for in the event loop (yet).
#[derive(Clone, Copy)]
struct Done {
    trb: u64,
    code: u8,
    left: u32,
}

// ---- devices ----

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum HidKind {
    Keyboard,
    Mouse,
}

/// A keyboard or mouse interface: one interrupt IN endpoint, one report queued at a time.
struct Hid {
    kind: HidKind,
    dci: u8,
    ring: Ring,
    buf: Dma,
    len: u16,
    prev: [u8; 8],
    /// The key that repeats while held, and the tick of its next repeat.
    repeat: Option<(u16, u64)>,
    stopped: bool,
}

/// A USB disk: bulk-only transport, LUN 0.
struct Msc {
    in_dci: u8,
    out_dci: u8,
    in_addr: u8,
    out_addr: u8,
    in_ring: Ring,
    out_ring: Ring,
    bounce: Dma,
    tag: u32,
    sectors: u64,
    model: String,
}

struct Device {
    id: u32,
    slot: u8,
    port: u8,
    speed: u8,
    ep0: Ring,
    input: Dma,
    _output: Dma,
    product: String,
    /// Interfaces this driver does not use, by class name.
    others: Vec<&'static str>,
    hid: Vec<Hid>,
    disk: Option<Msc>,
    gone: bool,
    broken: Option<String>,
}

struct Controller {
    name: String,
    cap: u64,
    op: u64,
    rt: u64,
    db: u64,
    below_4g: bool,
    csz: usize,
    max_slots: u8,
    ports: u8,
    usb3: Vec<bool>,
    dcbaa: Dma,
    _scratch: Vec<Dma>,
    cmd: Ring,
    events: Events,
    /// Data of control transfers.
    buf: Dma,
    devices: Vec<Device>,
    /// Ports where setting a device up failed, and why.
    problems: Vec<(u8, String)>,
    done: Vec<Done>,
    cmd_done: Option<(u64, u8, u8)>,
}

fn speed_name(speed: u8) -> &'static str {
    match speed {
        1 => "12 Mb/s",
        2 => "1.5 Mb/s",
        3 => "480 Mb/s",
        4 => "5 Gb/s",
        5 => "10 Gb/s",
        _ => "? Mb/s",
    }
}

fn class_name(class: u8) -> &'static str {
    match class {
        1 => "audio",
        2 | 10 => "network or modem",
        3 => "input (not a boot keyboard or mouse)",
        6 => "camera (still image)",
        7 => "printer",
        8 => "storage (not bulk-only SCSI)",
        9 => "hub (not supported yet: devices behind it are not used)",
        0x0B => "smart card",
        0x0E => "video",
        0xE0 => "wireless (Bluetooth)",
        _ => "other",
    }
}

impl Controller {
    fn port_reg(&self, port: u8) -> u64 {
        self.op + OP_PORTS + (port as u64 - 1) * 0x10
    }

    fn doorbell(&self, slot: u8, target: u32) {
        fence(Ordering::SeqCst);
        wr(self.db + slot as u64 * 4, target);
    }

    /// Reads every waiting event: keyboard and mouse reports are handled here, port changes
    /// noted for `service`, and the rest kept for whoever waits for them.
    fn process(&mut self) {
        let mut any = false;
        while let Some(event) = self.events.next() {
            any = true;
            let code = (event.status >> 24) as u8;
            match (event.control >> 10) & 0x3F {
                TRB_TRANSFER_EVENT => {
                    let slot = (event.control >> 24) as u8;
                    let dci = ((event.control >> 16) & 0x1F) as u8;
                    let left = event.status & 0xFF_FFFF;
                    if !self.input_report(slot, dci, code, left) {
                        if self.done.len() == self.done.capacity() {
                            self.done.remove(0);
                        }
                        self.done.push(Done { trb: event.param, code, left });
                    }
                }
                TRB_COMMAND_EVENT => self.cmd_done = Some((event.param, code, (event.control >> 24) as u8)),
                TRB_PORT_EVENT => {
                    let port = (event.param >> 24) as u8;
                    if port >= 1 && port <= self.ports {
                        let reg = self.port_reg(port);
                        let status = rd(reg);
                        wr(reg, status & PORT_KEEP | status & PORT_CHANGES);
                        if status & PORT_CONNECTED == 0 {
                            for d in self.devices.iter_mut().filter(|d| d.port == port) {
                                d.gone = true;
                            }
                        }
                        RESCAN.store(true, Ordering::Release);
                    }
                }
                _ => {}
            }
        }
        if any {
            let at = self.events.mem.phys + (self.events.dequeue * 16) as u64;
            wr64(self.rt + IR0_ERDP, at | ERDP_BUSY);
        }
    }

    /// A report from a keyboard or mouse endpoint (false if `slot`/`dci` is not one).
    fn input_report(&mut self, slot: u8, dci: u8, code: u8, left: u32) -> bool {
        let db = self.db;
        let Some(device) = self.devices.iter_mut().find(|d| d.slot == slot && !d.gone) else { return false };
        let Some(hid) = device.hid.iter_mut().find(|h| h.dci == dci) else { return false };
        if code != CC_SUCCESS && code != CC_SHORT {
            hid.stopped = true;
            return true;
        }
        let got = (hid.len as u32).saturating_sub(left) as usize;
        let mut report = [0u8; 8];
        let n = got.min(8);
        report[..n].copy_from_slice(&hid.buf.bytes(n)[..n]);
        match hid.kind {
            HidKind::Keyboard if n >= 3 => {
                let now = pit::ticks();
                let mut repeat = hid.repeat;
                key_scancodes(&hid.prev, &report, &mut |code, make| {
                    send_key(code, make);
                    match (make, repeat) {
                        (true, _) if !is_modifier(code) => repeat = Some((code, now + REPEAT_DELAY)),
                        (false, Some((held, _))) if held == code => repeat = None,
                        _ => {}
                    }
                });
                hid.repeat = repeat;
                if report[2] != 1 {
                    hid.prev = report;
                }
            }
            HidKind::Mouse if n >= 3 => mouse::usb_packet(mouse_packet(&report[..n]), n >= 4),
            _ => {}
        }
        hid.ring.push(hid.buf.phys, hid.len as u32, TRB_NORMAL << 10 | TRB_IOC | TRB_ISP);
        fence(Ordering::SeqCst);
        wr(db + slot as u64 * 4, dci as u32);
        true
    }

    /// Repeats held keys.
    fn repeat_keys(&mut self, now: u64) {
        for hid in self.devices.iter_mut().filter(|d| !d.gone).flat_map(|d| d.hid.iter_mut()) {
            if let Some((code, at)) = hid.repeat {
                if now >= at {
                    send_key(code, true);
                    hid.repeat = Some((code, now + REPEAT_EVERY));
                }
            }
        }
    }

    /// Processes events until `found` says the one waited for came, for up to `ms` ms.
    fn wait_for(&mut self, ms: u64, mut found: impl FnMut(&mut Self) -> bool) -> bool {
        for _ in 0..ms * 10 {
            self.process();
            if found(self) {
                return true;
            }
            pit::delay_us(100);
        }
        self.process();
        found(self)
    }

    /// Runs a command; returns the slot id of its completion event.
    fn command(&mut self, param: u64, control: u32) -> Result<u8> {
        self.cmd_done = None;
        let trb = self.cmd.push(param, 0, control);
        self.doorbell(0, 0);
        let mut result = None;
        let finished = self.wait_for(2000, |c| match c.cmd_done {
            Some((at, code, slot)) if at == trb => {
                result = Some((code, slot));
                true
            }
            _ => false,
        });
        match result {
            Some((CC_SUCCESS, slot)) => Ok(slot),
            Some((code, _)) => Err(Fail::Code(code)),
            None if !finished => Err(Fail::Timeout),
            None => Err(Fail::Timeout),
        }
    }

    /// Waits for the transfer TRB `trb` (or an error on `also`, a TRB before it in the same TD).
    fn wait_transfer(&mut self, trb: u64, also: Option<u64>, ms: u64) -> Result<u32> {
        let mut got = None;
        self.wait_for(ms, |c| {
            for d in &c.done {
                let failed = d.code != CC_SUCCESS && d.code != CC_SHORT;
                if d.trb == trb || (Some(d.trb) == also && failed) {
                    got = Some(*d);
                    return true;
                }
            }
            false
        });
        match got {
            Some(d) if d.code == CC_SUCCESS || d.code == CC_SHORT => Ok(d.left),
            Some(d) => Err(Fail::Code(d.code)),
            None => Err(Fail::Timeout),
        }
    }

    /// After a stall: the endpoint is reset and goes on from the next TRB we queue.
    fn recover(&mut self, dev: usize, dci: u8) -> Result<()> {
        let slot = self.devices[dev].slot;
        self.command(0, TRB_RESET_ENDPOINT << 10 | (dci as u32) << 16 | (slot as u32) << 24)?;
        let device = &self.devices[dev];
        let next = if dci == 1 {
            device.ep0.next()
        } else {
            let disk = device.disk.as_ref().ok_or(Fail::Bad("no such endpoint"))?;
            if dci == disk.in_dci { disk.in_ring.next() } else { disk.out_ring.next() }
        };
        self.command(next, TRB_SET_DEQUEUE << 10 | (dci as u32) << 16 | (slot as u32) << 24)?;
        Ok(())
    }

    /// A control transfer on endpoint 0, the data in `self.buf`. Returns the bytes moved.
    fn control(&mut self, dev: usize, request_type: u8, request: u8, value: u16, index: u16, len: u16) -> Result<usize> {
        let len = len.min(PAGE as u16);
        let setup = request_type as u64
            | (request as u64) << 8
            | (value as u64) << 16
            | (index as u64) << 32
            | (len as u64) << 48;
        let into_host = request_type & 0x80 != 0;
        let kind = match (len, into_host) {
            (0, _) => 0,
            (_, true) => 3,
            (_, false) => 2,
        };
        self.done.clear();
        let buf = self.buf.phys;
        let device = &mut self.devices[dev];
        let slot = device.slot;
        device.ep0.push(setup, 8, TRB_SETUP << 10 | TRB_IDT | kind << 16);
        let data = (len > 0).then(|| {
            let dir = if into_host { TRB_DIR_IN } else { 0 };
            device.ep0.push(buf, len as u32, TRB_DATA << 10 | TRB_ISP | dir)
        });
        let status_dir = if len > 0 && into_host { 0 } else { TRB_DIR_IN };
        let status = device.ep0.push(0, 0, TRB_STATUS << 10 | TRB_IOC | status_dir);
        self.doorbell(slot, 1);
        match self.wait_transfer(status, data, 1000) {
            Ok(_) => {
                let short = data.and_then(|t| self.done.iter().find(|d| d.trb == t)).map_or(0, |d| d.left);
                Ok(len as usize - (short as usize).min(len as usize))
            }
            Err(Fail::Code(CC_STALL)) => {
                self.recover(dev, 1)?;
                Err(Fail::Code(CC_STALL))
            }
            Err(e) => Err(e),
        }
    }

    fn descriptor(&mut self, dev: usize, kind: u8, index: u8, lang: u16, len: u16) -> Result<usize> {
        self.control(dev, 0x80, 6, (kind as u16) << 8 | index as u16, lang, len)
    }

    /// A string descriptor in plain ASCII ('?' for anything else).
    fn string(&mut self, dev: usize, index: u8) -> Option<String> {
        if index == 0 {
            return None;
        }
        let n = self.descriptor(dev, 3, index, 0x0409, 255).ok()?;
        let b = self.buf.bytes(n);
        let len = (b.first().copied().unwrap_or(0) as usize).min(n);
        let text: String = b[2.min(len)..len]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .map(|u| if (0x20..0x7F).contains(&u) { u as u8 as char } else { '?' })
            .collect();
        let text = String::from(text.trim());
        (!text.is_empty()).then_some(text)
    }

    /// Writes an endpoint context into the input context.
    fn endpoint_context(&self, input: &Dma, dci: u8, kind: u32, max_packet: u32, burst: u32, interval: u32, ring: u64) {
        let at = self.csz * (1 + dci as usize);
        input.w32(at, interval << 16);
        input.w32(at + 4, 3 << 1 | kind << 3 | burst << 8 | max_packet << 16);
        input.w64(at + 8, ring | 1);
        let average = if kind == EP_CONTROL { 8 } else { max_packet };
        let esit = if kind == EP_INTERRUPT_IN { max_packet * (burst + 1) } else { 0 };
        input.w32(at + 16, average | esit << 16);
    }

    /// Sets up the device on `port`, if there is one.
    fn attach(&mut self, port: u8) -> Result<()> {
        let reg = self.port_reg(port);
        if rd(reg) & PORT_CONNECTED == 0 {
            return Ok(());
        }
        if !self.usb3[port as usize] {
            // USB 2 and 1: a port reset enables the port.
            wr(reg, rd(reg) & PORT_KEEP | PORT_RESET);
            wait_ms(500, || rd(reg) & PORT_RESET_CHANGE != 0);
            wr(reg, rd(reg) & PORT_KEEP | PORT_RESET_CHANGE);
            pit::delay_us(10_000);
        } else if !wait_ms(200, || rd(reg) & PORT_ENABLED != 0) {
            // USB 3 trains the link by itself; a warm reset if that did not work.
            wr(reg, rd(reg) & PORT_KEEP | PORT_WARM_RESET);
            wait_ms(500, || rd(reg) & PORT_WARM_RESET_CHANGE != 0);
            wr(reg, rd(reg) & PORT_KEEP | PORT_WARM_RESET_CHANGE | PORT_RESET_CHANGE);
            wait_ms(200, || rd(reg) & PORT_ENABLED != 0);
        }
        let status = rd(reg);
        if status & PORT_ENABLED == 0 {
            return Err(Fail::Bad("the port did not come up"));
        }
        let speed = ((status >> 10) & 0xF) as u8;
        let slot = self.command(0, TRB_ENABLE_SLOT << 10)?;
        if slot == 0 || slot > self.max_slots {
            return Err(Fail::Bad("no device slot"));
        }
        let result = self.set_up(port, slot, speed);
        if result.is_err() {
            if let Some(i) = self.devices.iter().position(|d| d.slot == slot) {
                self.devices.remove(i);
            }
            let _ = self.command(0, TRB_DISABLE_SLOT << 10 | (slot as u32) << 24);
            self.dcbaa.w64(slot as usize * 8, 0);
        }
        result
    }

    fn set_up(&mut self, port: u8, slot: u8, speed: u8) -> Result<()> {
        let b4g = self.below_4g;
        let output = Dma::page(b4g)?;
        let input = Dma::page(b4g)?;
        let ep0 = Ring::new(b4g)?;
        self.dcbaa.w64(slot as usize * 8, output.phys);
        let max_packet: u32 = match speed {
            2 => 8,
            4 | 5 => 512,
            _ => 64,
        };
        // Address the device: slot context and endpoint 0.
        input.w32(4, 0b11);
        input.w32(self.csz, (speed as u32) << 20 | 1 << 27);
        input.w32(self.csz + 4, (port as u32) << 16);
        self.endpoint_context(&input, 1, EP_CONTROL, max_packet, 0, 0, ep0.mem.phys);
        self.devices.push(Device {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            slot,
            port,
            speed,
            ep0,
            input,
            _output: output,
            product: String::new(),
            others: Vec::new(),
            hid: Vec::new(),
            disk: None,
            gone: false,
            broken: None,
        });
        let dev = self.devices.len() - 1;
        let input_phys = self.devices[dev].input.phys;
        self.command(input_phys, TRB_ADDRESS_DEVICE << 10 | (slot as u32) << 24)?;
        pit::delay_us(2000);

        // The real packet size of endpoint 0 (full-speed devices have 8 to 64).
        self.descriptor(dev, 1, 0, 0, 8)?;
        let b = self.buf.bytes(8);
        let real = if speed >= 4 { 1u32 << b[7].min(9) } else { b[7] as u32 };
        if real != max_packet && real >= 8 {
            let input = &self.devices[dev].input;
            input.w32(0, 0);
            input.w32(4, 0b10);
            let at = self.csz * 2 + 4;
            input.w32(at, input.r32(at) & 0xFFFF | real << 16);
            self.command(input_phys, TRB_EVALUATE_CONTEXT << 10 | (slot as u32) << 24)?;
        }
        let n = self.descriptor(dev, 1, 0, 0, 18)?;
        if n < 18 {
            return Err(Fail::Bad("short device descriptor"));
        }
        let d = self.buf.bytes(18);
        let (vendor, product_id, i_product, device_class) =
            (u16::from_le_bytes([d[8], d[9]]), u16::from_le_bytes([d[10], d[11]]), d[15], d[4]);
        let product =
            self.string(dev, i_product).unwrap_or_else(|| alloc::format!("device {vendor:04x}:{product_id:04x}"));
        self.devices[dev].product = product;

        // The first configuration, all of it (at most a page).
        self.descriptor(dev, 2, 0, 0, 9)?;
        let total = u16::from_le_bytes([self.buf.bytes(4)[2], self.buf.bytes(4)[3]]).max(9);
        let n = self.descriptor(dev, 2, 0, 0, total)?;
        let config: Vec<u8> = self.buf.bytes(n).to_vec();
        let configuration = config.get(5).copied().unwrap_or(1);
        if device_class == 9 {
            self.devices[dev].others.push(class_name(9));
            return Ok(());
        }

        // Interfaces (alternate setting 0) and their endpoints.
        struct Iface {
            number: u8,
            class: u8,
            sub: u8,
            proto: u8,
            eps: Vec<(u8, u8, u16, u8, u8)>, // address, attributes, max packet, interval, burst
        }
        let mut ifaces: Vec<Iface> = Vec::new();
        let mut current_alt = 0;
        let mut at = 0;
        while at + 2 <= config.len() {
            let len = config[at] as usize;
            if len < 2 || at + len > config.len() {
                break;
            }
            let desc = &config[at..at + len];
            match desc[1] {
                4 if len >= 9 => {
                    current_alt = desc[3];
                    if current_alt == 0 {
                        ifaces.push(Iface { number: desc[2], class: desc[5], sub: desc[6], proto: desc[7], eps: Vec::new() });
                    }
                }
                5 if len >= 7 && current_alt == 0 => {
                    if let Some(i) = ifaces.last_mut() {
                        i.eps.push((desc[2], desc[3], u16::from_le_bytes([desc[4], desc[5]]), desc[6], 0));
                    }
                }
                0x30 if len >= 6 && current_alt == 0 => {
                    if let Some(e) = ifaces.last_mut().and_then(|i| i.eps.last_mut()) {
                        e.4 = desc[2];
                    }
                }
                _ => {}
            }
            at += len;
        }

        // Pick what this driver uses and describe the endpoints to the controller.
        let mut input_add = 1u32;
        let mut max_dci = 1u8;
        let mut hids = Vec::new();
        let mut disk = None;
        let mut hid_interfaces = Vec::new();
        for iface in &ifaces {
            let dci_of = |address: u8| (address & 0xF) * 2 + (address >> 7);
            match (iface.class, iface.sub, iface.proto) {
                (3, 1, proto @ (1 | 2)) => {
                    let Some(&(address, _, mps, interval, burst)) =
                        iface.eps.iter().find(|e| e.0 & 0x80 != 0 && e.1 & 3 == 3)
                    else {
                        continue;
                    };
                    let dci = dci_of(address);
                    let ring = Ring::new(b4g)?;
                    let mps = (mps & 0x7FF) as u32;
                    let burst = if speed >= 4 { burst as u32 } else { (mps >> 11) & 3 };
                    let interval = match speed {
                        1 | 2 => (31 - (interval.max(1) as u32 * 8).leading_zeros()).clamp(3, 10),
                        _ => (interval.clamp(1, 16) - 1) as u32,
                    };
                    self.endpoint_context(&self.devices[dev].input, dci, EP_INTERRUPT_IN, mps, burst, interval, ring.mem.phys);
                    input_add |= 1 << dci;
                    max_dci = max_dci.max(dci);
                    let kind = if proto == 1 { HidKind::Keyboard } else { HidKind::Mouse };
                    hids.push(Hid {
                        kind,
                        dci,
                        ring,
                        buf: Dma::new(64, 64, b4g)?,
                        len: mps.clamp(1, 64) as u16,
                        prev: [0; 8],
                        repeat: None,
                        stopped: false,
                    });
                    hid_interfaces.push(iface.number);
                }
                (8, _, 0x50) if disk.is_none() => {
                    let bulk_in = iface.eps.iter().find(|e| e.0 & 0x80 != 0 && e.1 & 3 == 2);
                    let bulk_out = iface.eps.iter().find(|e| e.0 & 0x80 == 0 && e.1 & 3 == 2);
                    let (Some(&bin), Some(&bout)) = (bulk_in, bulk_out) else { continue };
                    let in_ring = Ring::new(b4g)?;
                    let out_ring = Ring::new(b4g)?;
                    let (in_dci, out_dci) = (dci_of(bin.0), dci_of(bout.0));
                    let input = &self.devices[dev].input;
                    let burst = |b: u8| if speed >= 4 { b as u32 } else { 0 };
                    self.endpoint_context(input, in_dci, EP_BULK_IN, (bin.2 & 0x7FF) as u32, burst(bin.4), 0, in_ring.mem.phys);
                    self.endpoint_context(input, out_dci, EP_BULK_OUT, (bout.2 & 0x7FF) as u32, burst(bout.4), 0, out_ring.mem.phys);
                    input_add |= 1 << in_dci | 1 << out_dci;
                    max_dci = max_dci.max(in_dci).max(out_dci);
                    disk = Some(Msc {
                        in_dci,
                        out_dci,
                        in_addr: bin.0,
                        out_addr: bout.0,
                        in_ring,
                        out_ring,
                        bounce: Dma::new(BOUNCE, BOUNCE, b4g)?,
                        tag: 1,
                        sectors: 0,
                        model: String::new(),
                    });
                }
                (class, _, _) => {
                    let name = class_name(class);
                    if !self.devices[dev].others.contains(&name) {
                        self.devices[dev].others.push(name);
                    }
                }
            }
        }
        if input_add != 1 {
            let input = &self.devices[dev].input;
            input.w32(0, 0);
            input.w32(4, input_add);
            input.w32(self.csz, (speed as u32) << 20 | (max_dci as u32) << 27);
            input.w32(self.csz + 4, (port as u32) << 16);
            self.command(input_phys, TRB_CONFIGURE_ENDPOINT << 10 | (slot as u32) << 24)?;
        }
        self.control(dev, 0x00, 9, configuration as u16, 0, 0)?;

        for (hid, interface) in hids.iter().zip(&hid_interfaces) {
            // Boot protocol, and reports only when something changes (some devices refuse
            // these; they then send boot reports anyway).
            let _ = self.control(dev, 0x21, 0x0B, 0, *interface as u16, 0);
            let _ = self.control(dev, 0x21, 0x0A, 0, *interface as u16, 0);
            let _ = hid;
        }
        let db = self.db;
        for hid in &mut hids {
            hid.ring.push(hid.buf.phys, hid.len as u32, TRB_NORMAL << 10 | TRB_IOC | TRB_ISP);
            fence(Ordering::SeqCst);
            wr(db + slot as u64 * 4, hid.dci as u32);
        }
        self.devices[dev].hid = hids;
        if disk.is_some() {
            self.devices[dev].disk = disk;
            if let Err(e) = self.start_disk(dev) {
                self.devices[dev].disk = None;
                self.devices[dev].broken = Some(alloc::format!("disk: {}", e.text()));
            }
        }
        Ok(())
    }

    // ---- disks ----

    /// One bulk transfer of `len` bytes through the disk's buffer. Returns the bytes moved.
    fn bulk(&mut self, dev: usize, into_host: bool, len: usize) -> Result<usize> {
        self.done.clear();
        let device = &mut self.devices[dev];
        let slot = device.slot;
        let disk = device.disk.as_mut().ok_or(Fail::Bad("not a disk"))?;
        let (ring, dci) = if into_host { (&mut disk.in_ring, disk.in_dci) } else { (&mut disk.out_ring, disk.out_dci) };
        let trb = ring.push(disk.bounce.phys, len as u32, TRB_NORMAL << 10 | TRB_IOC | TRB_ISP);
        self.doorbell(slot, dci as u32);
        match self.wait_transfer(trb, None, 10_000) {
            Ok(left) => Ok(len - (left as usize).min(len)),
            Err(Fail::Code(CC_STALL)) => {
                // Clear the halt in the controller and in the device.
                self.recover(dev, dci)?;
                let disk = self.devices[dev].disk.as_ref().ok_or(Fail::Bad("not a disk"))?;
                let address = if into_host { disk.in_addr } else { disk.out_addr };
                self.control(dev, 0x02, 1, 0, address as u16, 0)?;
                Err(Fail::Code(CC_STALL))
            }
            Err(e) => Err(e),
        }
    }

    /// A SCSI command through bulk-only transport. `data` is copied out (`into_host`) or in.
    fn scsi(&mut self, dev: usize, cdb: &[u8], into_host: bool, data: &mut [u8]) -> Result<usize> {
        let disk = self.devices[dev].disk.as_mut().ok_or(Fail::Bad("not a disk"))?;
        let tag = disk.tag;
        disk.tag = disk.tag.wrapping_add(1);
        let len = data.len();
        let cbw = disk.bounce.bytes_mut(31);
        cbw.fill(0);
        cbw[0..4].copy_from_slice(b"USBC");
        cbw[4..8].copy_from_slice(&tag.to_le_bytes());
        cbw[8..12].copy_from_slice(&(len as u32).to_le_bytes());
        cbw[12] = if into_host { 0x80 } else { 0 };
        cbw[14] = cdb.len() as u8;
        cbw[15..15 + cdb.len()].copy_from_slice(cdb);
        self.bulk(dev, false, 31)?;
        let mut moved = 0;
        if len > 0 {
            if !into_host {
                let disk = self.devices[dev].disk.as_mut().ok_or(Fail::Bad("not a disk"))?;
                disk.bounce.bytes_mut(len).copy_from_slice(data);
            }
            match self.bulk(dev, into_host, len) {
                Ok(n) => moved = n,
                Err(Fail::Code(CC_STALL)) => {}
                Err(e) => return Err(e),
            }
            if into_host {
                let disk = self.devices[dev].disk.as_ref().ok_or(Fail::Bad("not a disk"))?;
                data[..moved].copy_from_slice(&disk.bounce.bytes(moved)[..moved]);
            }
        }
        // The status; a stall here is cleared and the status read once more.
        let n = match self.bulk(dev, true, 13) {
            Err(Fail::Code(CC_STALL)) => self.bulk(dev, true, 13)?,
            other => other?,
        };
        let disk = self.devices[dev].disk.as_ref().ok_or(Fail::Bad("not a disk"))?;
        let csw = disk.bounce.bytes(13);
        if n < 13 || &csw[0..4] != b"USBS" || csw[4..8] != tag.to_le_bytes() {
            return Err(Fail::Bad("the disk's answer made no sense"));
        }
        match csw[12] {
            0 => Ok(moved),
            1 => Err(Fail::Bad("the disk reported an error")),
            _ => Err(Fail::Bad("the disk lost track of the command")),
        }
    }

    /// INQUIRY, wait until ready, READ CAPACITY.
    fn start_disk(&mut self, dev: usize) -> Result<()> {
        let mut inquiry = [0u8; 36];
        self.scsi(dev, &[0x12, 0, 0, 0, 36, 0], true, &mut inquiry)?;
        if inquiry[0] & 0x1F != 0 {
            return Err(Fail::Bad("not a disk (a CD drive or other storage)"));
        }
        let text = |b: &[u8]| String::from(String::from_utf8_lossy(b).trim());
        let model = alloc::format!("{} {}", text(&inquiry[8..16]), text(&inquiry[16..32]));
        let mut ready = false;
        for _ in 0..20 {
            if self.scsi(dev, &[0; 6], false, &mut []).is_ok() {
                ready = true;
                break;
            }
            let mut sense = [0u8; 18];
            let _ = self.scsi(dev, &[0x03, 0, 0, 0, 18, 0], true, &mut sense);
            pit::delay_us(100_000);
        }
        if !ready {
            return Err(Fail::Bad("not ready (no medium?)"));
        }
        let mut cap = [0u8; 8];
        self.scsi(dev, &[0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0], true, &mut cap)?;
        let mut last = u32::from_be_bytes([cap[0], cap[1], cap[2], cap[3]]) as u64;
        let mut block = u32::from_be_bytes([cap[4], cap[5], cap[6], cap[7]]);
        if last == 0xFFFF_FFFF {
            let mut cap16 = [0u8; 32];
            self.scsi(dev, &[0x9E, 0x10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 32, 0, 0], true, &mut cap16)?;
            last = u64::from_be_bytes(cap16[0..8].try_into().unwrap());
            block = u32::from_be_bytes([cap16[8], cap16[9], cap16[10], cap16[11]]);
        }
        if block != SECTOR as u32 {
            return Err(Fail::Bad("blocks are not 512 bytes"));
        }
        let disk = self.devices[dev].disk.as_mut().ok_or(Fail::Bad("not a disk"))?;
        disk.sectors = last + 1;
        disk.model = model;
        Ok(())
    }

    /// Reads or writes sectors, at most 64 KiB per command.
    fn disk_io(&mut self, dev: usize, lba: u64, data: &mut [u8], write: bool) -> Result<()> {
        for (i, chunk) in data.chunks_mut(SECTORS_PER_COMMAND * SECTOR).enumerate() {
            let at = lba + (i * SECTORS_PER_COMMAND) as u64;
            let count = (chunk.len() / SECTOR) as u32;
            let op = if write { 0x2A } else { 0x28 };
            let mut cdb = [0u8; 16];
            let cdb: &[u8] = if at + count as u64 <= u32::MAX as u64 {
                cdb[0] = op;
                cdb[2..6].copy_from_slice(&(at as u32).to_be_bytes());
                cdb[7..9].copy_from_slice(&(count as u16).to_be_bytes());
                &cdb[..10]
            } else {
                cdb[0] = op + 0x60; // READ(16) / WRITE(16)
                cdb[2..10].copy_from_slice(&at.to_be_bytes());
                cdb[10..14].copy_from_slice(&count.to_be_bytes());
                &cdb[..]
            };
            let n = self.scsi(dev, cdb, !write, chunk)?;
            if n != chunk.len() {
                return Err(Fail::Bad("short transfer"));
            }
        }
        if write {
            // SYNCHRONIZE CACHE; disks without a cache may refuse it.
            let _ = self.scsi(dev, &[0x35, 0, 0, 0, 0, 0, 0, 0, 0, 0], false, &mut []);
        }
        Ok(())
    }
}

// ---- keyboard and mouse reports ----

/// HID keyboard usage (0x04-0x65) to PS/2 set 1: the make code, 0xE0xx for extended keys.
const KEYS: [u16; 0x66] = [
    0, 0, 0, 0, 0x1E, 0x30, 0x2E, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, // a-l
    0x32, 0x31, 0x18, 0x19, 0x10, 0x13, 0x1F, 0x14, 0x16, 0x2F, 0x11, 0x2D, 0x15, 0x2C, // m-z
    0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, // 1-0
    0x1C, 0x01, 0x0E, 0x0F, 0x39, 0x0C, 0x0D, 0x1A, 0x1B, 0x2B, 0x2B, 0x27, 0x28, 0x29, 0x33, 0x34,
    0x35, 0x3A, // Enter Esc Bksp Tab Space - = [ ] \ # ; ' ` , . / CapsLock
    0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x40, 0x41, 0x42, 0x43, 0x44, 0x57, 0x58, // F1-F12
    0, 0x46, 0, // PrintScreen (not sent), ScrollLock, Pause (not sent)
    0xE052, 0xE047, 0xE049, 0xE053, 0xE04F, 0xE051, // Insert Home PgUp Delete End PgDn
    0xE04D, 0xE04B, 0xE050, 0xE048, // Right Left Down Up
    0x45, 0xE035, 0x37, 0x4A, 0x4E, 0xE01C, // NumLock, keypad / * - + Enter
    0x4F, 0x50, 0x51, 0x4B, 0x4C, 0x4D, 0x47, 0x48, 0x49, 0x52, 0x53, // keypad 1-9 0 .
    0x56, 0xE05D, // non-US \, Menu
];

/// The modifier bits of a report: left Ctrl Shift Alt Win, right Ctrl Shift Alt Win.
const MODIFIERS: [u16; 8] = [0x1D, 0x2A, 0x38, 0xE05B, 0xE01D, 0x36, 0xE038, 0xE05C];

fn is_modifier(code: u16) -> bool {
    MODIFIERS.contains(&code)
}

fn send_key(code: u16, make: bool) {
    if code >> 8 == 0xE0 {
        keyboard::scancode_in(0xE0);
    }
    keyboard::scancode_in((code as u8 & 0x7F) | if make { 0 } else { 0x80 });
}

/// The keys that went down and up from boot keyboard report `prev` to `now` (modifier bits, a
/// reserved byte, six key codes), as PS/2 set 1 codes: `emit(code, make)`. A report full of
/// "too many keys" (code 1) changes nothing.
pub fn key_scancodes(prev: &[u8; 8], now: &[u8; 8], emit: &mut dyn FnMut(u16, bool)) {
    if now[2] == 1 {
        return;
    }
    for (bit, &code) in MODIFIERS.iter().enumerate() {
        let (was, is) = (prev[0] >> bit & 1, now[0] >> bit & 1);
        if was != is {
            emit(code, is == 1);
        }
    }
    let code_of = |usage: u8| KEYS.get(usage as usize).copied().unwrap_or(0);
    for &k in &prev[2..8] {
        if k >= 4 && !now[2..8].contains(&k) && code_of(k) != 0 {
            emit(code_of(k), false);
        }
    }
    for &k in &now[2..8] {
        if k >= 4 && !prev[2..8].contains(&k) && code_of(k) != 0 {
            emit(code_of(k), true);
        }
    }
}

/// A PS/2 packet (`[flags, dx, dy, wheel]`, as `mouse::Packet::parse` reads it) for a boot mouse
/// report: buttons, x, y (down is +), and on most mice a wheel byte (up is +).
pub fn mouse_packet(report: &[u8]) -> [u8; 4] {
    let byte = |i: usize| report.get(i).copied().unwrap_or(0) as i8 as i16;
    let buttons = report.first().copied().unwrap_or(0) & 7;
    let (dx, dy, wheel) = (byte(1), -byte(2), (-byte(3)).clamp(-8, 7));
    let mut flags = buttons | 0x08;
    if dx < 0 {
        flags |= 0x10;
    }
    if dy < 0 {
        flags |= 0x20;
    }
    [flags, dx as u8, dy as u8, wheel as u8 & 0x0F]
}

// ---- taking controllers ----

/// Takes one xHCI controller from the firmware and starts it. `None` if it cannot be used.
fn open(dev: &pci::Device) -> core::result::Result<Controller, String> {
    let Some(base) = dev.memory_bar(0) else { return Err(String::from("no registers")) };
    if base + 0x10000 > 1 << 32 {
        return Err(String::from("registers above 4 GiB"));
    }
    dev.enable();
    paging::set_uncached(base, 0x10000);
    let cap_length = rd(base) & 0xFF;
    let op = base + cap_length as u64;
    let hcs1 = rd(base + CAP_HCSPARAMS1);
    let hcs2 = rd(base + CAP_HCSPARAMS2);
    let hcc1 = rd(base + CAP_HCCPARAMS1);
    let rt = base + (rd(base + CAP_RTSOFF) & !0x1F) as u64;
    let db = base + (rd(base + CAP_DBOFF) & !0x3) as u64;
    let max_slots = (hcs1 & 0xFF) as u8;
    let ports = (hcs1 >> 24) as u8;
    let below_4g = hcc1 & 1 == 0;
    let csz = if hcc1 & (1 << 2) != 0 { 64 } else { 32 };

    // Extended capabilities: take the controller from the BIOS, and learn which ports are USB 3.
    let mut usb3 = alloc::vec![false; 256];
    let mut at = ((hcc1 >> 16) << 2) as u64;
    let mut steps = 0;
    while at != 0 && steps < 64 {
        let reg = base + at;
        let head = rd(reg);
        match head & 0xFF {
            1 => {
                wr(reg, head | 1 << 24);
                if !wait_ms(1000, || rd(reg) & (1 << 16) == 0) {
                    wr(reg, rd(reg) & !(1 << 16));
                }
                // No more SMIs from USB events; clear the ones pending.
                let control = rd(reg + 4);
                wr(reg + 4, control & ((7 << 1) | (0xFF << 5) | (7 << 17)) | 7 << 29);
            }
            2 => {
                let major = head >> 24;
                let range = rd(reg + 8);
                let (first, count) = ((range & 0xFF) as usize, ((range >> 8) & 0xFF) as usize);
                for p in first..(first + count).min(256) {
                    usb3[p] = major >= 3;
                }
            }
            _ => {}
        }
        let next = ((head >> 8) & 0xFF) as u64;
        at = if next == 0 { 0 } else { at + next * 4 };
        steps += 1;
    }
    // Intel chipsets with EHCI next to xHCI route ports to EHCI until told otherwise.
    if dev.vendor == 0x8086 {
        dev.write32(0xD8, dev.read32(0xDC));
        dev.write32(0xD0, dev.read32(0xD4));
    }

    // Stop and reset.
    let usbcmd = op + OP_USBCMD;
    let usbsts = op + OP_USBSTS;
    wr(usbcmd, rd(usbcmd) & !CMD_RUN);
    if !wait_ms(100, || rd(usbsts) & STS_HALTED != 0) {
        return Err(String::from("did not stop"));
    }
    wr(usbcmd, CMD_RESET);
    pit::delay_us(1000);
    if !wait_ms(1000, || rd(usbcmd) & CMD_RESET == 0 && rd(usbsts) & STS_NOT_READY == 0) {
        return Err(String::from("did not reset"));
    }
    if rd(op + OP_PAGESIZE) & 1 == 0 {
        return Err(String::from("no 4 KiB pages"));
    }

    let fail = |e: Fail| e.text();
    let dcbaa = Dma::page(below_4g).map_err(fail)?;
    let scratch_count = ((hcs2 >> 27) & 0x1F | ((hcs2 >> 21) & 0x1F) << 5) as usize;
    let mut scratch = Vec::new();
    if scratch_count > 0 {
        let array = Dma::page(below_4g).map_err(fail)?;
        for i in 0..scratch_count.min(PAGE / 8) {
            let page = Dma::page(below_4g).map_err(fail)?;
            array.w64(i * 8, page.phys);
            scratch.push(page);
        }
        dcbaa.w64(0, array.phys);
        scratch.push(array);
    }
    let cmd = Ring::new(below_4g).map_err(fail)?;
    let events = Events {
        mem: Dma::page(below_4g).map_err(fail)?,
        table: Dma::new(64, 64, below_4g).map_err(fail)?,
        dequeue: 0,
        cycle: 1,
    };
    events.table.w64(0, events.mem.phys);
    events.table.w32(8, RING_TRBS as u32);
    let buf = Dma::page(below_4g).map_err(fail)?;

    wr(op + OP_CONFIG, max_slots as u32);
    wr64(op + OP_DCBAAP, dcbaa.phys);
    wr64(op + OP_CRCR, cmd.mem.phys | 1);
    wr(rt + IR0_IMOD, 0);
    wr(rt + IR0_IMAN, 1); // clear a pending interrupt; interrupts stay off
    wr(rt + IR0_ERSTSZ, 1);
    wr64(rt + IR0_ERDP, events.mem.phys);
    wr64(rt + IR0_ERSTBA, events.table.phys);
    wr(usbcmd, CMD_RUN);
    if !wait_ms(100, || rd(usbsts) & STS_HALTED == 0) {
        return Err(String::from("did not start"));
    }

    let mut done = Vec::new();
    done.reserve_exact(32);
    let controller = Controller {
        name: dev.name(),
        cap: base,
        op,
        rt,
        db,
        below_4g,
        csz,
        max_slots,
        ports,
        usb3,
        dcbaa,
        _scratch: scratch,
        cmd,
        events,
        buf,
        devices: Vec::new(),
        problems: Vec::new(),
        done,
        cmd_done: None,
    };
    // Power every port; devices need a moment to show up after that and after the reset.
    for port in 1..=ports {
        let reg = controller.port_reg(port);
        let status = rd(reg);
        if status & PORT_POWER == 0 {
            wr(reg, status & PORT_KEEP | PORT_POWER);
        }
    }
    let _ = controller.cap;
    Ok(controller)
}

impl Controller {
    /// Sets up every connected device not set up yet, and drops the ones that are gone.
    fn scan_ports(&mut self) {
        for i in (0..self.devices.len()).rev() {
            let port = self.devices[i].port;
            if self.devices[i].gone || rd(self.port_reg(port)) & PORT_CONNECTED == 0 {
                let slot = self.devices[i].slot;
                self.devices.remove(i);
                let _ = self.command(0, TRB_DISABLE_SLOT << 10 | (slot as u32) << 24);
                self.dcbaa.w64(slot as usize * 8, 0);
            }
        }
        for port in 1..=self.ports {
            let reg = self.port_reg(port);
            let status = rd(reg);
            wr(reg, status & PORT_KEEP | status & PORT_CHANGES);
            if status & PORT_CONNECTED == 0 || self.devices.iter().any(|d| d.port == port) {
                if status & PORT_CONNECTED == 0 {
                    self.problems.retain(|p| p.0 != port);
                }
                continue;
            }
            self.problems.retain(|p| p.0 != port);
            if let Err(e) = self.attach(port) {
                self.problems.push((port, e.text()));
            }
        }
    }
}

// ---- the rest of the kernel ----

/// A USB disk for the file system: each transfer takes the USB lock.
pub struct UsbDisk {
    id: u32,
    sectors: u64,
    name: String,
    pub model: String,
}

impl UsbDisk {
    pub fn name(&self) -> &str {
        &self.name
    }

    fn io(&mut self, lba: u64, data: &mut [u8], write: bool) -> kfs::Result<()> {
        if data.len() % SECTOR != 0 || lba + (data.len() / SECTOR) as u64 > self.sectors {
            return Err(Error::Io);
        }
        let mut controllers = CONTROLLERS.lock();
        for c in controllers.iter_mut() {
            if let Some(dev) = c.devices.iter().position(|d| d.id == self.id && !d.gone && d.broken.is_none()) {
                return c.disk_io(dev, lba, data, write).map_err(|_| Error::Io);
            }
        }
        Err(Error::Io)
    }
}

impl BlockDevice for UsbDisk {
    fn sector_count(&self) -> u64 {
        self.sectors
    }

    fn read(&mut self, lba: u64, buf: &mut [u8]) -> kfs::Result<()> {
        self.io(lba, buf, false)
    }

    fn write(&mut self, lba: u64, buf: &[u8]) -> kfs::Result<()> {
        // `disk_io` copies through its own buffer; the slice is only read.
        let data = unsafe { core::slice::from_raw_parts_mut(buf.as_ptr() as *mut u8, buf.len()) };
        self.io(lba, data, true)
    }
}

/// `usb on` / `usb off` (`#` lines are comments).
pub fn parse_config(text: &str) -> Option<bool> {
    let mut result = None;
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let mut words = line.split_whitespace();
        match (words.next(), words.next(), words.next()) {
            (Some("usb"), Some("on"), None) => result = Some(true),
            (Some("usb"), Some("off"), None) => result = Some(false),
            _ => return None,
        }
    }
    result
}

pub fn is_enabled() -> bool {
    match fs::with(|fs| fs.read(CONFIG_PATH)) {
        Ok(data) => parse_config(&String::from_utf8_lossy(&data)).unwrap_or(true),
        Err(_) => true,
    }
}

/// `usb on` / `usb off`: saved, used from the next start (a controller cannot be given back).
pub fn set_enabled(on: bool) -> core::result::Result<(), String> {
    let text = if on { "usb on\n" } else { "usb off\n" };
    fs::with(|fs| fs.write(CONFIG_PATH, text.as_bytes())).map_err(|e| alloc::format!("{CONFIG_PATH}: {e}"))
}

/// At boot, after the disk is mounted: takes every xHCI controller (unless `usb off` or Shift
/// held), sets up what is plugged in, and moves the boot disk to a USB disk if it is one.
/// Returns a line for the boot screen.
pub fn init() -> String {
    let found = pci::find(0x0C, 0x03, Some(0x30));
    let line = if found.is_empty() {
        String::from("no xHCI controller")
    } else if crate::display::shift_at_boot() {
        String::from("left to the BIOS (Shift held)")
    } else if !is_enabled() {
        alloc::format!("left to the BIOS ({CONFIG_PATH} says 'usb off')")
    } else {
        start(&found)
    };
    *STATE.lock() = Some(line.clone());
    line
}

fn start(found: &[pci::Device]) -> String {
    let mut taken = Vec::new();
    let mut text = String::new();
    for dev in found {
        match open(dev) {
            Ok(c) => taken.push(c),
            Err(e) => {
                let _ = write!(text, "xHCI {}: {e}; ", dev.name());
            }
        }
    }
    if !taken.is_empty() {
        // Devices need up to 100 ms after power and reset before they show.
        pit::delay_us(150_000);
        for c in taken.iter_mut() {
            c.scan_ports();
        }
    }
    let mut disks = Vec::new();
    for c in &taken {
        let mut parts = Vec::new();
        for d in &c.devices {
            for h in &d.hid {
                parts.push(String::from(if h.kind == HidKind::Keyboard { "keyboard" } else { "mouse" }));
            }
            if let Some(m) = &d.disk {
                parts.push(alloc::format!("disk {} MiB", m.sectors / 2048));
                disks.push(UsbDisk {
                    id: d.id,
                    sectors: m.sectors,
                    name: alloc::format!("usb {} port {}", c.name, d.port),
                    model: m.model.clone(),
                });
            }
        }
        if !c.problems.is_empty() {
            parts.push(alloc::format!("{} not set up", c.problems.len()));
        }
        let _ = write!(text, "xHCI {}: {}; ", c.name, if parts.is_empty() { String::from("nothing plugged in") } else { parts.join(", ") });
    }
    let any = !taken.is_empty();
    *CONTROLLERS.lock() = taken;
    ACTIVE.store(any, Ordering::Release);
    let mut text = String::from(text.trim_end_matches("; "));
    if let Some(boot) = fs::adopt_usb(disks) {
        let _ = write!(text, "\n              boot disk is now {boot}");
    }
    text
}

/// From the timer IRQ: reads the event rings and repeats held keys. Never waits.
pub fn tick() {
    if !ACTIVE.load(Ordering::Relaxed) {
        return;
    }
    if let Some(mut controllers) = CONTROLLERS.try_lock() {
        let now = pit::ticks();
        for c in controllers.iter_mut() {
            c.process();
            c.repeat_keys(now);
        }
    }
}

/// From task context (when input is read): sets up devices plugged in since, drops those gone.
pub fn service() {
    if ACTIVE.load(Ordering::Relaxed) && RESCAN.swap(false, Ordering::AcqRel) {
        let mut controllers = CONTROLLERS.lock();
        for c in controllers.iter_mut() {
            c.process();
            c.scan_ports();
        }
    }
}

/// Whether USB controllers were taken from the firmware (its INT 13h no longer reaches USB disks).
pub fn taken() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// What `init` did, and every device: the `usb` command.
pub fn report() -> String {
    let mut out = String::new();
    let state = STATE.lock().clone().unwrap_or_else(|| String::from("not started"));
    let _ = writeln!(out, "USB: {}", state.lines().next().unwrap_or(""));
    service();
    let controllers = CONTROLLERS.lock();
    for c in controllers.iter() {
        let _ = writeln!(out, "xHCI {} ({} ports, {}-bit DMA)", c.name, c.ports, if c.below_4g { 32 } else { 64 });
        let mut lines: Vec<(u8, String)> = Vec::new();
        for d in c.devices.iter().filter(|d| !d.gone) {
            let mut what: Vec<String> = Vec::new();
            for h in &d.hid {
                let mut name = String::from(if h.kind == HidKind::Keyboard { "keyboard" } else { "mouse" });
                if h.stopped {
                    name.push_str(" (stopped)");
                }
                what.push(name);
            }
            if let Some(m) = &d.disk {
                what.push(alloc::format!("disk, {} MiB ({})", m.sectors / 2048, m.model));
            }
            if let Some(b) = &d.broken {
                what.push(b.clone());
            }
            what.extend(d.others.iter().map(|s| alloc::format!("{s}: not used")));
            if what.is_empty() {
                what.push(String::from("nothing this system uses"));
            }
            lines.push((d.port, alloc::format!("{}, {}: {}", d.product, speed_name(d.speed), what.join("; "))));
        }
        for (port, problem) in &c.problems {
            lines.push((*port, alloc::format!("could not be set up: {problem}")));
        }
        lines.sort();
        if lines.is_empty() {
            let _ = writeln!(out, "  nothing plugged in");
        }
        for (port, line) in lines {
            let _ = writeln!(out, "  port {port}: {line}");
        }
    }
    out
}

/// For the self-test: (devices set up, ports that failed), over all controllers.
pub fn counts() -> (usize, usize) {
    let controllers = CONTROLLERS.lock();
    let devices = controllers.iter().map(|c| c.devices.iter().filter(|d| !d.gone && d.broken.is_none()).count()).sum();
    let problems = controllers.iter().map(|c| c.problems.len()).sum();
    (devices, problems)
}

/// For the self-test: (keyboards, mice) set up.
pub fn input_devices() -> (usize, usize) {
    let controllers = CONTROLLERS.lock();
    let hids = || controllers.iter().flat_map(|c| c.devices.iter()).flat_map(|d| d.hid.iter());
    let keyboards = hids().filter(|h| h.kind == HidKind::Keyboard).count();
    (keyboards, hids().count() - keyboards)
}
