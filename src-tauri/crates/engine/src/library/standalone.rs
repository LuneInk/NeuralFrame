//! Standalone Windows clients and publisher registrations.
use super::{
    Game, Registration, aliases, basename, dedupe, folders, key, recorded_directory, resolve,
};
use crate::{discovery, pe::Pe, storage};
use regex::Regex;
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
};

fn verified_client(dir: &Path, relative: &str, companion: Option<&str>) -> bool {
    if !dir.join(relative).is_file() {
        return false;
    }
    if let Some(folder) = companion
        && !storage::checked_child(dir, folder).is_ok_and(|p| p.is_dir())
    {
        return false;
    }
    storage::checked_child(dir, relative)
        .ok()
        .and_then(|path| Pe::open(&path).ok().flatten())
        .and_then(|pe| pe.bitness(false, true))
        == Some(64)
}

pub(super) fn recognize(dir: &Path, label: Option<&str>) -> Option<Game> {
    const WUWA: &str = r"Client\Binaries\Win64\Client-Win64-Shipping.exe";
    const SILVER: &str = r"Binaries\Win64\SilverPalaceClient-Win64-Shipping.exe";
    const NESTED: &str = r"SilverPalace\Binaries\Win64\SilverPalaceClient-Win64-Shipping.exe";
    let mut aliases = None;
    let (launcher, name) =
        if dir.join("StarRail.exe").is_file() && dir.join("UnityPlayer.dll").is_file() {
            aliases = Some(vec!["Honkai: Star Rail".into(), "星穹铁道".into()]);
            ("HoYoPlay / Starward", "崩坏：星穹铁道")
        } else if dir.join("Wuthering Waves Game").join(WUWA).is_file()
            || ((basename(dir).eq_ignore_ascii_case("Wuthering Waves Game")
                || dir.join("Wuthering Waves.exe").is_file())
                && dir.join(WUWA).is_file())
        {
            aliases = Some(vec!["Wuthering Waves".into(), "鳴潮".into()]);
            ("Kuro Games", "鸣潮")
        } else if verified_client(dir, "AzurPromilia.exe", Some("AzurPromilia_Data")) {
            ("Standalone", "Azur Promilia")
        } else if (basename(dir).eq_ignore_ascii_case("SilverPalace")
            && verified_client(dir, SILVER, None))
            || verified_client(dir, NESTED, Some("Engine"))
        {
            ("Standalone", "Silver Palace")
        } else {
            return None;
        };
    let mut game = Game::new(label.unwrap_or(launcher), resolve(dir), name);
    game.search_aliases = aliases.or_else(|| Some(aliases::verified_title(name).to_vec()));
    Some(game)
}

fn visit(
    dir: &Path,
    depth: u8,
    label: Option<&str>,
    seen: &mut HashSet<PathBuf>,
    games: &mut Vec<Game>,
) {
    static CONTAINER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)^(?:starward|hoyoplay|hoyo games|mihoyo|kuro(?: games)?|games?|wuthering waves(?: game)?|honkai[: ]*star rail(?: games?)?|star rail(?: games?)?|hkrpg_[a-z0-9_]+|鸣潮|崩坏[：:]?星穹铁道|米哈游|silver\s*palace(?:launcher(?:global)?)?|azur\s*promilia(?:launcher)?|白银之城|蓝色星原(?:[：:]旅谣)?)$"
    ).unwrap()
    });
    if !seen.insert(key(dir))
        || !fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir() && !m.is_symlink())
    {
        return;
    }
    if let Some(game) = recognize(dir, label) {
        games.push(game);
        return;
    }
    if depth == 0 {
        return;
    }
    for entry in folders::entries(dir).into_iter().take(512) {
        if !entry.directory {
            continue;
        }
        let child = dir.join(&entry.name);
        let label = if entry.name.eq_ignore_ascii_case("Starward") {
            Some("Starward")
        } else {
            label
        };
        // Always inspect immediate game markers, even in renamed folders.
        // Descending further requires a known launcher or client container.
        if CONTAINER.is_match(&entry.name) {
            visit(&child, depth - 1, label, seen, games);
        } else {
            let child_key = key(&child);
            if !seen.contains(&child_key)
                && let Some(game) = recognize(&child, label)
            {
                seen.insert(child_key);
                games.push(game);
            }
        }
    }
}

fn command_executable(value: &str) -> Option<PathBuf> {
    // DisplayIcon and UninstallString are data only. Do not run the command.
    static EXE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)^"([^"]+\.exe)"|^(.+?\.exe)(?:\s|,|$)"#).unwrap());
    let parts = EXE.captures(value.trim())?;
    let path = PathBuf::from(parts.get(1).or_else(|| parts.get(2))?.as_str());
    path.is_absolute().then_some(path)
}

