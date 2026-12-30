//! ReShade's per-user Vulkan layer is shared between installations. Keep the
//! final owner recorded until every registry value and layer file is removed.
#[cfg(test)]
mod tests;

use super::*;
use crate::{hardware::enhanced, library::version::Version, runtime, storage::replace};
use winreg::{
    RegKey,
    enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE},
};

const REG_KEY: &str = r"Software\Khronos\Vulkan\ImplicitLayers";
const KEY: &str = r"HKCU\Software\Khronos\Vulkan\ImplicitLayers";
const FILES: [&str; 5] = [
    "ReShade64.dll",
    "ReShade64.json",
    "ReShade32.dll",
    "ReShade32.json",
    "installs.json",
];

pub fn checked_file(source: &Path, name: &str) -> Result<PathBuf> {
    let path = child(source, name)?;
    let rel = format!("reshade-vulkan/{name}");
    let expected = rows(&runtime::catalog()["packs"])
        .iter()
        .find(|pack| pack["id"] == "reshade")
        .and_then(|pack| rows(&pack["files"]).iter().find(|file| file["path"] == rel));
    ensure!(
        expected.is_some_and(|pin| path
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && pin["size"] == m.len())
            && sha256(&path).is_ok_and(|hash| pin["sha256"] == hash)),
        runtime::Missing::new(vec!["runtime:reshade".to_owned()], Vec::new())
    );
    Ok(path)
}

pub fn checked_layer(profile: &Path, manifest: &Value) -> Result<Option<PathBuf>> {
    let info = &manifest["vulkanLayer"];
    if info["owned"].is_null() || info["owned"] == false {
        return Ok(None);
    }
    Ok(Some(moves::checked_layer(profile, info).map_err(
        |err| JournalError::Rejected("errUnsafeTarget", err.to_string()),
    )?))
}

fn users(dir: &Path, preview: Option<&Transaction>) -> Result<Vec<PathBuf>> {
    let path = child(dir, "installs.json")?;
    let value: Value = if let Some(tx) = preview {
        if !tx.exists(&path) {
            return Ok(Vec::new());
        }
        tx.read_json(&path)?
    } else {
        if !path.try_exists()? {
            return Ok(Vec::new());
        }
        serde_json::from_slice(&fs::read(path)?)?
    };
    let games: Vec<PathBuf> = serde_json::from_value(value["games"].clone())?;
    ensure!(
        games.iter().all(|path| path.is_absolute()),
        "Invalid Vulkan layer ownership record"
    );
    Ok(games)
}

fn save_users(dir: &Path, games: &[PathBuf], preview: Option<&mut Transaction>) -> Result<()> {
    let path = child(dir, "installs.json")?;
    let data = json!({"version":1,"games":games});
    if let Some(tx) = preview {
        tx.preview_external(&path, None, Some(&serde_json::to_vec_pretty(&data)?))?
    } else {
        write_json(&path, &data)?
    }
    Ok(())
}

pub fn existing(mut accepts: impl FnMut(&Path) -> bool) -> Option<PathBuf> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let registry = hkcu.open_subkey_with_flags(REG_KEY, KEY_READ).ok()?;
    for (name, _) in registry.enum_values().flatten() {
        let path = Path::new(&name);
        if !path.is_absolute()
            || !name.to_lowercase().ends_with(".json")
            || registry.get_value::<u32, _>(&name).ok() != Some(0)
        {
            continue;
        }
        if path.is_file() && accepts(path) {
            return Some(path.to_owned());
        }
    }
    None
}

