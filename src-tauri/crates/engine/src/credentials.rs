//! Current-user storage for the optional GitHub metadata token. No UI and
//! no machine-wide key. The JS service stores only the protected bytes.
use std::{io, ptr, slice};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
};

const MAX_RECORD: usize = 16 * 1024;

pub fn protect(clear: &[u8]) -> io::Result<Vec<u8>> {
    transform(clear, false)
}

pub fn unprotect(record: &[u8]) -> io::Result<Vec<u8>> {
    transform(record, true)
}

fn transform(bytes: &[u8], decrypt: bool) -> io::Result<Vec<u8>> {
    if bytes.is_empty() || bytes.len() > MAX_RECORD {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid record size",
        ));
    }
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: DPAPI borrows the input for the duration of the call. Both
    // functions allocate the result with LocalAlloc and set its exact length.
    unsafe {
        let ok = if decrypt {
            CryptUnprotectData(
                &input,
                ptr::null_mut(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptProtectData(
                &input,
                ptr::null(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        if output.pbData.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Empty DPAPI record",
            ));
        }
        let data = slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let result = data.to_vec();
        if decrypt {
            for byte in data {
                ptr::write_volatile(byte, 0);
            }
        }
        LocalFree(output.pbData.cast());
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_user_round_trip() {
        let value = b"neuralframe-local-test-only";
        let stored = protect(value).unwrap();
        assert!(!stored.windows(value.len()).any(|w| w == value));
        assert_eq!(unprotect(&stored).unwrap(), value);
        assert!(unprotect(b"invalid record").is_err());
        assert!(protect(&[]).is_err());
        assert!(unprotect(&vec![0; MAX_RECORD + 1]).is_err());
    }
}
