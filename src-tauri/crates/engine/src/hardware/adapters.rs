use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::System::{
        Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            CoSetProxyBlanket, CoUninitialize, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
        },
        Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE},
        Variant::VARIANT,
        Wmi::{
            IWbemClassObject, IWbemLocator, WBEM_FLAG_CONNECT_USE_MAX_WAIT, WBEM_FLAG_FORWARD_ONLY,
            WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_S_TIMEDOUT, WbemLocator,
        },
    },
    core::{BSTR, PCWSTR, w},
};

/// ECMAScript word boundaries are ASCII, including on localized systems.
macro_rules! has {
    ($name:expr,$expr:literal) => {{
        static PATTERN: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(
                &concat!("(?i)", $expr)
                    .replace(r"\b", r"(?-u:\b)")
                    .replace(r"\d", "[0-9]"),
            )
            .unwrap()
        });
        PATTERN.is_match($name)
    }};
}
pub(super) use has;

#[derive(Clone, Default)]
pub(super) struct Adapter {
    pub(super) name: String,
    pnp: String,
    compatibility: String,
    driver: String,
}

fn virtual_name(text: &str) -> bool {
    has!(
        text,
        r"\b(?:parsec|sunlogin|oray|virtual\s*display|indirect\s*display|iddsample|usbmmidd|spacedesk|deskreen|luminadisplay|amiddf|citrix\s+indirect|vmware\s+svga|virtualbox|vboxvideo|qemu|qxl|bochs|hyper-v\s+video|remote\s+display|splashtop|anydesk|teamviewer|todesk|rustdesk|moonlight\s+virtual|apollo\s+virtual|sunshine\s+virtual|meta\s+virtual\s+monitor|oculus\s+virtual|mtt\s+virtual)\b"
    )
}

fn arc(name: &str) -> bool {
    has!(name, r"\barc\b.*(?:\b[ab]\d{3}\b|\bpro\s+[ab]\d{2,3}\b)")
}

impl Adapter {
    fn vendor(&self) -> Option<u16> {
        if !self.pnp.get(..8)?.eq_ignore_ascii_case(r"PCI\VEN_") {
            return None;
        }
        u16::from_str_radix(self.pnp.get(8..12)?, 16).ok()
    }

    pub(super) fn nvidia(&self) -> bool {
        self.vendor() == Some(0x10de) || has!(&self.name, r"\bnvidia\b")
    }

    fn kind(&self) -> &'static str {
        let name = self.name.as_str();
        if has!(
            name,
            r"\bmicrosoft\s+(?:basic\s+display\b|基本显示适配器|基本顯示卡)"
        ) || has!(&self.pnp, r"^ROOT\\BASICDISPLAY")
        {
            return "basic";
        }
        if virtual_name(name)
            || virtual_name(&self.compatibility)
            || (has!(&self.pnp, r"^(?:SWD|ROOT|USB|UMB)\\")
                && has!(
                    &format!("{name} {}", self.compatibility),
                    r"virtual|remote|mirror|idd(?:driver|device|adapter)|虚拟显示|远程显示"
                ))
        {
            return "virtual";
        }
        if self.vendor() == Some(0x10de)
            || (has!(name, r"\bnvidia\b")
                && has!(name, r"\b(?:rtx|gtx|geforce|quadro|tesla|titan|mx\d{3})\b"))
        {
            return "discrete";
        }
        match self.vendor() {
            Some(0x1002)
                if has!(
                    name,
                    r"\b(?:radeon\s+rx|radeon\s+pro\s+w|radeon\s+vii|r9\s+\d|r7\s+\d|rx\s*(?:[4-9]\d{2,3}|\d{4})|vega\s*(?:56|64)|firepro|instinct)\b"
                ) =>
            {
                "discrete"
            }
            Some(0x1002)
                if has!(
                    name,
                    r"\bradeon(?:\(tm\))?\s*(?:graphics|vega\s*(?:[3-9]|1[01])\b|\d{3}m\b)|(?:^|\s)amd\s+radeon(?:\(tm\))?\s+graphics\b"
                ) =>
            {
                "integrated"
            }
            Some(0x8086) if arc(name) => "discrete",
            Some(0x8086)
                if has!(
                    name,
                    r"\b(?:uhd|hd|iris|xe)\s*graphics\b|\bintel(?:\(r\))?\s+(?:arc(?:\(tm\))?\s+)?graphics\b"
                ) =>
            {
                "integrated"
            }
            _ => "unknown",
        }
    }

    fn rank(&self) -> u8 {
        match self.vendor() {
            Some(0x10de) if has!(&self.name, r"\bRTX\b") => 0,
            Some(0x10de) => 1,
            Some(0x1002) if has!(&self.name, r"\bRX\s*(?:[5-9]\d{3}|\d{5})") => 2,
            Some(0x1002) if has!(&self.name, r"\bRX\s*\d") => 3,
            Some(0x8086) if arc(&self.name) => 4,
            Some(0x8086) if has!(&self.name, r"\bArc\b") => 5,
            Some(0x1002) => 6,
            _ => 7,
        }
    }
}

