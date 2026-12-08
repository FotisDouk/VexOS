# VexOS

A hobby x86_64 operating system: a hand-written BIOS bootloader (NASM) and a Rust kernel.

The goal is a command-line OS (shell, files, processes and user programs; no GUI) that boots on real PCs and VMs. See [ROADMAP.md](ROADMAP.md) for the plan and progress.

## Requirements

- [Rust](https://rustup.rs). The right nightly and target are installed automatically from `rust-toolchain.toml`.
- [NASM](https://www.nasm.us)
- [QEMU](https://www.qemu.org) (`qemu-system-x86_64`)

## Build and run

```
cargo xtask run      # build build/os.img and boot it in QEMU
cargo xtask test     # headless boot test (builds build/os-test.img)
cargo xtask build    # only build the image
```

On Windows, `build.bat` does the same (`build.bat`, `build.bat test`, ...).

`build/os.img` keeps the files saved on it from one build to the next. It is 64 MiB; `--size` makes it bigger, keeping its files (`cargo xtask run --size 4G`, from 64 MiB up to 2 TiB; it never shrinks). Inside VexOS, `df -g` does the same for a disk that is bigger than its file system, such as a USB stick the image was written to.

QEMU gets 4 CPUs (`-smp 4`; pass `-smp N` to change it): VexOS starts the others as helpers that share out heavy 3D drawing.

`cargo xtask test --usb` (or `run --usb`) attaches the image as a USB stick on an xHCI controller, with a USB keyboard and mouse, instead of as an IDE disk.

`cargo xtask test` builds a separate image, `build/os-test.img`, which exits QEMU with a pass/fail code when the kernel's self-tests finish. It boots it twice: fresh, and with the saved settings in `xtask/saved/` (`build/os-test-saved.img`). Use `build/os.img` for everything else.

## Running on a real PC

The image boots through **legacy BIOS**. On a modern PC, enable *CSM* / *Legacy boot* in the firmware settings and turn off Secure Boot. Machines that only support UEFI (many made since about 2020) cannot boot it yet.

1. Write `build/os.img` to a USB stick. **This erases the stick.**
   - Windows: [Rufus](https://rufus.ie). Select the image and choose **DD image** mode when asked.
   - Linux: `sudo dd if=build/os.img of=/dev/sdX bs=1M conv=fsync` (check `/dev/sdX` carefully).
2. Boot from the stick using the firmware's boot menu (often F12, F11, F8 or Esc).

## Running in other virtual machines

Convert the raw image with `qemu-img` (included with QEMU), then attach it as the VM's hard disk. Use BIOS firmware, not EFI.

| VM | Convert | VM settings |
|----|---------|-------------|
| VirtualBox | `qemu-img convert -f raw -O vdi build/os.img os.vdi` | Type "Other/Unknown (64-bit)", EFI off |
| VMware | `qemu-img convert -f raw -O vmdk build/os.img os.vmdk` | Firmware: BIOS |
| Hyper-V | `qemu-img convert -f raw -O vpc -o subformat=fixed build/os.img os.vhd` | Generation 1 VM, disk on IDE |

## Credit
Claude Code has assisted in the development of the OS

UI font: derived from Open Sans (OFL 1.1), see [THIRD-PARTY-NOTICES](THIRD-PARTY-NOTICES)

## License

Non-Commercial Share-Alike Software License v1.1. See [LICENSE](LICENSE).
