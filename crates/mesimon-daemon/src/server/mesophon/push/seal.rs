//! Web Push content encoding. The subscription's keys never enter a relay frame.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use hkdf::Hkdf;
use ring::{
    aead, agreement, hmac,
    rand::{SecureRandom, SystemRandom},
};
use sha2::Sha256;

const SIZE: usize = 2048;
const HEADER: usize = 86;
const TAG: usize = 16;
pub(super) const LIMIT: usize = SIZE - HEADER - TAG - 1;

pub(super) fn random<const N: usize>() -> Option<[u8; N]> {
    let mut out = [0; N];
    SystemRandom::new().fill(&mut out).ok()?;
    Some(out)
}

pub(super) fn decode<const N: usize>(s: &str) -> Option<[u8; N]> {
    if s.len() != (N * 8).div_ceil(6) {
        return None;
    }
    B64.decode(s).ok()?.try_into().ok()
}

pub(super) fn topic(key: &[u8; 32], id: &[u8; 16]) -> String {
    let mut ctx = hmac::Context::with_key(&hmac::Key::new(hmac::HMAC_SHA256, key));
    ctx.update(b"mesimon/push/topic/v1\0");
    ctx.update(id);
    B64.encode(&ctx.sign().as_ref()[..16])
}

// ring validates the point during agreement, including curve membership.
fn exchange<T>(ua: &[u8], f: impl FnOnce(&[u8], &[u8]) -> T) -> Option<T> {
    if ua.len() != 65 || ua[0] != 4 {
        return None;
    }
    let curve = &agreement::ECDH_P256;
    let private = agreement::EphemeralPrivateKey::generate(curve, &SystemRandom::new()).ok()?;
    let public = private.compute_public_key().ok()?;
    agreement::agree_ephemeral(private, &agreement::UnparsedPublicKey::new(curve, ua), |shared| {
        f(public.as_ref(), shared)
    })
    .ok()
}

pub(super) fn valid(ua: &str, auth: &str) -> bool {
    decode::<16>(auth).is_some()
        && decode::<65>(ua).and_then(|point| exchange(&point, |_, _| ())).is_some()
}

pub(super) fn encrypt(ua: &str, auth: &str, plain: &[u8]) -> Option<String> {
    let ua = decode::<65>(ua)?;
    let auth = decode::<16>(auth)?;
    let salt = random::<16>()?;
    exchange(&ua, |sender, shared| {
        record(&ua, sender, shared, &auth, &salt, plain, SIZE).map(|bytes| B64.encode(bytes))
    })?
}

// RFC 8291 §3.4. rs describes the maximum encrypted record, excluding its header.
fn record(
    ua: &[u8],
    sender: &[u8],
    shared: &[u8],
    auth: &[u8],
    salt: &[u8],
    plain: &[u8],
    size: usize,
) -> Option<Vec<u8>> {
    if plain.len() + HEADER + TAG + 1 > size || size > 4096 {
        return None;
    }
    let mut ikm = [0; 32];
    Hkdf::<Sha256>::new(Some(auth), shared)
        .expand_multi_info(&[b"WebPush: info\0", ua, sender], &mut ikm)
        .ok()?;
    let hk = Hkdf::<Sha256>::new(Some(salt), &ikm);
    let mut key = [0; 16];
    let mut nonce = [0; 12];
    hk.expand(b"Content-Encoding: aes128gcm\0", &mut key).ok()?;
    hk.expand(b"Content-Encoding: nonce\0", &mut nonce).ok()?;
    let key = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_128_GCM, &key).ok()?);
    let mut bytes = Vec::with_capacity(size);
    bytes.extend_from_slice(salt);
    bytes.extend_from_slice(&4096u32.to_be_bytes());
    bytes.push(65);
    bytes.extend_from_slice(sender);
    bytes.extend_from_slice(plain);
    bytes.push(2);
    bytes.resize(size - TAG, 0);
    let tag = key
        .seal_in_place_separate_tag(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::empty(),
            &mut bytes[HEADER..],
        )
        .ok()?;
    bytes.extend_from_slice(tag.as_ref());
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rfc8291_appendix_a() {
        let b = |s| B64.decode(s).unwrap();
        let ua = b("BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4");
        let sender = b("BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8");
        let plain = b("V2hlbiBJIGdyb3cgdXAsIEkgd2FudCB0byBiZSBhIHdhdGVybWVsb24");
        let bytes = record(
            &ua,
            &sender,
            &b("kyrL1jIIOHEzg3sM2ZWRHDRB62YACZhhSlknJ672kSs"),
            &b("BTBZMqHH6r4Tts7J_aSIgg"),
            &b("DGv6ra1nlYgDCS1FRnbzlw"),
            &plain,
            HEADER + TAG + 1 + plain.len(),
        )
        .unwrap();
        assert_eq!(
            B64.encode(&bytes[HEADER..]),
            "8pfeW0KbunFT06SuDKoJH9Ql87S1QUrdirN6GcG7sFz1y1sqLgVi1VhjVkHsUoEsbI_0LpXMuGvnzQ"
        );
    }

    #[test]
    fn receiver_opens_fixed_size_records_and_rejects_tampering() {
        for n in [1, 120, LIMIT] {
            let private = agreement::EphemeralPrivateKey::generate(
                &agreement::ECDH_P256,
                &SystemRandom::new(),
            )
            .unwrap();
            let ua = private.compute_public_key().unwrap();
            let auth = [7; 16];
            let plain = vec![b'x'; n];
            let seal = || {
                B64.decode(encrypt(&B64.encode(ua.as_ref()), &B64.encode(auth), &plain).unwrap())
                    .unwrap()
            };
            let bytes = seal();
            assert_ne!(bytes, seal());
            assert_eq!(bytes.len(), SIZE);
            assert_eq!(&bytes[16..21], &[0, 0, 16, 0, 65]);
            let peer = agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, &bytes[21..86]);
            agreement::agree_ephemeral(private, &peer, |secret| {
                let mut material = [0; 32];
                Hkdf::<Sha256>::new(Some(&auth), secret)
                    .expand(
                        &[&b"WebPush: info\0"[..], ua.as_ref(), &bytes[21..86]].concat(),
                        &mut material,
                    )
                    .unwrap();
                let hk = Hkdf::<Sha256>::new(Some(&bytes[..16]), &material);
                let mut key = [0; 16];
                let mut nonce = [0; 12];
                hk.expand(b"Content-Encoding: aes128gcm\0", &mut key).unwrap();
                hk.expand(b"Content-Encoding: nonce\0", &mut nonce).unwrap();
                let open = |mut data: Vec<u8>, k: &[u8]| {
                    aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_128_GCM, k).unwrap())
                        .open_in_place(
                            aead::Nonce::assume_unique_for_key(nonce),
                            aead::Aad::empty(),
                            &mut data,
                        )
                        .map(|p| p.to_vec())
                };
                let mut data = bytes[86..].to_vec();
                let decoded = open(data.clone(), &key).unwrap();
                assert_eq!(decoded[..n], plain);
                assert_eq!(decoded[n], 2);
                assert!(decoded[n + 1..].iter().all(|b| *b == 0));
                assert!(open(data.clone(), &[0; 16]).is_err());
                data[0] ^= 1;
                assert!(open(data, &key).is_err());
            })
            .unwrap();
        }
        assert_ne!(topic(&[0; 32], &[0; 16]), topic(&[1; 32], &[0; 16]));
    }
}
