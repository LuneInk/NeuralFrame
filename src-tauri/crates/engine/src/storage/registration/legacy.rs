//! Private registry for the optional 32-bit compatibility loader. Only
//! missing values in the application's per-game HKCU namespace are filled.
use super::*;
use crate::{hardware::enhanced::ini, review::rejected};
use winreg::{
    RegKey,
    enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WOW64_32KEY, KEY_WRITE},
};
mod script;

struct Entry {
    subkey: String,
    name: String,
    data: String,
    number: Option<u32>,
}
fn invalid(message: &str) -> anyhow::Error {
    rejected("errLegacyRegistry", message)
}
fn exists(name: &str) -> Result<bool> {
    let name = name.strip_prefix("HKCU\\").ok_or(JournalError::Unsafe)?;
    match RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(name, KEY_READ | KEY_WOW64_32KEY)
    {
        Ok(_) => Ok(true),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(invalid(&e.to_string())),
    }
}

fn publish(name: &str, entries: &[Entry]) -> Result<()> {
    let name = name.strip_prefix("HKCU\\").ok_or(JournalError::Unsafe)?;
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    for entry in entries {
        let path = format!("{name}\\{}", entry.subkey);
        let (key, _) =
            hkcu.create_subkey_with_flags(path, KEY_READ | KEY_WRITE | KEY_WOW64_32KEY)?;
        let field = if entry.name == "(Default)" {
            ""
        } else {
            entry.name.as_str()
        };
        match key.get_raw_value(field) {
            Ok(_) => continue,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        if let Some(n) = entry.number {
            key.set_value(field, &n)?;
        } else {
            key.set_value(field, &entry.data)?;
        }
    }
    Ok(())
}

pub fn prepare(
    tx: &mut Transaction,
    dir: &Path,
    profile: &Path,
    manifest: &mut Value,
) -> Result<()> {
    let prior = checked_registry(profile, tx.root(), manifest)?;
    let values = script::collect(tx, dir)?;
    if values.is_empty() {
        return Ok(());
    }
    let fresh = prior.is_none();
    let name = prior.unwrap_or_else(|| namespace(tx.root()));
    if fresh && exists(&name)? {
        return Err(invalid("已有未登记的兼容注册表，请先恢复原始文件"));
    }
    manifest["legacyRegistry"] = json!({"version":1,"owned":true,"key":name});
    if tx.preview() {
        for value in values {
            let mut args = vec!["add".to_owned(), format!("{name}\\{}", value.subkey)];
            if value.name.is_empty() || value.name == "(Default)" {
                args.push("/ve".into());
            } else {
                args.extend(["/v".into(), value.name.clone()]);
            }
            args.extend([
                "/t".to_owned(),
                if value.number.is_some() {
                    "REG_DWORD".into()
                } else {
                    "REG_SZ".into()
                },
                "/d".to_owned(),
                value.data,
                "/f".to_owned(),
                "/reg:32".to_owned(),
            ]);
            tx.external_steps
                .push(json!({"file":"reg.exe","args":args}));
        }
    } else {
        tx.defer_external("legacy-registry", None, move || {
            if fresh && exists(&name).map_err(into_journal)? {
                return Err(JournalError::Rejected(
                    "errLegacyRegistry",
                    "已有未登记的兼容注册表，请先恢复原始文件".into(),
                ));
            }
            publish(&name, &values).map_err(|_| {
                JournalError::Rejected(
                    "errLegacyRegistry",
                    "兼容注册表准备失败，可通过恢复原始文件清理后重试".into(),
                )
            })
        })?;
    }
    Ok(())
}

pub fn configure(tx: &Transaction, exe: &Path, input: &str, receipt: &Value) -> String {
    let name = exe
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    let prototype = matches!(name.as_str(), "prototype.exe" | "prototypef.exe")
        || tx.exists(&exe.with_file_name("prototypeenginef.dll"));
    let delta = matches!(
        name.as_str(),
        "df.exe" | "df2.exe" | "df3.exe" | "dflw.exe" | "dftfd.exe" | "taskforcedagger.exe"
    );
    let mut text = input.to_owned();
    for (key, data) in [
        ("CpuLimit", if prototype { "8" } else { "0" }),
        ("LegacyMemory", if delta { "1" } else { "0" }),
        ("GoldSrc", if name == "hl.exe" { "1" } else { "0" }),
    ] {
        if ini::get(&text, "Compatibility", key).is_none() {
            text = ini::set(&text, "Compatibility", key, data);
        }
    }
    let registry = receipt["key"]
        .as_str()
        .and_then(|s| s.strip_prefix("HKCU\\"))
        .unwrap_or_default();
    ini::set(&text, "Compatibility", "RegistryRoot", registry)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserve_user_tuning_without_accepting_a_user_chosen_namespace() {
        let root = tempfile::tempdir().unwrap();
        let tx = Transaction::begin(root.path(), true).unwrap();
        let exe = tx.root().join("prototypef.exe");
        let initial = configure(&tx, &exe, "", &Value::Null);
        assert_eq!(ini::get(&initial, "Compatibility", "CpuLimit"), Some("8"));
        let input = "[Compatibility]\nCpuLimit=0\nRegistryRoot=Software\\OtherApp\n";
        let current = configure(&tx, &exe, input, &Value::Null);
        assert_eq!(ini::get(&current, "Compatibility", "CpuLimit"), Some("0"));
        assert!(!current.contains("OtherApp"));
        let current = configure(&tx, &tx.root().join("DFTFD.exe"), "", &Value::Null);
        assert_eq!(
            ini::get(&current, "Compatibility", "LegacyMemory"),
            Some("1")
        );
    }
}
