//! Read only typed data. No install command, registry script or path from
//! the game's VDF is ever executed. All referenced files stay below root.
use super::*;
use regex::{NoExpand, Regex};
use serde_json::Map;
use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

fn tokenize(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut chars = input.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(ch) = chars.next() {
        if ch.is_whitespace() {
            continue;
        }
        match ch {
            '/' if chars.peek() == Some(&'/') => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            '{' | '}' => tokens.push(ch.to_string()),
            '"' => {
                let mut value = String::new();
                while let Some(c) = chars.next() {
                    if c == '"' {
                        break;
                    }
                    if c == '\\'
                        && let Some(next) = chars.next_if(|c| matches!(c, '"' | '\\' | 'n' | 't'))
                    {
                        value.push(match next {
                            'n' => '\n',
                            't' => '\t',
                            other => other,
                        });
                    } else {
                        value.push(c);
                    }
                }
                tokens.push(value);
            }
            _ => {
                let mut value = ch.to_string();
                while let Some(c) =
                    chars.next_if(|c| !c.is_whitespace() && !matches!(c, '{' | '}' | '"'))
                {
                    value.push(c);
                }
                tokens.push(value);
            }
        }
    }
    tokens
}
fn parse(tokens: &[String], pos: &mut usize, depth: usize) -> Result<Value> {
    ensure!(depth <= 32, invalid("安装脚本嵌套过深"));
    let mut result = Map::new();
    while let Some(k) = tokens.get(*pos) {
        *pos += 1;
        match k.as_str() {
            "}" => break,
            "{" => continue,
            _ => {}
        }
        let Some(next) = tokens.get(*pos) else { break };
        if next == "{" {
            *pos += 1;
            let child = parse(tokens, pos, depth + 1)?;
            if let Some(Value::Object(map)) = result.get_mut(k) {
                if let Value::Object(object) = child {
                    map.extend(object);
                }
            } else {
                result.insert(k.clone(), child);
            }
        } else if next != "}" {
            *pos += 1;
            result.insert(k.clone(), json!(next));
        }
    }
    Ok(Value::Object(result))
}
fn lookup<'a>(v: &'a Value, name: &str) -> Option<&'a Value> {
    v.as_object()?
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v)
}
fn expand(input: &str, root: &Path) -> String {
    static DIR: LazyLock<Regex> = LazyLock::new(|| Regex::new("(?i)%INSTALLDIR%").unwrap());
    static DRIVE: LazyLock<Regex> = LazyLock::new(|| Regex::new("(?i)%ROOTDRIVE%").unwrap());
    let dir = root.to_string_lossy();
    let clean = dir.trim_end_matches(['\\', '/']);
    let expanded = DIR.replace_all(input, NoExpand(clean));
    DRIVE
        .replace_all(&expanded, NoExpand(clean.get(..2).unwrap_or_default()))
        .into_owned()
}
fn vendor(path: &str) -> Option<String> {
    let cleaned = path
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .replace('/', "\\");
    let mut parts = cleaned.trim_end_matches('\\').split('\\');
    let hive = match parts.next()?.to_ascii_uppercase().as_str() {
        "HKCU" | "HKEY_CURRENT_USER" => "HKCU",
        "HKLM" | "HKEY_LOCAL_MACHINE" => "HKLM",
        _ => return None,
    };
    if !parts.next()?.eq_ignore_ascii_case("SOFTWARE") {
        return None;
    }
    let mut parts = parts.peekable();
    parts.next_if(|s| s.eq_ignore_ascii_case("WOW6432Node"));
    if matches!(
        parts.peek()?.to_ascii_lowercase().as_str(),
        "microsoft" | "classes" | "policies" | "registeredapplications" | "neuralframe"
    ) {
        return None;
    }
    if parts
        .clone()
        .any(|s| matches!(s, "" | "." | "..") || s.chars().any(|v| v < ' '))
    {
        return None;
    }
    let rest = parts.collect::<Vec<_>>().join("\\");
    (rest.encode_utf16().count() <= 240).then(|| format!("{hive}\\{rest}"))
}
fn number(value: &str) -> Option<u32> {
    if let Some(hex) = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    {
        return u32::from_str_radix(hex, 16).ok();
    }
    if value.bytes().all(|v| v.is_ascii_digit()) {
        value.parse().ok()
    } else {
        None
    }
}
#[derive(Default)]
struct Script {
    values: Vec<Entry>,
    keys: HashMap<String, usize>,
}
impl Script {
    fn put(&mut self, subkey: &str, name: &str, data: String, dword: bool) -> Result<()> {
        if name.encode_utf16().count() > 256
            || name.contains(['\0', '\r', '\n'])
            || data.contains('\0')
            || data.encode_utf16().count() > 8192
        {
            return Ok(());
        }
        let number = if dword {
            let Some(value) = number(&data) else {
                return Ok(());
            };
            Some(value)
        } else {
            None
        };
        let key = format!("{subkey}\\{name}").to_lowercase();
        let entry = Entry {
            subkey: subkey.to_owned(),
            name: name.to_owned(),
            data,
            number,
        };
        if let Some(index) = self.keys.get(&key) {
            self.values[*index] = entry;
        } else {
            ensure!(self.values.len() < 512, invalid("安装脚本包含过多注册表项"));
            self.keys.insert(key, self.values.len());
            self.values.push(entry);
        }
        Ok(())
    }
    fn typed(&mut self, subkey: &str, block: &Value, dword: bool, root: &Path) -> Result<()> {
        let language = lookup(block, "english").or_else(|| lookup(block, "schinese"));
        for object in language.into_iter().chain([block]) {
            for (name, value) in object.as_object().into_iter().flatten() {
                if let Some(s) = value.as_str() {
                    self.put(subkey, name, expand(s, root), dword)?;
                }
            }
        }
        Ok(())
    }
    fn vdf(&mut self, input: &str, root: &Path) -> Result<Vec<PathBuf>> {
        let tree = parse(&tokenize(input), &mut 0, 0)?;
        let install = lookup(&tree, "InstallScript").unwrap_or(&tree);
        for (path, data) in lookup(install, "Registry")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            let Some(subkey) = vendor(path) else { continue };
            for (kind, dword) in [("string", false), ("dword", true)] {
                if let Some(block) = lookup(data, kind) {
                    self.typed(&subkey, block, dword, root)?;
                }
            }
        }
        let mut refs = Vec::new();
        if let Some(block) = lookup(install, "Run Process") {
            references(block, root, &mut refs);
        }
        Ok(refs)
    }
    fn reg(&mut self, input: &str, root: &Path) -> Result<()> {
        static VALUE: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r#"^"((?:[^"\\]|\\.)*)"\s*=\s*(.*)$"#).unwrap());
        static UNESCAPE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\\(["\\])"#).unwrap());
        let mut lines = input.lines();
        let mut current = None;
        while let Some(line) = lines.next() {
            let mut line = line.trim().to_owned();
            if line.starts_with(';') || line.is_empty() {
                continue;
            }
            while line.ends_with('\\')
                && let Some(next) = lines.next()
            {
                line.pop();
                line.push_str(next.trim());
            }
            if line.starts_with('[') && line.ends_with(']') {
                current = vendor(line[1..line.len() - 1].trim());
                continue;
            }
            let Some(path) = current.as_deref() else {
                continue;
            };
            let (name, rest) = if let Some(rest) = line.strip_prefix("@=") {
                ("(Default)".to_string(), rest.trim())
            } else if let Some(c) = VALUE.captures(&line) {
                (
                    UNESCAPE.replace_all(&c[1], "$1").into_owned(),
                    c.get(2).unwrap().as_str().trim(),
                )
            } else {
                continue;
            };
            if let Some(s) = rest.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
                self.put(
                    path,
                    &name,
                    expand(&UNESCAPE.replace_all(s, "$1"), root),
                    false,
                )?;
            } else if rest
                .get(..6)
                .is_some_and(|s| s.eq_ignore_ascii_case("dword:"))
                && let Ok(n) = u32::from_str_radix(&rest[6..], 16)
            {
                self.put(path, &name, n.to_string(), true)?;
            }
        }
        Ok(())
    }
}
fn references(value: &Value, root: &Path, files: &mut Vec<PathBuf>) {
    static REF: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)[a-z]:\\[^"<>|*?\r\n]+\.reg"#).unwrap());
    if let Some(s) = value.as_str() {
        let s = expand(s, root);
        for m in REF.find_iter(&s) {
            files.push(PathBuf::from(m.as_str()));
        }
    }
    for (_, v) in value.as_object().into_iter().flatten() {
        references(v, root, files);
    }
}
fn read(tx: &Transaction, path: &Path) -> Option<String> {
    let physical = tx.effective(path)?;
    if physical.metadata().ok()?.len() > 1024 * 1024 {
        return None;
    }
    let bytes = tx.read(path).ok()?;
    if let Some(wide) = bytes.strip_prefix(&[255, 254]) {
        Some(String::from_utf16_lossy(
            &wide
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_le_bytes)
                .collect::<Vec<_>>(),
        ))
    } else {
        Some(
            String::from_utf8_lossy(&bytes)
                .trim_start_matches('\u{feff}')
                .to_owned(),
        )
    }
}
pub(super) fn collect(tx: &Transaction, dir: &Path) -> Result<Vec<Entry>> {
    static SCRIPT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^(?:installscript|[a-z0-9_.-]+_install)\.vdf$").unwrap());
    let mut found = HashSet::new();
    let mut script = Script::default();
    for base in [tx.root(), dir] {
        if !found.insert(key(base)) {
            continue;
        }
        for file in tx.read_dir(base).unwrap_or_default() {
            if !SCRIPT.is_match(&file.file_name().unwrap_or_default().to_string_lossy()) {
                continue;
            }
            let file = tx.safe(&tx.relative(&file)?)?;
            let Some(body) = read(tx, &file) else {
                continue;
            };
            for reference in script.vdf(&body, tx.root())? {
                if !found.insert(key(&reference)) {
                    continue;
                }
                let file = tx.safe(&tx.relative(&reference)?)?;
                if let Some(body) = read(tx, &file) {
                    script.reg(&body, tx.root())?;
                }
            }
        }
    }
    Ok(script.values)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typed_vendor_values_only_and_defaults() {
        let root = Path::new(r"D:\Games\Title");
        let mut script = Script::default();
        script.vdf(r#""InstallScript" { "Registry" { "HKLM\\Software\\Vendor\\Title" { "string" { "english" { "Path" "wrong" } "Path" "%INSTALLDIR%" } "dword" { "Installed" "1" } } "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run" { "string" { "Bad" "bad.exe" } } } }"#,root).unwrap();
        assert_eq!(script.values.len(), 2);
        assert_eq!(script.values[0].data, root.to_string_lossy());
        assert_eq!(script.values[1].subkey, r"HKLM\Vendor\Title");
        script.reg("[HKEY_CURRENT_USER\\Software\\Vendor\\Game]\n@=\"hello\"\n\"Count\"=dword:00000010\n[-HKEY_LOCAL_MACHINE\\SOFTWARE\\Vendor]\n\"Delete\"=\"ignored\"",root).unwrap();
        assert_eq!(script.values.len(), 4);
        assert_eq!(script.values[2].name, "(Default)");
        assert_eq!(script.values[3].number, Some(16));
    }
    #[test]
    fn referenced_files_cannot_escape_the_game() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("Game");
        fs::create_dir(&dir).unwrap();
        let outside = root.path().join("outside.reg");
        fs::write(&outside, "").unwrap();
        fs::write(
            dir.join("installscript.vdf"),
            format!(
                r#""Run Process" {{ "Reg" {{ "command" "{}" }} }}"#,
                outside.to_string_lossy().replace('\\', "\\\\")
            ),
        )
        .unwrap();
        let tx = Transaction::begin(&dir, true).unwrap();
        assert!(collect(&tx, &dir).is_err());
    }
    #[test]
    fn reject_deep_and_system_paths() {
        let mut script = Script::default();
        assert!(
            script
                .vdf(&"branch {".repeat(40), Path::new(r"C:\Game"))
                .is_err()
        );
        for path in [
            r"HKLM\SOFTWARE\Classes\a",
            r"HKCU\SOFTWARE\WOW6432Node\Microsoft",
            r"HKLM\SOFTWARE\Vendor\..\Other",
            r"HKCU\SOFTWARE\NeuralFrame",
        ] {
            assert!(vendor(path).is_none());
        }
    }
}
