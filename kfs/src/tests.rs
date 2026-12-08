use super::*;

const DISK_SECTORS: usize = 8192; // 4 MiB

fn fresh() -> Fs<MemDisk> {
    Fs::format(MemDisk::new(DISK_SECTORS)).unwrap()
}

fn names(fs: &mut Fs<MemDisk>, path: &str) -> Vec<String> {
    let mut n: Vec<String> = fs.read_dir(path).unwrap().into_iter().map(|i| i.name).collect();
    n.sort();
    n
}

#[test]
fn resolve_paths() {
    assert_eq!(resolve("/", "a/b"), "/a/b");
    assert_eq!(resolve("/a/b", ".."), "/a");
    assert_eq!(resolve("/a/b", "../../.."), "/");
    assert_eq!(resolve("/a", "./c//d/"), "/a/c/d");
    assert_eq!(resolve("/a", "/x/./y"), "/x/y");
    assert_eq!(resolve("/", ""), "/");
}

#[test]
fn file_types() {
    assert_eq!(FileType::from_name("a.txt"), FileType::Text);
    assert_eq!(FileType::from_name("HELLO.ASM"), FileType::Asm);
    assert_eq!(FileType::from_name("x.vex"), FileType::Exe);
    assert_eq!(FileType::from_name("run.v"), FileType::Script);
    assert_eq!(FileType::from_name("kernel.sys"), FileType::Kernel);
    assert_eq!(FileType::from_name("boot.boot"), FileType::Boot);
    assert_eq!(FileType::from_name("d.raw"), FileType::Raw);
    assert_eq!(FileType::from_name("A.BMP"), FileType::Image);
    assert_eq!(FileType::from_name("pic.bmp"), FileType::Image);
    assert_eq!(FileType::Image.label(), "image");
    assert_eq!(FileType::from_name("Cube.OBJ"), FileType::Model);
    assert_eq!(FileType::from_name("obj"), FileType::Text);
    assert!(FileType::Model.is_text() && !FileType::Model.is_runnable() && !FileType::Model.is_system());
    assert_eq!(FileType::Model.label(), "model");
    assert!(!FileType::Image.is_text() && !FileType::Image.is_runnable() && !FileType::Image.is_system());
    assert_eq!(FileType::from_name("notes"), FileType::Text);
    assert_eq!(FileType::from_name(".vex"), FileType::Text);
    assert_eq!(FileType::from_name("x.foo"), FileType::Text);
}

#[test]
fn names_are_validated() {
    assert!(valid_name("hello world.txt"));
    assert!(!valid_name(""));
    assert!(!valid_name(".."));
    assert!(!valid_name("a/b"));
    assert!(!valid_name("a\"b"));
    assert!(!valid_name(&"x".repeat(48)));
    let mut fs = fresh();
    assert_eq!(fs.write("/bad\"name", b"x"), Err(Error::InvalidName));
}

#[test]
fn write_read_overwrite() {
    let mut fs = fresh();
    fs.write("/a.txt", b"hello").unwrap();
    assert_eq!(fs.read("/a.txt").unwrap(), b"hello");
    let (_, used_before) = fs.usage();
    let big = vec![7u8; 5000];
    fs.write("/a.txt", &big).unwrap();
    assert_eq!(fs.read("/a.txt").unwrap(), big);
    fs.write("/a.txt", b"").unwrap();
    assert_eq!(fs.read("/a.txt").unwrap(), b"");
    let (_, used_after) = fs.usage();
    assert_eq!(used_after, used_before - 1, "old extents were not freed");
}

#[test]
fn directories() {
    let mut fs = fresh();
    fs.mkdir("/docs").unwrap();
    fs.mkdir("/docs/deep").unwrap();
    fs.write("/docs/deep/x.txt", b"x").unwrap();
    assert_eq!(fs.mkdir("/docs"), Err(Error::AlreadyExists));
    assert_eq!(fs.mkdir("/nope/sub"), Err(Error::NotFound));
    assert_eq!(fs.write("/docs/deep/x.txt/y", b""), Err(Error::NotADirectory));
    assert_eq!(fs.read("/docs"), Err(Error::IsADirectory));
    assert_eq!(fs.write("/docs", b"x"), Err(Error::IsADirectory));
    assert_eq!(names(&mut fs, "/"), ["docs"]);
    assert!(fs.stat("/docs/deep").unwrap().is_dir);
    assert!(fs.stat("/").unwrap().is_dir);
}

