//! The Windows Credential Manager record behind `WinCredStore`: one generic credential named
//! [`target`], persisted for this user on this machine, the counterpart of the Secret Service
//! record on Linux. The token is stored as its ASCII bytes and never logged.

use std::ffi::c_void;
use std::iter::once;

use anyhow::{bail, Context, Result};
use windows_sys::Win32::Foundation::{GetLastError, ERROR_NOT_FOUND};
use windows_sys::Win32::Security::Credentials::{
    CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE,
    CRED_TYPE_GENERIC,
};

use super::{Token, ACCOUNT_ORIGIN};

/// `keldurn-linux/https://play.keldurn.com`, NUL-terminated UTF-16.
///
/// The target keeps the pre-rename name on purpose: installs already hold their session under
/// it, and a changed value would sign every Windows player out.
fn target() -> Vec<u16> {
    format!("keldurn-linux/{ACCOUNT_ORIGIN}")
        .encode_utf16()
        .chain(once(0))
        .collect()
}

pub(super) fn load() -> Result<Option<Token>> {
    let target = target();
    let mut credential: *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: `target` is NUL-terminated and outlives the call; on success the system allocates
    // `credential`, released with `CredFree` below.
    if unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential) } == 0 {
        // SAFETY: no preconditions; read straight after the failed call.
        let error = unsafe { GetLastError() };
        if error == ERROR_NOT_FOUND {
            return Ok(None);
        }
        bail!("session credential store is unavailable (error {error})");
    }
    // SAFETY: `CredReadW` succeeded, so `credential` is a valid `CREDENTIALW` whose blob holds
    // `CredentialBlobSize` bytes; they are copied out before the single `CredFree`.
    let bytes = unsafe {
        let record = &*credential;
        let bytes = if record.CredentialBlob.is_null() {
            Vec::new()
        } else {
            std::slice::from_raw_parts(record.CredentialBlob, record.CredentialBlobSize as usize)
                .to_vec()
        };
        CredFree(credential as *const c_void);
        bytes
    };
    let value = String::from_utf8(bytes).context("invalid credential record")?;
    Token::parse(value.trim()).map(Some)
}

pub(super) fn save(token: &Token) -> Result<()> {
    let mut target = target();
    let mut blob = token.expose().as_bytes().to_vec();
    // SAFETY: every `CREDENTIALW` field is an integer or a pointer, for which zero is valid
    // (no flags, no comment, alias, user name or attributes).
    let mut credential: CREDENTIALW = unsafe { std::mem::zeroed() };
    credential.Type = CRED_TYPE_GENERIC;
    credential.TargetName = target.as_mut_ptr();
    credential.CredentialBlobSize = u32::try_from(blob.len()).context("session is too large")?;
    credential.CredentialBlob = blob.as_mut_ptr();
    credential.Persist = CRED_PERSIST_LOCAL_MACHINE;
    // SAFETY: the record's pointers refer to the live local buffers above for the whole call.
    if unsafe { CredWriteW(&credential, 0) } == 0 {
        // SAFETY: no preconditions; read straight after the failed call.
        let error = unsafe { GetLastError() };
        bail!("session was not saved in the credential store (error {error})");
    }
    Ok(())
}

pub(super) fn clear() -> Result<()> {
    let target = target();
    // SAFETY: `target` is NUL-terminated and outlives the call.
    if unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
        // SAFETY: no preconditions; read straight after the failed call.
        let error = unsafe { GetLastError() };
        if error != ERROR_NOT_FOUND {
            bail!("session could not be removed from the credential store (error {error})");
        }
    }
    Ok(())
}
