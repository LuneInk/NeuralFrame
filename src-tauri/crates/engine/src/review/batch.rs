//! Only packages already in the trusted local catalog participate in a batch.
//! Each game's request and signature remain private until the batch is consumed.
use super::*;
use crate::{
    components::{Library, patches::Index, updates, withdrawn},
    library::{compare_names, compatibility, moves::assert_move_complete},
    maintenance::locations,
    storage::{preflight::game_images_in_use, restore::has_pending_recovery},
};
use regex::Regex;
use std::{
    cmp::Ordering,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};
use uuid::Uuid;

const SAFE: [&str; 7] = [
    "dlss-sr",
    "dlss-fg",
    "dlss-rr",
    "renodx-nr",
    "renodx-multipass",
    "mfg-renodx",
    "feeder",
];
const EXPIRED: &str = "批量升级预览已过期，请重新检查。";
const INTERRUPTED: &str = "有中断的操作待恢复，请先在单游戏页处理。";
const ANTI: &str = "检测到反作弊组件，请在单游戏页单独确认。";
const RUNNING: &str = "游戏正在运行，请先关闭游戏。";
fn numeric(s: &str) -> &str {
    static DIGITS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[0-9]+(\.[0-9]+){1,3}").unwrap());
    DIGITS.find(s).map(|m| m.as_str()).unwrap_or(s)
}
fn file_key(row: &Value, field: &str) -> String {
    format!(
        "{}/{}",
        text(&row[field]).to_lowercase(),
        row["bitness"].as_u64().unwrap_or_default()
    )
}
fn file_version<'a>(p: &'a Value, targets: &HashSet<String>) -> Option<&'a str> {
    static NUMBER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[0-9]+\.[0-9]+\.[0-9]+(\.[0-9]+)?$").unwrap());
    rows(&p["files"])
        .iter()
        .filter(|f| targets.contains(&file_key(f, "rel")))
        .map(|f| text(&f["version"]))
        .find(|v| NUMBER.is_match(v))
}
fn compare(a: &Value, b: &Value, files: &HashSet<String>) -> Ordering {
    let left = file_version(a, files);
    let right = file_version(b, files);
    match (left, right) {
        (Some(_), None) => return Ordering::Less,
        (None, Some(_)) => return Ordering::Greater,
        (Some(a), Some(b)) if selection::newer(a, b) => return Ordering::Less,
        (Some(a), Some(b)) if selection::newer(b, a) => return Ordering::Greater,
        _ => (),
    }
    compare_names(
        numeric(text(&b["version"])),
        numeric(text(&a["version"])),
        true,
    )
    .then_with(|| compare_names(text(&b["at"]), text(&a["at"]), false))
}
pub fn recommended(profile: &Value, packages: &[Value], inventory: &[Value]) -> Value {
    let mut saved = profile["selected"].as_object().cloned().unwrap_or_default();
    let mut protected = HashSet::new();
    for (c, policy) in entries(&profile["policies"]) {
        if policy["mode"] == "pinned"
            && policy["packageId"].is_string()
            && !matches!(c.as_str(), "encore" | "mfg-universal" | "optiscaler")
        {
            saved.insert(c.clone(), policy["packageId"].clone());
        } else {
            if policy["mode"] != "recommended" {
                protected.insert(c.as_str());
            }
            saved.shift_remove(c);
        }
    }
    let mut targets = HashSet::new();
    let mut native = HashSet::new();
    for row in inventory
        .iter()
        .filter(|r| r["present"] == true && r["selectionTarget"] == true)
    {
        let k = file_key(row, "name");
        if row["nativeRuntimeTarget"] == true {
            native.insert(k.clone());
        }
        targets.insert(k);
    }
    let applicable: Vec<_> = packages
        .iter()
        .filter(|p| {
            let files = if p["compatibility"]["nativeOnly"] == true {
                &native
            } else {
                &targets
            };
            p["present"] == true
                && p["compatibility"]["ready"] == true
                && rows(&p["files"])
                    .iter()
                    .any(|f| files.contains(&file_key(f, "rel")))
        })
        .collect();
    let mut result = json!({});
    for c in SAFE {
        if protected.contains(c) {
            continue;
        }
        if let Some(id) = saved.get(c).filter(|v| !text(v).is_empty()) {
            if applicable
                .iter()
                .any(|p| p["component"] == c && &p["id"] == id)
            {
                result[c] = id.clone();
            }
            continue;
        }
        if let Some(pkg) = applicable
            .iter()
            .filter(|p| {
                p["component"] == c
                    && (c != "dlss-fg"
                        || p["compatibility"]["nativeOnly"] == true
                        || matches!(
                            text(&p["files"][0]["version"]),
                            "310.9.0.0" | "310.9.1.0" | "310.9.16.0"
                        ))
            })
            .min_by(|a, b| compare(a, b, &targets))
        {
            result[c] = pkg["id"].clone();
        }
    }
    for (c, id) in saved {
        if !text(&id).is_empty()
            && result[&c].is_null()
            && applicable
                .iter()
                .any(|p| p["id"] == id && p["component"] == c)
        {
            result[c] = id;
        }
    }
    result
}

