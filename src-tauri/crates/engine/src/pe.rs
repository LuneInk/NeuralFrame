//! Bounded PE inspection. All offsets are checked against the open file and
//! we never map executable pages or load the inspected DLL.
mod exports;
use std::{
    collections::HashSet,
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};

fn word(buf: &[u8], start: usize) -> u16 {
    u16::from_le_bytes([buf[start], buf[start + 1]])
}
fn dword(buf: &[u8], start: usize) -> u32 {
    u32::from_le_bytes([buf[start], buf[start + 1], buf[start + 2], buf[start + 3]])
}

struct Source {
    file: File,
    len: u64,
}
impl Source {
    fn read(&mut self, offset: u64, size: usize) -> io::Result<Vec<u8>> {
        let available = self.len.saturating_sub(offset).min(size as u64) as usize;
        let mut bytes = vec![0; available];
        if available != 0 {
            self.file.seek(SeekFrom::Start(offset))?;
            self.file.read_exact(&mut bytes)?;
        }
        Ok(bytes)
    }
}

#[derive(Default, Clone, Copy)]
struct Directory {
    rva: u32,
    size: u32,
}
struct Section {
    start: u32,
    logical_len: u32,
    file_len: u32,
    offset: u32,
}
pub struct Pe {
    source: Source,
    dll: bool,
    is_64: bool,
    machine: u16,
    directories: [Directory; 16],
    sections: Vec<Section>,
}

