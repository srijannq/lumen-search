use crate::{catalog::APP, search::Hit};
use std::{
    fs::File,
    io::{self, Write},
    path::{Path, PathBuf},
    ptr::null_mut,
    thread,
};
use windows::{
    Win32::{System::Com::*, UI::Shell::*},
    core::*,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
    Storage::FileSystem::*,
};

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
pub fn store() -> PathBuf {
    PathBuf::from(std::env::var_os("LOCALAPPDATA").expect("LocalAppData")).join("LumenSearch")
}

// Never truncate an existing link. Use a new file in the same directory, then
// publish it in a single rename so readers see only complete versions.
pub fn publish(path: &Path, write: impl FnOnce(File) -> io::Result<()>) -> io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let temp = path.with_extension(format!(
        "{}-{}.part",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let file = File::create_new(&temp)?;
    let result = write(file).and_then(|()| std::fs::rename(&temp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

pub fn save_text(name: &str, text: String) -> io::Result<()> {
    let dir = store();
    std::fs::create_dir_all(&dir)?;
    publish(&dir.join(name), |mut f| f.write_all(text.as_bytes()))
}

pub fn local_path(path: &str) -> bool {
    let b = path.as_bytes();
    b.len() >= 3
        && b[0].is_ascii_alphabetic()
        && &b[1..3] == b":\\"
        && !path[2..].contains([':', '/', '"', '\0'])
        && !path[3..]
            .split('\\')
            .any(|s| matches!(s, "." | "..") || s.ends_with([' ', '.']))
}

fn application_list() -> Result<Vec<Hit>> {
    unsafe {
        let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
        let it: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        let mut items = Vec::new();
        loop {
            let mut one = [None];
            it.Next(&mut one, None)?;
            let Some(item) = one[0].take() else { break };
            let get = |format| {
                let ptr = item.GetDisplayName(format).ok()?;
                let s = ptr.to_string().ok();
                CoTaskMemFree(Some(ptr.0.cast()));
                s
            };
            if let (Some(title), Some(id)) =
                (get(SIGDN_NORMALDISPLAY), get(SIGDN_PARENTRELATIVEPARSING))
            {
                items.push(Hit {
                    title,
                    path: format!("shell:AppsFolder\\{id}"),
                    kind: APP,
                })
            }
        }
        items.sort_by(|a, b| a.title.cmp(&b.title));
        Ok(items)
    }
}
pub fn applications() -> Vec<Hit> {
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let apps = application_list().unwrap_or_default();
        if init {
            CoUninitialize()
        }
        apps
    }
}

pub fn watch(root: PathBuf, notify: impl Fn(Option<String>) + Send + 'static) {
    thread::spawn(move || unsafe {
        let h = CreateFileW(
            wide(&root.to_string_lossy()).as_ptr(),
            FILE_LIST_DIRECTORY,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null_mut(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            null_mut(),
        );
        if h == INVALID_HANDLE_VALUE {
            notify(None);
            return;
        }
        let mut buffer = vec![0u32; 16384];
        let exclude = store();
        loop {
            let mut size = 0;
            if ReadDirectoryChangesW(
                h,
                buffer.as_mut_ptr().cast(),
                65536,
                1,
                FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME,
                &mut size,
                null_mut(),
                None,
            ) == 0
            {
                notify(None);
                break;
            }
            if size == 0 {
                notify(None);
                continue;
            }
            let mut pos = 0;
            while pos + 12 <= size as usize {
                let data = &buffer[pos / 4..];
                let len = data[2] as usize;
                if pos + 12 + len > size as usize {
                    break;
                }
                let units: &[u16] = bytemuck::cast_slice(&data[3..]);
                let path = root.join(String::from_utf16_lossy(&units[..len / 2]));
                if !path.starts_with(&exclude)
                    && !path.components().any(|c| c.as_os_str() == "$Recycle.Bin")
                {
                    notify(Some(path.to_string_lossy().into_owned()));
                }
                if data[0] == 0 {
                    break;
                }
                pos += data[0] as usize;
            }
        }
        CloseHandle(h);
    });
}

pub fn startup(enable: Option<bool>) -> std::io::Result<bool> {
    use winreg::{RegKey, enums::*};
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let run = hkcu.open_subkey_with_flags(
        r"Software\Microsoft\Windows\CurrentVersion\Run",
        KEY_READ | if enable.is_some() { KEY_SET_VALUE } else { 0 },
    )?;
    let key = "LumenSearch";
    if let Some(on) = enable {
        if on {
            run.set_value(
                key,
                &format!("\"{}\" --hidden", std::env::current_exe()?.display()),
            )?
        } else {
            run.delete_value(key)?
        }
    }
    Ok(run.get_value::<String, _>(key).is_ok())
}
pub fn system_dark() -> bool {
    use winreg::{RegKey, enums::*};
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|k| k.get_value::<u32, _>("AppsUseLightTheme"))
        .unwrap_or(1)
        == 0
}

pub fn open(h: &Hit, reveal: bool) -> bool {
    use windows_sys::Win32::UI::Shell::ShellExecuteW as execute;
    if h.kind == APP {
        if !h.path.starts_with("shell:AppsFolder\\") {
            return false;
        }
    } else if !local_path(&h.path) || !Path::new(&h.path).exists() {
        return false;
    }
    let file = wide(&h.path);
    unsafe {
        if reveal && h.kind != APP {
            let item = ILCreateFromPathW(PCWSTR(file.as_ptr()));
            if item.is_null() {
                return false;
            }
            let ok = SHOpenFolderAndSelectItems(item, None, 0).is_ok();
            ILFree(Some(item));
            return ok;
        }
        execute(
            null_mut(),
            std::ptr::null(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
        ) as isize
            > 32
    }
}

#[test]
fn filesystem_results_must_be_local_absolute_paths() {
    assert!(local_path(r"C:\Documents\Report (final).pdf"));
    for s in [
        r"\\server\share\a",
        r"\\?\C:\a",
        r"D:app.exe",
        r"C:\a\..\b",
        r"C:\a:file",
        r"shell:AppsFolder\Example",
        r"https://example.com",
        "C:\\bad\0name",
    ] {
        assert!(!local_path(s), "{s}");
    }
}
