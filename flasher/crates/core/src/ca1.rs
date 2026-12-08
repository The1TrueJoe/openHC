//! CA-1 return-to-factory: hand the box to Control4's own recovery, by command.
//!
//! openHC's install drops `boot.scr` (plus its own zImage and DTB) on the eMMC's
//! FAT partition, which stock `bootcmd` sources before its own zImage, and writes
//! its rootfs over p2. Only Control4's recovery re-images p2 (from p3), and stock
//! U-Boot already has it as a command: `factoryrestore` boots the recovery kernel
//! from SPI-NOR, the same thing the recessed button does.
//!
//! So a restore is: delete our three files, then make the NEXT boot run
//! `factoryrestore` once. The one-shot is built from plain `setenv` words, no
//! nested quoting, because a `bootcmd` U-Boot 2014's shell mis-parses would leave
//! a box with a locked console that the button cannot fix (it never resets the
//! environment):
//!
//!   ohc_stock_bootcmd = <the original bootcmd>
//!   ohc_restore_once  = setenv bootcmd run ohc_stock_bootcmd; saveenv; run factoryrestore
//!   bootcmd           = run ohc_restore_once
//!
//! After the recovery, `bootcmd` runs the original through one indirection.
//! Running the restore again on the restored stock box folds it back to the
//! literal original and deletes the two helper variables.

/// What openHC's install puts on the FAT partition (`board/ca1/post-image.sh`),
/// and the installer's files, which only outlive an install that never finished.
/// Stock's own zImage and DTB sit beside them and are never touched.
pub const OUR_FILES: &[&str] = &[
    "boot.scr",
    "openhc-ca1-zImage",
    "c4-imx6sl-ca1.dtb",
    INSTALLER_KERNEL,
    INSTALLER_DTB,
    INSTALLER_INITRD,
    INSTALLER_SCRIPT,
];
pub const FAT_PART: &str = "/dev/mmcblk1p1";

pub const STOCK_HOLD: &str = "ohc_stock_bootcmd";
pub const ONCE: &str = "ohc_restore_once";
pub const ONCE_SCRIPT: &str = "setenv bootcmd run ohc_stock_bootcmd; saveenv; run factoryrestore";
pub const ONCE_BOOTCMD: &str = "run ohc_restore_once";
pub const HELD_BOOTCMD: &str = "run ohc_stock_bootcmd";

/// The env partitions' names, as stock and as openHC's device tree call them.
pub const ENV_NAMES: &[(&str, &str)] = &[
    ("U-Boot Environment", "U-Boot Redundant Environment"),
    ("u-boot-env", "u-boot-env-redundant"),
];
/// One SPI-NOR sector: the env partitions are exactly one each.
pub const ENV_SECTOR: u32 = 0x1_0000;

/// zlib/IEEE CRC-32, the one U-Boot's environment uses.
pub fn crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xedb8_8320 } else { c >> 1 };
        }
    }
    !c
}

/// The environment's size and header length (4 = CRC, 5 = CRC + redundancy
/// flag), found the only reliable way: the length whose CRC matches. Nothing
/// here is guessed from a board header.
pub fn env_geometry(copy: &[u8]) -> Option<(u32, usize)> {
    if copy.len() < 8 {
        return None;
    }
    let crc = u32::from_le_bytes(copy[..4].try_into().ok()?);
    for size in [0x1000usize, 0x2000, 0x4000, 0x8000, 0x10000] {
        if size > copy.len() {
            break;
        }
        for hdr in [5usize, 4] {
            if crc32(&copy[hdr..size]) == crc {
                return Some((size as u32, hdr));
            }
        }
    }
    None
}

/// The two env mtd nodes, from `/proc/mtd`, whichever OS named them.
pub fn env_devices(proc_mtd: &str) -> Option<(String, String)> {
    let dev = |name: &str| {
        proc_mtd.lines().find_map(|l| {
            let (d, rest) = l.split_once(':')?;
            (rest.trim_end().ends_with(&format!("\"{name}\""))).then(|| format!("/dev/{d}"))
        })
    };
    ENV_NAMES.iter().find_map(|(a, b)| Some((dev(a)?, dev(b)?)))
}

/// A `fw_env.config` for the measured geometry.
pub fn fw_env_config(primary: &str, redundant: &str, size: u32) -> String {
    format!(
        "{primary} 0x0 {size:#x} {ENV_SECTOR:#x}\n{redundant} 0x0 {size:#x} {ENV_SECTOR:#x}\n"
    )
}

