//! Minimal Windows DPAPI wrapper (`CryptProtectData` / `CryptUnprotectData`)
//! with RAII `LocalFree` cleanup and zero panics.

#![allow(unsafe_code)]

use std::ffi::c_void;

use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData,
    CryptUnprotectData,
};

struct LocalAllocGuard(*mut c_void);

impl Drop for LocalAllocGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: pointer was allocated by `CryptProtectData` or
            // `CryptUnprotectData` and must be released with `LocalFree`.
            let _ = unsafe { LocalFree(Some(HLOCAL(self.0))) };
        }
    }
}

/// Encrypt `plaintext` bound to the current Windows user account via DPAPI.
pub(super) fn protect(plaintext: &[u8]) -> Result<Vec<u8>, String> {
    let len = u32::try_from(plaintext.len())
        .map_err(|_| "DPAPI plaintext exceeds u32 length".to_owned())?;
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: len,
        pbData: plaintext.as_ptr().cast_mut(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `in_blob` points to valid memory for `plaintext.len()` bytes;
    // `out_blob` is an initialized out-parameter populated by Windows DPAPI.
    unsafe {
        CryptProtectData(
            &in_blob,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    }
    .map_err(|e| format!("DPAPI CryptProtectData failed: {e}"))?;

    let _guard = LocalAllocGuard(out_blob.pbData.cast::<c_void>());
    if out_blob.pbData.is_null() || out_blob.cbData == 0 {
        return Ok(Vec::new());
    }
    // SAFETY: `CryptProtectData` succeeded and allocated `cbData` readable bytes.
    let bytes = unsafe {
        std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize)
    };
    Ok(bytes.to_vec())
}

/// Decrypt a DPAPI ciphertext blob protected for the current Windows user.
pub(super) fn unprotect(ciphertext: &[u8]) -> Result<Vec<u8>, String> {
    let len = u32::try_from(ciphertext.len())
        .map_err(|_| "DPAPI ciphertext exceeds u32 length".to_owned())?;
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: len,
        pbData: ciphertext.as_ptr().cast_mut(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `in_blob` points to valid memory for `ciphertext.len()` bytes;
    // `out_blob` is an initialized out-parameter populated by Windows DPAPI.
    unsafe {
        CryptUnprotectData(
            &in_blob,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    }
    .map_err(|e| format!("DPAPI CryptUnprotectData failed: {e}"))?;

    let _guard = LocalAllocGuard(out_blob.pbData.cast::<c_void>());
    if out_blob.pbData.is_null() || out_blob.cbData == 0 {
        return Ok(Vec::new());
    }
    // SAFETY: `CryptUnprotectData` succeeded and allocated `cbData` readable bytes.
    let bytes = unsafe {
        std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize)
    };
    Ok(bytes.to_vec())
}
