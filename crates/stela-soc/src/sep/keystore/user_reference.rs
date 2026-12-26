//! User-scoped P-384 key generation. The guest supplies the access policy;
//! accept only unrestricted private use after first unlock on this device.
//! This path neither certifies a device nor accepts standalone references.
use super::super::Entropy;
use super::{
    Fields,
    dictionary::{dictionary, number, tagged},
    keybag::Keybags,
};
use crate::Result;
use alloc::vec::Vec;
use hmac::{Hmac, Mac};
use p384::{
    SecretKey,
    elliptic_curve::{bigint::U384, sec1::ToEncodedPoint},
};
use sha2::Sha384;
use stela_contracts::refuse;
use stela_formats::der::Cursor;
use zeroize::Zeroizing;

fn field<'a>(pairs: &mut Cursor<'a>, name: &[u8], tag: u32) -> Result<&'a [u8]> {
    let mut entry = Cursor(pairs.take(16)?.value);
    if entry.take(12)?.value != name {
        return Err(refuse!("SEP unexpected user reference parameter"));
    }
    let value = entry.take(tag)?.value;
    entry.end()?;
    Ok(value)
}

fn policy(bytes: &[u8]) -> Result<()> {
    let mut outer = Cursor(bytes);
    let mut pairs = Cursor(outer.take(17)?.value);
    outer.end()?;
    // The context is not evidence of authorization. Only the default ACL
    // needs no additional credential; no access groups or extra options.
    if field(&mut pairs, b"acmh", 4)?.len() != 16
        || !field(&mut pairs, b"ag", 16)?.is_empty()
        || field(&mut pairs, b"bc", 2)? != [10]
    {
        return Err(refuse!("SEP unsupported user reference scope"));
    }
    let mut external = Cursor(field(&mut pairs, b"ed", 17)?);
    let mut acl = Cursor(field(&mut external, b"acl", 17)?);
    external.end()?;
    if !matches!(field(&mut acl, b"dacl", 1)?, [0xff] | [1]) {
        return Err(refuse!("SEP user reference requires default ACL"));
    }
    acl.end()?;
    if field(&mut pairs, b"kt", 2)? != [7] || field(&mut pairs, b"o", 12)? != b"oc" {
        return Err(refuse!("SEP expected P-384 user reference creation"));
    }
    pairs.end()?;
    Ok(())
}

pub(super) fn create(
    handle: i32,
    fields: &mut Fields<'_>,
    bags: Option<&Keybags>,
    entropy: &mut dyn Entropy,
) -> Result<Vec<u8>> {
    if fields.word()? != 0 {
        return Err(refuse!("SEP unsupported user reference transport"));
    }
    let request = fields.blob()?;
    fields.end()?;
    policy(request)?;
    let root = bags
        .ok_or(refuse!("SEP missing user bags"))?
        .user_reference_root(handle)?;
    let mut salt = [0; 32];
    entropy.fill(&mut salt)?;
    descriptor(&root, &salt)
}

// A public salt identifies the pair. Reconstruct the same key from the
// bound bag without exporting a private scalar. Rejection sampling retains
// only the representative with smaller y for the compact x-only format.
fn derive(root: &[u8; 32], salt: &[u8; 32]) -> Result<SecretKey> {
    const P: U384 = U384::from_be_hex(
        "fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffeffffffff0000000000000000ffffffff",
    );
    for counter in 0..256u32 {
        let mut h = Hmac::<Sha384>::new_from_slice(root).expect("fixed key");
        h.update(b"Stela user P-384 scalar v1");
        h.update(salt);
        h.update(&counter.to_be_bytes());
        let bytes = Zeroizing::new(<[u8; 48]>::from(h.finalize().into_bytes()));
        if let Ok(key) = SecretKey::from_slice(bytes.as_ref()) {
            let point = key.public_key().to_encoded_point(false);
            let y = U384::from_be_slice(point.y().unwrap());
            if y < P.wrapping_sub(&y) {
                return Ok(key);
            }
        }
    }
    Err(refuse!("SEP compact P-384 generation failed"))
}

fn descriptor(root: &[u8; 32], salt: &[u8; 32]) -> Result<Vec<u8>> {
    let point = derive(root, salt)?.public_key().to_encoded_point(false);
    let public = point.x().unwrap();
    let mut h = Hmac::<Sha384>::new_from_slice(root).expect("fixed key");
    h.update(b"Stela user P-384 descriptor v1");
    h.update(salt);
    h.update(public);
    let mac = h.finalize().into_bytes();
    let rk = dictionary(&[
        (b"bc", number(10)),
        (b"kt", number(7)),
        (b"mac", tagged(4, &mac)),
        (b"pub", tagged(4, public)),
        (b"salt", tagged(4, salt)),
        (b"v", number(1)),
    ]);
    Ok(dictionary(&[(b"rk", rk)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(class: u8, kind: u8, allowed: u8) -> Vec<u8> {
        dictionary(&[
            (b"acmh", tagged(4, &[0; 16])),
            (b"ag", tagged(0x30, &[])),
            (b"bc", number(class)),
            (
                b"ed",
                dictionary(&[(b"acl", dictionary(&[(b"dacl", tagged(1, &[allowed]))]))]),
            ),
            (b"kt", number(kind)),
            (b"o", tagged(12, b"oc")),
        ])
    }

    #[test]
    fn only_a_complete_default_user_policy_is_accepted() {
        let bytes = request(10, 7, 0xff);
        policy(&bytes).unwrap();
        for n in 0..bytes.len() {
            assert!(policy(&bytes[..n]).is_err());
        }
        assert!(policy(&request(10, 7, 0)).is_err());
        assert!(policy(&request(13, 7, 1)).is_err());
        assert!(policy(&request(10, 4, 1)).is_err());
    }

    #[test]
    fn compact_public_key_matches_the_bag_scoped_pair() {
        let root = [1; 32];
        let salt = [2; 32];
        let blob = descriptor(&root, &salt).unwrap();
        assert_ne!(blob, descriptor(&[3; 32], &salt).unwrap());
        assert_ne!(blob, descriptor(&root, &[4; 32]).unwrap());
        let mut outer = Cursor(blob.as_slice());
        let mut fields = Cursor(outer.take(17).unwrap().value);
        let mut rk = Cursor(field(&mut fields, b"rk", 17).unwrap());
        assert_eq!(field(&mut rk, b"bc", 2).unwrap(), [10]);
        assert_eq!(field(&mut rk, b"kt", 2).unwrap(), [7]);
        assert_eq!(field(&mut rk, b"mac", 4).unwrap().len(), 48);
        let x = field(&mut rk, b"pub", 4).unwrap();
        let point = derive(&root, &salt)
            .unwrap()
            .public_key()
            .to_encoded_point(false);
        assert_eq!(x, &point.as_bytes()[1..49]);
        assert!(point.as_bytes()[49] < 128);
    }
}