struct Pending {
    token: String,
    games: Vec<Value>,
    expires: Instant,
}
#[derive(Default)]
pub struct Batch(Mutex<Option<Pending>>);
fn version(info: &Value) -> Value {
    if !text(&info["version"]).is_empty() {
        return info["version"].clone();
    }
    json!(info["sha256"].as_str().and_then(|s| s.get(..10)))
}
fn details(out: &mut Value, input: &Value) {
    for k in ["outcome", "issues", "checks"] {
        if let Some(v) = input.get(k) {
            out[k] = v.clone();
        }
    }
}
fn executable(tx: &Transaction, manifest: &Value) -> Result<Option<PathBuf>> {
    manifest["game"]["exe"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(|rel| {
            tx.safe(rel)
                .map_err(|_| anyhow::anyhow!("部署记录中的游戏主程序路径无效。"))
        })
        .transpose()
}
fn check(dir: &Path, exe: Option<&Path>) -> Result<()> {
    if compatibility::has_anti_cheat(dir, exe) {
        return Err(rejected("errBatchAntiCheat", ANTI));
    }
    ensure!(!game_images_in_use(dir, exe), RUNNING);
    ensure!(!has_pending_recovery(dir), INTERRUPTED);
    Ok(())
}

fn preview_game(
    game: &mut Value,
    lib: &Library,
    review: &Review,
    state: &Value,
    packages: &[Value],
    hooks: &impl Hooks,
) -> Result<bool> {
    let dir = path(&game["dir"]).to_owned();
    if !dir.is_absolute() || !dir.is_dir() {
        return Ok(false);
    }
    if !locations::has_backup(&dir)? && !dir.join(transaction::MANIFEST).exists() {
        return Ok(false);
    }
    ensure!(!has_pending_recovery(&dir), INTERRUPTED);
    let tx = Transaction::begin_restore(&dir, true)?;
    let Some(manifest) = tx.active_manifest()? else {
        return Ok(false);
    };
    game["route"] = json!(
        manifest["route"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("native")
    );
    let exe = executable(&tx, &manifest)?;
    assert_move_complete(state, &dir)?;
    ensure!(
        review.read(&dir)?["lock"].is_null(),
        "已开启组件版本锁定，已跳过自动升级。"
    );
    check(&dir, exe.as_deref())?;
    let inventory = review.inventory(&dir)?;
    let profile = lib.game_profile(&dir)?;
    let selection = recommended(&profile, packages, rows(&inventory["rows"]));
    let previous = &profile["selected"];
    if selection != json!({}) {
        let request = json!({"kind":"managed-batch-update","selection":selection,"previousPolicies":profile["policies"]});
        let plan = review.plan_reviewed(&dir, &request, hooks, |_, tx| {
            selection::apply(
                lib,
                tx,
                &selection,
                &json!({"upgradeOnly":true,"previousSelection":previous}),
            )
        })?;
        let mut blockers: Vec<_> = rows(&plan["conflicts"]).iter().map(text).collect();
        blockers.extend(
            rows(&plan["checks"])
                .iter()
                .filter(|c| c["level"] == "block")
                .map(|c| text(&c["reason"])),
        );
        if !blockers.is_empty() {
            game["status"] = json!("skipped");
            game["reason"] = json!(blockers.join("；"));
            details(game, &plan);
            return Ok(true);
        }
        let changed = rows(&plan["rows"])
            .iter()
            .filter(|r| r["scope"] == "game" && r["action"] != "keep")
            .collect::<Vec<_>>();
        if !changed.is_empty() {
            details(game, &plan);
            game["status"] = json!("ready");
            game["files"] = json!(changed.len());
            game["bytes"] = json!(
                changed
                    .iter()
                    .filter_map(|r| r["after"]["size"].as_u64())
                    .sum::<u64>()
            );
            game["changes"]=Value::Array(changed.iter().map(|r|json!({"rel":r["rel"],"action":r["action"],
                "beforeVersion":version(&r["before"]),"afterVersion":version(&r["after"]),"size":r["after"]["size"].as_u64().unwrap_or_default()})).collect());
            game["request"] = request;
            game["previousSelection"] = previous.clone();
            game["signature"] = plan["signature"].clone();
            return Ok(true);
        }
    }
    game["status"] = json!("up-to-date");
    game["files"] = json!(0);
    game["changes"] = json!([]);
    Ok(true)
}
impl Batch {
    pub fn clear(&self) {
        self.0.lock().unwrap().take();
    }
    pub fn preview(
        &self,
        lib: &Library,
        games: &[Value],
        state: &Value,
        hooks: &impl Hooks,
    ) -> Result<Value> {
        self.clear();
        let review = Review::new(&lib.profile);
        let excluded = withdrawn(&updates::read_index(lib)?);
        let mut packages = lib.packages(&Index::read(&lib.profile))?;
        packages.retain(|p| !excluded.contains(&p["id"]));
        let mut plans = vec![];
        let mut public = vec![];
        for item in games {
            let dir = path(&item["dir"]);
            let title = item["name"]
                .as_str()
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| name(dir));
            let mut game = json!({"dir":dir,"name":title});
            match preview_game(&mut game, lib, &review, state, &packages, hooks) {
                Ok(false) => continue,
                Ok(true) => (),
                Err(err) => {
                    game["status"] = json!("skipped");
                    game["reason"] = json!(err.to_string());
                    details(&mut game, &response(&err));
                }
            }
            plans.push(game.clone());
            for k in ["request", "previousSelection", "signature"] {
                game.as_object_mut().unwrap().shift_remove(k);
            }
            public.push(game);
        }
        let token = Uuid::new_v4().to_string();
        *self.0.lock().unwrap() = Some(Pending {
            token: token.clone(),
            games: plans,
            expires: Instant::now() + Duration::from_secs(600),
        });
        Ok(json!({"ok":true,"token":token,"games":public}))
    }
    pub fn apply(
        &self,
        lib: &Library,
        sessions: &Sessions,
        token: &Value,
        selection: &Value,
        hooks: &impl BatchHooks,
    ) -> Result<Value> {
        let mut guard = self.0.lock().unwrap();
        let plan = guard
            .as_ref()
            .filter(|p| token == &p.token && p.expires >= Instant::now())
            .context(EXPIRED)?;
        let dirs = plan
            .games
            .iter()
            .map(|r| path_key(path(&r["dir"])))
            .collect::<HashSet<_>>();
        ensure!(
            selection.is_array()
                && rows(selection)
                    .iter()
                    .all(|v| path(v).is_absolute() && dirs.contains(&path_key(path(v)))),
            "所选游戏目录与批量升级预览不符，请重新检查。"
        );
        let pending = guard.take().unwrap();
        drop(guard);
        let wanted = rows(selection)
            .iter()
            .map(|v| path_key(path(v)))
            .collect::<HashSet<_>>();
        let targets = pending
            .games
            .iter()
            .filter(|r| r["status"] == "ready" && wanted.contains(&path_key(path(&r["dir"]))))
            .collect::<Vec<_>>();
        let mut count = 0;
        let mut results = vec![];
        let review = Review::new(&lib.profile);
        for (i, row) in targets.iter().enumerate() {
            let dir = path(&row["dir"]);
            hooks.progress(json!({"dir":dir,"name":row["name"],"index":i+1,"total":targets.len()}));
            let mut result=review.confirm_reviewed(sessions,dir,&row["request"],&row["signature"],hooks,|request,tx|{
                let excluded=withdrawn(&updates::read_index(lib)?);
                ensure!(!entries(&request["selection"]).any(|(_,id)|excluded.contains(id)),"所选版本已被上游撤回，请重新检查。");
                hooks.check_game(dir)?;
                let profile=lib.game_profile(dir)?;
                ensure!(profile["selected"]==row["previousSelection"] && profile["policies"]==request["previousPolicies"],"游戏的组件版本选择已变化，请重新检查。");
                let manifest=tx.active_manifest()?.context("组件安装记录已变化，请重新预览")?;
                check(dir,executable(tx,&manifest)?.as_deref())?;
                selection::apply(lib,tx,&request["selection"],&json!({"upgradeOnly":true,"previousSelection":row["previousSelection"]}))
            }).unwrap_or_else(|err|response(&err));
            let mut item = json!({"dir":dir,"name":row["name"],"route":row["route"],"updated":result["ok"]==true});
            if result["ok"] == true {
                count += 1;
                hooks.applied(dir, &mut result);
                item["files"] = result.get("changed").unwrap_or(&row["files"]).clone();
                if let Some(warning) = result.get("recordWarning") {
                    item["warning"] = warning.clone();
                }
            } else if result["code"] == "errBatchAntiCheat" {
                item["status"] = json!("skipped");
                item["reason"] = result["message"].clone();
            } else {
                item["error"] = json!(
                    result["message"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .or_else(|| result["code"].as_str())
                        .unwrap_or("升级失败")
                );
                details(&mut item, &result);
            }
            results.push(item);
        }
        let success = results
            .iter()
            .all(|r| r["updated"] == true && text(&r["warning"]).is_empty());
        let mut result = json!({"ok":success,"updatedCount":count,"games":results});
        if !success {
            result["message"] = json!("部分游戏未能完成升级，请查看列表详情。");
        }
        Ok(result)
    }
}
pub trait BatchHooks: Hooks {
    fn progress(&self, progress: Value);
    fn applied(&self, dir: &Path, result: &mut Value);
    fn check_game(&self, dir: &Path) -> Result<()>;
}
