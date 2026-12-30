//! The Windows launcher probes expose a fixed set of game locations. They
//! accept no registry paths from the renderer, require no elevation, and never
//! spawn reg.exe or PowerShell.
use regex::Regex;
use std::{io, sync::LazyLock};
use windows_sys::Win32::Storage::FileSystem::GetLogicalDrives;
use winreg::{
    RegKey,
    enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE},
};

const STEAM: &str = r"Software\Valve\Steam";
const GOG: &str = r"SOFTWARE\WOW6432Node\GOG.com\Games";
const UBISOFT: &str = r"SOFTWARE\WOW6432Node\Ubisoft\Launcher\Installs";
const XBOX: &str = r"SOFTWARE\Microsoft\GamingServices\PackageRepository\Root";
const LIMIT: usize = 32_768;

#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
pub struct Registration {
    pub name: String,
    pub title: String,
    pub location: String,
    pub publisher: String,
    pub url: String,
    pub icon: String,
    pub uninstall: String,
}

fn text(key: &RegKey, name: &str) -> String {
    key.get_value::<String, _>(name)
        .unwrap_or_default()
        .trim_matches(['\0', ' ', '\t'])
        .to_owned()
}

pub fn steam_value(name: &str) -> Option<String> {
    if !matches!(name, "Language" | "SteamPath") {
        return None;
    }
    let key = RegKey::predef(HKEY_CURRENT_USER).open_subkey(STEAM).ok()?;
    let value = text(&key, name);
    (!value.is_empty()).then_some(value)
}

fn children(parent: &RegKey) -> impl Iterator<Item = (String, RegKey)> + '_ {
    parent.enum_keys().take(LIMIT).filter_map(|name| {
        let name = name.ok()?;
        let key = parent.open_subkey(&name).ok()?;
        Some((name, key))
    })
}

fn launcher(store: &str, field: &str) -> Vec<Registration> {
    let Ok(key) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(store) else {
        return Vec::new();
    };
    children(&key)
        .filter_map(|(name, subkey)| {
            let location = text(&subkey, field);
            if location.is_empty() {
                return None;
            }
            let title = if store == GOG {
                text(&subkey, "gameName")
            } else {
                String::new()
            };
            Some(Registration {
                name,
                location,
                title,
                ..Registration::default()
            })
        })
        .collect()
}

pub(crate) fn known_client(value: &str) -> bool {
    static GAMES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)Wuthering|Star.?Rail|Honkai|hkrpg|HoYoPlay|Starward|鸣潮|星穹|Silver\s*Palace|Azur\s*Promilia|白银之城|蓝色星原"
    ).unwrap()
    });
    GAMES.is_match(value)
}

fn interested(publisher: &str, name: &str, title: &str) -> bool {
    publisher.to_ascii_lowercase().contains("netease")
        || publisher.contains("网易")
        || known_client(name)
        || known_client(title)
}

fn standalone() -> Vec<Registration> {
    let mut matches = Vec::new();
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        for prefix in [r"SOFTWARE", r"SOFTWARE\WOW6432Node"] {
            let path = format!(r"{prefix}\Microsoft\Windows\CurrentVersion\Uninstall");
            let Ok(key) = RegKey::predef(hive).open_subkey(path) else {
                continue;
            };
            for (name, subkey) in children(&key) {
                let publisher = text(&subkey, "Publisher");
                let title = text(&subkey, "DisplayName");
                if !interested(&publisher, &name, &title) {
                    continue;
                }
                matches.push(Registration {
                    publisher,
                    name,
                    title,
                    url: text(&subkey, "URLInfoAbout"),
                    location: text(&subkey, "InstallLocation"),
                    icon: text(&subkey, "DisplayIcon"),
                    uninstall: text(&subkey, "UninstallString"),
                });
            }
        }
    }
    matches
}

pub fn registrations(store: &str) -> io::Result<Vec<Registration>> {
    match store {
        "gog" => Ok(launcher(GOG, "path")),
        "ubisoft" => Ok(launcher(UBISOFT, "InstallDir")),
        "standalone" => Ok(standalone()),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Unknown game store",
        )),
    }
}

fn package_roots(key: &RegKey, depth: u32, budget: &mut usize, out: &mut Vec<String>) {
    if *budget == 0 {
        return;
    }
    *budget -= 1;
    let value = text(key, "Root");
    if !value.is_empty() {
        out.push(value);
    }
    if depth >= 12 {
        return;
    }
    for (_, sub) in children(key) {
        package_roots(&sub, depth + 1, budget, out);
        if *budget == 0 {
            break;
        }
    }
}

pub fn xbox_roots() -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(key) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(XBOX) {
        let mut remaining = LIMIT;
        package_roots(&key, 0, &mut remaining, &mut out);
    }
    out
}

fn drive_roots(mask: u32) -> Vec<String> {
    (2..26)
        .filter(|n| mask & (1u32 << n) != 0)
        .map(|n| format!("{}:\\", char::from(b'A' + n)))
        .collect()
}

pub fn drives() -> Vec<String> {
    // SAFETY: GetLogicalDrives takes no inputs and returns a drive bitmask.
    drive_roots(unsafe { GetLogicalDrives() })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn store_names_and_registry_fields_are_closed_sets() {
        assert!(registrations(r"HKCU\Software").is_err());
        assert!(steam_value("Other").is_none());
        assert!(interested("网易游戏", "id", "中文游戏"));
        assert!(interested("", "Honkai Star Rail", ""));
        assert!(interested("", "", "Azur  Promilia"));
        assert!(!interested("Office", "not-a-game", "text editor"));
    }
    #[test]
    fn skips_floppy_letters_and_handles_the_last_drive() {
        assert_eq!(
            drive_roots(1 | 2 | 4 | 16 | (1 << 25)),
            [r"C:\", r"E:\", r"Z:\"]
        );
        assert!(drive_roots(0).is_empty());
    }
}
