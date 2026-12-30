use super::*;

impl Review {
    pub fn set_lock(&self, dir: &Path, enabled: bool) -> Result<Value> {
        check_game(dir)?;
        let mut record = self.read(dir)?;
        if enabled {
            if !record["lock"].is_null() {
                return Err(rejected(
                    "errVersionLocked",
                    "已经锁定；如要改用其他组合，请先明确解除锁定。",
                ));
            }
            let inventory = self.inventory(dir)?;
            let mut pins = json!({"at":now(),"files":{},"sharedFiles":{},"configuration":record["lastApplied"]["request"]});
            for row in rows(&inventory["rows"]) {
                let rel = text(&row["rel"]);
                if row["present"] == true && binary(rel) {
                    let field = if row["scope"] == "shared" {
                        "sharedFiles"
                    } else {
                        "files"
                    };
                    pins[field][rel] =
                        json!({"sha256":row["sha256"],"version":row["version"],"size":row["size"]});
                }
            }
            if pins["files"] == json!({}) && pins["sharedFiles"] == json!({}) {
                return Err(rejected(
                    "errNoComponents",
                    "没有可锁定的已安装组件。请先安装并在游戏中验证。",
                ));
            }
            record["lock"] = pins;
        } else {
            record["lock"] = Value::Null;
        }
        self.save(dir, &record)?;
        Ok(json!({"ok":true,"lock":record["lock"]}))
    }
    pub fn assert_unlocked_within(&self, dir: &Path) -> Result<()> {
        for folder in dir.ancestors() {
            if self.file(folder)?.try_exists()? && !self.read(folder)?["lock"].is_null() {
                return Err(rejected(
                    "errVersionLocked",
                    "此游戏已锁定组件版本，请先在游戏组件清单中手动解锁。",
                ));
            }
        }
        Ok(())
    }
    fn shared_records(&self) -> Result<Vec<Value>> {
        let invalid = || {
            rejected(
                "errComponentRecord",
                "无法核实共享 Vulkan 组件的版本锁定，请检查组件记录。",
            )
        };
        if !self.root.try_exists()? {
            return Ok(vec![]);
        }
        let mut records = vec![];
        for item in fs::read_dir(&self.root)? {
            let file = item?.path();
            if !name(&file).strip_suffix(".json").is_some_and(digest_id) {
                continue;
            }
            let record =
                read_json(&safe(&self.root, name(&file))?, Value::Null).map_err(|_| invalid())?;
            let owner = path(&record["dir"]);
            if record["version"] != 1
                || !owner.is_absolute()
                || name(&self.file(owner)?) != name(&file)
                || !record["receipts"].is_object()
                || (!record["lock"].is_null()
                    && (!record["lock"].is_object()
                        || record["lock"]
                            .get("sharedFiles")
                            .is_some_and(|v| !v.is_object())))
            {
                return Err(invalid());
            }
            records.push(record);
        }
        Ok(records)
    }
    pub(super) fn conflicts(
        &self,
        dir: &Path,
        changes: &[Value],
        kind: &str,
        pass: &mut Pass,
    ) -> Result<Vec<String>> {
        let record = self.read(dir)?;
        let lock = &record["lock"];
        let mut conflicts = vec![];
        let shared: Vec<_> = changes
            .iter()
            .filter(|r| {
                r["scope"] == "shared"
                    && r["action"] != "keep"
                    && shared_name(&self.shared, path(&r["rel"]))
            })
            .collect();
        if !shared.is_empty() {
            for entry in self.shared_records()? {
                let game = path(&entry["dir"]);
                if kind == "restore" && path_key(game) == path_key(dir) {
                    continue;
                }
                for (file, pin) in entries(&entry["lock"]["sharedFiles"]) {
                    if let Some(row) = shared
                        .iter()
                        .find(|row| path_key(path(&row["rel"])) == path_key(Path::new(file)))
                        && row["after"]["sha256"] != pin["sha256"]
                    {
                        conflicts.push(format!("{file}：受 {} 的共享组件锁保护", name(game)));
                    }
                }
            }
        }
        if lock.is_null() || kind == "restore" {
            return Ok(conflicts);
        }
        for (file, pin) in entries(&lock["sharedFiles"]) {
            if pass.inspect(&safe(&self.shared, name(Path::new(file)))?)?["sha256"] != pin["sha256"]
            {
                conflicts.push(format!("{file}：共享组件已偏离锁定版本"));
            }
        }
        let pins = map_entries(&lock["files"]);
        for (rel, pin) in entries(&lock["files"]) {
            let current = pass.inspect(&safe(dir, rel)?)?;
            if current["sha256"] != pin["sha256"] {
                conflicts.push(format!("{rel}：磁盘文件已偏离锁定版本"));
            }
            if changes.iter().any(|row| {
                row["scope"] == "game"
                    && key(text(&row["rel"])) == key(rel)
                    && row["after"]["sha256"] != pin["sha256"]
            }) {
                conflicts.push(format!("{rel}：本次操作会更换或移除锁定版本"));
            }
        }
        for row in changes.iter().filter(|row| row["scope"] == "game") {
            let rel = text(&row["rel"]);
            if binary(rel) && !row["after"].is_null() && !pins.contains_key(&key(rel)) {
                conflicts.push(format!("{rel}：本次操作会增加锁定组合以外的组件"));
            }
        }
        Ok(conflicts)
    }
}
