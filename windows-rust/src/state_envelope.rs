//! The Mac local-state envelope is also exercised on Windows with synthetic
//! keys. Operating-system key ownership lives outside this module.
use ring::{
    aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    error::Unspecified,
    rand::{SecureRandom, SystemRandom},
};

pub(crate) const PREFIX: &[u8] = b"keychain:v1:";

pub(crate) fn transform(
    secret: &[u8; 32],
    bytes: &[u8],
    encrypt: bool,
) -> Result<Vec<u8>, Unspecified> {
    let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, secret)?);
    let aad = Aad::from(PREFIX);
    if encrypt {
        let mut nonce = [0; 12];
        SystemRandom::new().fill(&mut nonce)?;
        let mut sealed = bytes.to_vec();
        key.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), aad, &mut sealed)?;
        let mut out = nonce.to_vec();
        out.extend_from_slice(&sealed);
        Ok(out)
    } else {
        let (nonce, payload) = bytes.split_at_checked(12).ok_or(Unspecified)?;
        let mut buf = payload.to_vec();
        let len = key
            .open_in_place(Nonce::try_assume_unique_for_key(nonce)?, aad, &mut buf)?
            .len();
        buf.truncate(len);
        Ok(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mac_envelope_round_trip_and_rejection() {
        let a = [7; 32];
        let b = [8; 32];
        for value in [&b""[..], b"synthetic profile", &[0xa5; 4096]] {
            let sealed = transform(&a, value, true).unwrap();
            assert_ne!(sealed, transform(&a, value, true).unwrap());
            assert_eq!(transform(&a, &sealed, false).unwrap(), value);
            assert!(transform(&b, &sealed, false).is_err());
            for len in [0, 11, 12, sealed.len() - 1] {
                assert!(transform(&a, &sealed[..len], false).is_err());
            }
            let mut altered = sealed;
            *altered.last_mut().unwrap() ^= 1;
            assert!(transform(&a, &altered, false).is_err());
        }
    }
}
