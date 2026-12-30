//! Keep the title-specific NVIDIA multiplier recoverable even if the app
//! exits after changing DRS but before recording the completed transition.
mod driver;
use super::*;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use windows_sys::Win32::{
    Foundation::INVALID_HANDLE_VALUE,
    Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX},
    System::Pipes::CreateNamedPipeW,
};

fn lock() -> Result<OwnedHandle> {
    let name: Vec<_> = r"\\.\pipe\NeuralFrame-Miles-DRS-v1"
        .encode_utf16()
        .chain([0])
        .collect();
    // SAFETY: The name is NUL-terminated. A single first-instance pipe is
    // compatible with the lock held by existing Electron installations.
    unsafe {
        let pipe = CreateNamedPipeW(
            name.as_ptr(),
            FILE_FLAG_FIRST_PIPE_INSTANCE | PIPE_ACCESS_DUPLEX,
            0,
            1,
            0,
            0,
            0,
            std::ptr::null(),
        );
        ensure!(
            pipe != INVALID_HANDLE_VALUE,
            "游戏驱动倍率正在由另一个操作处理。"
        );
        Ok(OwnedHandle::from_raw_handle(pipe))
    }
}
fn paths() -> Result<(PathBuf, PathBuf)> {
    let base = std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .context("无法定位游戏倍率恢复记录。")?;
    Ok((
        child(&base, "NeuralFrame/driver-profiles/miles-steam.json")?,
        child(&base, "RTXFGManager/driver-profiles/miles-steam.json")?,
    ))
}
fn saved(path: &Path) -> Result<Value> {
    const INVALID: &str = "游戏倍率恢复记录无效。";
    if !path.try_exists()? {
        return Ok(Value::Null);
    }
    let info = path.symlink_metadata()?;
    ensure!(info.is_file() && info.len() <= 32768, INVALID);
    let data: Value = serde_json::from_slice(&fs::read(path)?)?;
    let root = Path::new(text(&data["gameDir"]));
    let exe = Path::new(text(&data["exe"]));
    ensure!(
        data["schema"] == 1
            && root.is_absolute()
            && exe.is_absolute()
            && exe
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("milesmorales.exe"))
            && ["original", "applied", "previous"].iter().all(|field| data
                .get(field)
                .is_some_and(|v| v.is_null() || v.as_u64().is_some_and(|n| n <= 15))),
        INVALID
    );
    child(root, &journal::rel_path(root, exe)?)?;
    Ok(data)
}
pub fn owns(root: &Path) -> bool {
    paths()
        .and_then(|(path, _)| saved(&path))
        .is_ok_and(|r| key(root) == key(Path::new(text(&r["gameDir"]))))
}

/// When the active game claims the driver edit, detachment must validate
/// even a damaged receipt. Unrelated games ignore such a receipt.
pub(in crate::storage) fn needs_detach(root: &Path, manifest: &Value) -> bool {
    matches!(
        manifest["graphicsRoute"]["milesProfile"],
        Value::Bool(true) | Value::Object(_)
    ) || owns(root)
}