// ------------------------------------------------------------------ install
//
// p2 is the running root, so the install is two-stage, like the EA's:
//
//   STAGE 1 (from stock or openHC): put a RAM installer on p1 under names of its
//   own (the kernel and DTB from the release, an initramfs ohc-flash builds from
//   the release's rootfs.tar, and a boot script), then set U-Boot's `script`
//   variable to that boot script. Stock `bootcmd` loads `${script}` from p1, so
//   the next boot runs it. The script puts `script` back to boot.scr and saves
//   the environment BEFORE it boots the installer: every later boot is the one
//   the box had, so an installer that never comes up costs a power cycle, not a
//   console. Nothing the box booted before is touched in this stage.
//
//   STAGE 2 (from the installer): p2 is a plain block device. Stream rootfs.ext2
//   to it, put the release's zImage, DTB and boot.scr on p1, and reboot.
//
// Control4's recovery is untouched: p3 and the SPI-NOR recovery kernel are never
// written, and `ohc-flash restore` removes every file here (OUR_FILES).

pub const INSTALLER_KERNEL: &str = "ohc-install-zImage";
pub const INSTALLER_DTB: &str = "ohc-install.dtb";
pub const INSTALLER_INITRD: &str = "ohc-install-initrd";
pub const INSTALLER_SCRIPT: &str = "ohc-install.scr";
/// The partition stage 2 writes.
pub const ROOT_PART: &str = "/dev/mmcblk1p2";
/// Written into the initramfs; its presence is how stage 2 knows it runs there.
pub const INSTALLER_ENV: &str = "/etc/ohc-install.env";
/// Stage 2 touches this first; without it the installer reboots itself after
/// ten minutes, into the boot the box had (ca1-installer-init.sh).
pub const STAGE2_MARK: &str = "/tmp/ohc-stage2";

/// Load addresses: the release boot.scr's own (`board/ca1/post-image.sh` says
/// why the DTB sits at 0x83000000), and the initrd at stock's `initrd_addr`.
const LOADADDR: u32 = 0x8080_0000;
const FDTADDR: u32 = 0x8300_0000;
const INITRDADDR: u32 = 0x8380_0000;

/// The installer's boot script. Plain commands, no `if`: the only state it reads
/// is that U-Boot loaded it at all. `initcall_debug ignore_loglevel` is the
/// release cmdline's load-bearing workaround (post-image.sh); no `root=`, so the
/// kernel runs the initramfs. Every way out lands on the box's own boot: a
/// `bootz` that returns runs `bootcmd` again (now loading boot.scr), a kernel
/// panic reboots, and an installer no flasher reaches reboots itself (its /init).
pub fn installer_boot_cmd() -> String {
    format!(
        "echo openHC: one-shot RAM installer from ohc-flash\n\
         setenv script boot.scr\n\
         saveenv\n\
         setenv bootargs console=ttymxc0,115200 initcall_debug ignore_loglevel panic=10\n\
         fatload mmc 1:1 {LOADADDR:#x} {INSTALLER_KERNEL}\n\
         fatload mmc 1:1 {FDTADDR:#x} {INSTALLER_DTB}\n\
         fatload mmc 1:1 {INITRDADDR:#x} {INSTALLER_INITRD}\n\
         bootz {LOADADDR:#x} {INITRDADDR:#x} {FDTADDR:#x}\n\
         run bootcmd\n"
    )
}

pub const UIMAGE_SCRIPT: u8 = 6;
pub const UIMAGE_RAMDISK: u8 = 3;

/// A legacy U-Boot image (what `mkimage -A arm -O linux -C none` writes). A
/// script's payload is mkimage's multi-file form: its length, a zero, the text.
pub fn uimage(kind: u8, name: &str, data: &[u8]) -> Vec<u8> {
    let payload = if kind == UIMAGE_SCRIPT {
        let mut v = (data.len() as u32).to_be_bytes().to_vec();
        v.extend([0; 4]);
        v.extend(data);
        v
    } else {
        data.to_vec()
    };
    let mut h = vec![0u8; 64];
    h[..4].copy_from_slice(&0x2705_1956u32.to_be_bytes());
    h[12..16].copy_from_slice(&(payload.len() as u32).to_be_bytes());
    h[24..28].copy_from_slice(&crc32(&payload).to_be_bytes());
    h[28] = 5; // Linux
    h[29] = 2; // ARM
    h[30] = kind;
    let n = name.as_bytes();
    h[32..32 + n.len().min(31)].copy_from_slice(&n[..n.len().min(31)]);
    let hc = crc32(&h);
    h[4..8].copy_from_slice(&hc.to_be_bytes());
    h.extend(payload);
    h
}

