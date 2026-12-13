//! Inline, uncompressed RBoot firmware + DTB FITs. Project Ed25519 signing convention.
use ddr::{
    early::Model,
    fdt::{cell, Node, Tree},
    Region,
};
use ed25519_dalek::{Signature, VerifyingKey};
use sha2::{Digest, Sha256};
type Result<T> = core::result::Result<T, &'static str>;
pub const SLOT_SIZE: usize = 2 << 20;
pub const SLOTS: [u32; 2] = [2048, 8192];
pub struct Image<'a> {
    pub version: u32,
    pub code: &'a [u8],
    pub dtb: &'a [u8],
}
fn node<'a>(tree: &Tree<'a>, path: &[&str]) -> Result<Node<'a>> {
    let mut matched = [false; 5];
    let mut result = None;
    tree.walk(|n| {
        if n.depth <= path.len() {
            matched[n.depth] = n.enabled
                && (n.depth == 0 || (matched[n.depth - 1] && n.name == path[n.depth - 1]));
            if matched[n.depth] && n.depth == path.len() && result.replace(n).is_some() {
                return Err("fit duplicate");
            }
        }
        Ok(())
    })?;
    result.ok_or("fit missing node")
}
fn data<'a>(tree: &Tree<'a>, name: &str, kind: &str) -> Result<&'a [u8]> {
    let n = node(tree, &["images", name])?;
    if n.text("type") != Some(kind)
        || n.text("arch") != Some("arm64")
        || n.text("compression") != Some("none")
    {
        return Err("fit format");
    }
    let bytes = n.prop("data").ok_or("fit data")?;
    let h = node(tree, &["images", name, "hash-1"])?;
    if h.text("algo") != Some("sha256") || h.prop("value") != Some(&Sha256::digest(bytes)[..]) {
        return Err("fit hash");
    }
    Ok(bytes)
}
fn parse(blob: &[u8], bank: Region) -> Result<Image<'_>> {
    let tree = Tree::parse(blob)?;
    let root = node(&tree, &[])?;
    let raw = root.prop("rboot,ed25519").ok_or("fit unsigned")?;
    let sig = Signature::from_slice(raw).map_err(|_| "fit signature")?;
    let at = raw.as_ptr() as usize - blob.as_ptr() as usize;
    let mut hash = Sha256::new();
    hash.update(b"RBOOT-FIT-V1\0");
    hash.update(&blob[..at]);
    hash.update([0; 64]);
    hash.update(&blob[at + 64..]);
    VerifyingKey::from_bytes(include_bytes!("../../firmware.pub"))
        .map_err(|_| "fit public key")?
        .verify_strict(&hash.finalize(), &sig)
        .map_err(|_| "fit signature")?;
    if root.text("compatible") != Some("rboot,imx8mp-evk-spl") {
        return Err("fit board");
    }
    let version = root.width("rboot,version", 0)? as u32;
    if version == 0 {
        return Err("fit version");
    }
    let config = node(&tree, &["configurations", "conf-1"])?;
    if node(&tree, &["configurations"])?.text("default") != Some("conf-1")
        || config.text("firmware") != Some("firmware")
        || config.text("fdt") != Some("fdt")
        || node(&tree, &["images", "firmware"])?.text("os") != Some("u-boot")
    {
        return Err("fit config");
    }
    let code = data(&tree, "firmware", "firmware")?;
    if code.len() < 28
        || code[..4] != 0x14000006u32.to_le_bytes()
        || &code[4..12] != b"RBOOT64!"
        || code[16..20] != 3u32.to_le_bytes()
    {
        return Err("fit entry");
    }
    let dtb = data(&tree, "fdt", "flat_dt")?;
    ddr::spl::check_dtb(dtb, dtb.len()).map_err(|_| "fit dtb")?;
    let dt = Tree::parse(dtb)?;
    if node(&dt, &[])?.text("compatible") != Some("fsl,imx8mp-evk") {
        return Err("dtb board");
    }
    let ram = Model::scan(&dt)?.ram()?;
    if ram.base as u64 != bank.start || ram.size as u64 != bank.bytes {
        return Err("dtb ram");
    }
    Ok(Image { version, code, dtb })
}
pub fn read_slot(
    buf: &mut [u8],
    lba: u32,
    bank: Region,
    mut read: impl FnMut(u32, &mut [u8]) -> Result<()>,
) -> Result<Image<'_>> {
    if buf.len() != SLOT_SIZE || !SLOTS.contains(&lba) {
        return Err("sd slot");
    }
    read(lba, &mut buf[..512])?;
    let size = cell(buf, 4)?;
    if cell(buf, 0)? != 0xd00dfeed || !(56..=SLOT_SIZE).contains(&size) {
        return Err("fit header");
    }
    for i in 1..size.div_ceil(512) {
        read(lba + i as u32, &mut buf[i * 512..i * 512 + 512])?;
    }
    parse(&buf[..size], bank)
}
