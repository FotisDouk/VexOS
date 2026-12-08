use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::thread;
use std::time::{Duration, Instant};

type Result<T = ()> = std::result::Result<T, String>;

const KERNEL_LOAD: u64 = 0x100000;
const SECTOR: usize = 512;
/// The whole disk image, which is also the size of the file system.
const IMAGE_SECTORS: usize = 64 * 1024 * 1024 / SECTOR;
const TEST_TIMEOUT: Duration = Duration::from_secs(30);

// The kernel's `qemu-test` feature reports through QEMU's isa-debug-exit device; QEMU then exits
// with status (code << 1) | 1. Keep in sync with kernel/src/qemu.rs.
const DEBUG_EXIT_DEVICE: &str = "isa-debug-exit,iobase=0xf4,iosize=0x04";
const EXIT_SUCCESS: i32 = (0x10 << 1) | 1;
const EXIT_FAILED: i32 = (0x11 << 1) | 1;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// `build/os.img`: the normal image, for QEMU and real hardware.
    Normal,
    /// `build/os-test.img`: built with the kernel's `qemu-test` feature, exits QEMU when done.
    Test,
}

fn main() -> ExitCode {
    let mut args: Vec<String> = env::args().skip(1).collect();
    let fresh = args.iter().any(|a| a == "--fresh");
    args.retain(|a| a != "--fresh");
    // `--size N` (MiB, or with a G suffix): grow build/os.img to N, keeping its files.
    let mut size_mib = None;
    if let Some(i) = args.iter().position(|a| a == "--size" || a.starts_with("--size=")) {
        let value = match args[i].strip_prefix("--size=") {
            Some(v) => v.to_string(),
            None if i + 1 < args.len() => args.remove(i + 1),
            None => String::new(),
        };
        args.remove(i);
        let parsed = match value.strip_suffix(['G', 'g']) {
            Some(g) => g.parse::<u64>().ok().map(|g| g * 1024),
            None => value.trim_end_matches(['M', 'm']).parse::<u64>().ok(),
        };
        match parsed {
            Some(n) if n >= 64 && n <= 2 * 1024 * 1024 => size_mib = Some(n),
            _ => {
                eprintln!("error: --size wants a size from 64 (MiB) to 2048G, e.g. --size 1G");
                return ExitCode::FAILURE;
            }
        }
    }
    let (cmd, rest) = match args.split_first() {
        Some((cmd, rest)) => (cmd.as_str(), rest),
        None => ("help", &[][..]),
    };
    let result = match cmd {
        "build" => build(Kind::Normal, fresh, size_mib).map(|_| ()),
        "run" => build(Kind::Normal, fresh, size_mib).and_then(|image| run(&image, rest)),
        "test" => host_tests().and_then(|_| build(Kind::Test, true, None)).and_then(|image| {
            let saved = saved_image(&image)?;
            test(&image, rest, "serial.log", "Boot test", true)?;
            test(&saved, rest, "serial-saved.log", "Boot test with saved settings", false)
        }),
        _ => {
            eprintln!("usage: cargo xtask <build | run [qemu args] | test [qemu args]> [--fresh] [--size N]");
            eprintln!("  --fresh: reformat build/os.img instead of keeping the files saved on it");
            eprintln!("  --size N: make build/os.img N MiB (or NG) big, keeping its files; it never shrinks");
            return ExitCode::FAILURE;
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

fn build_dir() -> PathBuf {
    root().join("build")
}

/// A cargo command with the variables of the outer `cargo xtask` invocation removed, so the
/// inner build uses the target directory's own toolchain and config.
fn cargo(dir: &Path) -> Command {
    let mut cargo = Command::new("cargo");
    cargo.current_dir(dir);
    for var in ["RUSTUP_TOOLCHAIN", "CARGO", "RUSTC", "RUSTDOC", "RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CARGO_TARGET_DIR"] {
        cargo.env_remove(var);
    }
    cargo
}

/// Unit tests of the crates that also build for the host.
fn host_tests() -> Result {
    for krate in HOST_TESTED {
        let mut cmd = cargo(&root().join(krate));
        cmd.args(["test", "--quiet"]);
        run_checked(&mut cmd, &format!("cargo test ({krate})"))?;
    }
    Ok(())
}

const HOST_TESTED: &[&str] = &["kfs", "vasm", "bmp", "gfx"];

fn build(kind: Kind, fresh: bool, size_mib: Option<u64>) -> Result<PathBuf> {
    let root = root();
    let out = build_dir();
    fs::create_dir_all(&out).map_err(|e| format!("creating {}: {e}", out.display()))?;

    // The kernel embeds the BIOS call trampoline, so assemble it first.
    let nasm = find_tool("NASM", "nasm", &nasm_fallbacks())?;
    let defines = [format!("-DIMAGE_SECTORS={IMAGE_SECTORS}")];
    assemble(&nasm, "bioscall", &defines)?;
    assemble(&nasm, "apstart", &defines)?;

    let kernel_dir = root.join("kernel");
    let mut cmd = cargo(&kernel_dir);
    cmd.args(["build", "--release"]);
    if kind == Kind::Test {
        cmd.args(["--features", "qemu-test"]);
    }
    run_checked(&mut cmd, "cargo build (kernel)")?;

    let elf_path = kernel_dir.join("target/x86_64-unknown-none/release/kernel");
    let elf = fs::read(&elf_path).map_err(|e| format!("reading {}: {e}", elf_path.display()))?;
    let kernel = elf_to_flat(&elf)?;

    let stage1 = assemble(&nasm, "stage1", &defines)?;
    let stage2 = assemble(&nasm, "stage2", &defines)?;
    if stage1.len() != SECTOR {
        return Err(format!("stage1 is {} bytes, expected exactly {SECTOR}", stage1.len()));
    }
    let boot = [stage1, stage2].concat();
    if boot.len() != kfs::BOOT_SECTORS as usize * SECTOR {
        return Err(format!(
            "stage1 + stage2 is {} bytes, but kfs reserves {} sectors for the boot area",
            boot.len(),
            kfs::BOOT_SECTORS
        ));
    }

    let image_path = out.join(match kind {
        Kind::Normal => "os.img",
        Kind::Test => "os-test.img",
    });
    let (mut disk, kept) = open_or_format(&image_path, fresh)?;
    if let Some(mib) = size_mib {
        let sectors = (mib * 1024 * 1024 / SECTOR as u64) as usize;
        if sectors * SECTOR > disk.device().data.len() {
            disk.device().data.resize(sectors * SECTOR, 0);
            disk.grow(u64::MAX).map_err(fs_err("growing the file system"))?;
        }
    }
    install(&mut disk, &boot, &kernel)?;
    let image = disk.into_device().data;
    fs::write(&image_path, &image).map_err(|e| format!("writing {}: {e}", image_path.display()))?;
    println!(
        "Built {} ({} KiB kernel, {} MiB disk, {})",
        image_path.display(),
        kernel.len() / 1024,
        image.len() / (1024 * 1024),
        if kept { "files on it kept" } else { "freshly formatted" }
    );
    Ok(image_path)
}

type Disk = kfs::Fs<kfs::MemDisk>;

/// Opens an existing image so the files saved on it survive the rebuild, or formats a new one.
fn open_or_format(path: &Path, fresh: bool) -> Result<(Disk, bool)> {
    if !fresh {
        if let Ok(data) = fs::read(path) {
            // Any size from the standard one up: an image grown with --size or 'df -g' keeps its
            // files too.
            if data.len() >= IMAGE_SECTORS * SECTOR && data.len() % SECTOR == 0 {
                if let Ok(disk) = kfs::Fs::mount(kfs::MemDisk { data }) {
                    return Ok((disk, true));
                }
            }
            println!("{} has no usable file system; formatting it", path.display());
        }
    }
    let disk = kfs::Fs::format(kfs::MemDisk::new(IMAGE_SECTORS)).map_err(fs_err("formatting"))?;
    Ok((disk, false))
}

fn fs_err(what: &str) -> impl Fn(kfs::Error) -> String + '_ {
    move |e| format!("{what}: {e}")
}

/// Writes the bootloader and kernel, and copies files from `disk/` that are not on the image yet.
fn install(disk: &mut Disk, boot: &[u8], kernel: &[u8]) -> Result {
    for dir in ["/system", "/programs"] {
        match disk.mkdir(dir) {
            Ok(()) | Err(kfs::Error::AlreadyExists) => {}
            Err(e) => return Err(format!("creating {dir}: {e}")),
        }
    }
    disk.write(kfs::BOOT_PATH, boot).map_err(fs_err("writing the bootloader"))?;
    disk.write(kfs::KERNEL_PATH, kernel).map_err(fs_err("writing the kernel"))?;
    copy_tree(disk, &root().join("disk"), "/")
}

fn copy_tree(disk: &mut Disk, dir: &Path, dest: &str) -> Result {
    let Ok(entries) = fs::read_dir(dir) else { return Ok(()) };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = kfs::resolve(dest, &name);
        if entry.path().is_dir() {
            match disk.mkdir(&path) {
                Ok(()) | Err(kfs::Error::AlreadyExists) => {}
                Err(e) => return Err(format!("creating {path}: {e}")),
            }
            copy_tree(disk, &entry.path(), &path)?;
        } else if disk.stat(&path).is_err() {
            let data = fs::read(entry.path()).map_err(|e| format!("reading {}: {e}", entry.path().display()))?;
            disk.write(&path, &data).map_err(fs_err(&path))?;
            // Example programs also get a ready-made executable next to the source.
            if let Some(stem) = path.strip_suffix(".asm") {
                let vex_path = format!("{stem}.vex");
                let source = String::from_utf8_lossy(&data);
                let program = vasm::assemble(&source, vasm::PROGRAM_BASE)
                    .map_err(|e| format!("{}: {e}", entry.path().display()))?;
                disk.write(&vex_path, &vasm::to_vex(&program)).map_err(fs_err(&vex_path))?;
            }
        }
    }
    Ok(())
}

/// Settings a user may have saved, laid out like `disk/`: a theme other than the default (amber,
/// whose taskbar is as black as the desktop, with a wallpaper), a display mode, moved icons, a clock
/// offset and a file of their own on the desktop. The second test boot runs with them, because
/// the boot reads them and they once stopped every boot (only fresh images were tested).
const SAVED_DIR: &str = "xtask/saved";

/// `build/os-test-saved.img`: the fresh test image with `SAVED_DIR` written over it.
fn saved_image(image: &Path) -> Result<PathBuf> {
    let data = fs::read(image).map_err(|e| format!("reading {}: {e}", image.display()))?;
    let mut disk = kfs::Fs::mount(kfs::MemDisk { data }).map_err(fs_err("mounting the test image"))?;
    let mut written = Vec::new();
    overlay(&mut disk, &root().join(SAVED_DIR), "/", &mut written)?;
    let path = build_dir().join("os-test-saved.img");
    // 32 MiB more disk than file system, for the boot test's 'df -g'.
    let mut data = disk.into_device().data;
    data.resize(data.len() + 32 * 1024 * 1024, 0);
    fs::write(&path, &data).map_err(|e| format!("writing {}: {e}", path.display()))?;
    println!("Built {} (the test image plus {})", path.display(), written.join(", "));
    Ok(path)
}

/// Writes every file under `dir` to `dest` on the disk, replacing what is there. They are text
/// files, which the system writes with LF line ends (a Windows checkout may have made them CRLF).
fn overlay(disk: &mut Disk, dir: &Path, dest: &str, written: &mut Vec<String>) -> Result {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(|e| format!("reading {}: {e}", dir.display()))?
        .flatten()
        .collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = kfs::resolve(dest, &entry.file_name().to_string_lossy());
        if entry.path().is_dir() {
            match disk.mkdir(&path) {
                Ok(()) | Err(kfs::Error::AlreadyExists) => {}
                Err(e) => return Err(format!("creating {path}: {e}")),
            }
            overlay(disk, &entry.path(), &path, written)?;
        } else {
            let mut data = fs::read(entry.path()).map_err(|e| format!("reading {}: {e}", entry.path().display()))?;
            data.retain(|&b| b != b'\r');
            disk.write(&path, &data).map_err(fs_err(&path))?;
            written.push(path);
        }
    }
    Ok(())
}

