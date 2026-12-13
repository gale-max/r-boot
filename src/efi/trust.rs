//! UEFI 2.11 time-based authenticated updates and SHA256/RSA Authenticode.
use super::Result;
use alloc::vec::Vec;
use cms::{
    content_info::ContentInfo,
    signed_data::{SignedData, SignerIdentifier, SignerInfo},
};
use der::{asn1::ObjectIdentifier as Oid, Decode, Encode};
use rsa::{pkcs8::DecodePublicKey, traits::PublicKeyParts, Pkcs1v15Sign, RsaPublicKey};
use sha2::{Digest, Sha256};
use x509_cert::Certificate;
type Guid = [u64; 2];
const GLOBAL: Guid = [0x11d293ca8be4df61, 0x8c2b0398e0000daa];
const DATABASE: Guid = [0x45963d3ad719b2cb, 0x6f65670ed0dabca3];
const X509: Guid = [0x4aa794e4a5c059a1, 0x72f02b5c15abb587];
const HASH: Guid = [0x4092504cc1c41626, 0x28439336f941a9ac];
const PKCS7: Guid = [0x49ee68df4aafd29d, 0xa76556377d34a98a];
const SHA: Oid = Oid::new_unwrap("2.16.840.1.101.3.4.2.1");
const RSA: Oid = Oid::new_unwrap("1.2.840.113549.1.1.1");
const RSA_SHA: Oid = Oid::new_unwrap("1.2.840.113549.1.1.11");
pub const KEYS: [&str; 4] = ["PK", "KEK", "db", "dbx"];
pub fn guid(i: usize) -> Guid {
    if i < 2 {
        GLOBAL
    } else {
        DATABASE
    }
}
fn raw(g: Guid) -> [u8; 16] {
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&g[0].to_le_bytes());
    out[8..].copy_from_slice(&g[1].to_le_bytes());
    out
}
pub fn index(id: Guid, k: &[u16; 64]) -> Option<usize> {
    KEYS.iter().enumerate().position(|(i, n)| {
        guid(i) == id
            && k.iter()
                .copied()
                .take_while(|x| *x != 0)
                .eq(n.encode_utf16())
    })
}
fn lists(mut b: &[u8], i: usize, mut visit: impl FnMut(bool, &[u8])) -> Option<()> {
    let mut count = 0;
    while !b.is_empty() {
        let h = b.get(..28)?;
        let cert = h[..16] == raw(X509);
        if !cert && (i < 2 || h[..16] != raw(HASH)) {
            return None;
        }
        let n = super::word(h, 16).ok()?;
        let stride = super::word(h, 24).ok()?;
        if super::word(h, 20).ok()? != 0
            || stride <= 16
            || (!cert && stride != 48)
            || n <= 28
            || !(n - 28).is_multiple_of(stride)
        {
            return None;
        }
        for v in b.get(28..n)?.chunks_exact(stride) {
            visit(cert, &v[16..]);
            count += 1;
        }
        b = b.get(n..)?;
    }
    (count > 0 && (i != 0 || count == 1)).then_some(())
}
fn key(c: &Certificate) -> Option<RsaPublicKey> {
    let k = RsaPublicKey::from_public_key_der(
        &c.tbs_certificate.subject_public_key_info.to_der().ok()?,
    )
    .ok()?;
    (2048..=4096).contains(&k.n().bits()).then_some(k)
}
fn signed(k: &RsaPublicKey, msg: &[u8], sig: &[u8]) -> bool {
    k.verify(Pkcs1v15Sign::new::<Sha256>(), &Sha256::digest(msg), sig)
        .is_ok()
}
fn verify(si: &SignerInfo, msg: &[u8], cert: &Certificate, pe: bool) -> Option<()> {
    let SignerIdentifier::IssuerAndSerialNumber(id) = &si.sid else {
        return None;
    };
    if id.issuer != cert.tbs_certificate.issuer
        || id.serial_number != cert.tbs_certificate.serial_number
        || si.digest_alg.oid != SHA
        || ![RSA, RSA_SHA].contains(&si.signature_algorithm.oid)
    {
        return None;
    }
    let encoded;
    let payload = if let Some(a) = &si.signed_attrs {
        let field = |oid| {
            let mut it = a.iter().filter(|v| v.oid == oid);
            let attr = it.next()?;
            if it.next().is_some() || attr.values.len() != 1 {
                return None;
            }
            attr.values.get(0)
        };
        let digest = field(Oid::new_unwrap("1.2.840.113549.1.9.4"))?
            .decode_as::<der::asn1::OctetString>()
            .ok()?;
        let kind = field(Oid::new_unwrap("1.2.840.113549.1.9.3"))?
            .decode_as::<Oid>()
            .ok()?;
        if kind
            != if pe {
                Oid::new_unwrap("1.3.6.1.4.1.311.2.1.4")
            } else {
                Oid::new_unwrap("1.2.840.113549.1.7.1")
            }
            || digest.as_bytes() != &Sha256::digest(msg)[..]
        {
            return None;
        }
        encoded = a.to_der().ok()?;
        &encoded[..]
    } else {
        if pe {
            return None;
        }
        msg
    };
    signed(&key(cert)?, payload, si.signature.as_bytes()).then_some(())
}
fn permits(esl: &[u8], i: usize, si: &SignerInfo, msg: &[u8]) -> bool {
    let mut ok = false;
    lists(esl, i, |_, v| {
        if let Ok(c) = Certificate::from_der(v) {
            ok |= verify(si, msg, &c, false).is_some()
        }
    })
    .is_some()
        && ok
}
pub fn update<'a>(
    i: usize,
    attr: u32,
    buf: &'a [u8],
    prev: u64,
    db: [&[u8]; 4],
) -> Option<(u64, &'a [u8])> {
    let t = buf.get(..16)?;
    let year = super::half(t, 0).ok()? as u32;
    if !(1900..=9999).contains(&year)
        || !(1..=12).contains(&t[2])
        || t[3] == 0
        || t[3] as u32 > super::runtime::days(year, t[2] as u32)
        || t[4] > 23
        || t[5] > 59
        || t[6] > 59
        || t[7..] != [0; 9]
    {
        return None;
    }
    let stamp = t[2..7]
        .iter()
        .fold(year as u64, |n, b| (n << 8) | *b as u64);
    let n = super::word(buf, 16).ok()?;
    if stamp <= prev
        || n < 24
        || buf.get(20..24)? != [0, 2, 0xf1, 0x0e]
        || buf.get(24..40)? != raw(PKCS7)
    {
        return None;
    }
    let val = buf.get(16 + n..)?;
    if !val.is_empty() {
        let mut valid = true;
        lists(val, i, |is_cert, der| {
            if is_cert {
                valid &= Certificate::from_der(der)
                    .ok()
                    .and_then(|c| key(&c))
                    .is_some()
            }
        })?;
        if !valid {
            return None;
        }
    }
    if !db[0].is_empty() {
        // efitools emits bare SignedData. Other writers wrap it in ContentInfo.
        let sig = buf.get(40..16 + n)?;
        let sd = if let Ok(sd) = SignedData::from_der(sig) {
            sd
        } else {
            let ci = ContentInfo::from_der(sig).ok()?;
            if ci.content_type != Oid::new_unwrap("1.2.840.113549.1.7.2") {
                return None;
            }
            ci.content.decode_as::<SignedData>().ok()?
        };
        if sd.signer_infos.0.len() != 1
            || sd.encap_content_info.econtent.is_some()
            || sd.encap_content_info.econtent_type != Oid::new_unwrap("1.2.840.113549.1.7.1")
        {
            return None;
        }
        let si = sd.signer_infos.0.get(0)?;
        let mut msg: Vec<u8> = KEYS[i].encode_utf16().flat_map(u16::to_le_bytes).collect();
        msg.extend(raw(guid(i)));
        msg.extend(attr.to_le_bytes());
        msg.extend(t);
        msg.extend(val);
        if !(permits(db[0], 0, si, &msg) || i >= 2 && permits(db[1], 1, si, &msg)) {
            return None;
        }
    }
    Some((stamp, val))
}
pub fn image(src: &[u8], allow: &[u8], deny: &[u8]) -> Result<()> {
    use sha_new::Digest;
    let pe = object::read::pe::PeFile64::parse(src).map_err(|_| "PE format")?;
    let mut h = sha_new::Sha256::new();
    authenticode::authenticode_digest(&pe, &mut h).map_err(|_| "PE digest")?;
    let hash = h.finalize();
    let mut ok = false;
    let mut revoked = false;
    for (esl, state) in [(deny, &mut revoked), (allow, &mut ok)] {
        if !esl.is_empty() {
            lists(esl, 2, |cert, v| *state |= !cert && v == &hash[..]).ok_or("EFI database")?
        }
    }
    if let Some(entries) =
        authenticode::AttributeCertificateIterator::new(&pe).map_err(|_| "PE table")?
    {
        for entry in entries {
            let item = entry.map_err(|_| "PE certificate")?;
            let sig = item
                .get_authenticode_signature()
                .map_err(|_| "Authenticode format")?;
            if sig.digest_algorithm().oid != SHA || sig.digest() != &hash[..] {
                return Err("Authenticode digest");
            }
            let msg = sig.encapsulated_content().ok_or("Authenticode content")?;
            for c in sig.certificates() {
                if verify(sig.signer_info(), msg, c, true).is_none() {
                    continue;
                }
                for (esl, state) in [(deny, &mut revoked), (allow, &mut ok)] {
                    if esl.is_empty() {
                        continue;
                    }
                    lists(esl, 2, |is_cert, v| {
                        if !is_cert {
                            return;
                        }
                        if c.to_der().is_ok_and(|b| b == v) {
                            *state = true;
                            return;
                        }
                        if let Ok(ca) = Certificate::from_der(v) {
                            if ca.tbs_certificate.subject == c.tbs_certificate.issuer
                                && c.signature_algorithm.oid == RSA_SHA
                                && c.tbs_certificate.signature == c.signature_algorithm
                            {
                                if let (Some(k), Ok(msg), Some(sig)) =
                                    (key(&ca), c.tbs_certificate.to_der(), c.signature.as_bytes())
                                {
                                    *state |= signed(&k, &msg, sig)
                                }
                            }
                        }
                    })
                    .ok_or("EFI database")?;
                }
            }
        }
    }
    if revoked {
        Err("dbx revoked")
    } else if !ok {
        Err("not trusted by db")
    } else {
        Ok(())
    }
}
