//! Inline FIT images. Linux payloads have SHA-256 hashes. Updates additionally
//! require the board-specific Ed25519 signature over the entire FIT.
use crate::{
    bsp,
    dm::Model,
    fdt::{cell, Node, Tree},
    memory::lmb,
    range, say, Res,
};
use ed25519_dalek::{Signature, VerifyingKey};
use miniz_oxide::inflate::{
    core::{
        decompress, inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF, DecompressorOxide,
    },
    TINFLStatus,
};
use sha2::{Digest, Sha256};
type Result<T> = core::result::Result<T, &'static str>;
pub fn crc(data: &[u8]) -> u32 {
    crc::Crc::<u32>::new(&crc::CRC_32_ISO_HDLC).checksum(data)
}
struct Payload<'a> {
    data: &'a [u8],
    gzip: bool,
}
impl Payload<'_> {
    fn size(&self) -> Result<usize> {
        if !self.gzip {
            return Ok(self.data.len());
        }
        let d = self.data;
        if d.len() < 18 || d[..3] != [31, 139, 8] || d[3] & 0xe0 != 0 {
            return Err("gzip header");
        }
        Ok(u32::from_le_bytes(d[d.len() - 4..].try_into().unwrap()) as usize)
    }
    fn unpack(&self, out: &mut [u8]) -> Res {
        let b = self.data;
        if out.len() != self.size()? {
            return Err("image length");
        }
        if !self.gzip {
            out.copy_from_slice(b);
            return Ok(());
        }
        let end = b.len() - 8;
        let flags = b[3];
        let mut pos = 10;
        if flags & 4 != 0 {
            pos += 2 + u16::from_le_bytes([b[10], b[11]]) as usize
        }
        for flag in [8, 16] {
            if flags & flag != 0 {
                pos += b
                    .get(pos..end)
                    .and_then(|s| s.iter().position(|v| *v == 0))
                    .ok_or("gzip string")?
                    + 1;
            }
        }
        if flags & 2 != 0 {
            if pos + 2 > end || crc(&b[..pos]) as u16 != u16::from_le_bytes([b[pos], b[pos + 1]]) {
                return Err("gzip header CRC");
            }
            pos += 2
        }
        if pos >= end {
            return Err("gzip truncated");
        }
        let (status, used, written) = decompress(
            &mut DecompressorOxide::new(),
            &b[pos..end],
            out,
            0,
            TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
        );
        if status != TINFLStatus::Done || used != end - pos || written != out.len() {
            return Err("gzip stream");
        }
        if crc(out) != u32::from_le_bytes(b[end..end + 4].try_into().unwrap()) {
            return Err("gzip CRC");
        }
        Ok(())
    }
}
fn node<'a>(tree: &Tree<'a>, path: &[&str]) -> Result<Node<'a>> {
    let mut path_match = [false; crate::fdt::DEPTH];
    let mut found = None;
    tree.walk(|n| {
        let i = n.depth;
        path_match[i] =
            n.enabled && (i == 0 || path_match[i - 1] && path.get(i - 1) == Some(&n.name));
        if i == path.len() && path_match[i] && found.replace(n).is_some() {
            return Err("duplicate FIT node");
        }
        Ok(())
    })?;
    found.ok_or("FIT node missing")
}
fn configuration<'a>(tree: &Tree<'a>) -> Result<Node<'a>> {
    let group = node(tree, &["configurations"])?;
    node(
        tree,
        &[
            "configurations",
            group.text("default").ok_or("FIT default")?,
        ],
    )
}
fn part<'a>(tree: &Tree<'a>, cfg: Node<'a>, kind: &str) -> Result<Payload<'a>> {
    let name = cfg.text(kind).ok_or("FIT reference")?;
    let img = node(tree, &["images", name])?;
    if img.text("type") != Some(kind) || img.text("arch") != Some("arm64") {
        return Err("FIT type/arch");
    }
    if kind == "kernel" && img.text("os") != Some("linux") {
        return Err("FIT OS");
    }
    let data = img.prop("data").ok_or("FIT inline data required")?;
    let mut inside = false;
    let mut selected = false;
    let mut valid = false;
    tree.walk(|n| {
        match n.depth {
            1 => inside = n.name == "images",
            2 => selected = inside && n.name == name,
            3 if selected && n.name.starts_with("hash") && n.text("algo") == Some("sha256") => {
                if n.prop("value") != Some(&Sha256::digest(data)[..]) {
                    return Err("FIT hash");
                }
                valid = true;
            }
            _ => {}
        }
        Ok(())
    })?;
    if !valid {
        return Err("FIT SHA256 required");
    }
    let gzip = match img.text("compression") {
        Some("gzip") => true,
        Some("none") | None => false,
        _ => return Err("unsupported compression"),
    };
    Ok(Payload { data, gzip })
}
fn signed(blob: &[u8]) -> Result<(u32, Tree<'_>)> {
    if cell(blob, 4)? != blob.len() {
        return Err("FIT length");
    }
    let tree = Tree::parse(blob)?;
    let root = node(&tree, &[])?;
    if root.text("compatible") != Some("rboot,qemu-virt-arm64") {
        return Err("wrong board");
    }
    let raw = root.prop("rboot,ed25519").ok_or("signature required")?;
    let sig = Signature::from_slice(raw).map_err(|_| "signature format")?;
    let at = raw.as_ptr() as usize - blob.as_ptr() as usize;
    let mut hash = Sha256::new();
    hash.update(b"RBOOT-FIT-V1\0");
    hash.update(&blob[..at]);
    hash.update([0; 64]);
    hash.update(&blob[at + 64..]);
    let key =
        VerifyingKey::from_bytes(include_bytes!("../firmware.pub")).map_err(|_| "public key")?;
    key.verify_strict(&hash.finalize(), &sig)
        .map_err(|_| "bad signature")?;
    let version = cell(root.prop("rboot,version").ok_or("FIT version")?, 0)? as u32;
    if version == 0 {
        return Err("version zero");
    }
    Ok((version, tree))
}
pub fn system(blob: &[u8]) -> Result<(u32, &[u8])> {
    let (version, t) = signed(blob)?;
    let cfg = configuration(&t)?;
    if cfg.prop("firmware").is_some()
        || cfg.prop("fdt").is_some()
        || cfg.prop("loadables").is_some()
    {
        return Err("system FIT configuration");
    }
    let k = part(&t, cfg, "kernel")?;
    let rd = part(&t, cfg, "ramdisk")?;
    let fs = part(&t, cfg, "filesystem")?;
    if !(64..=96 << 20).contains(&k.size()?)
        || !(1..=32 << 20).contains(&rd.size()?)
        || fs.gzip
        || !fs.data.starts_with(b"hsqs")
        || fs.data.len() > 32 << 20
        || !fs.data.len().is_multiple_of(512)
    {
        return Err("system payload");
    }
    Ok((version, fs.data))
}
pub fn firmware(blob: &[u8]) -> Result<(u32, alloc::vec::Vec<u8>)> {
    let (version, tree) = signed(blob)?;
    let fw = part(&tree, configuration(&tree)?, "firmware")?;
    let n = fw.size()?;
    if !(64..=0x200000).contains(&n) || version == 0 {
        return Err("firmware bounds");
    }
    let mut out = alloc::vec![0;n.next_multiple_of(16)];
    fw.unpack(&mut out[..n])?;
    if &out[4..12] != b"RBOOT64!" {
        return Err("firmware magic");
    }
    if cfg!(CONFIG_SECURE_BOOT) && out[12..16] != 1u32.to_le_bytes() {
        return Err("secure firmware required");
    }
    #[cfg(CONFIG_EFI_LOADER)]
    if crate::efi::runtime::active() && out[20..24] != 1u32.to_le_bytes() {
        return Err("UEFI policy support required");
    }
    Ok((version, out))
}
pub fn boot(dm: &mut Model, p: usize, len: usize) -> Res {
    boot_with_initrd(dm, p, len, None, None)
}
pub fn boot_with_initrd(
    dm: &mut Model,
    p: usize,
    len: usize,
    external: Option<(usize, usize)>,
    args: Option<&str>,
) -> Res {
    range(p, len)?;
    let input = unsafe { core::slice::from_raw_parts(p as *const u8, len) };
    if crate::enforce_boot() {
        if external.is_some() || args.is_some() || crate::dtree::active() != bsp::DT {
            return Err("secure boot external input");
        }
        let (_, tree) = signed(input)?;
        let cfg = configuration(&tree)?;
        if cfg.prop("kernel").is_none() || cfg.prop("ramdisk").is_none() {
            return Err("secure kernel and initrd required");
        }
        say!("secure FIT verified");
    }
    let (kernel, init) = if input.starts_with(&[31, 139]) {
        (
            Payload {
                data: input,
                gzip: true,
            },
            None,
        )
    } else {
        let t = Tree::parse(input)?;
        let cfg = configuration(&t)?;
        if cfg.prop("fdt").is_some() || cfg.prop("loadables").is_some() {
            return Err("use board DTB, no loadables");
        }
        let k = part(&t, cfg, "kernel")?;
        let rd = if cfg.prop("ramdisk").is_some() {
            Some(part(&t, cfg, "ramdisk")?)
        } else {
            None
        };
        (k, rd)
    };
    let n = kernel.size()?;
    if n < 64 {
        return Err("short Image");
    }
    let mut dst = lmb::first_fit(n, 0x200000)?;
    if dst < p + len && p < dst + n {
        dst = (p + len).next_multiple_of(0x200000)
    }
    range(dst, n)?;
    if external.is_some_and(|(rd, _)| dst + n > rd) {
        return Err("gzip overlaps initrd");
    }
    let out = unsafe { core::slice::from_raw_parts_mut(dst as *mut u8, n) };
    kernel.unpack(out)?;
    if &out[56..60] != b"ARMd" {
        return Err("kernel magic");
    }
    let span = n.max(u64::from_le_bytes(out[16..24].try_into().unwrap()) as usize);
    range(dst, span)?;
    let rd = if let Some(rd) = init {
        let size = rd.size()?;
        let high = if p >= dst + span {
            p
        } else {
            bsp::memory_end()
        };
        let at = lmb::find(size, 4096, dst + span, high)?;
        rd.unpack(unsafe { core::slice::from_raw_parts_mut(at as *mut u8, size) })?;
        Some((at, size))
    } else {
        external
    };
    say!("Image {} bytes at {:x}", n, dst);
    crate::boot::verified(dm, dst, rd, args)
}

#[cfg(CONFIG_EFI_LOADER)]
pub fn authenticate_pe(data: &[u8]) -> Result<&[u8]> {
    if !cfg!(CONFIG_SECURE_BOOT) {
        return Ok(data);
    }
    let n = data.len().checked_sub(72).ok_or("signed EFI required")?;
    if &data[n..n + 8] != b"RBOOTPE1" {
        return Err("signed EFI required");
    }
    let sig = Signature::from_slice(&data[n + 8..]).map_err(|_| "signature format")?;
    let key =
        VerifyingKey::from_bytes(include_bytes!("../firmware.pub")).map_err(|_| "public key")?;
    let mut hash = Sha256::new();
    hash.update(b"RBOOT-PE-V1\0");
    hash.update(&data[..n]);
    key.verify_strict(&hash.finalize(), &sig)
        .map_err(|_| "bad EFI signature")?;
    Ok(&data[..n])
}