#[test]
fn directories_grow() {
    let mut fs = fresh();
    fs.mkdir("/many").unwrap();
    for i in 0..100 {
        fs.write(&format!("/many/f{i}.txt"), format!("{i}").as_bytes()).unwrap();
    }
    // Also grow the root directory, which lives in the superblock.
    for i in 0..20 {
        fs.mkdir(&format!("/d{i}")).unwrap();
    }
    assert_eq!(fs.read_dir("/many").unwrap().len(), 100);
    assert_eq!(fs.read_dir("/").unwrap().len(), 21);
    for i in 0..100 {
        assert_eq!(fs.read(&format!("/many/f{i}.txt")).unwrap(), format!("{i}").as_bytes());
    }
}

#[test]
fn remove() {
    let mut fs = fresh();
    let (_, used_empty) = fs.usage();
    fs.mkdir("/d").unwrap();
    fs.write("/d/a.txt", &[1; 2000]).unwrap();
    fs.mkdir("/d/e").unwrap();
    assert_eq!(fs.remove("/d", false), Err(Error::DirectoryNotEmpty));
    assert_eq!(fs.remove("/", true), Err(Error::Root));
    fs.remove("/d", true).unwrap();
    assert_eq!(fs.stat("/d").unwrap_err(), Error::NotFound);
    assert_eq!(fs.usage().1, used_empty, "space was not freed");
    assert_eq!(fs.remove("/d", false), Err(Error::NotFound));
}

#[test]
fn rename_and_move() {
    let mut fs = fresh();
    fs.mkdir("/a").unwrap();
    fs.mkdir("/b").unwrap();
    fs.write("/a/f.txt", b"data").unwrap();
    fs.rename("/a/f.txt", "/a/g.txt").unwrap();
    assert_eq!(names(&mut fs, "/a"), ["g.txt"]);
    fs.rename("/a/g.txt", "/b").unwrap();
    assert_eq!(fs.read("/b/g.txt").unwrap(), b"data");
    assert!(fs.read_dir("/a").unwrap().is_empty());
    // Replace an existing file.
    fs.write("/b/h.txt", b"old").unwrap();
    fs.rename("/b/g.txt", "/b/h.txt").unwrap();
    assert_eq!(fs.read("/b/h.txt").unwrap(), b"data");
    assert_eq!(names(&mut fs, "/b"), ["h.txt"]);
    // Directories move with their contents, but not into themselves.
    fs.rename("/b", "/a").unwrap();
    assert_eq!(fs.read("/a/b/h.txt").unwrap(), b"data");
    assert_eq!(fs.rename("/a", "/a/b"), Err(Error::MoveIntoSelf));
    assert_eq!(fs.rename("/", "/x"), Err(Error::Root));
}

#[test]
fn copy() {
    let mut fs = fresh();
    fs.mkdir("/d").unwrap();
    fs.write("/x.txt", b"abc").unwrap();
    fs.copy("/x.txt", "/y.txt").unwrap();
    fs.copy("/x.txt", "/d").unwrap();
    assert_eq!(fs.read("/y.txt").unwrap(), b"abc");
    assert_eq!(fs.read("/d/x.txt").unwrap(), b"abc");
}

#[test]
fn boot_area_and_kernel_pointer() {
    let mut fs = fresh();
    fs.mkdir("/system").unwrap();
    let boot = vec![0xB0u8; 17 * 512];
    fs.write(BOOT_PATH, &boot).unwrap();
    assert_eq!(fs.device().data[..17 * 512], boot[..]);
    assert_eq!(fs.stat(BOOT_PATH).unwrap().extent.start, 0);
    assert_eq!(fs.write(BOOT_PATH, &vec![0; 17 * 512 + 1]), Err(Error::BootTooLarge));

    let kernel = vec![0x4Bu8; 3000];
    fs.write(KERNEL_PATH, &kernel).unwrap();
    let k = fs.kernel_extent();
    assert_eq!((k.sectors, k.size), (6, 3000));
    let start = k.start as usize * 512;
    assert_eq!(fs.device().data[start..start + 3000], kernel[..]);

    // Renaming the boot file keeps it in the boot area.
    fs.rename(BOOT_PATH, "/system/old.boot").unwrap();
    fs.write("/system/old.boot", b"new boot").unwrap();
    assert_eq!(&fs.device().data[..8], b"new boot");

    // Deleting destroys: the boot area is zeroed and the kernel pointer cleared.
    fs.remove("/system/old.boot", false).unwrap();
    assert!(fs.device().data[..17 * 512].iter().all(|&b| b == 0));
    fs.remove(KERNEL_PATH, false).unwrap();
    assert_eq!(fs.kernel_extent().sectors, 0);
    fs.write(KERNEL_PATH, b"k").unwrap();
    assert_eq!(fs.kernel_extent().size, 1);
    fs.rename(KERNEL_PATH, "/kernel.sys").unwrap();
    assert_eq!(fs.kernel_extent().sectors, 0, "moving the kernel away must clear the pointer");
}

