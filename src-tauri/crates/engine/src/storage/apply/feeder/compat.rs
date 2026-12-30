use super::*;
use crate::review::occupied;
use crate::storage::registration::legacy;

impl Feeder<'_> {
    pub(super) fn wrapper(&mut self) -> Result<()> {
        let dg = Path::new(text(&self.files["dgVoodooDir"]));
        ensure!(!dg.as_os_str().is_empty(), fail("errDgVoodooMissing"));
        let dll = match self.api {
            "d3d8" => "D3D8.dll",
            "ddraw" => "DDraw.dll",
            _ => "D3D9.dll",
        };
        let official = dg
            .join(if self.bits == 32 { "MS/x86" } else { "MS/x64" })
            .join(dll);
        let src = if official.exists() || self.bits == 64 {
            official
        } else {
            dg.join(dll)
        };
        let conf = dg.join("dgVoodoo.conf");
        let cpl = dg.join("dgVoodooCpl.exe");
        ensure!(
            [&src, &cpl, &conf].iter().all(|f| f.is_file()),
            fail("errDgVoodooMissing")
        );
        ensure!(
            bitness(&src, false).is_none_or(|n| n == self.bits),
            fail("errReShadeArchitecture")
        );
        let imm = src.with_file_name("D3DImm.dll");
        for name in ["DDraw.dll", "D3DImm.dll", "D3D8.dll", "D3D9.dll"] {
            if name == dll || (name == "D3DImm.dll" && self.api == "ddraw") {
                continue;
            }
            let stale = child(self.bin, name)?;
            if self
                .tx
                .effective(&stale)
                .is_some_and(|file| Version::open(&file).mentions("dgVoodoo"))
            {
                self.disable(&stale)?;
            }
        }
        for file in [&src, &cpl]
            .into_iter()
            .chain((self.api == "ddraw" && imm.is_file()).then_some(&imm))
        {
            let dest = self.bin.join(file.file_name().ok_or(JournalError::Unsafe)?);
            self.copy(file, &dest, "dgvoodoo")?;
            (self.log)(
                json!({"code":"added","params":{"rel":self.tx.relative(&dest)?,"version":Version::open(file).number()}}),
            );
        }
        let dest = child(self.bin, "dgVoodoo.conf")?;
        let exists = self.tx.exists(&dest);
        let base = if exists {
            self.read_text(&dest)?
        } else {
            ini::decode(&std::fs::read(&conf)?)
        };
        let configured = ini::configure_dg_voodoo(&base, self.bits, exists);
        self.write_config(&dest, &configured)?;
        for sub in ["e2driver", "drivers", "driver", "renderers"] {
            let dir = child(self.bin, sub)?;
            if !self.tx.is_dir(&dir) {
                continue;
            }
            let dest = child(&dir, "dgVoodoo.conf")?;
            let value = if self.tx.exists(&dest) {
                ini::configure_dg_voodoo(&self.read_text(&dest)?, self.bits, true)
            } else {
                configured.clone()
            };
            self.write_config(&dest, &value)?;
        }
        Ok(())
    }

    pub(super) fn preloader(&mut self) -> Result<bool> {
        if self.bits != 32 || !matches!(self.api, "ddraw" | "d3d8" | "d3d9" | "opengl") {
            return Ok(false);
        }
        let src = Path::new(text(&self.files["preloader32"]));
        if !src.is_file() {
            return Ok(false);
        }
        let dest = child(self.bin, "winmm.dll")?;
        if self.tx.exists(&dest) && !was_added(&self.manifest, &self.tx.relative(&dest)?) {
            self.tx.notice(format!(
                "{} 已保留原文件，跳过可选的 32 位预加载器。",
                occupied(&dest)
            ));
            return Ok(false);
        }
        ensure!(
            bitness(src, false) == Some(32),
            fail("errReShadeArchitecture")
        );
        self.copy(src, &dest, "dgvoodoo")?;
        (self.log)(
            json!({"code":"added","params":{"rel":self.tx.relative(&dest)?,"version":Version::open(src).number()}}),
        );
        legacy::prepare(self.tx, self.bin, self.profile, &mut self.manifest)?;
        let file = child(self.bin, "NeuralFrame-Legacy.ini")?;
        let configured = legacy::configure(
            self.tx,
            self.exe,
            &self.read_text(&file)?,
            &self.manifest["legacyRegistry"],
        );
        self.write_config(&file, &configured)?;
        Ok(true)
    }

    pub(super) fn loader(&mut self) -> Result<()> {
        let wrapped = matches!(self.api, "ddraw" | "d3d8" | "d3d9");
        if wrapped {
            self.wrapper()?;
        }
        let preloader = self.preloader()?;
        if self.api == "vulkan" {
            self.manifest["vulkanLayer"] = crate::storage::registration::vulkan::register(
                self.tx,
                Path::new(text(&self.files["vulkanLayerDir"])),
                self.profile,
                self.bits,
                false,
            )?;
            self.tx.save_manifest(&self.manifest)?;
            (self.log)(
                json!({"code":"vulkanLayerInstalled","params":{"global":true,"manifest":self.manifest["vulkanLayer"]["manifest"]}}),
            );
        } else {
            let api = if wrapped || self.api == "d3d10" {
                "dxgi"
            } else {
                self.api
            };
            let hook = host::install_at(
                self.tx,
                &mut self.manifest,
                self.config,
                host::Instance {
                    dir: self.bin,
                    api,
                    bits: self.bits,
                    game: true,
                },
                self.log,
            )?;
            if preloader && self.api == "opengl" {
                let file = child(self.bin, "ReShade32.dll")?;
                if self.tx.exists(&file)
                    && !was_added(&self.manifest, &self.tx.relative(&file)?)
                    && self.tx.effective(&file).is_none_or(|p| {
                        !Version::open(&p).mentions("ReShade") || bitness(&p, false) != Some(32)
                    })
                {
                    return Err(fail("errLoaderConflict"));
                }
                self.copy(&hook, &file, "reshade")?;
            }
        }
        Ok(())
    }
}
