use super::*;

impl Install<'_> {
    pub(super) fn base(&self, dest: &Path, template: &[u8]) -> Result<ConfigText> {
        if self.tx.exists(dest) {
            return self.read(dest);
        }
        let rel = self.tx.relative(dest)?;
        let source = self.options["profile"][&rel]
            .as_str()
            .map_or(template, str::as_bytes);
        ConfigText::parse(dest, source)
    }
    pub(super) fn edit(
        &mut self,
        dest: &Path,
        template: &[u8],
        fields: &[Field],
        allow_existing: bool,
    ) -> Result<()> {
        let rel = self.tx.relative(dest)?;
        let present = self.tx.exists(dest);
        if present
            && !allow_existing
            && !items(&self.previous["settings"]).iter().any(|v| *v == rel)
        {
            return Err(conflict(&rel));
        }
        let mut base = self.base(dest, template)?;
        let current = if present {
            base.text.clone()
        } else {
            String::new()
        };
        let before = ownership::hash(self.tx, dest)?;
        let mut created = vec![];
        for field in fields {
            let Field {
                section,
                key,
                value,
            } = field;
            if ini::get(&base.text, section, key) == Some(value.as_str()) {
                continue;
            }
            base.text = if allow_existing {
                ini::edit_field(&base.text, section, key, Some(value), &mut created)
            } else {
                ini::set(&base.text, section, key, value)
            };
        }
        let changed = !present || current != base.text;
        let bytes = base.encode();
        let host_shared =
            self.overlay && self.manifest["graphicsRoute"]["shared"][&rel].is_object();
        let managed = self.overlay
            && !host_shared
            && !self.previous["shared"][&rel].is_object()
            && (ownership::added(&self.active, &rel)
                || ownership::replaced(&self.active, &rel)
                    .is_some_and(|v| v["kind"] != "optiscaler-shared-config"));
        let monitor = self.route == "hud";
        if allow_existing
            && !fields.is_empty()
            && (present || monitor)
            && self.options["keepOptiHost"] != true
            && (monitor || !self.manifest["optiscaler"].is_object())
            && !managed
        {
            let records = if host_shared {
                &mut self.manifest["graphicsRoute"]["shared"]
            } else {
                &mut self.shared
            };
            let previous = &records[&rel];
            let original = items(&previous["fields"]);
            let same_field =
                |v: &Value, field: &Field| v["section"] == field.section && v["key"] == field.key;
            let mut changes = original
                .iter()
                .filter(|v| !fields.iter().any(|f| same_field(v, f)))
                .cloned()
                .collect::<Vec<_>>();
            for field in fields {
                let current_value = json!(ini::get(&current, &field.section, &field.key));
                let old = original
                    .iter()
                    .find(|v| same_field(v, field) && v["value"] == current_value)
                    .map(|v| &v["before"])
                    .unwrap_or(&current_value);
                changes.push(json!({"section":field.section,"key":field.key,"value":field.value,"before":old}));
            }
            let mut sections = items(&previous["created"]).to_vec();
            for section in created {
                let value = Value::String(section);
                if !sections.contains(&value) {
                    sections.push(value);
                }
            }
            let edited = previous["edited"] == true
                || (previous.is_object() && present && before != previous["installed"]);
            records[&rel] = json!({"created":sections,"fields":changes,"edited":edited,"installed":components::hash(&bytes)});
        }
        if changed {
            self.tx.write_tracked(
                self.manifest,
                dest,
                &bytes,
                &json!({"kind":"config","expectedBefore":before}),
            )?;
        }
        if !self.settings.iter().any(|v| *v == rel) {
            self.settings.push(rel.into());
        }
        Ok(())
    }
}