#[derive(PartialEq)]
struct Action {
    prior: Value,
    current: Option<u32>,
    next: Option<u32>,
}
fn setting(value: &Value) -> Option<u32> {
    value.as_u64().map(|v| v as u32)
}
fn transition(prior: Value, current: Option<u32>, count: Option<u32>) -> Result<Option<Action>> {
    let managed = prior.is_object()
        && (setting(&prior["applied"]) == current || setting(&prior["previous"]) == current);
    ensure!(
        count.is_none() || !prior.is_object() || managed,
        "驱动倍率已被其他程序修改。请先选择跟随驱动默认。"
    );
    if prior.is_null() && count == current {
        return Ok(None);
    }
    let next = if count.is_some() {
        count
    } else if managed {
        setting(&prior["original"])
    } else {
        current
    };
    Ok(Some(Action {
        prior,
        current,
        next,
    }))
}
fn plan(root: &Path, exe: &Path, count: Option<u32>) -> Result<Option<Action>> {
    let (path, upstream) = paths()?;
    let prior = saved(&path)?;
    if !prior.is_null()
        && (key(root) != key(Path::new(text(&prior["gameDir"])))
            || key(exe) != key(Path::new(text(&prior["exe"]))))
    {
        ensure!(
            count.is_none(),
            "另一个《迈尔斯》游戏目录正在管理 NVIDIA 倍率。"
        );
        return Ok(None);
    }
    if count.is_none() && prior.is_null() {
        return Ok(None);
    }
    ensure!(
        !upstream.try_exists()?,
        "RTXManager 仍在管理该游戏的 NVIDIA 倍率，请先在其中还原。"
    );
    transition(
        prior,
        driver::read().context("无法读取 NVIDIA 游戏配置。")?,
        count,
    )
}
fn commit(root: &Path, exe: &Path, count: Option<u32>, action: &Action) -> Result<()> {
    let _guard = lock()?;
    ensure!(
        count.is_none() || crate::library::miles(exe),
        "Steam 游戏身份已变化，请重新扫描。"
    );
    let (path, _) = paths()?;
    ensure!(
        plan(root, exe, count)?.as_ref() == Some(action),
        "驱动配置在预览后发生了变化，请重新应用。"
    );
    let Action {
        prior,
        current,
        next,
    } = action;
    let mut receipt = json!({"schema":1,"exe":exe,"gameDir":root,"original":if prior.is_null(){json!(current)}else{prior["original"].clone()},"previous":current,"applied":next});
    if count.is_some() {
        write_json(&path, &receipt)?
    }
    if current != next {
        driver::replace(*current, *next).context("无法写入 NVIDIA 游戏配置。")?;
        if count.is_some() {
            receipt["previous"] = json!(next);
            write_json(&path, &receipt)?
        }
    }
    if count.is_none() {
        remove_owned(&path)?
    }
    Ok(())
}

fn apply(tx: &mut Transaction, exe: &Path, count: Option<u32>, immediate: bool) -> Result<bool> {
    if let Some(n) = count {
        ensure!(
            (1..=5).contains(&n) && crate::library::miles(exe),
            "Steam 游戏身份或倍率无效。"
        );
    }
    let Some(action) = plan(tx.root(), exe, count)? else {
        return Ok(false);
    };
    if tx.preview() {
        let label =
            |n: Option<u32>| n.map_or_else(|| "驱动默认".to_owned(), |n| format!("{}×", n + 1));
        tx.external_steps.push(json!({"file":"NVIDIA · MilesMorales.exe","args":[label(action.current),"→",label(action.next)]}));
    } else if immediate {
        commit(tx.root(), exe, count, &action)?;
    } else {
        let root = tx.root().to_owned();
        let exe = exe.to_owned();
        tx.defer_external("miles-driver-profile", None, move || {
            commit(&root, &exe, count, &action).map_err(into_journal)
        })?;
    }
    Ok(count.is_some())
}
pub fn schedule(tx: &mut Transaction, exe: &Path, count: Option<u32>) -> Result<bool> {
    tx.relative(exe)?;
    apply(tx, exe, count, false)
}
pub fn detach(tx: &mut Transaction) -> Result<()> {
    let (path, _) = paths()?;
    let receipt = saved(&path)?;
    if receipt.is_object() && key(tx.root()) == key(Path::new(text(&receipt["gameDir"]))) {
        apply(tx, Path::new(text(&receipt["exe"])), None, true)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_route_changes_and_restores_validate_driver_claims() {
        let game = tempfile::tempdir().unwrap();
        for claim in [json!(true), json!({"owned":true})] {
            let record = json!({"graphicsRoute":{"milesProfile":claim}});
            assert!(needs_detach(game.path(), &record));
        }
        assert!(!needs_detach(
            game.path(),
            &json!({"graphicsRoute":{"milesProfile":false}})
        ));
    }

    #[test]
    fn accepts_interrupted_apply_and_preserves_subsequent_manual_changes() {
        let r = json!({"original":null,"previous":2,"applied":3});
        for current in [2, 3] {
            assert_eq!(
                transition(r.clone(), Some(current), None)
                    .unwrap()
                    .unwrap()
                    .next,
                None
            )
        }
        assert!(transition(r.clone(), Some(5), Some(4)).is_err());
        assert_eq!(transition(r, Some(5), None).unwrap().unwrap().next, Some(5));
        assert!(transition(Value::Null, Some(2), Some(2)).unwrap().is_none());
    }
}
