//! NVAPI dynamic DRS bindings for one title-specific setting. The API IDs,
//! structure revisions and offsets mirror the original MilesDriverProfile.cs.
//! Never edit a base profile, a global profile or a shared game profile.
use anyhow::{Context, Result, ensure};
use std::{ffi::c_void, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{FreeLibrary, HMODULE},
    System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
};

const SETTING: u32 = 0x104d6667;
const APP_SIZE: usize = 20492;
const PROFILE_SIZE: usize = 4116;
const SETTING_SIZE: usize = 12320;
const MISSING: &str = "NVIDIA DRS interface unavailable.";
const UNSUPPORTED: &str = "Dedicated Miles Morales driver profile unavailable.";
type Handle = *mut c_void;
type Query = unsafe extern "C" fn(u32) -> Handle;
type Simple = unsafe extern "C" fn() -> i32;
type SessionFn = unsafe extern "C" fn(Handle) -> i32;
type Create = unsafe extern "C" fn(*mut Handle) -> i32;
type Profile = unsafe extern "C" fn(Handle, *mut Handle) -> i32;
type Find = unsafe extern "C" fn(Handle, *const u16, *mut Handle, *mut u32) -> i32;
type BufferCall = unsafe extern "C" fn(Handle, Handle, *mut u32) -> i32;
type List = unsafe extern "C" fn(Handle, Handle, u32, *mut u32, *mut u32) -> i32;
type Get = unsafe extern "C" fn(Handle, Handle, u32, *mut u32) -> i32;
type Delete = unsafe extern "C" fn(Handle, Handle, u32) -> i32;

struct Library(HMODULE);
impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: This guard owns the successful LoadLibraryExW reference.
        unsafe {
            FreeLibrary(self.0);
        }
    }
}
struct Session {
    ptr: Handle,
    query: Query,
    destroy: SessionFn,
    unload: Simple,
    _library: Library,
}
impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: The initialized library remains loaded until after this
        // destructor. A failed Create can leave the session pointer null.
        unsafe {
            if !self.ptr.is_null() {
                (self.destroy)(self.ptr);
            }
            (self.unload)();
        }
    }
}
struct Buffer(Vec<u32>);
impl Buffer {
    fn new(size: usize, revision: u32, count: usize) -> Self {
        let mut data = vec![0; size / 4 * count];
        for chunk in data.chunks_exact_mut(size / 4) {
            chunk[0] = size as u32 | (revision << 16)
        }
        Self(data)
    }
    fn ptr(&mut self) -> *mut u32 {
        self.0.as_mut_ptr()
    }
    fn get(&self, offset: usize) -> u32 {
        self.0[offset / 4]
    }
    fn name(&self, offset: usize) -> Result<String> {
        let mut units = self.0[offset / 4..offset / 4 + 1024]
            .iter()
            .flat_map(|v| [*v as u16, (*v >> 16) as u16]);
        let mut text = Vec::new();
        for unit in units.by_ref() {
            if unit == 0 {
                return Ok(String::from_utf16(&text)?);
            }
            text.push(unit)
        }
        anyhow::bail!("Invalid DRS profile name.")
    }
}

fn check(status: i32) -> Result<()> {
    ensure!(status == 0, "NVIDIA DRS {status}");
    Ok(())
}
macro_rules! bind {
    ($query:expr,$id:expr,$signature:ty) => {{
        let ptr = ($query)($id);
        ensure!(!ptr.is_null(), MISSING);
        std::mem::transmute::<Handle, $signature>(ptr)
    }};
}

