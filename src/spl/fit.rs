//! Inline, uncompressed RBoot firmware + DTB FITs. Project Ed25519 signing convention.
use ddr::{
    early::Model,
    fdt::{cell, Node, Tree},
    Region,
};
use ed25519_dalek::{Signature, VerifyingKey};
use sha2::{Digest, Sha256};
type Result<T> = core::result::Result<T, &'static str>;
pub const BL31: usize = 0x970000;
pub struct Image<'a> {
    pub bl31: Option<&'a [u8]>,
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
fn reference<'a>(n: Node<'a>, key: &str) -> Result<&'a str> {
    let val = n.text(key).ok_or("fit reference")?;
    if val.is_empty() || val.contains('/') || n.prop(key).unwrap().len() != val.len() + 1 {
        return Err("fit reference");
    }
    Ok(val)
}
pub fn parse(blob: &[u8], bank: Region) -> Result<Image<'_>> {
    if cell(blob, 4)? != blob.len() {
        return Err("fit size");
    }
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
    let configs = node(&tree, &["configurations"])?;
    let name = reference(configs, "default")?;
    let config = node(&tree, &["configurations", name])?;
    let fdt = reference(config, "fdt")?;
    let primary = reference(config, "firmware")?;
    let os = node(&tree, &["images", primary])?.text("os");
    let (uboot, bl31) = match (os, config.prop("loadables")) {
        (Some("u-boot"), None) => (primary, None),
        (Some("arm-trusted-firmware"), Some(_)) => {
            let second = reference(config, "loadables")?;
            let bytes = data(&tree, primary, "firmware")?;
            if !(4..=128 * 1024).contains(&bytes.len()) {
                return Err("fit atf size");
            }
            (second, Some(bytes))
        }
        _ => return Err("fit loadables"),
    };
    if node(&tree, &["images", uboot])?.text("os") != Some("u-boot") {
        return Err("fit config");
    }
    // Each role has a single allowed board window. No arbitrary load or entry pointers.
    let roles = [(uboot, 0x40200000), (fdt, 0x40000000), (primary, BL31)];
    for &(name, address) in &roles[..if bl31.is_some() { 3 } else { 2 }] {
        let image = node(&tree, &["images", name])?;
        for key in ["load", "entry"] {
            let required = bl31.is_some() && (key == "load" || name != fdt);
            if let Some(value) = image.prop(key) {
                if !matches!(value.len(), 4 | 8)
                    || ddr::fdt::number(value, value.len() / 4)? != address
                    || (key == "entry" && name == fdt)
                {
                    return Err("fit address");
                }
            } else if required {
                return Err("fit address");
            }
        }
    }
    let code = data(&tree, uboot, "firmware")?;
    if code.len() < 28
        || code[..4] != 0x14000006u32.to_le_bytes()
        || &code[4..12] != b"RBOOT64!"
        || code[16..20] != 3u32.to_le_bytes()
    {
        return Err("fit entry");
    }
    let dtb = data(&tree, fdt, "flat_dt")?;
    ddr::spl::check_dtb(dtb, dtb.len()).map_err(|_| "fit dtb")?;
    let dt = Tree::parse(dtb)?;
    if node(&dt, &[])?.text("compatible") != Some("fsl,imx8mp-evk") {
        return Err("dtb board");
    }
    let ram = Model::scan(&dt)?.ram()?;
    if ram.base as u64 != bank.start || ram.size as u64 != bank.bytes {
        return Err("dtb ram");
    }
    Ok(Image {
        version,
        code,
        dtb,
        bl31,
    })
}
