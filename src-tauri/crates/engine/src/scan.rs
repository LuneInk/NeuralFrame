//! File reads in this module never load a library or execute a game.
use aho_corasick::AhoCorasick;
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
};

const BLOCK: usize = 256 * 1024;
const MAX_PATTERNS: usize = 1024;
const MAX_NEEDLE: usize = 4096;
const MAX_TOTAL: usize = 256 * 1024;

/// Match a set of literal byte strings in a single sequential pass. Keep
/// only the suffix that can start a match spanning two blocks.
pub fn find_markers(path: &Path, patterns: &[String]) -> io::Result<Vec<String>> {
    if patterns.is_empty() {
        return Ok(Vec::new());
    }
    if patterns.len() > MAX_PATTERNS
        || patterns
            .iter()
            .any(|s| s.is_empty() || s.len() > MAX_NEEDLE || !s.is_ascii())
        || patterns.iter().map(String::len).sum::<usize>() > MAX_TOTAL
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid marker set",
        ));
    }
    let ac = AhoCorasick::new(patterns).map_err(io::Error::other)?;
    let mut file = File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a file"));
    }
    let mut remaining = metadata.len();
    let overlap = ac.max_pattern_len() - 1;
    let mut buffer = vec![0; BLOCK + overlap];
    let mut matched = vec![false; patterns.len()];
    let mut found = Vec::new();
    let mut carried = 0;
    while remaining > 0 {
        let count = remaining.min(BLOCK as u64) as usize;
        file.read_exact(&mut buffer[carried..carried + count])?;
        let end = carried + count;
        for hit in ac.find_overlapping_iter(&buffer[..end]) {
            let i = hit.pattern().as_usize();
            if !matched[i] {
                matched[i] = true;
                found.push(patterns[i].clone());
                if found.len() == patterns.len() {
                    return Ok(found);
                }
            }
        }
        carried = overlap.min(end);
        buffer.copy_within(end - carried..end, 0);
        remaining -= count as u64;
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::BTreeSet, io::Write};
    use tempfile::NamedTempFile;

    #[test]
    fn finds_prefixes_and_overlapping_matches_across_blocks() {
        let mut f = NamedTempFile::new().unwrap();
        f.write_all(&vec![0; BLOCK - 2]).unwrap();
        f.write_all(b"ababab.dll\0\xff").unwrap();
        let names = ["aba", "bab", "ababab.dll", "ab.dll", "absent", ".dll", "AB"];
        let matches = find_markers(f.path(), &names.map(str::to_owned)).unwrap();
        assert_eq!(
            BTreeSet::from_iter(matches),
            ["aba", "bab", "ababab.dll", "ab.dll", ".dll"]
                .map(str::to_owned)
                .into()
        );
    }

    #[test]
    fn incomplete_and_unreadable_inputs_dont_become_cached_negatives() {
        let d = tempfile::tempdir().unwrap();
        assert!(find_markers(&d.path().join("missing"), &["x".into()]).is_err());
        let file = NamedTempFile::new().unwrap();
        assert!(find_markers(file.path(), &["x".into()]).unwrap().is_empty());
        assert!(find_markers(file.path(), &["".into()]).is_err());
        assert!(find_markers(file.path(), &["x".repeat(MAX_NEEDLE + 1)]).is_err());
    }
}
