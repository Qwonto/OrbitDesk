//! Native folder selection. No command shell or external dialog utility.
//! The HTTP thread owns its COM apartment; no borrowed values escape the call.
use std::{
    ffi::c_void,
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, Ordering},
};

static OPEN: AtomicBool = AtomicBool::new(false);
struct DialogGuard;
impl Drop for DialogGuard {
    fn drop(&mut self) {
        OPEN.store(false, Ordering::Release);
    }
}

#[repr(C)]
struct BrowseInfo {
    owner: isize,
    root: *const c_void,
    name: *mut u16,
    title: *const u16,
    flags: u32,
    callback: Option<unsafe extern "system" fn(isize, u32, isize, isize) -> i32>,
    data: isize,
    image: i32,
}
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<BrowseInfo>() == 64);

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoInitializeEx(reserved: *mut c_void, flags: u32) -> i32;
    fn CoUninitialize();
    fn CoTaskMemFree(ptr: *mut c_void);
}
#[link(name = "shell32")]
unsafe extern "system" {
    fn SHBrowseForFolderW(info: *mut BrowseInfo) -> *mut c_void;
    fn SHGetPathFromIDListEx(id: *const c_void, path: *mut u16, count: u32, flags: u32) -> i32;
}

pub fn choose() -> Result<String, &'static str> {
    if OPEN.swap(true, Ordering::AcqRel) {
        return Err("Окно выбора папки уже открыто.");
    }
    let _guard = DialogGuard;
    let title: Vec<u16> = "Orbit Desk · Выберите локальную папку проекта"
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let mut display = [0u16; 260];
    let mut path = vec![0u16; 32768];
    const FILESYSTEM_FOLDERS: u32 = 0x0001;
    const EDITABLE_DIALOG: u32 = 0x0050;
    const NO_NEW_FOLDER: u32 = 0x0200;
    let mut info = BrowseInfo {
        owner: 0,
        root: null(),
        name: display.as_mut_ptr(),
        title: title.as_ptr(),
        flags: FILESYSTEM_FOLDERS | EDITABLE_DIALOG | NO_NEW_FOLDER,
        callback: None,
        data: 0,
        image: 0,
    };
    // SAFETY: BROWSEINFOW has Windows SDK layout (pack 8). One STA for this
    // synchronous call, live UTF-16 buffers, bounded copy and exactly one free
    // of the PIDLIST returned by the shell. Null means cancelled by the user.
    unsafe {
        if CoInitializeEx(null_mut(), 0x2) < 0 {
            return Err("Проводник недоступен. Вставьте путь вручную.");
        }
        let pidl = SHBrowseForFolderW(&mut info);
        if pidl.is_null() {
            CoUninitialize();
            return Ok(String::new());
        }
        let ok = SHGetPathFromIDListEx(pidl, path.as_mut_ptr(), path.len() as u32, 0);
        CoTaskMemFree(pidl);
        CoUninitialize();
        if ok == 0 {
            return Err("Выберите локальный каталог или вставьте его путь вручную.");
        }
    }
    let end = path
        .iter()
        .position(|v| *v == 0)
        .ok_or("Не удалось получить путь.")?;
    let result = String::from_utf16(&path[..end]).map_err(|_| "Не удалось прочитать путь.")?;
    let selected = std::path::Path::new(&result);
    if result.len() > 4096
        || result.starts_with(r"\\")
        || result.chars().any(char::is_control)
        || selected.parent().is_none()
        || !crate::providers::local_absolute(selected)
    {
        return Err("Выберите локальную папку проекта, не сетевой путь или корень диска.");
    }
    if crate::providers::looks_like_secret(&result) {
        return Err("Путь похож на строку с ключом доступа. Выберите другую папку.");
    }
    Ok(result)
}