pub(super) fn primary(rows: &[Adapter]) -> (&str, Option<bool>) {
    let mut hardware = rows.iter().filter(|row| row.kind() != "virtual");
    let Some(first) = hardware.clone().min_by_key(|row| row.rank()) else {
        return ("", None);
    };
    let present = if first.vendor() == Some(0x10de) {
        Some(true)
    } else if hardware.all(|row| matches!(row.vendor(), Some(0x1002 | 0x8086))) {
        Some(false)
    } else {
        None
    };
    (&first.name, present)
}

pub(super) fn normalize(
    inventory: Option<Vec<Adapter>>,
    smi: Option<&str>,
) -> (Vec<Value>, Option<bool>) {
    let ok = inventory.is_some();
    let mut devices = HashMap::<String, usize>::new();
    let mut out = Vec::<Value>::new();
    for adapter in inventory.unwrap_or_default() {
        let id = adapter.pnp.to_lowercase();
        let i = if !id.is_empty() {
            *devices.entry(id).or_insert(out.len())
        } else {
            out.len()
        };
        if i == out.len() {
            out.push(json!({"name":adapter.name,"kind":adapter.kind()}));
        } else if out[i]["kind"] == "unknown" {
            out[i]["kind"] = adapter.kind().into();
        }
        if !adapter.driver.is_empty() && out[i]["driver"].is_null() {
            out[i]["driver"] = adapter.driver.into();
        }
    }
    let initial = out.len();
    for line in smi.unwrap_or_default().lines() {
        let mut parts = line.split(',').map(str::trim);
        let (Some(name), Some(driver)) = (parts.next(), parts.next()) else {
            continue;
        };
        if name.is_empty()
            || driver.is_empty()
            || has!(name, r"^(?:N/A|unknown)$")
            || out[..initial].iter().any(|row| {
                row["name"]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case(name))
            })
        {
            continue;
        }
        out.push(json!({"name":name,"kind":"discrete","driver":driver}));
    }
    let has_kind = |kind: &str| out.iter().any(|r| r["kind"] == kind);
    let discrete = has_kind("discrete");
    let integrated = has_kind("integrated");
    let hybrid = if !ok {
        None
    } else if discrete && integrated {
        Some(true)
    } else if has_kind("basic") || has_kind("unknown") || !(discrete || integrated) {
        None
    } else {
        Some(false)
    };
    (out, hybrid)
}

