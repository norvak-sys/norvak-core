//! RC1 only. Native BCrypt handles live for one opt-in export, never in a KSP.
use crate::c3d::BoundKey;
use ferrum_core::j04::key;
use std::{
    io,
    ptr::{null, null_mut},
};
use windows_sys::Win32::Security::Cryptography::*;
const SPKI_HEAD: [u8; 26] = [
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x02, 0x01, 0x06, 0x08, 0x2A,
    0x86, 0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];
fn check(status: i32) -> io::Result<()> {
    if status < 0 {
        Err(io::Error::other(format!("BCrypt P-256: {status:#x}")))
    } else {
        Ok(())
    }
}
pub(crate) struct Pair(BCRYPT_ALG_HANDLE, BCRYPT_KEY_HANDLE, Vec<u8>);
// SAFETY: single ownership is moved to the export thread. BCrypt provider
// and volatile key handles are process-local, never accessed concurrently.
#[cfg(test)]
unsafe impl Send for Pair {}
impl Drop for Pair {
    fn drop(&mut self) {
        unsafe {
            if !self.1.is_null() {
                BCryptDestroyKey(self.1);
            }
            if !self.0.is_null() {
                BCryptCloseAlgorithmProvider(self.0, 0);
            }
        }
    }
}

impl Pair {
    pub(crate) fn ephemeral() -> io::Result<Self> {
        // SAFETY: all handles are owned by p, all buffers remain live for the calls.
        unsafe {
            let mut p = Self(null_mut(), null_mut(), vec![]);
            check(BCryptOpenAlgorithmProvider(
                &mut p.0,
                BCRYPT_ECDSA_P256_ALGORITHM,
                null(),
                0,
            ))?;
            check(BCryptGenerateKeyPair(p.0, &mut p.1, 256, 0))?;
            check(BCryptFinalizeKeyPair(p.1, 0))?;
            let mut blob = [0u8; 72];
            let mut len = 0;
            check(BCryptExportKey(
                p.1,
                null_mut(),
                BCRYPT_ECCPUBLIC_BLOB,
                blob.as_mut_ptr(),
                72,
                &mut len,
                0,
            ))?;
            if len != 72
                || blob[..4] != BCRYPT_ECDSA_PUBLIC_P256_MAGIC.to_le_bytes()
                || blob[4..8] != 32u32.to_le_bytes()
            {
                return Err(io::Error::other("Invalid P-256 public key"));
            }
            p.2.extend_from_slice(&SPKI_HEAD);
            p.2.push(4);
            p.2.extend_from_slice(&blob[8..]);
            Ok(p)
        }
    }
    #[cfg(test)]
    pub(crate) fn public(&self) -> Vec<u8> {
        self.2.clone()
    }
}
impl BoundKey for Pair {
    fn fingerprint(&self) -> io::Result<[u8; 32]> {
        key::sha256(&self.2)
    }
    fn sign(&self, data: &[u8]) -> io::Result<[u8; 64]> {
        let hash = key::sha256(data)?;
        let mut signature = [0u8; 64];
        let mut len = 0;
        // SAFETY: fixed digest and P1363 buffers match P-256.
        unsafe {
            check(BCryptSignHash(
                self.1,
                null(),
                hash.as_ptr(),
                32,
                signature.as_mut_ptr(),
                64,
                &mut len,
                0,
            ))?;
        }
        if len != 64 {
            return Err(io::Error::other("Invalid P1363 length"));
        }
        Ok(signature)
    }
    fn attest(&self, record: &[u8]) -> io::Result<Option<[u8; 64]>> {
        self.sign(record).map(Some)
    }
    fn verifies(&self, data: &[u8], signature: &[u8; 64]) -> io::Result<bool> {
        let hash = key::sha256(data)?;
        // SAFETY: fixed digest and P1363 buffers match P-256.
        let status = unsafe {
            BCryptVerifySignature(self.1, null(), hash.as_ptr(), 32, signature.as_ptr(), 64, 0)
        };
        Ok(status >= 0)
    }
}