#[test]
fn persists_across_mount() {
    let mut fs = fresh();
    fs.mkdir("/d").unwrap();
    fs.write("/d/f.txt", b"persist").unwrap();
    let used = fs.usage().1;
    let disk = fs.into_device();
    let mut fs = Fs::mount(disk).unwrap();
    assert_eq!(fs.read("/d/f.txt").unwrap(), b"persist");
    assert_eq!(fs.usage().1, used);
    assert!(matches!(Fs::mount(MemDisk::new(DISK_SECTORS)), Err(Error::NotFormatted)));
}

#[test]
fn out_of_space() {
    let mut fs = Fs::format(MemDisk::new(256)).unwrap();
    assert_eq!(fs.write("/big.raw", &vec![0; 300 * 512]), Err(Error::NoSpace));
    let used = fs.usage().1;
    fs.write("/fits.raw", &vec![1; 100 * 512]).unwrap();
    assert_eq!(fs.usage().1, used + 100);
}

#[test]
fn format_keeps_boot_area() {
    let mut disk = MemDisk::new(DISK_SECTORS);
    disk.data[..4].copy_from_slice(b"BOOT");
    let fs = Fs::format(disk).unwrap();
    assert_eq!(&fs.into_device().data[..4], b"BOOT");
}

#[test]
fn largest_free_run_is_the_largest_file_that_fits() {
    let mut fs = fresh();
    let (total, used) = fs.usage();
    // A fresh disk: everything after the root directory is one run.
    assert_eq!(fs.largest_free_run(), total - used);
    let run = fs.largest_free_run() as usize;
    // A file of exactly that size fits; one sector more does not, and changes nothing.
    assert_eq!(fs.write("/big.raw", &vec![1u8; (run + 1) * SECTOR]), Err(Error::NoSpace));
    assert_eq!(fs.usage().1, used);
    fs.write("/a.raw", &vec![2u8; 10 * SECTOR]).unwrap();
    fs.write("/b.raw", &vec![3u8; 10 * SECTOR]).unwrap();
    fs.write("/c.raw", &vec![4u8; 10 * SECTOR]).unwrap();
    let after_three = fs.largest_free_run();
    // A hole in the middle: the run after the files stays the largest.
    fs.remove("/b.raw", false).unwrap();
    assert_eq!(fs.largest_free_run(), after_three);
    // Overwriting needs a new extent before the old one is freed.
    let free_now = fs.largest_free_run() as usize;
    assert_eq!(fs.write("/c.raw", &vec![5u8; (free_now + 1) * SECTOR]), Err(Error::NoSpace));
    assert_eq!(fs.read("/c.raw").unwrap(), vec![4u8; 10 * SECTOR], "a failed overwrite keeps the old file");
    fs.write("/c.raw", &vec![6u8; free_now * SECTOR]).unwrap();
    assert_eq!(fs.read("/c.raw").unwrap().len(), free_now * SECTOR);
}

/// A file system made on the first `small` sectors of a bigger disk, with files in the sectors
/// right after its bitmap (where a bigger bitmap must go), a nested directory, a kernel and a
/// boot area.
fn small_fs_on_big_disk(small: usize, big: usize) -> Fs<MemDisk> {
    let mut disk = MemDisk::new(big);
    disk.data.truncate(small * SECTOR);
    let mut fs = Fs::format(disk).unwrap();
    fs.mkdir("/system").unwrap();
    fs.write(BOOT_PATH, &[0xB0; 1024]).unwrap();
    fs.write(KERNEL_PATH, &[0x4B; 3000]).unwrap();
    fs.mkdir("/a").unwrap();
    fs.mkdir("/a/b").unwrap();
    for i in 0..40 {
        let data: Vec<u8> = (0..(i * 37 + 5)).map(|x| (x * 7 + i) as u8).collect();
        fs.write(&alloc::format!("/a/b/f{i}.raw"), &data).unwrap();
    }
    fs.write("/big.raw", &vec![0xA5; 200 * SECTOR]).unwrap();
    let mut disk = fs.into_device();
    disk.data.resize(big * SECTOR, 0);
    Fs::mount(disk).unwrap()
}

