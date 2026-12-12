use crate::{
    calculator::{Calculation, calculate},
    paint::Canvas,
    platform::{self, wide},
    view::*,
    worker::{Reply, UPDATE, Worker},
};
use std::{
    cell::RefCell,
    fs,
    ptr::{null, null_mut},
    sync::atomic::Ordering,
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Dwm::*, Gdi::*},
    System::{Com::*, DataExchange::*, LibraryLoader::GetModuleHandleW, Memory::*},
    UI::{
        Controls::MARGINS, HiDpi::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*,
    },
};
const TRAY: u32 = WM_APP + 2;
const SHOW: u32 = WM_APP + 3;
const HIDE: u32 = WM_APP + 4;
const CLASS: &str = "LumenSearch.FloatingWindow.v1";
thread_local! {static APP:RefCell<Option<App>>=const{RefCell::new(None)};}
struct App {
    hwnd: HWND,
    p: Panel,
    canvas: Option<Canvas>,
    worker: Worker,
    factor: f32,
    x: i32,
    y: i32,
    high: u16,
    restart: u32,
    icon: HICON,
    launch_pending: bool,
}
fn ctrl() -> bool {
    unsafe { GetKeyState(VK_CONTROL as i32) < 0 }
}
fn paste() -> String {
    unsafe {
        if OpenClipboard(null_mut()) == 0 {
            return String::new();
        }
        let h = GetClipboardData(13);
        let mut result = String::new();
        if !h.is_null() {
            let ptr = GlobalLock(h) as *const u16;
            if !ptr.is_null() {
                let data = std::slice::from_raw_parts(ptr, (GlobalSize(h) / 2).min(512));
                result = String::from_utf16_lossy(
                    &data[..data.iter().position(|c| *c == 0).unwrap_or(data.len())],
                );
                GlobalUnlock(h);
            }
        }
        CloseClipboard();
        result
    }
}
#[cfg(not(test))]
fn copy(hwnd: HWND, s: &str) -> bool {
    unsafe {
        if OpenClipboard(hwnd) == 0 {
            return false;
        }
        let mut ok = false;
        let txt = wide(s);
        let h = GlobalAlloc(GMEM_MOVEABLE, txt.len() * 2);
        if !h.is_null() {
            let ptr = GlobalLock(h) as *mut u16;
            if !ptr.is_null() {
                ptr.copy_from_nonoverlapping(txt.as_ptr(), txt.len());
                GlobalUnlock(h);
                ok = EmptyClipboard() != 0 && !SetClipboardData(13, h).is_null();
                if !ok {
                    GlobalFree(h);
                }
            } else {
                GlobalFree(h);
            }
        }
        CloseClipboard();
        ok
    }
}
fn register(hwnd: HWND, index: usize) -> bool {
    let (mods, vk) = [
        (MOD_ALT, VK_SPACE),
        (MOD_ALT | MOD_SHIFT, VK_SPACE),
        (MOD_CONTROL | MOD_ALT, VK_L),
        (MOD_CONTROL | MOD_SHIFT, VK_L),
    ][index];
    unsafe { RegisterHotKey(hwnd, index as i32 + 1, mods | MOD_NOREPEAT, vk as u32) != 0 }
}
impl App {
    fn save(&self) {
        let _ = platform::save_text(
            "settings.txt",
            format!("{} {} {}", self.p.theme, self.p.tint, self.p.shortcut),
        );
    }
    fn appearance(&mut self) {
        self.p.dark = match self.p.theme {
            1 => false,
            2 => true,
            _ => platform::system_dark(),
        };
        unsafe {
            let set = |key: i32, v: i32| {
                DwmSetWindowAttribute(self.hwnd, key as u32, (&v as *const i32).cast(), 4)
            };
            set(DWMWA_USE_IMMERSIVE_DARK_MODE, self.p.dark as i32);
            set(DWMWA_WINDOW_CORNER_PREFERENCE, 2);
            let margins = MARGINS {
                cxLeftWidth: -1,
                cxRightWidth: -1,
                cyTopHeight: -1,
                cyBottomHeight: -1,
            };
            DwmExtendFrameIntoClientArea(self.hwnd, &margins);
            self.p.glass = set(
                DWMWA_SYSTEMBACKDROP_TYPE,
                if self.p.tint == 2 { 1 } else { 3 },
            ) >= 0;
        }
    }
    fn tray(&self, add: bool) {
        unsafe {
            let mut data: NOTIFYICONDATAW = std::mem::zeroed();
            data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
            data.hWnd = self.hwnd;
            data.uID = 1;
            data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
            data.uCallbackMessage = TRAY;
            data.hIcon = self.icon;
            let tip = wide("Lumen · Search apps and files");
            data.szTip[..tip.len()].copy_from_slice(&tip);
            Shell_NotifyIconW(if add { NIM_ADD } else { NIM_DELETE }, &data);
        }
    }
    fn tray_menu(&mut self) {
        unsafe {
            let menu = CreatePopupMenu();
            let mut pt = POINT::default();
            GetCursorPos(&mut pt);
            for (n, s) in ["Search", "Settings", "Rebuild index", "Quit Lumen"]
                .iter()
                .enumerate()
            {
                AppendMenuW(menu, MF_STRING, n + 1, wide(s).as_ptr());
            }
            SetForegroundWindow(self.hwnd);
            let id = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                null(),
            );
            DestroyMenu(menu);
            match id {
                1 => self.show(false),
                2 => self.show(true),
                3 => self.worker.refresh(),
                4 => self.act(Act::Quit),
                _ => {}
            }
        }
    }
    fn position(&mut self) {
        unsafe {
            let mut pt = POINT::default();
            GetCursorPos(&mut pt);
            let monitor = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            GetMonitorInfoW(monitor, &mut info);
            let r = info.rcWork;
            let (mut dx, mut dy) = (96, 96);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            let w = (r.right - r.left) as f32;
            let h = (r.bottom - r.top) as f32;
            self.factor = (dx as f32 / 96.)
                .min((w - 26.) / W)
                .min((h - 16.) / 458.)
                .max(0.5);
            self.p.rows = (((h / self.factor - 192.) / ROW) as usize).clamp(3, 7);
            self.x = r.left + ((w - W * self.factor) * 0.5) as i32;
            let max_height = (LIST + ROW * self.p.rows as f32 + 48.).max(458.) * self.factor;
            self.y = r.top + (h * 0.255).min(h - max_height - 8.).max(6.) as i32;
        }
    }
    fn resize(&self) {
        unsafe {
            SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                self.x,
                self.y,
                (W * self.factor).round() as i32,
                (self.p.height() * self.factor).round() as i32,
                SWP_NOACTIVATE | SWP_NOCOPYBITS,
            );
            self.redraw();
        }
    }
    fn redraw(&self) {
        unsafe {
            InvalidateRect(self.hwnd, null(), 0);
        }
    }
    fn show(&mut self, prefs: bool) {
        self.p.prefs = prefs;
        self.p.hover = None;
        self.p.cursor_on = true;
        self.position();
        self.appearance();
        self.resize();
        unsafe {
            ShowWindow(self.hwnd, SW_SHOW);
            SetForegroundWindow(self.hwnd);
            SetFocus(self.hwnd);
            SetTimer(self.hwnd, 1, 530, None);
        }
    }
    fn hide(&mut self) {
        unsafe {
            KillTimer(self.hwnd, 1);
            KillTimer(self.hwnd, 2);
            ShowWindow(self.hwnd, SW_HIDE);
        }
        self.p.calculation = None;
        self.p.copy_status = CopyStatus::Ready;
        self.p.query.clear();
        self.p.caret = 0;
        self.p.scope = 0;
        self.p.selected = false;
        self.p.note.clear();
        self.p.list.clear();
        self.p.first = 0;
        self.p.row = 0;
        self.p.waiting = false;
        self.launch_pending = false;
        self.worker.query("", 0);
    }
    fn paint(&mut self) {
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(self.hwnd, &mut ps);
            let mut rc = RECT::default();
            GetClientRect(self.hwnd, &mut rc);
            if self.canvas.is_none() {
                self.canvas = Canvas::new(self.hwnd as usize).ok()
            }
            if let Some(g) = self.canvas.as_mut() {
                let bg = if self.p.dark { 0x141b26 } else { 0xf6f9fc };
                let alpha = if self.p.glass {
                    [0.36, 0.70, 1.][self.p.tint]
                } else {
                    1.
                };
                if g.begin(hdc, rc.right, rc.bottom, 96. * self.factor, bg, alpha)
                    .is_ok()
                {
                    self.p.draw(g);
                    if g.end().is_err() {
                        self.canvas = None;
                    }
                }
            }
            EndPaint(self.hwnd, &ps);
        }
    }
    fn update(&mut self) {
        self.p.note.clear();
        self.p.cursor_on = true;
        self.p.selected = false;
        self.launch_pending = false;
        self.p.first = 0;
        self.p.row = 0;
        self.p.copy_status = CopyStatus::Ready;
        self.p.calculation = if self.p.scope == 0 {
            calculate(&self.p.query)
        } else {
            None
        };
        self.p.waiting = self.p.calculation.is_none() && !self.p.query.trim().is_empty();
        if !self.p.waiting {
            self.p.list.clear()
        }
        // Advance the query ID even for math to invalidate in-flight file results.
        self.worker.query(
            if self.p.waiting { &self.p.query } else { "" },
            self.p.scope,
        );
        self.resize();
    }
    fn receive(&mut self) {
        let mut layout = false;
        while let Ok(msg) = self.worker.rx.try_recv() {
            match msg {
                Reply::Status(s) => self.p.status = s,
                Reply::Hits(id, list) if id == self.worker.id.load(Ordering::Relaxed) => {
                    self.p.list = list;
                    self.p.waiting = false;
                    self.select(self.p.row);
                    layout = true;
                }
                _ => {}
            }
        }
        if unsafe { IsWindowVisible(self.hwnd) } == 0 {
            return;
        }
        if layout {
            self.resize()
        } else {
            self.redraw()
        }
        if self.launch_pending && !self.p.waiting {
            self.launch_pending = false;
            self.open(false)
        }
    }
    fn select(&mut self, n: usize) {
        self.p.row = n.min(self.p.list.len().saturating_sub(1));
        self.p.first = self
            .p
            .first
            .min(self.p.row)
            .max((self.p.row + 1).saturating_sub(self.p.rows));
    }
    fn open(&mut self, reveal: bool) {
        if self.p.waiting {
            self.launch_pending = !reveal;
            return;
        }
        let Some(h) = self.p.list.get(self.p.row).cloned() else {
            return;
        };
        if platform::open(&h, reveal) {
            self.worker.used(h);
            self.hide();
        } else {
            self.p.note = "Couldn’t open this item. Try rebuilding the index.".into();
            self.redraw()
        }
    }
    fn act(&mut self, a: Act) {
        self.p.note.clear();
        match a {
            Act::Settings => {
                self.p.prefs = !self.p.prefs;
                self.p.hover = None;
            }
            Act::Theme(t) => {
                self.p.theme = t;
                self.appearance();
                self.save()
            }
            Act::Tint(t) => {
                self.p.tint = t;
                self.appearance();
                self.save()
            }
            Act::Shortcut => {
                let old = self.p.shortcut;
                for step in 1..=4 {
                    let i = (old + step) % 4;
                    if register(self.hwnd, i) {
                        if self.p.registered {
                            unsafe {
                                UnregisterHotKey(self.hwnd, old as i32 + 1);
                            }
                        }
                        self.p.shortcut = i;
                        self.p.registered = true;
                        self.p.note = format!("Shortcut set to {}", KEYS[i]);
                        self.save();
                        break;
                    }
                }
                if self.p.note.is_empty() {
                    self.p.note = "No other shortcut is currently available.".into()
                }
            }
            Act::Start => match platform::startup(Some(!self.p.startup)) {
                Ok(val) => self.p.startup = val,
                Err(_) => self.p.note = "Couldn’t update launch at sign-in".into(),
            },
            Act::Rebuild => {
                self.worker.refresh();
                self.p.note = "Refreshing your local search index…".into()
            }
            Act::Quit => unsafe {
                self.tray(false);
                UnregisterHotKey(self.hwnd, self.p.shortcut as i32 + 1);
                PostQuitMessage(0);
                return;
            },
            Act::Scope(i) => {
                self.p.scope = i;
                self.update();
                return;
            }
            Act::Open(i) => {
                if !self.p.waiting {
                    self.select(i);
                    self.open(ctrl())
                }
                return;
            }
            Act::CopyAnswer => {
                if let Some(Calculation::Answer(answer)) = &self.p.calculation {
                    self.p.copy_status = if copy(self.hwnd, answer) {
                        CopyStatus::Copied
                    } else {
                        CopyStatus::Busy
                    };
                    if !self.hwnd.is_null() {
                        unsafe {
                            SetTimer(self.hwnd, 2, 1600, None);
                        }
                        self.redraw();
                    }
                }
                return;
            }
            Act::Clear => {
                self.p.caret = 0;
                self.p.query.clear();
                self.p.scope = 0;
                self.update();
                return;
            }
            Act::Input => {
                self.p.selected = false;
                self.p.cursor_on = true;
            }
            Act::Dismiss => {
                self.hide();
                return;
            }
        }
        self.resize()
    }
    fn insert(&mut self, s: &str) {
        if self.p.prefs {
            return;
        }
        if self.p.selected {
            self.p.query.clear();
            self.p.caret = 0;
        }
        let text: String = s
            .chars()
            .filter(|c| !c.is_control())
            .take(512 - self.p.query.chars().count().min(512))
            .collect();
        self.p.query.insert_str(self.p.caret, &text);
        self.p.caret += text.len();
        self.update();
    }
    fn key(&mut self, v: u16, control: bool) {
        if v == VK_ESCAPE {
            self.act(if self.p.prefs {
                Act::Settings
            } else {
                Act::Dismiss
            });
            return;
        }
        if control && v == VK_OEM_COMMA {
            self.act(Act::Settings);
            return;
        }
        if self.p.prefs {
            return;
        }
        let prev = self.p.query[..self.p.caret]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i);
        let next = self.p.caret
            + self.p.query[self.p.caret..]
                .chars()
                .next()
                .map_or(0, char::len_utf8);
        match v {
            VK_RETURN if self.p.calculation.is_some() => {
                self.act(Act::CopyAnswer);
                return;
            }
            VK_RETURN => {
                self.open(control);
                return;
            }
            VK_TAB => {
                self.act(Act::Scope(
                    (self.p.scope
                        + if unsafe { GetKeyState(VK_SHIFT.into()) } < 0 {
                            3
                        } else {
                            1
                        })
                        % 4,
                ));
                return;
            }
            VK_UP => self.select(self.p.row.saturating_sub(1)),
            VK_DOWN => self.select(self.p.row + 1),
            VK_NEXT => self.select(self.p.row + self.p.rows),
            VK_PRIOR => self.select(self.p.row.saturating_sub(self.p.rows)),
            VK_HOME | VK_LEFT | VK_END | VK_RIGHT => {
                self.p.caret = match v {
                    VK_HOME => 0,
                    VK_END => self.p.query.len(),
                    VK_LEFT => prev,
                    _ => next,
                };
                self.p.selected = false;
            }
            VK_A if control => {
                self.p.selected = true;
                self.p.caret = self.p.query.len()
            }
            VK_V if control => {
                let s = paste();
                if !s.is_empty() {
                    self.insert(&s)
                }
            }
            VK_C | VK_X if control && self.p.selected => {
                if copy(self.hwnd, &self.p.query) && v == VK_X {
                    self.insert("")
                }
            }
            VK_C if control && self.p.calculation.is_some() => {
                self.act(Act::CopyAnswer);
                return;
            }
            VK_BACK | VK_DELETE => {
                if self.p.selected {
                    self.insert("");
                    return;
                }
                let (start, end) = if v == VK_BACK {
                    (if control { 0 } else { prev }, self.p.caret)
                } else {
                    (self.p.caret, next)
                };
                self.p.query.replace_range(start..end, "");
                self.p.caret = start;
                self.update()
            }
            _ => {}
        }
        self.p.cursor_on = true;
        self.redraw()
    }
    fn handle(&mut self, msg: u32, w: usize, l: isize) -> Option<isize> {
        if msg == self.restart {
            self.tray(true);
            return Some(0);
        }
        unsafe {
            match msg {
                WM_HOTKEY => {
                    if IsWindowVisible(self.hwnd) != 0 {
                        self.hide()
                    } else {
                        self.show(false)
                    }
                }
                SHOW => self.show(w == 1),
                HIDE => {
                    if GetForegroundWindow() != self.hwnd {
                        self.hide()
                    }
                }
                WM_CLOSE => self.hide(),
                WM_ACTIVATE if w & 65535 == 0 => {
                    PostMessageW(self.hwnd, HIDE, 0, 0);
                }
                WM_PAINT => self.paint(),
                WM_ERASEBKGND => return Some(1),
                WM_SETTINGCHANGE | WM_THEMECHANGED => {
                    self.appearance();
                    self.redraw()
                }
                WM_TIMER if w == 2 => {
                    KillTimer(self.hwnd, 2);
                    self.p.copy_status = CopyStatus::Ready;
                    self.redraw();
                }
                WM_TIMER => {
                    if !self.p.prefs && !self.p.selected {
                        self.p.cursor_on = !self.p.cursor_on;
                        self.redraw()
                    }
                }
                WM_KEYDOWN => self.key(w as u16, ctrl()),
                WM_CHAR if w >= 32 && w != 127 => {
                    let unit = w as u16;
                    if (0xd800..=0xdbff).contains(&unit) {
                        self.high = unit
                    } else {
                        let high = std::mem::take(&mut self.high);
                        self.insert(&if high != 0 {
                            String::from_utf16_lossy(&[high, unit])
                        } else {
                            String::from_utf16_lossy(&[unit])
                        })
                    }
                }
                WM_LBUTTONUP | WM_MOUSEMOVE => {
                    let x = (l as i16) as f32 / self.factor;
                    let y = ((l >> 16) as i16) as f32 / self.factor;
                    let a = self.p.at(x, y);
                    if msg == WM_MOUSEMOVE {
                        if self.p.hover != a {
                            self.p.hover = a;
                            self.redraw()
                        }
                        SetCursor(LoadCursorW(
                            null_mut(),
                            match a {
                                Some(Act::Input) => IDC_IBEAM,
                                Some(_) => IDC_HAND,
                                None => IDC_ARROW,
                            },
                        ));
                    } else if let Some(a) = a {
                        if self.p.query.is_char_boundary(self.p.offset)
                            && a == Act::Input
                            && let Some(g) = &mut self.canvas
                        {
                            self.p.caret = self.p.query.len();
                            for (j, c) in self.p.query[self.p.offset..].char_indices() {
                                let i = self.p.offset + j;
                                if 67.
                                    + g.measure(
                                        &self.p.query[self.p.offset..i + c.len_utf8()],
                                        24,
                                        0,
                                    )
                                    > x
                                {
                                    self.p.caret = i;
                                    break;
                                }
                            }
                        }
                        self.act(a)
                    }
                }
                WM_MOUSEWHEEL if !self.p.prefs => {
                    if ((w >> 16) as i16) > 0 {
                        self.select(self.p.row.saturating_sub(2))
                    } else {
                        self.select(self.p.row + 2)
                    }
                    self.redraw()
                }
                TRAY => match l as u32 {
                    WM_LBUTTONUP => self.show(false),
                    WM_RBUTTONUP => self.tray_menu(),
                    _ => {}
                },
                UPDATE => self.receive(),
                _ => return None,
            }
        }
        Some(0)
    }
}
unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: usize, l: isize) -> isize {
    // User32 can synchronously re-enter during window placement and activation.
    let handled = APP.with(|cell| cell.try_borrow_mut().ok()?.as_mut()?.handle(msg, w, l));
    handled.unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, w, l) })
}
pub fn run() {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let class = wide(CLASS);
        let prior = FindWindowW(class.as_ptr(), null());
        let hidden = std::env::args().any(|s| s == "--hidden");
        if !prior.is_null() {
            if !hidden {
                let mut pid = 0;
                GetWindowThreadProcessId(prior, &mut pid);
                AllowSetForegroundWindow(pid);
                PostMessageW(prior, SHOW, 0, 0);
            }
            return;
        }
        CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        let instance = GetModuleHandleW(null());
        let mut icon = LoadIconW(instance, 1usize as _);
        if icon.is_null() {
            icon = LoadIconW(null_mut(), IDI_APPLICATION)
        }
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: instance,
            hIcon: icon,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW | WS_EX_TOPMOST,
            class.as_ptr(),
            wide("Lumen Search").as_ptr(),
            WS_POPUP,
            0,
            0,
            692,
            78,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            return;
        }
        let mut p = Panel::default();
        let settings_path = platform::store().join("settings.txt");
        if fs::symlink_metadata(&settings_path).is_ok_and(|m| m.is_file() && m.len() <= 64)
            && let Ok(settings) = fs::read_to_string(settings_path)
        {
            let v: Vec<usize> = settings
                .split_whitespace()
                .filter_map(|s| s.parse().ok())
                .collect();
            if let [t, a, k] = v[..] {
                p.theme = t.min(2);
                p.tint = a.min(2);
                p.shortcut = k.min(3)
            }
        }
        p.startup = platform::startup(None).unwrap_or(false);
        p.registered = register(hwnd, p.shortcut);
        let app = App {
            hwnd,
            p,
            canvas: None,
            worker: Worker::start(hwnd as usize),
            factor: 1.,
            x: 0,
            y: 0,
            high: 0,
            restart: RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()),
            icon,
            launch_pending: false,
        };
        app.tray(true);
        APP.with(|c| c.replace(Some(app)));
        if !hidden {
            PostMessageW(hwnd, SHOW, 0, 0);
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        APP.with(|c| c.replace(None));
        DestroyWindow(hwnd);
        CoUninitialize();
    }
}