fn netease_title(item: &Registration) -> Option<&str> {
    static STORE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^(?:Steam App|Uplay Install)\s+[0-9]+$").unwrap());
    let title = item.title.trim();
    if title.is_empty() || STORE.is_match(&item.name) {
        return None;
    }
    if !matches!(
        item.publisher.trim().to_lowercase().as_str(),
        "netease"
            | "netease games"
            | "netease, inc."
            | "netease games global"
            | "netease (hangzhou) network co., ltd."
            | "netease interactive entertainment pte. ltd."
            | "网易"
            | "网易游戏"
            | "杭州网易雷火科技有限公司"
            | "广州网易计算机系统有限公司"
            | "网易（杭州）网络有限公司"
            | "杭州网易雷火科技有限公司广州分公司"
    ) {
        return None;
    }
    if matches!(
        title.to_lowercase().as_str(),
        "永劫无间"
            | "naraka: bladepoint"
            | "燕云十六声"
            | "where winds meet"
            | "逆水寒"
            | "梦幻西游"
            | "七日世界"
            | "once human"
    ) {
        return Some(title);
    }
    let url = url::Url::parse(&item.url).ok()?;
    let host = url.host_str()?;
    (matches!(url.scheme(), "http" | "https")
        && matches!(
            host.strip_prefix("www.").unwrap_or(host),
            "yjwujian.cn"
                | "yysls.cn"
                | "16.163.com"
                | "n.163.com"
                | "xyq.163.com"
                | "qrsj.163.com"
                | "oncehuman.game"
        ))
    .then_some(title)
}

fn local_dir(dir: &Path) -> bool {
    dir.is_absolute() && !dir.to_string_lossy().starts_with(['\\', '/'])
}

fn steam_path(dir: &Path) -> bool {
    dir.components()
        .any(|part| part.as_os_str().eq_ignore_ascii_case("steamapps"))
}

fn netease_client(exe: &Path) -> bool {
    static HELPER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)launcher|uninstall|updater|crashreport|cefprocess|webview|qtwebengineprocess|cefsubprocess|loadingbay"
    ).unwrap()
    });
    !HELPER.is_match(basename(exe))
        && Pe::open(exe)
            .ok()
            .flatten()
            .and_then(|pe| pe.bitness(false, true))
            .is_some()
}

fn netease_game(record: &Registration, location: &Path, icon: Option<&Path>) -> Option<Game> {
    let name = netease_title(record)?;
    let has_location = !location.as_os_str().is_empty();
    if has_location && !local_dir(location) {
        return None;
    }
    let use_icon = icon.is_some() && (!has_location || !location.exists());
    let raw = if use_icon { icon?.parent()? } else { location };
    if !local_dir(raw) {
        return None;
    }
    let dir = resolve(raw);
    let base = basename(&dir).to_lowercase();
    if base.is_empty()
        || folders::system_dir(&base)
        || folders::library_name(&base)
        || matches!(
            base.as_str(),
            "netease" | "netease games" | "loading bay" | "网易游戏" | "common"
        )
        || steam_path(&dir)
        || !dir.symlink_metadata().ok()?.is_dir()
        || key(&recorded_directory(&dir)?) != key(&dir)
    {
        return None;
    }
    if use_icon {
        let file = icon?;
        if !file.symlink_metadata().ok()?.is_file()
            || !folders::runnable(basename(file))
            || !netease_client(file)
        {
            return None;
        }
    }
    if has_location && !folders::holds_game(&dir, 3, netease_client) {
        return None;
    }
    Some(Game::new("NetEase Games", dir, name))
}

pub(super) fn games(drives: &[PathBuf], records: &[Registration]) -> Vec<Game> {
    let mut roots: Vec<_> = drives
        .iter()
        .flat_map(|drive| {
            ["Program Files", "Program Files (x86)", "Games"].map(|name| drive.join(name))
        })
        .collect();
    let mut official = vec![];
    for record in records {
        let text = record.location.trim();
        let location = Path::new(
            text.strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .unwrap_or(text),
        );
        let icon = command_executable(&record.icon);
        if discovery::known_client(&format!("{} {}", record.name, record.title)) {
            let uninstall = command_executable(&record.uninstall);
            for dir in [
                Some(location),
                icon.as_deref().and_then(Path::parent),
                uninstall.as_deref().and_then(Path::parent),
            ]
            .into_iter()
            .flatten()
            {
                if local_dir(dir) && dir.parent().is_some() && !steam_path(dir) {
                    roots.push(resolve(dir));
                }
            }
        }
        if let Some(game) = netease_game(record, location, icon.as_deref()) {
            official.push(game);
        }
    }
    let mut seen = HashSet::new();
    let mut games = vec![];
    for root in &roots {
        visit(root, 4, None, &mut seen, &mut games);
    }
    games.extend(official);
    dedupe(games)
}
