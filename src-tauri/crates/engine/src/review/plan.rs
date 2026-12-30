use super::*;
use crate::{
    library::{compare_names, compatibility},
    storage::{
        encore,
        preflight::{self, WriteTarget},
    },
};

pub(super) struct Plan {
    pub data: Value,
    pub targets: Vec<WriteTarget>,
    pub receipt: Value,
    pub observed: Value,
    pub restore_choices: Value,
    pub restore_records: Value,
}
pub fn deployment_kind(kind: &str) -> bool {
    matches!(
        kind,
        "install" | "enhanced" | "component-update" | "managed-batch-update"
    )
}
fn internal(rel: &str) -> bool {
    key(rel).starts_with("_dlss5_backup\\")
        || name(Path::new(rel)).starts_with(".dlss5_write_test_")
}
fn sort_rows(values: &mut [Value]) {
    values.sort_by(|a, b| compare_names(text(&a["rel"]), text(&b["rel"]), false));
}
pub fn reservation(file: &Path) -> Option<String> {
    let lower = name(file).to_ascii_lowercase();
    let owner = match lower.as_str() {
        "version.dll" => "Cyber Engine Tweaks",
        "winmm.dll" => "RED4ext",
        _ => return None,
    };
    file.parent()?
        .join("Cyberpunk2077.exe")
        .symlink_metadata()
        .ok()
        .filter(|m| m.is_file() && !storage::is_redirect(m))?;
    Some(format!("《赛博朋克 2077》的 {lower} 已为 {owner} 预留。"))
}
pub fn occupied(file: &Path) -> String {
    let hint = foreign::proxy_product(file)
        .map(|v| format!("文件标识为 {v}。"))
        .unwrap_or_else(|| "来源未确认。".into());
    format!("目标已由现有文件 {} 占用，{hint}", name(file))
}
fn ownership(
    tx: &Transaction,
    changes: &[Value],
    kind: &str,
    inventory: &Value,
    manifest: &Value,
    wuwa: bool,
) -> Result<Vec<String>> {
    let mut issues = vec![];
    if kind == "restore" {
        return Ok(issues);
    }
    let installed = map_entries(&manifest["installedFileHashes"]);
    for row in changes
        .iter()
        .filter(|r| r["scope"] == "game" && matches!(text(&r["action"]), "add" | "replace"))
    {
        let rel = text(&row["rel"]);
        let file = tx.safe(rel)?;
        if let Some(msg) = reservation(&file) {
            issues.push(msg);
            continue;
        }
        if deployment_kind(kind)
            && row["action"] == "replace"
            && matches!(
                name(&file).to_ascii_lowercase().as_str(),
                "version.dll" | "winmm.dll"
            )
            && !(wuwa && tx.wuwa_output_matches(&file, text(&row["after"]["sha256"])))
        {
            let old = rows(&inventory["rows"])
                .iter()
                .find(|r| r["scope"] == "game" && key(text(&r["rel"])) == key(rel))
                .unwrap_or(&Value::Null);
            let before = &row["before"]["sha256"];
            if old["externalOwner"].is_null()
                && old["proxyRoute"].is_null()
                && before != &old["receiptSha256"]
                && before != &old["routeSha256"]
                && installed.get(&key(rel)).copied() != Some(before)
            {
                issues.push(format!("{} 将保留现有文件 {rel}。", occupied(&file)));
            }
        }
    }
    Ok(issues)
}
fn anti_cheat(
    tx: &Transaction,
    request: &Value,
    inventory: &Value,
    changes: &[Value],
) -> Result<Value> {
    let kind = text(&request["kind"]);
    let mut anti = tx.install_risk["antiCheat"].clone();
    if matches!(kind, "enhanced" | "component-update" | "component-rollback")
        && changes
            .iter()
            .any(|r| r["scope"] == "game" && matches!(text(&r["action"]), "add" | "replace"))
    {
        let requested = request["config"]
            .get("exePath")
            .filter(|p| !p.is_null() && **p != "")
            .unwrap_or(&request["exePath"]);
        let exe = if kind == "enhanced" && !requested.is_null() && requested != "" {
            let file = path(requested);
            if !file.is_absolute() {
                return Err(rejected("errUnsafeTarget", "无效的游戏程序路径"));
            }
            Some(tx.safe(&tx.relative(file)?)?)
        } else {
            inventory["exePath"].as_str().map(PathBuf::from)
        };
        let details = compatibility::anti_cheat_details(tx.root(), exe.as_deref());
        if details["antiCheatWarning"] == true {
            let mut components = rows(&details["antiCheatComponents"]).to_vec();
            components.sort_by(|a, b| text(a).cmp(text(b)));
            anti = json!({"components":components});
        }
    }
    Ok(anti)
}
fn evidence(row: &Value) -> Value {
    json!({"size":row["size"],"version":row["version"],"sha256":row["sha256"]})
}
fn planned_id(row: &Value) -> String {
    format!("{}:{}", text(&row["scope"]), key(text(&row["rel"])))
}
fn add_inventory(changes: &mut Vec<Value>, inventory: &Value, ownership: &mut Vec<String>) {
    let planned: HashMap<_, _> = changes
        .iter()
        .enumerate()
        .map(|(i, row)| (planned_id(row), i))
        .collect();
    for row in rows(&inventory["rows"]) {
        if let Some(i) = planned.get(&planned_id(row)) {
            let item = &mut changes[*i];
            if let Some(owner) = row["externalOwner"].as_str() {
                ownership.push(format!("{owner} · {}", text(&item["rel"])));
            }
            item["backup"] = if !row["backup"].is_null() {
                row["backup"].clone()
            } else if row["present"] == true && item["action"] == "replace" {
                json!({"version":row["version"],"create":true})
            } else {
                Value::Null
            };
        } else if row["present"] == true {
            let info = evidence(row);
            let mut item = json!({"rel":row["rel"],"scope":row["scope"],"category":row["category"],"action":"keep","before":info,"after":info,"source":row["source"]});
            if let Some(backup) = row.get("backup") {
                item["backup"] = backup.clone();
            }
            changes.push(item);
        }
    }
}
fn planned_purposes(tx: &Transaction, changes: &mut Vec<Value>, pass: &mut Pass) -> Result<()> {
    for (file, purpose) in &tx.purposes {
        let rel = tx.relative(file)?;
        if let Some(row) = changes
            .iter_mut()
            .find(|r| r["scope"] == "game" && key(text(&r["rel"])) == key(&rel))
        {
            row["purpose"] = json!(purpose);
        } else if purpose == "reuse" {
            let info = pass.inspect(&tx.safe(&rel)?)?;
            if !info.is_null() {
                changes.push(json!({"rel":rel,"scope":"game","category":category(&file.to_string_lossy()),"action":"keep","purpose":purpose,"before":info,"after":info}));
            }
        }
    }
    Ok(())
}

