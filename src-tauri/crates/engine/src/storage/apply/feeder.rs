//! Feeder's game-side host, shaders, optional compatibility shim and
//! (on x86) the independent 64-bit process all share one backup ledger.
mod compat;
mod shaders;
mod source;
use super::*;
use crate::storage::preflight::can_write;
pub use source::{prepare_feeder, reshade_setup};

const CONSUMER: &str = "renodx-dlss5.addon64";
const RUNTIMES: [(&str, &str); 2] = [("nvngx_dlssnr.dll", "nr"), ("nvngx_dlss.dll", "sr")];

struct Feeder<'a> {
    tx: &'a mut Transaction,
    manifest: Value,
    config: &'a Value,
    files: &'a Value,
    bin: &'a Path,
    exe: &'a Path,
    host: PathBuf,
    profile: &'a Path,
    api: &'a str,
    bits: u32,
    log: &'a mut dyn FnMut(Value),
}

impl Feeder<'_> {
    fn read_text(&self, file: &Path) -> Result<String> {
        Ok(if self.tx.exists(file) {
            ini::decode(&self.tx.read(file)?)
        } else {
            String::new()
        })
    }
    fn write_config(&mut self, file: &Path, value: &str) -> Result<()> {
        self.tx.write_tracked(
            &mut self.manifest,
            file,
            value.as_bytes(),
            &json!({"kind":"config"}),
        )?;
        Ok(())
    }
    fn copy(&mut self, source: &Path, dest: &Path, kind: &str) -> Result<()> {
        self.tx
            .copy_tracked(&mut self.manifest, source, dest, &json!({"kind":kind}))?;
        Ok(())
    }
    fn disable(&mut self, file: &Path) -> Result<()> {
        let before = self.tx.digest(file)?;
        let rel = self.tx.track_before_write(
            &mut self.manifest,
            file,
            &json!({"kind":"disabled-component"}),
            Some(&before),
        )?;
        set_installed_hash(&mut self.manifest, &rel, None);
        self.tx.save_manifest(&self.manifest)?;
        self.tx.guarded_remove(file, &json!(before))?;
        Ok(())
    }

    fn runtime(&self, name: &str) -> Result<&Value> {
        rows(&self.config["source"]["payload"])
            .iter()
            .rev()
            .find(|v| text(&v["name"]).eq_ignore_ascii_case(name))
            .ok_or_else(|| fail("errNoNeuralRuntime"))
    }
    fn check_runtime(&self) -> Result<()> {
        for (name, feature) in RUNTIMES {
            let _ = self.runtime(name)?;
            let dest = self.host.join(name);
            if let Some(file) = self.tx.effective(&dest) {
                ensure!(
                    Version::open(&file).matches_nvidia(feature),
                    fail("errRuntimeIdentity")
                );
                ensure!(
                    bitness(&file, true) == Some(64),
                    fail("errRuntimeArchitecture")
                );
            }
        }
        Ok(())
    }
    fn install_host_file(&mut self, source: &Path, name: &str, kind: &str) -> Result<()> {
        let dest = child(&self.host, name)?;
        let rel = self.tx.relative(&dest)?;
        let version = Version::open(source).number();
        if kind == "runtime"
            && let Some(current) = self.tx.effective(&dest)
        {
            if name.eq_ignore_ascii_case("nvngx_dlssnr.dll") && key(source) == key(&dest) {
                self.tx.purpose(
                    &dest,
                    if recorded(&self.manifest, &rel) {
                        "required"
                    } else {
                        "reuse"
                    },
                );
                return Ok(());
            }
            let installed = Version::open(&current).number();
            if newer_than(
                installed.as_deref().unwrap_or_default(),
                version.as_deref().unwrap_or_default(),
            ) {
                (self.log)(
                    json!({"code":"skipNewerVersion","params":{"rel":rel,"version":installed,"ours":version}}),
                );
                return Ok(());
            }
        }
        self.tx.copy_tracked(
            &mut self.manifest,
            source,
            &dest,
            &json!({"kind":kind,"newVersion":version}),
        )?;
        (self.log)(
            json!({"code":if kind=="addon"{"addonInstalled"}else{"added"},"params":{"rel":rel,"name":name,"version":version}}),
        );
        Ok(())
    }
    fn install_host(&mut self) -> Result<()> {
        set_aside_rivals(self.tx, &mut self.manifest, &self.host, CONSUMER, self.log)?;
        if self.bits == 32 {
            self.install_host_file(
                Path::new(text(&self.files["host64"])),
                "dlss5-feed-host64.exe",
                "feeder",
            )?;
        }
        self.install_host_file(Path::new(text(&self.files["hostAddon"])), CONSUMER, "addon")?;
        for (name, _) in RUNTIMES {
            let file = self.runtime(name)?.clone();
            self.install_host_file(
                Path::new(text(&file["path"])),
                text(&file["name"]),
                "runtime",
            )?;
        }
        if self.bits == 32 {
            host::install_at(
                self.tx,
                &mut self.manifest,
                self.config,
                host::Instance {
                    dir: &self.host,
                    api: "dxgi",
                    bits: 64,
                    game: false,
                },
                self.log,
            )?;
            let file = child(&self.host, "ReShade.ini")?;
            self.write_config(&file, &ini::configure_host_reshade(&self.read_text(&file)?))?;
        }
        Ok(())
    }

    fn vulkan_files(&mut self) -> Result<()> {
        let root = Path::new(text(
            &self.files[if self.bits == 32 {
                "feedLayer32"
            } else {
                "feedLayer64"
            }],
        ));
        if !root.is_dir() {
            return Ok(());
        }
        let files = self.tx.read_dir(root)?;
        let dir = child(self.bin, "dlss5-feed-vk-layer")?;
        let mut launcher = None;
        for file in &files {
            let dest = dir.join(file.file_name().ok_or(JournalError::Unsafe)?);
            self.copy(file, &dest, "feeder")?;
            if file
                .extension()
                .is_some_and(|v| v.eq_ignore_ascii_case("bat"))
            {
                launcher.get_or_insert(dest);
            }
        }
        if !files.is_empty() {
            (self.log)(
                json!({"code":"feedVkLayerReady","params":{"rel":self.tx.relative(launcher.as_deref().unwrap_or(&dir))?}}),
            );
        }
        Ok(())
    }

    fn run(mut self) -> Result<Value> {
        self.check_runtime()?;
        self.manifest["route"] = json!("feeder");
        self.manifest["game"]["bitness"] = json!(self.bits);
        self.manifest["game"]["apiLabel"] = self.config["apiLabel"].clone();
        self.manifest["game"]["emulator"] = self.config["emulator"].clone();
        retire_old_shader_compiler(self.tx, &mut self.manifest, self.bin, self.log)?;
        self.loader()?;
        let (addon, name) = if self.bits == 32 {
            ("addon32", "dlss5-feed.addon32")
        } else {
            ("addon64", "dlss5-feed.addon64")
        };
        self.copy(
            Path::new(text(&self.files[addon])),
            &child(self.bin, name)?,
            "feeder",
        )?;
        (self.log)(json!({"code":"addonInstalled","params":{"name":name}}));
        let provider = self.shaders()?;
        self.configure(provider)?;
        self.install_host()?;
        if self.api == "vulkan" {
            self.vulkan_files()?;
        }
        let payload = Path::new(text(&self.config["source"]["payloadRoot"]));
        enable_addon_in_ini(
            self.tx,
            self.bin,
            &[name],
            &mut self.manifest,
            payload,
            self.log,
        )?;
        enable_addon_in_ini(
            self.tx,
            &self.host,
            &[CONSUMER],
            &mut self.manifest,
            payload,
            self.log,
        )?;
        self.tx.save_manifest(&self.manifest)?;
        (self.log)(json!({"code":"applyDone","params":{}}));
        Ok(self.manifest)
    }
}