fn contents(fs: &mut Fs<MemDisk>) -> Vec<(String, Vec<u8>)> {
    let mut all = Vec::new();
    let mut dirs = vec![String::from("/")];
    while let Some(dir) = dirs.pop() {
        for info in fs.read_dir(&dir).unwrap() {
            let path = if dir == "/" { alloc::format!("/{}", info.name) } else { alloc::format!("{dir}/{}", info.name) };
            if info.is_dir {
                dirs.push(path);
            } else {
                let data = fs.read(&path).unwrap();
                all.push((path, data));
            }
        }
    }
    all.sort();
    all
}

#[test]
fn grow_keeps_every_file() {
    // 2 MiB grown to 64 MiB: the bitmap goes from 1 sector to 32, over the first files.
    let mut fs = small_fs_on_big_disk(4096, 131072);
    let before = contents(&mut fs);
    let (_, used_before) = fs.usage();
    assert_eq!(fs.grow(u64::MAX), Ok(131072));
    assert_eq!(fs.total_sectors(), 131072);
    assert_eq!(contents(&mut fs), before);
    // The 31 extra bitmap sectors are used now; nothing else was lost or leaked.
    let (total, used) = fs.usage();
    assert_eq!((total, used), (131072, used_before + 31));
    // The kernel pointer follows the kernel, and it all survives a remount.
    let kernel = fs.kernel_extent();
    assert_eq!(fs.read(KERNEL_PATH).unwrap(), vec![0x4B; 3000]);
    assert!(kernel.start >= BITMAP_LBA + 32);
    let mut fs = Fs::mount(fs.into_device()).unwrap();
    assert_eq!(contents(&mut fs), before);
    assert_eq!(fs.kernel_extent(), kernel);
    // The new space is usable: a file bigger than the old disk.
    fs.write("/huge.raw", &vec![1; 8 * 1024 * 1024]).unwrap();
    assert_eq!(fs.read("/huge.raw").unwrap().len(), 8 * 1024 * 1024);
    // Growing to the same size again changes nothing.
    assert_eq!(fs.grow(u64::MAX), Ok(131072));
}

#[test]
fn grow_by_a_little_on_a_full_disk() {
    // A full 4096-sector disk grown to 4200: the bitmap needs a second sector, where the root
    // directory is; it moves into the new space, and everything is still there.
    let mut disk = MemDisk::new(4200);
    disk.data.truncate(4096 * SECTOR);
    let mut fs = Fs::format(disk).unwrap();
    fs.write("/a.txt", b"hello").unwrap();
    fs.write("/fill.raw", &vec![9; fs.largest_free_run() as usize * SECTOR]).unwrap();
    let mut disk = fs.into_device();
    disk.data.resize(4200 * SECTOR, 0);
    let mut fs = Fs::mount(disk).unwrap();
    let before = contents(&mut fs);
    assert_eq!(fs.grow(u64::MAX), Ok(4200));
    assert_eq!(contents(&mut fs), before);
    let mut fs = Fs::mount(fs.into_device()).unwrap();
    assert_eq!(contents(&mut fs), before);
    // The new 104 sectors, less the one the root directory moved to.
    assert_eq!(fs.largest_free_run(), 4200 - 4096 - 1);
}

#[test]
fn allocation_skips_whole_bytes() {
    // Allocation and the free-run count agree with a sector-by-sector look on a patchy bitmap.
    let mut fs = fresh();
    for i in 0..30 {
        fs.write(&alloc::format!("/f{i}"), &vec![i as u8; (i % 7 + 1) * 3 * SECTOR + 1]).unwrap();
    }
    for i in (0..30).step_by(3) {
        fs.remove(&alloc::format!("/f{i}"), false).unwrap();
    }
    let run = fs.largest_free_run();
    fs.write("/run", &vec![5; run as usize * SECTOR]).unwrap();
    assert_eq!(fs.read("/run").unwrap().len(), run as usize * SECTOR);
    assert_eq!(fs.write("/more", &vec![5; (fs.largest_free_run() as usize + 1) * SECTOR]), Err(Error::NoSpace));
}
