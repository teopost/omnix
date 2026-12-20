//! Primitive crittografiche per l'autenticazione VNC (DES, AES-128, MD5, numeri casuali).
//! Windows: CNG (BCrypt), come prima. Altri sistemi: crate RustCrypto e `getrandom`.

#[cfg(windows)]
mod imp {
    use windows::Win32::Security::Cryptography::*;

    /// Cifratura a blocchi in modalità ECB (DES o AES) con la CNG di Windows.
    fn ecb_encrypt(alg_id: windows::core::PCWSTR, key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
        unsafe {
            let mut alg = BCRYPT_ALG_HANDLE::default();
            BCryptOpenAlgorithmProvider(&mut alg, alg_id, None, BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0)).ok().ok()?;
            let mode: Vec<u16> = "ChainingModeECB\0".encode_utf16().collect();
            let mode_bytes = std::slice::from_raw_parts(mode.as_ptr() as *const u8, mode.len() * 2);
            let ok = BCryptSetProperty(alg.into(), BCRYPT_CHAINING_MODE, mode_bytes, 0).is_ok();
            let mut out = vec![0u8; data.len()];
            let mut done = false;
            if ok {
                let mut hkey = BCRYPT_KEY_HANDLE::default();
                if BCryptGenerateSymmetricKey(alg, &mut hkey, None, key, 0).is_ok() {
                    let mut written = 0u32;
                    done = BCryptEncrypt(hkey, Some(data), None, None, Some(&mut out), &mut written, BCRYPT_FLAGS(0)).is_ok() && written as usize == data.len();
                    let _ = BCryptDestroyKey(hkey);
                }
            }
            let _ = BCryptCloseAlgorithmProvider(alg, 0);
            done.then_some(out)
        }
    }

    pub fn des_ecb(key: &[u8; 8], data: &[u8; 16]) -> Option<[u8; 16]> {
        ecb_encrypt(BCRYPT_DES_ALGORITHM, key, data)?.try_into().ok()
    }

    pub fn aes128_ecb(key: &[u8; 16], data: &[u8]) -> Option<Vec<u8>> {
        ecb_encrypt(BCRYPT_AES_ALGORITHM, key, data)
    }

    pub fn md5(data: &[u8]) -> Option<[u8; 16]> {
        let mut out = [0u8; 16];
        unsafe { BCryptHash(BCRYPT_MD5_ALG_HANDLE, None, data, &mut out) }.is_ok().then_some(out)
    }

    pub fn random(buf: &mut [u8]) -> bool {
        unsafe { BCryptGenRandom(None, buf, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.is_ok()
    }
}

#[cfg(not(windows))]
mod imp {
    use aes::cipher::{BlockEncrypt, KeyInit};

    pub fn des_ecb(key: &[u8; 8], data: &[u8; 16]) -> Option<[u8; 16]> {
        let c = des::Des::new_from_slice(key).ok()?;
        let mut out = *data;
        for b in out.chunks_exact_mut(8) {
            c.encrypt_block(b.into());
        }
        Some(out)
    }

    pub fn aes128_ecb(key: &[u8; 16], data: &[u8]) -> Option<Vec<u8>> {
        if data.len() % 16 != 0 {
            return None;
        }
        let c = aes::Aes128::new_from_slice(key).ok()?;
        let mut out = data.to_vec();
        for b in out.chunks_exact_mut(16) {
            c.encrypt_block(b.into());
        }
        Some(out)
    }

    pub fn md5(data: &[u8]) -> Option<[u8; 16]> {
        use md5::Digest;
        Some(md5::Md5::digest(data).into())
    }

    pub fn random(buf: &mut [u8]) -> bool {
        getrandom::fill(buf).is_ok()
    }
}

pub use imp::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_vectors() {
        // MD5("abc")
        assert_eq!(md5(b"abc").unwrap()[..4], [0x90, 0x01, 0x50, 0x98]);
        // FIPS-197 C.1: AES-128
        let key: [u8; 16] = core::array::from_fn(|i| i as u8);
        let pt: Vec<u8> = (0..16).map(|i| (i * 0x11) as u8).collect();
        let ct = aes128_ecb(&key, &pt).unwrap();
        assert_eq!(ct[..4], [0x69, 0xc4, 0xe0, 0xd8]);
        // DES: chiave 133457799BBCDFF1, testo 0123456789ABCDEF -> 85E813540F0AB405
        let k = [0x13, 0x34, 0x57, 0x79, 0x9B, 0xBC, 0xDF, 0xF1];
        let mut d = [0u8; 16];
        d[..8].copy_from_slice(&[0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF]);
        d[8..].copy_from_slice(&[0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF]);
        let e = des_ecb(&k, &d).unwrap();
        assert_eq!(e[..8], [0x85, 0xE8, 0x13, 0x54, 0x0F, 0x0A, 0xB4, 0x05]);
        assert_eq!(e[..8], e[8..]);
    }
}