pub fn install_feeder(
    tx: &mut Transaction,
    config: &Value,
    log: &mut dyn FnMut(Value),
) -> Result<Value> {
    let exe = Path::new(text(&config["exePath"]));
    let bin = exe.parent().ok_or(JournalError::Unsafe)?;
    let bits = config["bitness"]
        .as_u64()
        .map(|v| v as u32)
        .or_else(|| bitness(exe, false))
        .unwrap_or(0);
    let source = &config["source"];
    let files = &source["feeder"];
    let api = text(&config["api"]);
    let profile = Path::new(text(&config["userDataDir"]));
    ensure!(can_write(tx, bin), fail("errNoWriteAccess"));
    ensure!(
        source["hasNeuralRendering"] == true,
        fail("errNoNeuralRuntime")
    );
    let ready = files
        .get(if bits == 32 { "ok32" } else { "ok64" })
        .unwrap_or(&files["ok"]);
    ensure!(ready == true, fail("errFeederSupportMissing"));
    ensure!(
        matches!(bits, 32 | 64)
            && matches!(
                api,
                "dxgi" | "ddraw" | "d3d8" | "d3d9" | "d3d10" | "opengl" | "vulkan"
            )
            && (!matches!(api, "ddraw" | "d3d8") || bits == 32),
        fail("errFeederApiUnsupported")
    );
    ensure!(
        api != "vulkan" || (files["vulkanOk"] == true && profile.is_absolute()),
        fail("errVulkanSupportMissing")
    );
    let host = if bits == 32 {
        child(bin, "host64")?
    } else {
        bin.to_owned()
    };
    let manifest = tx.begin_manifest(exe, api, false)?;
    Feeder {
        tx,
        manifest,
        config,
        files,
        bin,
        exe,
        host,
        profile,
        api,
        bits,
        log,
    }
    .run()
}