impl Review {
    pub(super) fn plan(
        &self,
        dir: &Path,
        request: &Value,
        work: &mut Work<'_>,
        hooks: &impl Hooks,
        confirming: bool,
    ) -> Result<Plan> {
        let kind = text(&request["kind"]);
        let deploy = deployment_kind(kind);
        let mut tx = transaction_for(dir, kind, true)?;
        // The receipt determines which player files can be replaced. A
        // second installation may have changed it without changing a DLL.
        let receipt = disk_info(&tx.safe(transaction::MANIFEST)?)?["sha256"].clone();
        let mut records = Value::Null;
        if kind == "restore" {
            for rel in [transaction::PENDING, transaction::CHECKPOINT] {
                records[rel] = disk_info(&tx.safe(rel)?)?["sha256"].clone();
            }
        }
        let result = work(request, &mut tx)?;
        if result["ok"] == false {
            let mut failed = result;
            if failed["code"].is_null() {
                failed["code"] = json!("errPreview");
            }
            if failed["message"].is_null() {
                failed["message"] = failed["code"].clone();
            }
            return Err(Failure(failed).into());
        }
        let mut pass = Pass::default();
        let mut changes = vec![];
        let mut internal_files = HashSet::new();
        let mut backup_bytes = 0u64;
        let touched = tx.changes()?;
        let targets = if deploy && confirming {
            preflight::collect_targets(dir, &touched, &self.profile)
        } else {
            vec![]
        };
        let mut kit_dirs = vec![];
        let mut folders = vec![];
        for change in &touched {
            if change["directory"] == true {
                continue;
            }
            let file = path(&change["path"]);
            let local =
                file.starts_with(dir) || path_key(file).starts_with(&(path_key(dir) + "\\"));
            let (rel, scope) = if local {
                (tx.relative(file)?, "game")
            } else {
                (text(&change["path"]).to_owned(), "shared")
            };
            let before = &change["before"];
            let after = &change["after"];
            if local && internal(&rel) {
                if !change["source"].is_null() && before.is_null() {
                    backup_bytes += after["size"].as_u64().unwrap_or_default();
                }
                internal_files.insert(key(&rel));
                continue;
            }
            if before.is_null() && after.is_null() {
                continue;
            }
            if local && let Some(folder) = file.parent() {
                if inventory::kit(file) {
                    kit_dirs.push(folder.to_owned());
                }
                if inventory::kit(file) || name(file).to_ascii_lowercase().ends_with(".dll") {
                    folders.push(folder.to_owned());
                }
            }
            let action = if before.is_null() {
                "add"
            } else if after.is_null() {
                "remove"
            } else if before["sha256"] == after["sha256"] {
                "keep"
            } else {
                "replace"
            };
            let source = if change["source"].is_null() && !after.is_null() {
                json!("管理器生成的配置")
            } else {
                change["source"].clone()
            };
            pass.0.insert(path_key(file), before.clone());
            changes.push(json!({"rel":rel,"scope":scope,"category":category(&file.to_string_lossy()),"action":action,"before":before,"after":after,"source":source}));
        }
        let recovered = if kind == "restore" {
            result.get("inventoryManifest")
        } else {
            None
        };
        let inventory = self.inventory_with(dir, &mut pass, recovered, false, &folders)?;
        let manifest = if kind == "restore" {
            Value::Null
        } else {
            Transaction::begin_restore(dir, true)?
                .active_manifest()?
                .unwrap_or_default()
        };
        // A damaged or partially updated client need not be a scannable
        // executable. The launcher index still protects its game files.
        let installed = recovered.unwrap_or(&manifest)["game"]["exe"]
            .as_str()
            .and_then(|rel| tx.safe(rel).ok());
        let root = wuwa::game_root_from(
            dir,
            [
                tx.observed_target_exe.as_deref(),
                installed.as_deref(),
                inventory["exePath"].as_str().map(Path::new),
            ],
        );
        if let Some(root) = &root {
            wuwa::check_preview(root, dir, &changes, &tx, kind, Some(&self.profile))?;
        }
        encore::check_preview(dir, &changes, kind)?;
        if matches!(kind, "component-update" | "component-rollback") {
            let pins = map_entries(&manifest["graphicsRoute"]["files"]);
            let monitor = map_entries(&manifest["performanceMonitor"]["files"]);
            if changes.iter().any(|r| {
                let id = key(text(&r["rel"]));
                r["scope"] == "game"
                    && r["action"] != "keep"
                    && (pins.contains_key(&id) || monitor.contains_key(&id))
            }) {
                return Err(rejected(
                    "errGraphicsRoute",
                    "此运行库由已安装路线管理，请在游戏页修改。",
                ));
            }
        }
        let mut owners = ownership(&tx, &changes, kind, &inventory, &manifest, root.is_some())?;
        add_inventory(&mut changes, &inventory, &mut owners);
        planned_purposes(&tx, &mut changes, &mut pass)?;
        sort_rows(&mut changes);
        let mut conflicts = self.conflicts(dir, &changes, kind, &mut pass)?;
        conflicts.extend(owners.iter().cloned());
        let anti = anti_cheat(&tx, request, &inventory, &changes)?;
        let mut checks = vec![];
        if deploy {
            if !touched.is_empty() {
                checks.extend(preflight::target_hints(dir));
            }
            let state = json!({"plannedManifest":tx.active_manifest()?,"settingsOnly":tx.settings_only,"installTarget":tx.install_target,"deploymentGpu":tx.deployment_gpu});
            checks.extend(hooks.checks(dir,&json!({"dir":dir,"request":request,"state":state,"result":result,"inventory":inventory,"rows":changes,"confirming":confirming}))?);
            checks.sort_by_key(|v| match text(&v["level"]) {
                "block" => 0,
                "warn" => 1,
                _ => 2,
            });
        }
        let impact = impact(kind, &changes, &self.shared);
        if kind == "restore" {
            let archive = &tx.captured()["archiveRestore"];
            records["archive"] = json!([archive["name"], archive["sha256"]]);
        }
        let mut observed = Value::Null;
        if let Some(file) = &tx.observed_target_exe {
            let rel = tx.relative(file)?;
            let info = pass.inspect(file)?;
            if !info.is_null() {
                observed = json!([rel, info["sha256"], info["size"]]);
            }
        }
        let data: Vec<_> = changes
            .iter()
            .map(|row| {
                json!([
                    row["rel"],
                    row["action"],
                    row["before"]["sha256"],
                    row["after"]["sha256"],
                    row["source"],
                    row["purpose"]
                ])
            })
            .collect();
        let lock = &inventory["lock"];
        let signature = hash(serde_json::to_vec(
            &json!({"request":request,"restoreRecords":records,"activeReceipt":receipt,"rows":data,
            "restoreChoices":result["restoreChoices"],"clearedSelections":result["clearedSelections"],
            "optionalDependencies":tx.optional_dependencies,"ownershipConflicts":owners,"notices":tx.notices,"externalSteps":tx.external_steps,
            "antiCheat":anti,"backupBytes":backup_bytes,"installRisk":tx.install_risk,"observedTargetExe":observed,
            "restoreLock":if kind=="restore"{lock}else{&Value::Null},"impact":impact}),
        )?);
        let mut plan = json!({"rows":changes,"conflicts":conflicts,"optionalDependencies":tx.optional_dependencies,"signature":signature,"lock":lock,
            "impact":impact,"externalSteps":tx.external_steps,"internalFiles":internal_files.len(),"backupBytes":backup_bytes});
        for (k, v) in [
            ("checks", json!(checks)),
            ("notices", json!(tx.notices)),
            ("ownershipConflicts", json!(owners)),
            ("kitDirs", json!(kit_dirs)),
        ] {
            if !rows(&v).is_empty() {
                plan[k] = v;
            }
        }
        if !tx.install_risk.is_null() {
            plan["installRisk"] = tx.install_risk.take();
        }
        if !anti.is_null() {
            plan["antiCheat"] = anti;
        }
        if !result["clearedSelections"].is_null() {
            plan["clearedSelections"] = result["clearedSelections"].clone();
        }
        Ok(Plan {
            data: plan,
            targets,
            receipt,
            observed,
            restore_choices: result["restoreChoices"].clone(),
            restore_records: records,
        })
    }
}