impl Pe {
    /// A non-PE file is a normal scan result, distinct from an I/O failure.
    pub fn open(path: &Path) -> io::Result<Option<Self>> {
        let file = File::open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected a file",
            ));
        }
        let mut source = Source {
            file,
            len: metadata.len(),
        };
        let dos = source.read(0, 64)?;
        if dos.len() != 64 || &dos[..2] != b"MZ" {
            return Ok(None);
        }
        let address = dword(&dos, 60) as u64;
        let header = source.read(address, 24)?;
        if header.len() != 24 || &header[..4] != b"PE\0\0" {
            return Ok(None);
        }
        let machine = word(&header, 4);
        let count = word(&header, 6) as usize;
        let opt_size = word(&header, 20) as usize;
        let dll = word(&header, 22) & 0x2000 != 0;
        let opt = source.read(address + 24, opt_size)?;
        if opt.len() < 2 || opt.len() != opt_size || count > 1024 {
            return Ok(None);
        }
        let (is_64, start) = match word(&opt, 0) {
            0x10b => (false, 96),
            0x20b => (true, 112),
            _ => return Ok(None),
        };
        let mut directories = [Directory::default(); 16];
        for (i, dir) in directories.iter_mut().enumerate() {
            let p = start + i * 8;
            if p + 8 > opt.len() {
                break;
            }
            *dir = Directory {
                rva: dword(&opt, p),
                size: dword(&opt, p + 4),
            };
        }
        let raw = source.read(address + 24 + opt_size as u64, count * 40)?;
        if raw.len() != count * 40 {
            return Ok(None);
        }
        let sections = raw
            .as_chunks::<40>()
            .0
            .iter()
            .map(|s| Section {
                logical_len: dword(s, 8),
                start: dword(s, 12),
                file_len: dword(s, 16),
                offset: dword(s, 20),
            })
            .collect();
        Ok(Some(Self {
            source,
            dll,
            is_64,
            machine,
            directories,
            sections,
        }))
    }

    pub fn bitness(&self, dll_only: bool, exe_only: bool) -> Option<u32> {
        if (dll_only && !self.dll) || (exe_only && self.dll) {
            return None;
        }
        let arch = if self.is_64 { 0x8664 } else { 0x14c };
        if (dll_only || exe_only) && self.machine != arch {
            return None;
        }
        Some(if self.is_64 { 64 } else { 32 })
    }

    fn at(&self, rva: u32) -> Option<(u64, usize)> {
        if rva == 0 {
            return None;
        }
        self.sections.iter().find_map(|s| {
            let delta = rva.checked_sub(s.start)?;
            if delta >= s.logical_len.max(s.file_len) || delta >= s.file_len {
                return None;
            }
            let offset = u64::from(s.offset) + u64::from(delta);
            let available = self
                .source
                .len
                .checked_sub(offset)?
                .min(u64::from(s.file_len - delta));
            (available > 0).then_some((offset, available as usize))
        })
    }

    pub fn imports(&mut self) -> io::Result<Vec<String>> {
        let mut names = Vec::new();
        let mut seen = HashSet::new();
        for (index, stride, name_offset) in [(1, 20, 12), (13, 32, 4)] {
            let dir = self.directories[index];
            let Some((offset, available)) = self.at(dir.rva) else {
                continue;
            };
            let size = if dir.size == 0 {
                4096
            } else {
                dir.size.min(65536)
            };
            let table = self.source.read(offset, available.min(size as usize))?;
            for descriptor in table.chunks_exact(stride) {
                let rva = dword(descriptor, name_offset);
                if rva == 0 {
                    break;
                }
                let Some((pos, max)) = self.at(rva) else {
                    continue;
                };
                let string = self.source.read(pos, 256.min(max))?;
                let end = string.iter().position(|&b| b == 0).unwrap_or(string.len());
                let name = string[..end]
                    .iter()
                    .copied()
                    .map(char::from)
                    .collect::<String>()
                    .to_lowercase();
                if !name.is_empty() && seen.insert(name.clone()) {
                    names.push(name);
                }
            }
        }
        Ok(names)
    }

    pub fn version_blob(&mut self) -> io::Result<Option<Vec<u8>>> {
        const SUBDIR: u32 = 0x8000_0000;
        let Some((base, size)) = self.at(self.directories[2].rva) else {
            return Ok(None);
        };
        let mut rel = 0usize;
        // Type (RT_VERSION), first name, first language. Never recursively
        // follow offsets even if a directory points back to itself.
        for depth in 0..3 {
            if rel + 16 > size {
                return Ok(None);
            }
            let d = self.source.read(base + rel as u64, 16)?;
            let count = usize::from(word(&d, 12)) + usize::from(word(&d, 14));
            let length = (count * 8).min(size - rel - 16);
            let entries = self.source.read(base + rel as u64 + 16, length)?;
            let Some(entry) = entries.as_chunks::<8>().0.iter().find(|&e| {
                depth != 0 || (dword(e, 0) & !SUBDIR == 16 && dword(e, 4) & SUBDIR != 0)
            }) else {
                return Ok(None);
            };
            let offset = dword(entry, 4);
            if (offset & SUBDIR != 0) != (depth != 2) {
                return Ok(None);
            }
            rel = (offset & !SUBDIR) as usize;
        }
        if rel + 16 > size {
            return Ok(None);
        }
        let data = self.source.read(base + rel as u64, 16)?;
        let len = dword(&data, 4).min(65536) as usize;
        let Some((at, max)) = self.at(dword(&data, 0)) else {
            return Ok(None);
        };
        if len == 0 || len > max {
            return Ok(None);
        }
        Ok(Some(self.source.read(at, len)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    fn u32_at(b: &mut [u8], pos: usize, val: u32) {
        b[pos..pos + 4].copy_from_slice(&val.to_le_bytes());
    }
    fn put(b: &[u8]) -> NamedTempFile {
        let mut f = NamedTempFile::new().unwrap();
        f.write_all(b).unwrap();
        f
    }
    fn fixture() -> Vec<u8> {
        let mut b = vec![0; 2048];
        b[..2].copy_from_slice(b"MZ");
        u32_at(&mut b, 60, 64);
        b[64..66].copy_from_slice(b"PE");
        u32_at(&mut b, 68, 0x00018664);
        u32_at(&mut b, 84, 240);
        u32_at(&mut b, 88, 0x20b);
        let section = 88 + 240;
        for (off, val) in [(8, 0x1000), (12, 0x1000), (16, 1536), (20, 512)] {
            u32_at(&mut b, section + off, val);
        }
        for (idx, rva, size) in [(1, 0x1000, 60), (13, 0x1070, 64), (2, 0x1200, 256)] {
            u32_at(&mut b, 200 + 8 * idx, rva);
            u32_at(&mut b, 204 + 8 * idx, size);
        }
        u32_at(&mut b, 512 + 12, 0x1100);
        u32_at(&mut b, 512 + 32, 0x1100);
        u32_at(&mut b, 512 + 0x74, 0x1110);
        b[768..777].copy_from_slice(b"D3D11.DLL");
        b[784..793].copy_from_slice(b"d3d12.dll");
        for (at, id, next) in [
            (1024, 16, 0x80000020),
            (1056, 1, 0x80000040),
            (1088, 1, 0x60),
        ] {
            u32_at(&mut b, at + 12, 1 << 16);
            u32_at(&mut b, at + 16, id);
            u32_at(&mut b, at + 20, next);
        }
        u32_at(&mut b, 1120, 0x1300);
        u32_at(&mut b, 1124, 3);
        b[1280..1283].copy_from_slice(b"abc");
        b
    }
    #[test]
    fn both_import_tables_and_version_without_loading_the_file() {
        let mut b = fixture();
        let f = put(&b);
        let mut pe = Pe::open(f.path()).unwrap().unwrap();
        assert_eq!(pe.bitness(false, true), Some(64));
        assert_eq!(pe.bitness(true, false), None);
        assert_eq!(pe.imports().unwrap(), ["d3d11.dll", "d3d12.dll"]);
        assert_eq!(pe.version_blob().unwrap().unwrap(), b"abc");
        b[87] |= 0x20;
        let dll = put(&b);
        assert_eq!(
            Pe::open(dll.path()).unwrap().unwrap().bitness(true, false),
            Some(64)
        );
        b[68] = 0;
        let mismatch = put(&b);
        assert_eq!(
            Pe::open(mismatch.path())
                .unwrap()
                .unwrap()
                .bitness(true, false),
            None
        );
    }
    #[test]
    fn bounded_truncated_input() {
        let mut data = fixture();
        for len in [0, 2, 64, 85, 90, 100, 327, 330, 367] {
            let f = put(&data[..len]);
            assert!(Pe::open(f.path()).unwrap().is_none());
        }
        u32_at(&mut data, 1044, u32::MAX);
        u32_at(&mut data, 524, u32::MAX);
        let f = put(&data);
        let mut pe = Pe::open(f.path()).unwrap().unwrap();
        assert!(pe.version_blob().unwrap().is_none());
        assert_eq!(pe.imports().unwrap(), ["d3d11.dll", "d3d12.dll"]);
    }
}
