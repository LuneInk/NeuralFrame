use super::*;
use std::collections::VecDeque;

impl Feeder<'_> {
    fn tree(&mut self, source: &Path, dest: &Path) -> Result<()> {
        ensure!(
            !source.as_os_str().is_empty() && source.is_dir(),
            fail("errShaderInstall")
        );
        let mut pending = VecDeque::from([PathBuf::new()]);
        while let Some(relative) = pending.pop_front() {
            let dir = source.join(&relative);
            for file in self.tx.read_dir(&dir)? {
                let metadata = file.symlink_metadata()?;
                if crate::storage::is_redirect(&metadata) {
                    continue;
                }
                let rel = relative.join(file.file_name().ok_or(JournalError::Unsafe)?);
                if metadata.is_dir() {
                    pending.push_back(rel);
                } else if metadata.is_file() {
                    let target = dest.join(&rel);
                    self.copy(&file, &target, "shader")?;
                    (self.log)(
                        json!({"code":"added","params":{"rel":self.tx.relative(&target)?,"version":Value::Null}}),
                    );
                }
            }
        }
        Ok(())
    }

    fn lumenite(&mut self, source: &Path, dest: &Path) -> Result<()> {
        let shaders = dest.join("Shaders");
        for name in [
            "AnamorphicBloom",
            "LSAO",
            "QuantAO",
            "QuantMotion",
            "RTAO",
            "SSSR",
            "TRAA",
        ] {
            let stale = shaders.join(format!("lumenite_{name}.fx"));
            if self.tx.exists(&stale) {
                self.disable(&stale)?;
            }
        }
        let kernel = source.join("Shaders/lumenite_Kernel.fx");
        if kernel.is_file() {
            self.copy(&kernel, &shaders.join("lumenite_Kernel.fx"), "shader")?;
        }
        let includes = source.join("Shaders/include");
        if includes.is_dir() {
            self.tree(&includes, &shaders.join("include"))?;
        }
        self.tree(&source.join("Textures"), &dest.join("Textures"))?;
        for name in ["LICENSE.md", "NOTICE"] {
            let file = source.join(name);
            if file.is_file() {
                self.copy(
                    &file,
                    &dest.join("Licenses").join(format!("LumeniteFX-{name}")),
                    "license",
                )?;
            }
        }
        Ok(())
    }

    pub(super) fn shaders(&mut self) -> Result<u32> {
        let root = Path::new(text(&self.files["shaderRoot"]));
        let dest = child(self.bin, "reshade-shaders")?;
        self.tree(root, &dest)?;
        let feed = Path::new(text(&self.files["feedShader"]));
        if feed.is_file() && key(feed) != key(&root.join("Shaders/DLSS5_Feed.fx")) {
            self.copy(feed, &dest.join("Shaders/DLSS5_Feed.fx"), "shader")?;
        }
        let lumenite = Path::new(text(&self.files["lumeniteRoot"]));
        let provider = if self.bits == 32 || lumenite.as_os_str().is_empty() {
            2
        } else {
            3
        };
        if !lumenite.as_os_str().is_empty() {
            self.lumenite(lumenite, &dest)?;
        }
        self.manifest["feeder"] = json!({"version":self.files["version"].as_str().unwrap_or("unknown"),"provider":provider});
        if let Some(base) = feed.ancestors().nth(3) {
            let name = "Verify-DLSS5Feeder.ps1";
            let source = base.join(name);
            if source.is_file() {
                self.copy(&source, &self.bin.join(name), "diagnostics")?;
            }
        }
        let motion = if provider == 3 {
            "Shaders/lumenite_Kernel.fx"
        } else {
            "Shaders/vort_Motion.fx"
        };
        for rel in [
            "Shaders/DLSS5_Feed.fx",
            motion,
            "Shaders/ReShade.fxh",
            "Shaders/ReShadeUI.fxh",
            "Shaders/Includes/vort_Defs.fxh",
            "Textures/vort_BlueNoise.png",
        ] {
            ensure!(self.tx.is_file(&dest.join(rel)), fail("errShaderInstall"));
        }
        Ok(provider)
    }

    pub(super) fn configure(&mut self, provider: u32) -> Result<()> {
        let file = child(self.bin, "ReShade.ini")?;
        let mut body = ini::configure_game_reshade(&self.read_text(&file)?, provider);
        let xenia = self.config["emulator"]["key"] == "xenia";
        if self.bits == 64 {
            body = ini::configure_consumer(&body, false, xenia);
        }
        let mut preset = ini::preset_path(self.bin, &body);
        if self.tx.relative(&preset).is_err() {
            body = ini::set(&body, "GENERAL", "PresetPath", r".\ReShadePreset.ini");
            preset = child(self.bin, "ReShadePreset.ini")?;
        }
        self.write_config(&file, &body)?;
        let preset_text = ini::configure_preset(&self.read_text(&preset)?, provider, xenia);
        self.write_config(&preset, &preset_text)?;
        let config = child(self.bin, "dlss5-feed.cfg")?;
        self.write_config(&config, &ini::configure_feed(&self.read_text(&config)?))?;
        Ok(())
    }
}