fn install(
    game: &Path,
    target: &Path,
    source: &Path,
    bits: u32,
    reuse: bool,
    mut preview: Option<&mut Transaction>,
) -> Result<()> {
    let mut games = users(target, preview.as_deref())?;
    if !games.iter().any(|dir| key(dir) == key(game)) {
        games.push(game.to_owned());
        save_users(target, &games, preview.as_deref_mut())?;
    }
    if reuse {
        return Ok(());
    }
    let names = &FILES[..if bits == 32 { 4 } else { 2 }];
    for name in names {
        let src = checked_file(source, name)?;
        let dest = child(target, name)?;
        if let Some(tx) = preview.as_deref_mut() {
            tx.preview_external(&dest, Some(&src), None)?
        } else {
            replace::copy_file(&src, &dest, true, true)?;
            ensure!(
                sha256(&src)? == sha256(&dest)?,
                JournalError::Rejected(
                    "errReShadePayloadMissing",
                    "请重新准备 ReShade 加载器组件。".into()
                )
            );
        }
    }
    for name in names.iter().filter(|n| n.ends_with(".json")) {
        let file = child(target, name)?;
        let mut data: Value = if let Some(tx) = preview.as_deref() {
            tx.read_json(&file)?
        } else {
            serde_json::from_slice(&fs::read(&file)?)?
        };
        ensure!(
            data.is_object() && (data["layer"].is_null() || data["layer"].is_object()),
            JournalError::Invalid
        );
        data["layer"]["library_path"] = json!(format!(".\\{}", name.replace(".json", ".dll")));
        if let Some(tx) = preview.as_deref_mut() {
            let src = child(source, name)?;
            tx.preview_external(&file, Some(&src), Some(&serde_json::to_vec_pretty(&data)?))?;
            tx.external_steps.push(json!({"file":"reg.exe","args":["add",KEY,"/v",file,"/t","REG_DWORD","/d","0","/f"]}));
        } else {
            write_json(&file, &data)?;
            let (registry, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(REG_KEY)?;
            registry
                .set_value(file.as_os_str(), &0u32)
                .context("Vulkan layer registration failed")?;
        }
    }
    Ok(())
}

pub fn register(
    tx: &mut Transaction,
    source_dir: &Path,
    profile: &Path,
    bits: u32,
    require_addon: bool,
) -> Result<Value> {
    ensure!(matches!(bits, 32 | 64), JournalError::Invalid);
    let target = moves::vulkan_directory(profile);
    let ours = target.join("ReShade64.json");
    let mut incompatible = false;
    let current = existing(|file| {
        if !require_addon {
            return key(file).contains("reshade");
        }
        if key(file) == key(&ours) {
            return true;
        }
        let info = enhanced::layer_info(file, None);
        if enhanced::addon_layer(file, bits, Some(&info), None) {
            return true;
        }
        if info["name"] == "VK_LAYER_reshade"
            || (info.is_null()
                && file
                    .file_name()
                    .is_some_and(|s| s.to_string_lossy().to_ascii_lowercase().contains("reshade")))
        {
            incompatible = true
        }
        false
    });
    ensure!(
        current.is_some() || !incompatible,
        JournalError::Rejected(
            "errReShadeHost",
            "已注册的 ReShade Vulkan 层与游戏架构或插件加载要求不匹配。".into()
        )
    );
    if let Some(file) = current.as_ref()
        && key(file) != key(&ours)
    {
        return Ok(json!({"manifest":file,"owned":false,"global":true}));
    }
    let info = json!({"manifest":ours,"owned":true,"global":true,"dir":target});
    moves::checked_layer(profile, &info)?;
    let reuse =
        require_addon && current.is_some() && enhanced::addon_layer(&ours, bits, None, None);
    if require_addon && !reuse {
        checked_file(source_dir, &format!("ReShade{bits}.dll"))?;
        checked_file(source_dir, &format!("ReShade{bits}.json"))?;
    }
    let root = tx.root().to_owned();
    if tx.preview() {
        install(&root, &target, source_dir, bits, reuse, Some(tx))?;
    } else {
        let profile = profile.to_owned();
        let proof = info.clone();
        let src = source_dir.to_owned();
        tx.defer_external(&format!("{}:{bits}", key(&ours)), None, move || {
            moves::checked_layer(&profile, &proof).map_err(into_journal)?;
            install(&root, &target, &src, bits, reuse, None).map_err(into_journal)
        })?;
    }
    Ok(info)
}

pub fn detach(tx: &mut Transaction, profile: &Path, manifest: &Value) -> Result<bool> {
    let Some(dir) = checked_layer(profile, manifest)? else {
        return Ok(false);
    };
    let mut games = users(&dir, tx.preview().then_some(tx))?;
    let before = games.len();
    games.retain(|game| key(game) != key(tx.root()));
    if games.len() == before {
        return Ok(false);
    }
    if !games.is_empty() {
        save_users(&dir, &games, tx.preview().then_some(tx))?;
        return Ok(false);
    }
    for name in ["ReShade64.json", "ReShade32.json"] {
        let file = child(&dir, name)?;
        if tx.preview() {
            tx.external_steps
                .push(json!({"file":"reg.exe","args":["delete",KEY,"/v",file,"/f"]}));
        } else {
            let result = RegKey::predef(HKEY_CURRENT_USER)
                .open_subkey_with_flags(REG_KEY, KEY_SET_VALUE)
                .and_then(|registry| registry.delete_value(file.as_os_str()));
            if let Err(err) = result
                && err.kind() != io::ErrorKind::NotFound
            {
                return Err(err).context("Vulkan layer removal failed");
            }
        }
    }
    for name in FILES {
        let file = child(&dir, name)?;
        if tx.preview() {
            if tx.exists(&file) {
                tx.preview_external(&file, None, None)?
            }
        } else {
            remove_owned(&file)?
        }
    }
    if !tx.preview() {
        remove_empty(&dir)?
    }
    Ok(true)
}

pub fn retire_dxgi(tx: &mut Transaction, manifest: &mut Value, bin: &Path) -> Result<()> {
    let file = bin.join("dxgi.dll");
    tx.relative(&file)?;
    if !tx
        .effective(&file)
        .is_some_and(|p| Version::open(&p).mentions("ReShade"))
    {
        return Ok(());
    }
    let rel = tx.track_before_write(manifest, &file, &json!({"kind":"reshade"}), None)?;
    tx.remove(&file)?;
    let target = key(Path::new(&rel));
    manifest["added"]
        .as_array_mut()
        .ok_or(JournalError::Invalid)?
        .retain(|v| key(Path::new(text(v))) != target);
    if let Some(rs) = manifest.get_mut("reshade").filter(|r| r.is_object()) {
        rs["filesAdded"] = Value::Array(
            rows(&rs["filesAdded"])
                .iter()
                .filter(|s| !text(s).eq_ignore_ascii_case("dxgi.dll"))
                .cloned()
                .collect(),
        );
        if text(&rs["file"]).eq_ignore_ascii_case("dxgi.dll") {
            rs["file"] = Value::Null;
            rs["installedByUs"] = json!(false)
        }
    }
    Ok(())
}
