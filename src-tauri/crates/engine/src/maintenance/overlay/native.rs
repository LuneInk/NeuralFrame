//! The overlay importer checks the DOS and COFF headers only. In particular,
//! the size limit is for add-ons, not for potentially enormous game EXEs.
use super::*;
use std::{
    io::{Read, Seek, SeekFrom},
    os::windows::fs::MetadataExt,
};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

const INVALID: &str = "Invalid Windows PE binary.";

pub(super) fn regular(file: &Path) -> io::Result<bool> {
    let stat = fs::symlink_metadata(file)?;
    Ok(stat.is_file() && stat.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0)
}
fn headers(file: &Path, addon: bool) -> Result<(fs::File, u64, u64)> {
    ensure!(regular(file)?, "Expected a regular Windows binary.");
    let mut input = fs::File::open(file)?;
    let stat = input.metadata()?;
    let size = stat.len();
    ensure!(stat.is_file() && size >= 128, INVALID);
    ensure!(
        !addon || size <= 64 * 1024 * 1024,
        "ReShade add-ons must not exceed 64 MB."
    );
    let mut dos = [0; 64];
    input.read_exact(&mut dos)?;
    let offset = u32::from_le_bytes(dos[60..].try_into()?) as u64;
    ensure!(
        dos.starts_with(b"MZ") && offset >= 64 && offset + 24 <= size,
        INVALID
    );
    input.seek(SeekFrom::Start(offset))?;
    let mut coff = [0; 24];
    input.read_exact(&mut coff)?;
    ensure!(coff.starts_with(b"PE\0\0"), INVALID);
    let bits = match u16::from_le_bytes([coff[4], coff[5]]) {
        0x8664 => 64,
        0x14c => 32,
        _ => bail!("Only x64 and x86 Windows binaries are supported."),
    };
    let dll = coff[23] & 0x20 != 0;
    let extension = file
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    if addon {
        ensure!(
            dll && extension.eq_ignore_ascii_case(&format!("addon{bits}")),
            "Choose a .addon64 or .addon32 DLL with matching architecture."
        );
    } else {
        ensure!(
            !dll && extension.eq_ignore_ascii_case("exe"),
            "Choose the game executable, not a DLL."
        );
    }
    Ok((input, size, bits))
}
pub(super) fn exe_bits(file: &Path) -> Result<u64> {
    Ok(headers(file, false)?.2)
}
pub fn builtin_ready(file: &Path) -> bool {
    headers(file, true).is_ok_and(|(_, _, bits)| bits == 64)
}
pub struct Native {
    pub architecture: u64,
    pub sha256: String,
    pub data: Vec<u8>,
}
pub fn read_native(file: &Path) -> Result<Native> {
    let (mut input, size, architecture) = headers(file, true)?;
    let mut data = vec![0; size as usize];
    input.rewind()?;
    input.read_exact(&mut data)?;
    ensure!(input.metadata()?.len() == size, INVALID);
    Ok(Native {
        architecture,
        sha256: hash(&data),
        data,
    })
}
