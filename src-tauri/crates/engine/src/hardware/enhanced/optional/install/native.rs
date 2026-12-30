//! sm86's optional native files. Plan the complete matching group before
//! writing any member. Private Streamline companions are independent of it.
use super::*;
use crate::hardware::enhanced::{checks::exports, compare_versions};
use std::collections::HashMap;

fn release(kind: &str) -> Option<&'static str> {
    match kind {
        "sr" => Some("sm86-native-sr"),
        "rr" => Some("rr-modern"),
        "fg" => Some("sm86-native-fg"),
        "streamline" => Some("sm86-native-streamline"),
        _ => None,
    }
}
pub(super) fn validate(value: &Value) -> Result<Vec<&str>> {
    let requested = items(value);
    let mut kinds = Vec::new();
    ensure!(
        value.is_array() && requested.len() <= 4,
        "原生运行库选择无效。"
    );
    for item in requested {
        let id = string(item);
        ensure!(
            release(id).is_some() && !kinds.contains(&id),
            "原生运行库选择无效。"
        );
        kinds.push(id);
    }
    Ok(kinds)
}
fn parts(version: &str) -> [u32; 4] {
    let mut fields = version
        .split(|ch: char| !ch.is_ascii_digit())
        .filter(|s| !s.is_empty());
    std::array::from_fn(|_| {
        fields
            .next()
            .and_then(|field| field.parse().ok())
            .unwrap_or_default()
    })
}
fn key(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\").to_lowercase()
}
fn folder(item: &Value) -> String {
    file(&item["path"])
        .and_then(Path::parent)
        .map(key)
        .unwrap_or_default()
}
fn available<'a>(scan: &'a Value, kind: &str) -> Vec<&'a Value> {
    let original = |row: &&Value| {
        row["bitness"] == 64
            && row["featureMismatch"] != true
            && !ownership::added(&scan["install"], string(&row["rel"]))
    };
    if kind == "streamline" {
        let sl = items(&scan["streamlineFiles"]).iter().filter(original);
        let roots = sl
            .clone()
            .filter(|v| {
                matches!(
                    string(&v["name"]).to_ascii_lowercase().as_str(),
                    "sl.dlss.dll" | "sl.dlss_g.dll" | "sl.dlss_d.dll" | "sl.common.dll"
                )
            })
            .map(folder)
            .collect::<HashSet<_>>();
        return sl
            .filter(|v| {
                roots.contains(&folder(v))
                    && parts(string(&v["version"]))[0] == 2
                    && !matches!(
                        string(&v["name"]).to_ascii_lowercase().as_str(),
                        "sl.dlss_nr.dll" | "sl.latewarp.dll"
                    )
            })
            .collect();
    }
    let name = match kind {
        "sr" => "nvngx_dlss.dll",
        "rr" => "nvngx_dlssd.dll",
        _ => "nvngx_dlssg.dll",
    };
    items(&scan["dlssFiles"])
        .iter()
        .filter(original)
        .filter(|row| {
            string(&row["name"]).eq_ignore_ascii_case(name)
                && !string(&row["version"]).is_empty()
                && !string(&row["version"]).starts_with("1.")
                && (row["xeMfgNgxDx12"] == kind || row["xeMfgNgxVk"] == kind)
        })
        .collect()
}

struct Plan {
    src: PathBuf,
    dest: PathBuf,
    rel: String,
    installed: String,
    current: Value,
    kind: String,
}

