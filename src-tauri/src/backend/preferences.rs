use super::*;
pub(super) fn handle(ctx: &Context<'_>) -> Result<Value> {
    let b = ctx.backend;
    let channel = ctx.channel;
    // Read the live profile without building a full transaction and diff.
    // The command handler samples maximized once, after the worker completes.
    if channel == "boot" {
        let data = json!({"safeGraphics":b.safe_graphics,
            "version":PACKAGE["version"],"distribution":PACKAGE["distribution"]});
        let state = b.state.lock().map_err(|_| anyhow!("设置读取失败"))?;
        return Ok(profile::boot(&state, &data));
    }
    if channel == "settings" {
        let roots = b.view.lock().unwrap().roots.clone();
        let data =
            json!({"roots":roots,"stateFile":b.profile.join("library.json"),"userData":b.profile});
        let state = b.state.lock().map_err(|_| anyhow!("设置读取失败"))?;
        return profile::settings(&state, &data).map_err(anyhow::Error::msg);
    }
    let mut args = ctx.args.to_vec();
    if matches!(channel, "add-game" | "add-folder") {
        let title = if channel == "add-game" {
            ctx.text("添加游戏目录", "Add one game")
        } else {
            ctx.text("扫描游戏文件夹", "Scan this folder for games")
        };
        let picked = platform::request(
            ctx.app,
            "pick",
            json!({"title":title,"properties":["openDirectory"]}),
        )?;
        if picked["canceled"] == true || !picked["filePaths"][0].is_string() {
            return Ok(Value::Null);
        }
        args = vec![picked["filePaths"][0].clone()];
    }
    let mut data = json!({"safeGraphics":b.safe_graphics});
    if matches!(
        channel,
        "exclude-root" | "remove-folder" | "set-auto-scan-drives"
    ) {
        data["roots"] = json!(b.view.lock().unwrap().roots);
    }
    let mut state = b.state.lock().map_err(|_| anyhow!("设置读取失败"))?;
    let mut lean = serde_json::Map::new();
    for (key, value) in state.as_object().unwrap() {
        if !matches!(
            key.as_str(),
            "scans"
                | "posters"
                | "art"
                | "apiOverrides"
                | "reshadeProxy"
                | "optiscalerVersion"
                | "addonFiles"
        ) {
            lean.insert(key.to_owned(), value.clone());
        }
    }
    let result =
        profile::action(channel, &args, Value::Object(lean), &data).map_err(anyhow::Error::msg)?;
    let mut value = result["value"].clone();
    if result["persist"] != true {
        return Ok(value);
    }
    let mut next = state.clone();
    let fields = next.as_object_mut().unwrap();
    for key in result["deleted"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        fields.remove(key);
    }
    fields.extend(result["patch"].as_object().unwrap().clone());
    if b.save(&next).is_err() {
        drop(state);
        match channel {
            "set-rail" | "set-skin" => value["ok"] = json!(false),
            "set-safe-graphics" => value = json!({"ok":false,"on":value["on"]!=true}),
            "toggle-favorite" => {
                value = json!({"ok":false,"message":ctx.text("无法保存收藏设置","Could not save favorite setting")})
            }
            "touch" | "acknowledge-driver" => (),
            "add-folder" => bail!(ctx.text("无法保存扫描目录", "Could not save the scan folder")),
            "add-game" | "add-game-path" => {
                bail!(ctx.text("无法保存游戏目录", "Could not save the game directory"))
            }
            _ => bail!("Could not save settings"),
        }
        return Ok(value);
    }
    *state = next;
    drop(state);
    match channel {
        "set-remember-window" => desktop::remember(ctx.app, value == true),
        "set-close-to-tray" => desktop::tray_enabled(ctx.app, value == true),
        "reset-library" => b.invalidate(),
        "exclude-root" | "remove-folder" | "set-auto-scan-drives" => {
            b.view.lock().unwrap().roots = result["roots"].as_array().cloned().unwrap_or_default();
        }
        "toggle-favorite" => {
            let dir = ctx.arg(0).as_str().unwrap_or_default();
            let mut view = b.view.lock().unwrap();
            if let Some(game) = view.games.iter_mut().find(|g| {
                g["dir"]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case(dir))
            }) {
                game["favorite"] = value["favorite"].clone()
            }
        }
        _ => (),
    }
    Ok(value)
}
