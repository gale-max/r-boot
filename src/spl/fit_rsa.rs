//! mkimage configuration signatures, SHA-256 and PKCS#1 v1.5.
//! Rebuild the signed set from the configuration, never from untrusted hashed-nodes.
use super::{cell, node, reference, Result, Tree};
use crypto_bigint::{
    modular::runtime_mod::{DynResidue, DynResidueParams},
    Encoding, U2048, U4096, U64,
};
use sha2::{Digest, Sha256};

fn check(modulus: &[u8], signature: &[u8], digest: &[u8]) -> Result<()> {
    let size = modulus.len();
    if !matches!(size, 256 | 512)
        || modulus[0] & 128 == 0
        || modulus[size - 1] & 1 == 0
        || signature.len() != size
        || signature >= modulus
    {
        return Err("fit rsa encoding");
    }
    let mut expected = [0xff; 512];
    let expected = &mut expected[..size];
    expected[..2].copy_from_slice(&[0, 1]);
    expected[size - 52..size - 32].copy_from_slice(&[
        0, 0x30, 0x31, 0x30, 0x0d, 6, 9, 0x60, 0x86, 0x48, 1, 0x65, 3, 4, 2, 1, 5, 0, 4, 32,
    ]);
    expected[size - 32..].copy_from_slice(digest);
    macro_rules! verify {
        ($n:ty) => {{
            let params = DynResidueParams::new(&<$n>::from_be_slice(modulus));
            let base = DynResidue::new(&<$n>::from_be_slice(signature), params);
            base.pow_bounded_exp(&U64::from_u64(65537), 17)
                .retrieve()
                .to_be_bytes()
                .as_slice()
                == expected
        }};
    }
    if match size {
        256 => verify!(U2048),
        _ => verify!(U4096),
    } {
        Ok(())
    } else {
        Err("fit rsa signature")
    }
}

fn cstr(bytes: &[u8]) -> Result<&[u8]> {
    Ok(&bytes[..bytes.iter().position(|&v| v == 0).ok_or("fit rsa string")?])
}

// Hash FDT tokens in wire order. Include immediate child delimiters, but
// only include properties of the selected nodes. Payloads use signed hashes.
fn regions(blob: &[u8], selected: &[usize], len: usize) -> Result<[u8; 32]> {
    let offset = cell(blob, 12)?;
    if len == 0 || len > cell(blob, 32)? {
        return Err("fit rsa strings");
    }
    let strings = blob
        .get(offset..offset + cell(blob, 32)?)
        .ok_or("fit rsa strings")?;
    let mut hash = Sha256::new();
    let mut stack = [0u8; ddr::fdt::DEPTH + 1];
    let mut depth = 0;
    let mut i = cell(blob, 8)?;
    let end = i + cell(blob, 36)?;
    loop {
        let begin = i;
        let token = cell(blob, i)?;
        i += 4;
        let include = match token {
            1 => {
                let name = cstr(blob.get(i..end).ok_or("fit rsa node")?)?;
                i += (name.len() + 1).next_multiple_of(4);
                let parent = stack[depth];
                depth += 1;
                *stack.get_mut(depth).ok_or("fit rsa depth")? = if selected.contains(&i) {
                    2
                } else {
                    parent.saturating_sub(1)
                };
                stack[depth] > 0
            }
            2 if depth > 0 => {
                depth -= 1;
                stack[depth + 1] > 0
            }
            3 => {
                let size = cell(blob, i)?;
                let at = cell(blob, i + 4)?;
                let property = cstr(strings.get(at..).ok_or("fit rsa property")?)?;
                i += 8 + size.next_multiple_of(4);
                let signed = stack[depth] == 2
                    && !matches!(
                        property,
                        b"data" | b"data-size" | b"data-position" | b"data-offset"
                    );
                if signed && at + property.len() >= len {
                    return Err("fit rsa property name");
                }
                signed
            }
            4 => stack[depth] == 2,
            9 if depth == 0 && i == end => true,
            _ => return Err("fit rsa token"),
        };
        if include {
            hash.update(blob.get(begin..i).ok_or("fit rsa region")?)
        }
        if token == 9 {
            break;
        }
    }
    hash.update(&strings[..len]);
    Ok(hash.finalize().into())
}

pub(super) fn verify(blob: &[u8], tree: &Tree<'_>) -> Result<()> {
    let control = Tree::parse(include_bytes!(env!("SPL_DTB")))?;
    let key = node(&control, &["signature", "key-dev"])?;
    let name = reference(node(tree, &["configurations"])?, "default")?;
    let config = node(tree, &["configurations", name])?;
    let sig = node(tree, &["configurations", name, "signature-1"])?;
    let modulus = key.prop("rsa,modulus").ok_or("fit rsa key")?;
    let algorithm = match modulus.len() {
        256 => "sha256,rsa2048",
        512 => "sha256,rsa4096",
        _ => return Err("fit rsa bits"),
    };
    if reference(sig, "algo")? != algorithm
        || reference(sig, "key-name-hint")? != "dev"
        || key.text("required") != Some("conf")
        || key.text("algo") != Some(algorithm)
        || key.prop("rsa,exponent") != Some(&65537u64.to_be_bytes())
        || !matches!(sig.prop("padding"), None | Some(b"pkcs-1.5\0"))
    {
        return Err("fit rsa policy");
    }
    let mut selected = [0usize; 8];
    selected[0] = node(tree, &[])?.insert;
    selected[1] = config.insert;
    let mut count = 2;
    for field in ["firmware", "loadables", "fdt"] {
        if field == "loadables" && config.prop(field).is_none() {
            continue;
        }
        let image = reference(config, field)?;
        selected[count] = node(tree, &["images", image])?.insert;
        selected[count + 1] = node(tree, &["images", image, "hash-1"])?.insert;
        count += 2;
    }
    let strings = sig.prop("hashed-strings").ok_or("fit rsa strings")?;
    if strings.len() != 8 || cell(strings, 0)? != 0 {
        return Err("fit rsa strings");
    }
    let digest = regions(blob, &selected[..count], cell(strings, 4)?)?;
    check(modulus, sig.prop("value").ok_or("fit rsa value")?, &digest)
}