impl Install<'_> {
    fn add_companions(
        &self,
        targets: &[&Value],
        pack: &Value,
        by_name: &HashMap<String, &Value>,
        plans: &mut Vec<Plan>,
    ) -> Result<()> {
        let mut visited = HashSet::new();
        for dir in targets
            .iter()
            .filter_map(|t| file(&t["path"]).and_then(Path::parent))
        {
            if !visited.insert(key(dir)) {
                continue;
            }
            let mut present = HashSet::new();
            let plugins = items(&self.scan["streamlineFiles"])
                .iter()
                .filter(|v| folder(v) == key(dir));
            for entry in self.tx.read_dir(dir)? {
                let name = entry
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_ascii_lowercase();
                if name.starts_with("sl.")
                    && name.ends_with(".dll")
                    && name.len() > 7
                    && !by_name.contains_key(&name)
                {
                    let extra = plugins
                        .clone()
                        .find(|f| string(&f["name"]).eq_ignore_ascii_case(&name));
                    let ok = matches!(name.as_str(), "sl.dlss_nr.dll" | "sl.latewarp.dll")
                        && extra.is_some_and(|f| {
                            f["bitness"] == 64
                                && !string(&f["version"]).is_empty()
                                && compare_versions(string(&f["version"]), string(&pack["version"]))
                                    .is_eq()
                        });
                    ensure!(ok, "已有 Streamline 插件不在匹配组内：{name}");
                }
                present.insert(name);
            }
            for plugin in plugins {
                ensure!(
                    string(&plugin["name"]).eq_ignore_ascii_case("sl.interposer.dll")
                        || (parts(string(&plugin["version"]))[0] == 2 && plugin["bitness"] == 64),
                    "已有 Streamline 插件不在匹配组内：{}",
                    string(&plugin["rel"])
                );
            }
            let mut required = vec!["RTXFG-Streamline-LICENSE.txt"];
            if present.contains("sl.dlss_g.dll") {
                required.extend(["sl.common.dll", "sl.pcl.dll", "sl.reflex.dll"]);
            } else if present.contains("sl.dlss.dll") || present.contains("sl.dlss_d.dll") {
                required.push("sl.common.dll");
            }
            for name in required {
                let spec = *by_name
                    .get(&name.to_ascii_lowercase())
                    .ok_or_else(|| anyhow::anyhow!("缺少配套文件：{name}"))?;
                let dest = checked(dir, name)?;
                if present.contains(&name.to_ascii_lowercase()) {
                    ensure!(
                        !name.ends_with(".txt") || self.tx.digest(&dest)? == spec["sha256"],
                        "现有 Streamline 许可文件与配套包不同：{}",
                        dest.display()
                    );
                    continue;
                }
                plans.push(Plan {
                    src: self.source(pack, spec)?,
                    rel: self.tx.relative(&dest)?,
                    dest,
                    installed: string(&spec["sha256"]).to_owned(),
                    current: Value::Null,
                    kind: "streamline".into(),
                });
            }
        }
        Ok(())
    }

    pub(super) fn native_runtimes(&mut self, selection: &Value) -> Result<()> {
        let kinds = validate(selection)?;
        let mut records = obj(&self.manifest["graphicsRoute"]["nativeFiles"]);
        if !kinds.is_empty() || records.as_object().is_some_and(|v| !v.is_empty()) {
            ensure!(
                same(
                    string(&self.scan["chosen"]["path"]),
                    &self.exe.to_string_lossy()
                ),
                "无法核实原生运行库所属的游戏程序。"
            );
        }
        let groups = kinds
            .iter()
            .map(|&kind| (kind, available(self.scan, kind)))
            .collect::<Vec<_>>();
        let paths = groups
            .iter()
            .flat_map(|(_, files)| {
                files
                    .iter()
                    .filter_map(|v| file(&v["path"]).map(Path::to_owned))
            })
            .collect::<Vec<_>>();
        let foreign = shared::external_owners(self.tx, self.exe, &paths)?;
        let mut plans = Vec::new();
        for (kind, mut targets) in groups {
            let pack = pack(release(kind).expect("validated runtime"));
            let by_name = items(&pack["files"])
                .iter()
                .map(|f| (basename(string(&f["path"])).to_ascii_lowercase(), f))
                .collect::<HashMap<_, _>>();
            if kind == "streamline" {
                let interposer = self.route == "sm86-delta"
                    && miles(self.exe)
                    && targets.iter().any(|v| {
                        folder(v) == key(self.bin)
                            && string(&v["name"]).eq_ignore_ascii_case("sl.dlss_g.dll")
                    });
                targets.retain(|v| {
                    !string(&v["name"]).eq_ignore_ascii_case("sl.interposer.dll")
                        || (interposer && folder(v) == key(self.bin))
                });
                self.add_companions(&targets, pack, &by_name, &mut plans)?;
            }
            ensure!(
                !targets.is_empty(),
                "当前游戏程序没有可更新的原生运行库：{kind}"
            );
            for target in targets {
                let rel = string(&target["rel"]);
                let dest = self.tx.safe(rel)?;
                let name = string(&target["name"]).to_ascii_lowercase();
                let spec = *by_name
                    .get(&name)
                    .ok_or_else(|| anyhow::anyhow!("已有 Streamline 插件不在匹配组内：{rel}"))?;
                let current = self.tx.digest(&dest)?;
                if spec["sha256"] == current {
                    continue;
                }
                ensure!(
                    !foreign.contains(&key(&dest)),
                    "运行库由 RTXManager 管理：{rel}"
                );
                ensure!(
                    records[rel].is_object()
                        || (self.files[rel].is_null()
                            && ownership::replaced(self.manifest, rel).is_none()),
                    "原生运行库已有其他部署记录：{rel}"
                );
                let src = self.source(pack, spec)?;
                let latest = Version::open(&src).number().unwrap_or_default();
                ensure!(
                    parts(string(&target["version"])) <= parts(&latest),
                    "已安装的运行库版本较新：{rel}"
                );
                if kind == "streamline" {
                    let entry = if name == "sl.interposer.dll" {
                        "slInit"
                    } else {
                        "slGetPluginFunction"
                    };
                    ensure!(
                        self.tx
                            .effective(&dest)
                            .is_some_and(|p| exports(&p, &[entry], None)),
                        "Streamline 文件身份不匹配：{rel}"
                    );
                }
                plans.push(Plan {
                    src,
                    dest,
                    rel: rel.to_owned(),
                    installed: string(&spec["sha256"]).to_owned(),
                    current: current.into(),
                    kind: kind.into(),
                });
            }
        }
        let removed = records
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, v)| !kinds.contains(&string(&v["kind"])))
            .map(|(k, _)| k.clone())
            .collect::<Vec<_>>();
        for rel in removed {
            let path = self.tx.safe(&rel)?;
            ensure!(
                !self.tx.exists(&path) || self.tx.digest(&path)? == self.files[&rel],
                "原生运行库已变化：{rel}"
            );
            let original = &records[&rel]["original"];
            if !original.is_null() {
                let backup =
                    storage::transaction::original_path(self.tx.root(), self.manifest, &rel)?;
                ensure!(
                    self.tx.exists(&backup) && self.tx.digest(&backup)? == *original,
                    "原件备份已变化：{rel}"
                );
            }
            self.tx.restore_tracked(self.manifest, &rel)?;
            remove(&mut self.files, &rel);
            remove(&mut records, &rel);
        }
        for Plan {
            src,
            dest,
            rel,
            installed,
            current,
            kind,
        } in plans
        {
            ensure!(
                !foreign.contains(&key(&dest)) && ownership::hash(self.tx, &dest)? == current,
                "原生运行库已变化，请重新预览：{rel}"
            );
            self.copy(&src, &dest, &installed, true)?;
            ensure!(
                self.tx.digest(&dest)? == installed,
                "原生运行库与所选版本不一致：{rel}"
            );
            if !records[&rel].is_object() {
                records[rel] = json!({"kind":kind,"original":current});
            }
        }
        self.manifest["graphicsRoute"]["nativeRuntimes"] = json!(kinds);
        self.manifest["graphicsRoute"]["nativeFiles"] = records;
        Ok(())
    }
}