/// A regular file's bytes in a tar (ustar or GNU), by its path as listed.
pub fn tar_file<'a>(tar: &'a [u8], path: &str) -> Option<&'a [u8]> {
    let mut off = 0;
    while off + 512 <= tar.len() && tar[off] != 0 {
        let h = &tar[off..off + 512];
        let field = |a: usize, b: usize| {
            let f = &h[a..b];
            String::from_utf8_lossy(&f[..f.iter().position(|&c| c == 0).unwrap_or(f.len())]).into_owned()
        };
        let size = usize::from_str_radix(field(124, 136).trim(), 8).ok()?;
        let (prefix, name) = (field(345, 500), field(0, 100));
        let full = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
        let data = off + 512;
        if full == path && matches!(h[156], b'0' | 0) {
            return tar.get(data..data + size);
        }
        off = data + size.div_ceil(512) * 512;
    }
    None
}

/// One initramfs entry.
pub enum Node<'a> {
    Dir,
    File(&'a [u8], u32),
    Link(&'a str),
    Char(u32, u32),
}

/// An uncompressed `newc` cpio archive, as the kernel unpacks an initramfs.
pub fn cpio_newc(entries: &[(&str, Node)]) -> Vec<u8> {
    let mut out = Vec::new();
    let pad = |v: &mut Vec<u8>| v.resize(v.len().div_ceil(4) * 4, 0);
    let mut put = |ino: usize, name: &str, mode: u32, data: &[u8], rdev: (u32, u32)| {
        let f = [ino as u32, mode, 0, 0, 1, 0, data.len() as u32, 0, 0, rdev.0, rdev.1, name.len() as u32 + 1, 0];
        out.extend(b"070701");
        for x in f {
            out.extend(format!("{x:08x}").bytes());
        }
        out.extend(name.bytes());
        out.push(0);
        pad(&mut out);
        out.extend(data);
        pad(&mut out);
    };
    for (i, (name, node)) in entries.iter().enumerate() {
        match node {
            Node::Dir => put(i + 1, name, 0o040755, &[], (0, 0)),
            Node::File(d, perm) => put(i + 1, name, 0o100000 | perm, d, (0, 0)),
            Node::Link(t) => put(i + 1, name, 0o120777, t.as_bytes(), (0, 0)),
            Node::Char(ma, mi) => put(i + 1, name, 0o020600, &[], (*ma, *mi)),
        }
    }
    put(0, "TRAILER!!!", 0, &[], (0, 0));
    out
}

/// The address eth0 has now, from `ip -4 -o addr show dev eth0` and `ip -4 route
/// show default`, as the installer's /etc/ohc-install.env: it asks DHCP for the
/// same address and falls back to it statically.
pub fn install_env(addr: &str, route: &str) -> Option<(String, String)> {
    let cidr = addr.split_whitespace().skip_while(|w| *w != "inet").nth(1)?;
    let (ip, len) = cidr.split_once('/')?;
    let len: u32 = len.parse().ok().filter(|l| *l <= 32)?;
    let m = (!0u32).checked_shl(32 - len).unwrap_or(0).to_be_bytes();
    let gw = route.split_whitespace().skip_while(|w| *w != "via").nth(1).unwrap_or("");
    Some((ip.into(), format!("IP={ip}\nMASK={}.{}.{}.{}\nGW={gw}\n", m[0], m[1], m[2], m[3])))
}

pub const INSTALLER_INIT: &str = include_str!("ca1-installer-init.sh");

/// root's password in the installer is `openhc`, the first login ohc-flash
/// tries (the hash build/mk-boot-init.sh falls back to for the EA's boot-init).
const OPENHC_SHADOW: &str =
    "root:$6$ohcboot1$IzoDlPnv29L3Y9der0/4ha.GpfcGgMnTri7bOa.XlvYU3HWJCb3OMMtRbTBHmUAXL7AFwSe/9hV064yjH8ml81:19000:0:99999:7:::\n";

const UDHCPC_SCRIPT: &str = "#!/bin/sh\n\
case \"$1\" in bound|renew)\n\
  ifconfig \"$interface\" \"$ip\" netmask \"${subnet:-255.255.255.0}\"\n\
  [ -n \"$router\" ] && route add default gw \"$router\" dev \"$interface\"\n;;\n\
esac\nexit 0\n";

/// The installer initramfs (uncompressed cpio): busybox, musl and dropbear out of
/// the release's own rootfs.tar, so they share its ABI and nothing is built
/// here. `env` becomes /etc/ohc-install.env (the address to come back on);
/// `keys` are the running box's authorized_keys, so whatever key logged in to
/// stage 1 logs in to stage 2 too.
pub fn installer_cpio(rootfs_tar: &[u8], env: &str, keys: Option<&str>) -> Result<Vec<u8>, String> {
    let get = |p: &str| tar_file(rootfs_tar, p).ok_or(format!("rootfs.tar has no {p}"));
    let (busybox, libc, dropbear) = (get("./bin/busybox")?, get("./lib/libc.so")?, get("./usr/sbin/dropbear")?);
    let mut e: Vec<(&str, Node)> = ["bin", "dev", "etc", "lib", "root", "usr", "usr/sbin"]
        .into_iter()
        .map(|d| (d, Node::Dir))
        .collect();
    e.extend([
        ("dev/console", Node::Char(5, 1)),
        ("init", Node::File(INSTALLER_INIT.as_bytes(), 0o755)),
        ("bin/busybox", Node::File(busybox, 0o755)),
        ("bin/sh", Node::Link("busybox")),
        ("lib/libc.so", Node::File(libc, 0o755)),
        ("lib/ld-musl-armhf.so.1", Node::Link("libc.so")),
        ("usr/sbin/dropbear", Node::File(dropbear, 0o755)),
        ("etc/passwd", Node::File(b"root:x:0:0:root:/root:/bin/sh\n", 0o644)),
        ("etc/group", Node::File(b"root:x:0:\n", 0o644)),
        ("etc/shadow", Node::File(OPENHC_SHADOW.as_bytes(), 0o600)),
        ("etc/udhcpc.script", Node::File(UDHCPC_SCRIPT.as_bytes(), 0o755)),
        ("etc/ohc-install.env", Node::File(env.as_bytes(), 0o644)),
    ]);
    if let Some(k) = keys {
        e.push(("root/.ssh", Node::Dir));
        e.push(("root/.ssh/authorized_keys", Node::File(k.as_bytes(), 0o600)));
    }
    Ok(cpio_newc(&e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(size: usize, body: &[u8]) -> Vec<u8> {
        let mut v = vec![0u8; size];
        v[5..5 + body.len()].copy_from_slice(body);
        let c = crc32(&v[5..]);
        v[..4].copy_from_slice(&c.to_le_bytes());
        v[4] = 1;
        v.resize(ENV_SECTOR as usize, 0xff);
        v
    }

    #[test]
    fn crc32_matches_zlib() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    }

    #[test]
    fn the_env_size_is_measured_not_guessed() {
        let e = env(0x2000, b"bootcmd=run foo\0\0");
        assert_eq!(env_geometry(&e), Some((0x2000, 5)));
        assert_eq!(env_geometry(&[0xffu8; 0x10000]), None, "an erased sector has no env");
    }

    #[test]
    fn env_devices_are_found_under_either_name() {
        let stock = "mtd2: 00010000 00010000 \"U-Boot Environment\"\n\
                     mtd5: 00010000 00010000 \"U-Boot Redundant Environment\"\n";
        let ohc = "mtd1: 00010000 00010000 \"u-boot-env\"\n\
                   mtd4: 00010000 00010000 \"u-boot-env-redundant\"\n";
        assert_eq!(env_devices(stock), Some(("/dev/mtd2".into(), "/dev/mtd5".into())));
        assert_eq!(env_devices(ohc), Some(("/dev/mtd1".into(), "/dev/mtd4".into())));
        assert_eq!(env_devices("mtd0: 01000000 00010000 \"SPI-NOR\"\n"), None);
    }

    #[test]
    fn the_one_shot_needs_no_quoting() {
        for s in [ONCE_SCRIPT, ONCE_BOOTCMD, HELD_BOOTCMD] {
            assert!(!s.contains('\'') && !s.contains('"'), "{s}");
        }
        assert!(ONCE_SCRIPT.ends_with("run factoryrestore"));
        assert!(ONCE_SCRIPT.starts_with(&format!("setenv bootcmd {HELD_BOOTCMD}")));
    }

    #[test]
    fn a_script_image_matches_mkimage() {
        // `mkimage -A arm -O linux -T script -C none -n x -d <"echo hi\n">`,
        // with its timestamp zeroed (and the header CRC recomputed for that).
        let img = uimage(UIMAGE_SCRIPT, "x", b"echo hi\n");
        assert_eq!(&img[..4], &[0x27, 0x05, 0x19, 0x56]);
        assert_eq!(u32::from_be_bytes(img[12..16].try_into().unwrap()), 16);
        assert_eq!(&img[64..72], &[0, 0, 0, 8, 0, 0, 0, 0]);
        assert_eq!(&img[72..], b"echo hi\n");
        assert_eq!(u32::from_be_bytes(img[24..28].try_into().unwrap()), crc32(&img[64..]));
        let mut h = img[..64].to_vec();
        let hc = u32::from_be_bytes(h[4..8].try_into().unwrap());
        h[4..8].fill(0);
        assert_eq!(crc32(&h), hc);
        assert_eq!((img[28], img[29], img[30], img[31]), (5, 2, UIMAGE_SCRIPT, 0));
    }

    #[test]
    fn the_installer_script_resets_script_before_it_boots() {
        let cmd = installer_boot_cmd();
        let at = |s: &str| cmd.find(s).unwrap_or_else(|| panic!("no {s:?} in\n{cmd}"));
        assert!(at("setenv script boot.scr") < at("saveenv"));
        assert!(at("saveenv") < at("bootz"));
        assert!(at("bootz") < at("run bootcmd"), "a failed bootz must fall back to the normal boot");
        assert!(cmd.contains("panic=10"));
        assert!(!cmd.contains("root="), "the installer must not mount p2");
        assert!(cmd.contains("bootz 0x80800000 0x83800000 0x83000000"));
        for f in [INSTALLER_KERNEL, INSTALLER_DTB, INSTALLER_INITRD] {
            assert!(cmd.contains(f) && OUR_FILES.contains(&f));
        }
        assert!(OUR_FILES.contains(&INSTALLER_SCRIPT), "restore must clean up a half install");
    }

    fn tar_entry(name: &str, kind: u8, data: &[u8]) -> Vec<u8> {
        let mut h = vec![0u8; 512];
        h[..name.len()].copy_from_slice(name.as_bytes());
        h[124..135].copy_from_slice(format!("{:011o}", data.len()).as_bytes());
        h[156] = kind;
        h.extend(data);
        h.resize(h.len().div_ceil(512) * 512, 0);
        h
    }

    #[test]
    fn tar_file_finds_regular_files_only() {
        let mut t = tar_entry("./lib/ld-musl-armhf.so.1", b'2', b"");
        t.extend(tar_entry("././@LongLink", b'L', &[b'x'; 700]));
        t.extend(tar_entry("./bin/busybox", b'0', b"BB"));
        t.extend([0u8; 1024]);
        assert_eq!(tar_file(&t, "./bin/busybox"), Some(&b"BB"[..]));
        assert_eq!(tar_file(&t, "./lib/ld-musl-armhf.so.1"), None);
        assert_eq!(tar_file(&t, "./nope"), None);
    }

    #[test]
    fn the_installer_cpio_has_what_init_needs() {
        let mut t = Vec::new();
        for p in ["./bin/busybox", "./lib/libc.so", "./usr/sbin/dropbear"] {
            t.extend(tar_entry(p, b'0', p.as_bytes()));
        }
        t.extend([0u8; 1024]);
        let c = installer_cpio(&t, "IP=10.0.0.115\n", Some("ssh-ed25519 AAAA k\n")).unwrap();
        let s = String::from_utf8_lossy(&c);
        for name in ["init\0", "bin/sh\0", "lib/ld-musl-armhf.so.1\0", "dev/console\0",
                     "root/.ssh/authorized_keys\0", "etc/ohc-install.env\0", "TRAILER!!!\0"] {
            assert!(s.contains(name), "{name}");
        }
        assert!(c.starts_with(b"070701") && c.len().is_multiple_of(4));
        assert!(s.contains("./usr/sbin/dropbear"), "dropbear's bytes are the tar's");
        assert!(installer_cpio(&t[..512], "", None).is_err(), "a rootfs.tar without them is refused");
    }

    #[test]
    fn install_env_keeps_the_address() {
        let (ip, env) = install_env(
            "2: eth0    inet 10.0.0.115/24 brd 10.0.0.255 scope global eth0\\       valid_lft forever",
            "default via 10.0.0.1 dev eth0 \n",
        )
        .unwrap();
        assert_eq!(ip, "10.0.0.115");
        assert_eq!(env, "IP=10.0.0.115\nMASK=255.255.255.0\nGW=10.0.0.1\n");
        assert!(install_env("", "").is_none());
        assert!(install_env("inet 192.168.1.9/32", "").unwrap().1.contains("MASK=255.255.255.255\nGW=\n"));
    }

    #[test]
    fn the_installer_init_is_valid_sh() {
        let st = std::process::Command::new("sh").args(["-n", "-c", INSTALLER_INIT]).status().unwrap();
        assert!(st.success());
        assert!(INSTALLER_INIT.contains(STAGE2_MARK));
    }
}