fn assemble(nasm: &Path, name: &str, defines: &[String]) -> Result<Vec<u8>> {
    let src_dir = root().join("Bootloader");
    let output = build_dir().join(format!("{name}.bin"));
    let mut cmd = Command::new(nasm);
    cmd.args(["-f", "bin"])
        .arg(format!("-I{}/", src_dir.display()))
        .args(defines)
        .arg(src_dir.join(format!("{name}.asm")))
        .arg("-o")
        .arg(&output);
    run_checked(&mut cmd, &format!("nasm ({name})"))?;
    fs::read(&output).map_err(|e| format!("reading {}: {e}", output.display()))
}

fn elf_to_flat(elf: &[u8]) -> Result<Vec<u8>> {
    let u16_at = |off: usize| elf.get(off..off + 2).map(|b| u16::from_le_bytes(b.try_into().unwrap()));
    let u32_at = |off: usize| elf.get(off..off + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
    let u64_at = |off: usize| elf.get(off..off + 8).map(|b| u64::from_le_bytes(b.try_into().unwrap()));
    let bad = || "kernel is not a valid x86_64 ELF file".to_string();

    if elf.get(..4) != Some(b"\x7FELF") || elf.get(4) != Some(&2) || elf.get(5) != Some(&1) {
        return Err(bad());
    }
    if u16_at(18) != Some(0x3E) {
        return Err(bad());
    }
    if u16_at(16) != Some(2) {
        return Err("kernel must be a static, non-PIE executable (ET_EXEC); check kernel/.cargo/config.toml".into());
    }
    let entry = u64_at(24).ok_or_else(bad)?;
    if entry != KERNEL_LOAD {
        return Err(format!("kernel entry is {entry:#x}, expected {KERNEL_LOAD:#x}; check kernel/linker.ld"));
    }

    let phoff = u64_at(32).ok_or_else(bad)? as usize;
    let phentsize = u16_at(54).ok_or_else(bad)? as usize;
    let phnum = u16_at(56).ok_or_else(bad)? as usize;

    let mut segments = Vec::new();
    for i in 0..phnum {
        let ph = phoff + i * phentsize;
        if u32_at(ph).ok_or_else(bad)? != 1 {
            continue;
        }
        let offset = u64_at(ph + 8).ok_or_else(bad)? as usize;
        let paddr = u64_at(ph + 24).ok_or_else(bad)?;
        let filesz = u64_at(ph + 32).ok_or_else(bad)? as usize;
        if filesz > 0 {
            segments.push((paddr, offset, filesz));
        }
    }

    let base = segments.iter().map(|s| s.0).min().ok_or("kernel has no loadable segments")?;
    if base != KERNEL_LOAD {
        return Err(format!("kernel is linked at {base:#x}, expected {KERNEL_LOAD:#x}"));
    }
    let end = segments.iter().map(|&(paddr, _, size)| paddr + size as u64).max().unwrap();

    let mut flat = vec![0u8; (end - base) as usize];
    for (paddr, offset, size) in segments {
        let src = elf.get(offset..offset + size).ok_or_else(bad)?;
        let dst = (paddr - base) as usize;
        flat[dst..dst + size].copy_from_slice(src);
    }
    Ok(flat)
}

fn qemu_command(image: &Path, extra: &[String]) -> Result<Command> {
    let qemu = find_tool("QEMU", "qemu-system-x86_64", &qemu_fallbacks())?;
    let mut cmd = Command::new(qemu);
    let file = image.file_name().unwrap().to_string_lossy().into_owned();
    cmd.current_dir(build_dir());
    // `--usb`: the image is a USB stick on an xHCI controller, with a USB keyboard and mouse.
    let usb = extra.iter().any(|a| a == "--usb");
    let extra: Vec<String> = extra.iter().filter(|a| *a != "--usb").cloned().collect();
    if usb {
        cmd.args(["-drive", &format!("if=none,id=stick,format=raw,file={file}")]);
        cmd.args(["-device", "qemu-xhci,id=xhci"]);
        cmd.args(["-device", "usb-storage,bus=xhci.0,drive=stick,bootindex=1"]);
        cmd.args(["-device", "usb-kbd,bus=xhci.0", "-device", "usb-mouse,bus=xhci.0"]);
    } else {
        cmd.arg("-drive").arg(format!("format=raw,file={file}"));
    }
    cmd.args(["-m", "512M", "-no-reboot"]);
    // Four CPUs (the others help draw), unless the extra arguments say how many.
    if !extra.iter().any(|a| a == "-smp") {
        cmd.args(["-smp", "4"]);
    }
    // The standard VGA with 64 MiB of video memory, so graphics modes up to 4K and beyond fit
    // (`display`), unless the extra arguments choose a display device themselves.
    let display_device = |a: &String| {
        let a = a.to_ascii_lowercase();
        ["vga", "bochs-display", "virtio-gpu", "ramfb", "cirrus"].iter().any(|d| a.contains(d))
    };
    if !extra.iter().any(display_device) {
        cmd.args(["-device", "VGA,vgamem_mb=64"]);
    }
    cmd.args(&extra);
    Ok(cmd)
}

fn run(image: &Path, extra: &[String]) -> Result {
    let mut cmd = qemu_command(image, extra)?;
    cmd.args(["-serial", "stdio"]);
    run_checked(&mut cmd, "qemu")
}

/// Boots `image` headless and judges the run by QEMU's exit status. The serial output goes to
/// `build/<log>`; it is printed always if `show_log`, else only when the boot fails.
fn test(image: &Path, extra: &[String], log: &str, what: &str, show_log: bool) -> Result {
    let log_path = build_dir().join(log);
    let _ = fs::remove_file(&log_path);

    let mut cmd = qemu_command(image, extra)?;
    cmd.args(["-device", DEBUG_EXIT_DEVICE, "-display", "none", "-serial", &format!("file:{log}")])
        .stdout(Stdio::null());
    let mut child = cmd.spawn().map_err(|e| format!("starting qemu: {e}"))?;

    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => {}
            Err(e) => break Err(format!("waiting for qemu: {e}")),
        }
        if start.elapsed() > TEST_TIMEOUT {
            break Err(format!("the kernel did not finish within {}s", TEST_TIMEOUT.as_secs()));
        }
        thread::sleep(Duration::from_millis(50));
    };
    stop(&mut child);

    let passed = matches!(status, Ok(s) if s.code() == Some(EXIT_SUCCESS));
    if show_log || !passed {
        println!("----- serial output ({what}) -----");
        print!("{}", fs::read_to_string(&log_path).unwrap_or_default());
        println!("-------------------------");
    }
    let status = status.map_err(|e| format!("{what}: {e}"))?;
    match status.code() {
        Some(EXIT_SUCCESS) => {
            println!("{what} passed in {:.1}s (serial output in {})", start.elapsed().as_secs_f32(), log_path.display());
            Ok(())
        }
        Some(EXIT_FAILED) => Err(format!("{what}: the kernel reported a failure (see the serial output above)")),
        _ => Err(format!(
            "{what}: QEMU exited unexpectedly ({status}); with -no-reboot this usually means a triple fault"
        )),
    }
}

