use super::adapters::{Adapter, has, primary};
use serde_json::{Value, json};
use std::{
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// Driver telemetry is optional. Only two fixed, read-only queries exist.
pub(super) fn smi(full: bool) -> Option<String> {
    let (query, format, timeout) = if full {
        (
            "--query-gpu=name,driver_version,memory.total,memory.used,memory.free,power.default_limit,power.max_limit",
            "--format=csv,noheader,nounits",
            8,
        )
    } else {
        (
            "--query-gpu=name,driver_version",
            "--format=csv,noheader",
            3,
        )
    };
    let mut child = Command::new("nvidia-smi.exe")
        .args([query, format])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000)
        .spawn()
        .ok()?;
    let deadline = Instant::now() + Duration::from_secs(timeout);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => {
                let output = child.wait_with_output().ok()?;
                return String::from_utf8(output.stdout).ok();
            }
            Ok(Some(_)) => return None,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(15)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

pub(super) fn architecture(name: &str) -> Value {
    let laptop = has!(name, r"\b(?:Laptop|Mobile|Max-Q|Notebook)\b");
    let (family, code, sm, ngx, series) = if has!(name, r"\bRTX\s*50\d{2}|\bblackwell\b|\bGB20\d") {
        ("Blackwell", "blackwell", "120", "0x1B0", "RTX 50")
    } else if has!(name, r"\bRTX\s*40\d{2}|\bAda\b|\bL40|\bAD10\d") {
        ("Ada Lovelace", "ada", "89", "0x190", "RTX 40")
    } else if has!(name, r"\bRTX\s*30\d{2}|\bA\d000\b|\bGA10\d") {
        ("Ampere", "ampere", "86", "0x170", "RTX 30")
    } else if has!(name, r"\bRTX\s*20\d{2}|\bTITAN\s*RTX\b|\bTU10\d") {
        ("Turing", "turing", "75", "0x160", "RTX 20")
    } else {
        return json!({"family":"Unknown","code":"unknown","sm":null,"ngxArch":null,"series":"Unknown","isLaptop":false});
    };
    json!({"family":family,"code":code,"sm":sm,"ngxArch":ngx,"series":series,"isLaptop":laptop})
}

pub(super) fn detected_name(gpu: &Value) -> &str {
    if gpu["detected"] == false {
        ""
    } else {
        gpu["name"].as_str().unwrap_or_default()
    }
}

pub(super) fn profile(gpu: &Value) -> (&'static str, &'static str) {
    let name = detected_name(gpu);
    let arch = architecture(name);
    let mobile = arch["isLaptop"] == true;
    if arch["code"] == "blackwell" {
        return (
            "rtx50_desktop",
            if mobile {
                "blackwell-mobile"
            } else {
                "detected"
            },
        );
    }
    if has!(name, r"\bRTX\s*40\d{2}") {
        if mobile {
            return ("rtx40_laptop", "detected");
        }
        if gpu["vramTotalMB"]
            .as_f64()
            .is_some_and(|mb| mb > 0.0 && mb < 10240.0)
        {
            return ("rtx40_laptop", "low-vram");
        }
        return ("rtx40_desktop", "detected");
    }
    ("rtx40_laptop", "fallback")
}

fn telemetry(text: &str) -> Option<Vec<&str>> {
    text.lines()
        .map(|line| line.split(',').map(str::trim).collect::<Vec<_>>())
        .filter(|row| {
            row.len() == 7 && !row[0].is_empty() && !has!(row[0], r"^(?:N/A|unknown|\[.*\])$")
        })
        .min_by_key(|row| !has!(row[0], r"\bRTX\b"))
}

pub(super) fn gpu(text: Option<&str>, fallback: impl FnOnce() -> Option<Vec<Adapter>>) -> Value {
    let mut fields = [None; 5];
    let mut driver = "";
    let inventory;
    let (name, present) = if let Some(row) = text.and_then(telemetry) {
        if has!(row[1], r"^\d+(?:\.\d+)+$") {
            driver = row[1];
        }
        for (i, field) in row[2..].iter().enumerate() {
            if has!(field, r"^\d+(?:\.\d+)?$") {
                fields[i] = field
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite() && (*v > 0.0 || i == 1 || i == 2));
            }
        }
        (row[0], Some(true))
    } else {
        inventory = fallback().unwrap_or_default();
        primary(&inventory)
    };
    json!({
        "name":name, "detected":!name.is_empty(), "nvidiaPresent":present, "driver":driver,
        "architecture":architecture(name), "vramTotalMB":fields[0],"vramUsedMB":fields[1],
        "vramFreeMB":fields[2],"powerDefaultW":fields[3],"powerMaxW":fields[4],
    })
}