#[cfg(test)]
thread_local! {static TEST_CLIPBOARD: RefCell<String> = const {RefCell::new(String::new())};}
#[cfg(test)]
fn copy(_: HWND, text: &str) -> bool {
    TEST_CLIPBOARD.with(|value| value.replace(text.to_owned()));
    true
}

#[test]
fn calculator_panel_and_copy_actions() {
    // Exercise the real Direct2D layout on an offscreen DC without touching the
    // desktop, clipboard, running search engine, or global shortcut.
    unsafe {
        assert!(CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) >= 0);
        let mut app = App {
            hwnd: null_mut(),
            p: Panel::default(),
            canvas: None,
            worker: Worker::detached(),
            factor: 1.,
            x: 0,
            y: 0,
            high: 0,
            restart: 0,
            icon: null_mut(),
            launch_pending: false,
        };
        let mut canvas = Canvas::new(0).unwrap();
        let dc = CreateCompatibleDC(null_mut());
        let mut info = BITMAPINFO::default();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = W as i32;
        info.bmiHeader.biHeight = 180;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        let mut bits = null_mut();
        let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        assert!(!bmp.is_null());
        let original = SelectObject(dc, bmp);
        for (q, dark, action) in [
            ("29 / 5", false, 0),
            ("29 divided by 5", true, 1),
            ("29 ÷ 5", false, 2),
            ("29/0", true, 3),
        ] {
            app.p.query = q.into();
            app.p.caret = q.len();
            app.p.dark = dark;
            app.p.copy_status = CopyStatus::Ready;
            app.p.calculation = calculate(q);
            assert_eq!(app.p.height(), 180.);
            canvas
                .begin(
                    dc,
                    W as i32,
                    180,
                    96.,
                    if dark { 0x141b26 } else { 0xf6f9fc },
                    1.,
                )
                .unwrap();
            app.p.draw(&mut canvas);
            canvas.end().unwrap();
            if std::env::var_os("LUMEN_RENDER_TEST").is_some() {
                let pixels = std::slice::from_raw_parts(bits.cast::<u8>(), 692 * 180 * 4);
                std::fs::write(format!("target/calculator-{action}.bgra"), pixels).unwrap();
            }
            let target = app.p.at(606., 118.);
            if action == 3 {
                assert_eq!(target, None);
                continue;
            }
            assert_eq!(target, Some(Act::CopyAnswer));
            TEST_CLIPBOARD.with(|v| v.borrow_mut().clear());
            match action {
                0 => app.act(target.unwrap()),
                1 => app.key(VK_RETURN, false),
                _ => app.key(VK_C, true),
            }
            TEST_CLIPBOARD.with(|v| assert_eq!(v.borrow().as_str(), "5.8"));
            assert!(matches!(app.p.copy_status, CopyStatus::Copied));
        }
        drop(canvas);
        SelectObject(dc, original);
        DeleteObject(bmp);
        DeleteDC(dc);
        CoUninitialize();
    }
}
