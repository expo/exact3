//! Windows Credential Manager backend (`CredReadW` / `CredWriteW` / `CredDeleteW`)
//! replacing unencrypted file storage on Windows (LLP 1198 D2; LLP 1172.009 E5).

use crate::{check_name, SecretError, TypedBackend};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;

const CRED_TYPE_GENERIC: u32 = 1;
const CRED_PERSIST_LOCAL_MACHINE: u32 = 2;
const ERROR_NOT_FOUND: u32 = 1168;
/// Win32 `CRED_MAX_CREDENTIAL_BLOB_SIZE` (5 * 512 bytes = 2560 bytes).
const CRED_MAX_CREDENTIAL_BLOB_SIZE: usize = 5 * 512;

#[repr(C)]
struct CredentialW {
    flags: u32,
    cred_type: u32,
    target_name: *mut u16,
    comment: *mut u16,
    last_written: u64,
    credential_blob_size: u32,
    credential_blob: *mut u8,
    persist: u32,
    attribute_count: u32,
    attributes: *mut std::ffi::c_void,
    target_alias: *mut u16,
    user_name: *mut u16,
}

#[link(name = "advapi32")]
extern "system" {
    fn CredReadW(
        target_name: *const u16,
        cred_type: u32,
        flags: u32,
        credential: *mut *mut CredentialW,
    ) -> i32;
    fn CredWriteW(credential: *mut CredentialW, flags: u32) -> i32;
    fn CredDeleteW(target_name: *const u16, cred_type: u32, flags: u32) -> i32;
    fn CredFree(buffer: *mut std::ffi::c_void);
}

#[link(name = "kernel32")]
extern "system" {
    fn GetLastError() -> u32;
}

pub struct WindowsCredentialBackend {
    service: String,
}

impl WindowsCredentialBackend {
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }

    fn target_wide(&self, name: &str) -> Result<Vec<u16>, SecretError> {
        check_name(name)?;
        let full = format!("{}:{name}", self.service);
        Ok(OsStr::new(&full)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect())
    }
}

impl TypedBackend for WindowsCredentialBackend {
    fn read_typed(&self, name: &str) -> Result<Option<String>, SecretError> {
        let target = self.target_wide(name)?;
        let mut cred: *mut CredentialW = std::ptr::null_mut();
        let ok = unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred) };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            if err == ERROR_NOT_FOUND {
                return Ok(None);
            }
            return Err(SecretError::Io(format!("CredReadW failed: Win32 {err}")));
        }
        let bytes = unsafe {
            let c = &*cred;
            let slice = if c.credential_blob.is_null() || c.credential_blob_size == 0 {
                &[]
            } else {
                std::slice::from_raw_parts(c.credential_blob, c.credential_blob_size as usize)
            };
            let owned = slice.to_vec();
            CredFree(cred as *mut std::ffi::c_void);
            owned
        };
        String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| SecretError::InvalidData(format!("credential `{name}` is not UTF-8")))
    }

    fn write_typed(&self, name: &str, value: Option<&str>) -> Result<(), SecretError> {
        let mut target = self.target_wide(name)?;
        let Some(value) = value else {
            let ok = unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                if err != ERROR_NOT_FOUND {
                    return Err(SecretError::Io(format!("CredDeleteW failed: Win32 {err}")));
                }
            }
            return Ok(());
        };
        let mut blob = value.as_bytes().to_vec();
        if blob.len() > CRED_MAX_CREDENTIAL_BLOB_SIZE {
            return Err(SecretError::InvalidData(format!(
                "credential `{name}` exceeds Windows Credential Manager maximum size ({CRED_MAX_CREDENTIAL_BLOB_SIZE} bytes)"
            )));
        }
        let credential_blob_size = u32::try_from(blob.len()).map_err(|_| {
            SecretError::InvalidData(format!("credential `{name}` size overflows u32"))
        })?;
        let mut user: Vec<u16> = OsStr::new(name)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut cred = CredentialW {
            flags: 0,
            cred_type: CRED_TYPE_GENERIC,
            target_name: target.as_mut_ptr(),
            comment: std::ptr::null_mut(),
            last_written: 0,
            credential_blob_size,
            credential_blob: blob.as_mut_ptr(),
            persist: CRED_PERSIST_LOCAL_MACHINE,
            attribute_count: 0,
            attributes: std::ptr::null_mut(),
            target_alias: std::ptr::null_mut(),
            user_name: user.as_mut_ptr(),
        };
        let ok = unsafe { CredWriteW(&mut cred, 0) };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            return Err(SecretError::Io(format!("CredWriteW failed: Win32 {err}")));
        }
        Ok(())
    }
}
