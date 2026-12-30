//! Graphics-provider compatibility checks. Read tables as data and never
//! execute a module. The digest encodes the same tuples as the JS preview.
use super::{Directory, Pe, dword, word};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

type Export = Option<(u64, String, Vec<String>)>;
type Import = (usize, String, Vec<String>);

impl Pe {
    fn table(&mut self, rva: u32, len: usize) -> Option<Vec<u8>> {
        let (offset, remaining) = self.at(rva)?;
        if len > remaining {
            return None;
        }
        self.source.read(offset, len).ok()
    }

    fn name(&mut self, rva: u32) -> Option<String> {
        let (offset, remaining) = self.at(rva)?;
        let bytes = self.source.read(offset, remaining.min(256)).ok()?;
        let len = bytes.iter().position(|&v| v == 0).unwrap_or(bytes.len());
        if len == 0 || len >= 256 || !bytes[..len].iter().all(u8::is_ascii_graphic) {
            return None;
        }
        String::from_utf8(bytes[..len].to_vec()).ok()
    }

    fn forwarder(&self, rva: u32) -> bool {
        let Directory { rva: start, size } = self.directories[0];
        rva.checked_sub(start).is_some_and(|delta| delta < size)
    }

    fn valid_target(&mut self, rva: u32) -> bool {
        let Some((offset, remaining)) = self.at(rva) else {
            return false;
        };
        if !self.forwarder(rva) {
            return true;
        }
        let dir = self.directories[0];
        let max = (dir.size - (rva - dir.rva)) as usize;
        let Ok(bytes) = self.source.read(offset, remaining.min(max).min(4096)) else {
            return false;
        };
        let Some(end) = bytes.iter().position(|&v| v == 0) else {
            return false;
        };
        let name = &bytes[..end];
        name.iter()
            .position(|&v| v == b'.')
            .is_some_and(|dot| dot > 0 && dot + 1 < end)
            && name.iter().all(u8::is_ascii_graphic)
    }

    pub fn has_exports(&mut self, names: &[String], module: Option<&str>) -> bool {
        self.match_exports(names, module).unwrap_or(false)
    }

    fn match_exports(&mut self, names: &[String], module: Option<&str>) -> Option<bool> {
        if !self.dll || names.is_empty() || names.len() > 8192 {
            return None;
        }
        let header = self.table(self.directories[0].rva, 40)?;
        if let Some(module) = module.filter(|name| !name.is_empty())
            && !self.name(dword(&header, 12))?.eq_ignore_ascii_case(module)
        {
            return None;
        }
        let count = dword(&header, 24) as usize;
        let functions = dword(&header, 20) as usize;
        if !(1..=8192).contains(&count) || !(1..=65536).contains(&functions) {
            return None;
        }
        let table = self.table(dword(&header, 32), count * 4)?;
        let ordinals = self.table(dword(&header, 36), count * 2)?;
        let addresses = self.table(dword(&header, 28), functions * 4)?;
        let mut missing: HashSet<_> = names.iter().map(String::as_str).collect();
        for i in 0..count {
            let Some(name) = self.name(dword(&table, i * 4)) else {
                continue;
            };
            if !missing.contains(name.as_str()) {
                continue;
            }
            let index = word(&ordinals, i * 2) as usize;
            if index >= functions || !self.valid_target(dword(&addresses, index * 4)) {
                continue;
            }
            missing.remove(name.as_str());
            if missing.is_empty() {
                return Some(true);
            }
        }
        Some(false)
    }

    fn exports(&mut self) -> Option<Vec<Export>> {
        let header = self.table(self.directories[0].rva, 40)?;
        let base = u64::from(dword(&header, 16));
        let count = dword(&header, 20) as usize;
        let named = dword(&header, 24) as usize;
        if !(1..=8192).contains(&count) || named > 8192 {
            return None;
        }
        let addresses = self.table(dword(&header, 28), count * 4)?;
        let mut entries = Vec::with_capacity(count);
        for i in 0..count {
            let rva = dword(&addresses, i * 4);
            if rva == 0 {
                entries.push(None);
                continue;
            }
            self.at(rva)?;
            let forward = if self.forwarder(rva) {
                self.name(rva)?
            } else {
                String::new()
            };
            entries.push(Some((base + i as u64, forward, Vec::new())));
        }
        if named > 0 {
            let names = self.table(dword(&header, 32), named * 4)?;
            let ordinals = self.table(dword(&header, 36), named * 2)?;
            for i in 0..named {
                let target = entries.get_mut(word(&ordinals, i * 2) as usize)?.as_mut()?;
                target.2.push(self.name(dword(&names, i * 4))?);
            }
        }
        Some(entries)
    }

    fn interface_imports(&mut self) -> Option<Vec<Import>> {
        let mut imports = Vec::new();
        // Repeated thunks in a malformed file must not multiply memory or
        // turn the per-descriptor limit into millions of disk requests.
        let mut budget = 65536usize;
        for (index, stride) in [(1usize, 20), (13, 32)] {
            let dir = self.directories[index];
            if dir.rva == 0 {
                continue;
            }
            if !(stride..=65536).contains(&(dir.size as usize)) {
                return None;
            }
            let data = self.table(dir.rva, dir.size as usize)?;
            let mut terminated = false;
            for row in data.chunks_exact(stride) {
                if row.iter().all(|&n| n == 0) {
                    terminated = true;
                    break;
                }
                let delay = index == 13;
                if delay && dword(row, 0) != 1 {
                    return None;
                }
                let name = self
                    .name(dword(row, if delay { 4 } else { 12 }))?
                    .to_ascii_lowercase();
                let mut thunk = dword(row, if delay { 16 } else { 0 });
                if !delay && thunk == 0 {
                    thunk = dword(row, 16);
                }
                let mut symbols = Vec::new();
                loop {
                    if symbols.len() >= 8192 {
                        return None;
                    }
                    let slot = self.table(thunk, 8)?;
                    let value = u64::from_le_bytes(slot.try_into().ok()?);
                    if value == 0 {
                        break;
                    }
                    budget = budget.checked_sub(1)?;
                    let symbol = if value >> 63 != 0 {
                        format!("#{}", value & 0xffff)
                    } else {
                        self.name(u32::try_from(value).ok()?.checked_add(2)?)?
                    };
                    symbols.push(symbol);
                    thunk = thunk.checked_add(8)?;
                }
                if symbols.is_empty() {
                    return None;
                }
                symbols.sort_unstable();
                imports.push((index, name, symbols));
            }
            if !terminated {
                return None;
            }
        }
        if imports.is_empty() {
            return None;
        }
        imports.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        Some(imports)
    }

    pub fn interface_digest(&mut self) -> Option<String> {
        if self.bitness(true, false) != Some(64) {
            return None;
        }
        let entries = self.exports()?;
        let imports = self.interface_imports()?;
        let canonical = serde_json::to_vec(&(imports, entries)).ok()?;
        Some(format!("{:x}", Sha256::digest(canonical)))
    }
}