/// A WMI timeout must not hide adapters that GDI can still enumerate. GDI
/// may omit a sleeping discrete adapter, so this inventory is only partial.
pub(super) fn display_devices() -> Vec<Adapter> {
    use windows_sys::Win32::Graphics::Gdi::{
        DISPLAY_DEVICE_MIRRORING_DRIVER, DISPLAY_DEVICEW, EnumDisplayDevicesW,
    };
    fn text(field: &[u16]) -> String {
        String::from_utf16_lossy(
            &field[..field.iter().position(|&c| c == 0).unwrap_or(field.len())],
        )
        .trim()
        .to_owned()
    }
    let mut rows = Vec::new();
    for index in 0..128 {
        let mut device = DISPLAY_DEVICEW {
            cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        // SAFETY: null selects the desktop. The output buffer has the stated size.
        if unsafe { EnumDisplayDevicesW(std::ptr::null(), index, &mut device, 0) } == 0 {
            break;
        }
        let name = text(&device.DeviceString);
        if !name.is_empty() && device.StateFlags & DISPLAY_DEVICE_MIRRORING_DRIVER == 0 {
            rows.push(Adapter {
                name,
                pnp: text(&device.DeviceID),
                ..Default::default()
            });
        }
    }
    rows
}

fn property(object: &IWbemClassObject, key: PCWSTR) -> String {
    let mut value = VARIANT::default();
    // SAFETY: keys are NUL-terminated literals. VARIANT clears its own storage.
    if unsafe { object.Get(key, 0, &mut value, None, None) }.is_err() {
        return String::new();
    }
    BSTR::try_from(&value)
        .map(|s| String::from_utf16_lossy(&s).trim().to_owned())
        .unwrap_or_default()
}

fn wmi() -> Option<Vec<Adapter>> {
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: constructed only after successful initialization on this thread.
            unsafe { CoUninitialize() };
        }
    }
    // SAFETY: all COM calls and interfaces stay on this worker. The apartment
    // is dropped after the enumerator, service, and locator have been released.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?;
        let _apartment = Apartment;
        let locator: IWbemLocator =
            CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).ok()?;
        let blank = BSTR::new();
        let services = locator
            .ConnectServer(
                &BSTR::from(r"ROOT\CIMV2"),
                &blank,
                &blank,
                &blank,
                WBEM_FLAG_CONNECT_USE_MAX_WAIT.0,
                &blank,
                None,
            )
            .ok()?;
        CoSetProxyBlanket(
            &services,
            RPC_C_AUTHN_WINNT,
            RPC_C_AUTHZ_NONE,
            None,
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )
        .ok()?;
        let rows=services.ExecQuery(&BSTR::from("WQL"),
            &BSTR::from("SELECT Name, PNPDeviceID, DriverVersion, AdapterCompatibility FROM Win32_VideoController"),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY, None).ok()?;
        let deadline = Instant::now() + Duration::from_secs(4);
        let mut inventory = Vec::new();
        loop {
            let mut object = [None];
            let mut count = 0;
            let remaining = deadline.checked_duration_since(Instant::now())?;
            let status = rows.Next(remaining.as_millis() as i32, &mut object, &mut count);
            if status.is_err() || status.0 == WBEM_S_TIMEDOUT.0 {
                return None;
            }
            if count == 0 {
                return Some(inventory);
            }
            let item = object[0].as_ref()?;
            let name = property(item, w!("Name"));
            if name.is_empty() {
                continue;
            }
            inventory.push(Adapter {
                name,
                pnp: property(item, w!("PNPDeviceID")),
                compatibility: property(item, w!("AdapterCompatibility")),
                driver: property(item, w!("DriverVersion")),
            });
        }
    }
}

// ConnectServer can block even with a semisynchronous query. Share the
// outstanding request when GPU and environment checks run concurrently.
pub(super) fn enumerate() -> Option<Vec<Adapter>> {
    type Waiter = mpsc::Sender<Option<Vec<Adapter>>>;
    static PENDING: Mutex<Vec<Waiter>> = Mutex::new(Vec::new());
    let (tx, rx) = mpsc::channel();
    {
        let mut pending = PENDING.lock().ok()?;
        if pending.len() >= 128 {
            return None;
        }
        if pending.is_empty() {
            thread::Builder::new()
                .name("video-inventory".into())
                .spawn(move || {
                    let result = wmi();
                    let mut waiters = PENDING.lock().unwrap_or_else(|e| e.into_inner());
                    for tx in waiters.drain(..) {
                        let _ = tx.send(result.clone());
                    }
                })
                .ok()?;
        }
        pending.push(tx);
    }
    rx.recv_timeout(Duration::from_secs(5)).ok().flatten()
}