impl Session {
    fn open() -> Result<Self> {
        ensure!(size_of::<usize>() == 8, MISSING);
        let name: Vec<u16> = "nvapi64.dll".encode_utf16().chain([0]).collect();
        // SAFETY: Only load the system driver. Each interface ID is bound to
        // its NVAPI C signature, and all function pointers are checked for
        // absence before use. The session owns the library on every path.
        unsafe {
            let module = LoadLibraryExW(name.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            ensure!(!module.is_null(), MISSING);
            let library = Library(module);
            let raw =
                GetProcAddress(module, c"nvapi_QueryInterface".as_ptr().cast()).context(MISSING)?;
            let query = std::mem::transmute::<unsafe extern "system" fn() -> isize, Query>(raw);
            let unload = bind!(query, 0xd22bdd7e, Simple);
            let destroy = bind!(query, 0xdad9cff8, SessionFn);
            check(bind!(query, 0x0150e828, Simple)())?;
            let mut session = Session {
                ptr: null_mut(),
                query,
                destroy,
                unload,
                _library: library,
            };
            check(bind!(query, 0x0694d52e, Create)(&mut session.ptr))?;
            ensure!(!session.ptr.is_null(), MISSING);
            check(bind!(query, 0x375dbd6b, SessionFn)(session.ptr))?;
            Ok(session)
        }
    }

    fn game(&self) -> Result<Handle> {
        let (mut game, mut base, mut global) = (null_mut(), null_mut(), null_mut());
        let mut app = Buffer::new(APP_SIZE, 4, 1);
        let mut info = Buffer::new(PROFILE_SIZE, 1, 1);
        let name: Vec<u16> = "MilesMorales.exe".encode_utf16().chain([0]).collect();
        // SAFETY: The session is live, each output buffer has its ABI size
        // and revision, and the application count is bounded before use.
        unsafe {
            check(bind!(self.query, 0xeee566b2, Find)(
                self.ptr,
                name.as_ptr(),
                &mut game,
                app.ptr(),
            ))?;
            check(bind!(self.query, 0xda8466a0, Profile)(self.ptr, &mut base))?;
            check(bind!(self.query, 0x617bff9f, Profile)(
                self.ptr,
                &mut global,
            ))?;
            ensure!(
                !game.is_null() && game != base && game != global,
                UNSUPPORTED
            );
            check(bind!(self.query, 0x61cd6fd6, BufferCall)(
                self.ptr,
                game,
                info.ptr(),
            ))?;
            let count = info.get(4108);
            ensure!(
                info.get(4104) != 0
                    && (1..=16).contains(&count)
                    && info.name(4)? == "Marvel's Spider-Man: Miles Morales",
                UNSUPPORTED
            );
            let mut apps = Buffer::new(APP_SIZE, 4, count as usize);
            let mut actual = count;
            check(bind!(self.query, 0x7fa2173a, List)(
                self.ptr,
                game,
                0,
                &mut actual,
                apps.ptr(),
            ))?;
            ensure!(actual == count, "Application list changed.");
            let mut renderer = false;
            for i in 0..count as usize {
                let name = apps.name(APP_SIZE * i + 8)?;
                match name
                    .rsplit(['\\', '/'])
                    .next()
                    .unwrap_or_default()
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "milesmorales.exe" => renderer = true,
                    "i31_steam_release.exe" | "i31_steam_finaldm.exe" => (),
                    _ => anyhow::bail!("Driver profile also controls another game."),
                }
            }
            ensure!(renderer, "Renderer missing from driver profile.");
            Ok(game)
        }
    }

    fn read(&self, game: Handle) -> Result<Option<u32>> {
        let mut data = Buffer::new(SETTING_SIZE, 1, 1);
        // SAFETY: The handle came from this session and the DRS_SETTING_V1
        // buffer is live and correctly aligned for the requested setting.
        let result =
            unsafe { bind!(self.query, 0x73bf8338, Get)(self.ptr, game, SETTING, data.ptr()) };
        if result == -160 {
            return Ok(None);
        }
        check(result)?;
        ensure!(data.get(4104) == 0, "Unexpected DRS setting type.");
        if data.get(4108) != 0 || data.get(4112) != 0 {
            return Ok(None);
        }
        let current = data.get(8220);
        ensure!(current <= 15, "Unsupported driver count.");
        Ok(Some(current))
    }
}

pub(super) fn read() -> Result<Option<u32>> {
    let session = Session::open()?;
    session.read(session.game()?)
}

pub(super) fn replace(expected: Option<u32>, next: Option<u32>) -> Result<()> {
    ensure!(next.is_none_or(|n| n <= 15), "Unsupported driver count.");
    let session = Session::open()?;
    let game = session.game()?;
    ensure!(
        session.read(game)? == expected,
        "Driver count changed since preview."
    );
    if expected == next {
        return Ok(());
    }
    // SAFETY: Only the dedicated, revalidated game profile is writable. The
    // DWORD structure remains allocated until NvAPI_DRS_SetSetting returns.
    unsafe {
        if let Some(value) = next {
            let mut data = Buffer::new(SETTING_SIZE, 1, 1);
            data.0[4100 / 4] = SETTING;
            data.0[8220 / 4] = value;
            check(bind!(session.query, 0x577dd202, BufferCall)(
                session.ptr,
                game,
                data.ptr(),
            ))?;
        } else {
            check(bind!(session.query, 0xe4a26362, Delete)(
                session.ptr,
                game,
                SETTING,
            ))?;
        }
        check(bind!(session.query, 0xfcbc7e14, SessionFn)(session.ptr))?;
    }
    drop(session);
    ensure!(
        read()? == next,
        "Driver did not retain the requested count."
    );
    Ok(())
}