fn stop(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn run_checked(cmd: &mut Command, what: &str) -> Result {
    let status = cmd.status().map_err(|e| format!("failed to start {what}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{what} failed ({status})"))
    }
}

fn find_tool(env_var: &str, name: &str, fallbacks: &[PathBuf]) -> Result<PathBuf> {
    if let Some(path) = env::var_os(env_var) {
        return Ok(PathBuf::from(path));
    }
    let exe = format!("{name}{}", env::consts::EXE_SUFFIX);
    let on_path = env::var_os("PATH")
        .map(|paths| env::split_paths(&paths).map(|dir| dir.join(&exe)).collect::<Vec<_>>())
        .unwrap_or_default();
    on_path
        .into_iter()
        .chain(fallbacks.iter().cloned())
        .find(|p| p.is_file())
        .ok_or_else(|| format!("could not find {name}; install it, add it to PATH, or set {env_var}=<path>"))
}

fn nasm_fallbacks() -> Vec<PathBuf> {
    let mut paths = vec![PathBuf::from(r"C:\Program Files\NASM\nasm.exe")];
    if let Some(local) = env::var_os("LOCALAPPDATA") {
        paths.push(Path::new(&local).join(r"bin\NASM\nasm.exe"));
    }
    paths
}

fn qemu_fallbacks() -> Vec<PathBuf> {
    vec![PathBuf::from(r"C:\Program Files\qemu\qemu-system-x86_64.exe")]
}
