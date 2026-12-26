#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod http;
mod summarize;
mod updater;

use std::cell::RefCell;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Write};
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::{Arc, Mutex};

use serde::Serialize;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::System::Threading::{
    CreateMutexW, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
    ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW,
    EVENT_OBJECT_NAMECHANGE, EVENT_SYSTEM_FOREGROUND, EnumChildWindows, GetClassNameW,
    GetCursorPos, GetForegroundWindow, GetMessageW, GetWindowRect, GetWindowTextLengthW,
    GetWindowTextW, GetWindowThreadProcessId, IDI_APPLICATION, IDYES, KillTimer, LoadIconW,
    MB_ICONERROR, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_YESNO, MF_GRAYED, MF_SEPARATOR,
    MF_STRING, MSG, MessageBoxW, PBT_APMRESUMEAUTOMATIC, PBT_APMSUSPEND, PostMessageW,
    PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SW_SHOWNORMAL, SetForegroundWindow,
    SetTimer, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TrackPopupMenu, TranslateMessage,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP, WM_COMMAND, WM_DESTROY, WM_NULL,
    WM_POWERBROADCAST, WM_RBUTTONUP, WM_TIMER, WM_WTSSESSION_CHANGE, WNDCLASSW, WTS_SESSION_LOCK,
    WTS_SESSION_UNLOCK,
};

const TIMER_ID: usize = 1;
const TIMER_INTERVAL_MS: u32 = 5_000;
const IDLE_THRESHOLD_MS: u32 = 180_000; // 3 minutes
const NAMECHANGE_DEBOUNCE_MS: u32 = 500;
const OBJID_WINDOW: i32 = 0;

const WM_TRAYICON: u32 = WM_APP + 1;
const TRAY_UID: u32 = 1;
const IDM_HEADER: usize = 1000;
const IDM_TOGGLE_PAUSE: usize = 1001;
const IDM_SUMMARIZE: usize = 1002;
const IDM_OPEN_LOGS: usize = 1003;
const IDM_CHECK_UPDATE: usize = 1004;
const IDM_QUIT: usize = 1005;

const CADENCE_FLUSH_TICKS: u32 = 12; // 12 * 5s = 60s

#[derive(Serialize)]
#[serde(tag = "src", rename_all = "lowercase")]
pub enum LogEntry<'a> {
    Win {
        ts: &'a str,
        app: &'a str,
        title: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        fullscreen: Option<bool>,
    },
    Chrome {
        ts: &'a str,
        domain: &'a str,
        url: &'a str,
        title: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        audible: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        muted: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pinned: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        grouped: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        tabs: Option<u32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        win_state: Option<&'a str>,
    },
    Cadence {
        ts: &'a str,
        ratio: f32,
        ticks: u32,
    },
    State {
        ts: &'a str,
        event: &'a str,
    },
}

pub struct JsonlLogger {
    dir: PathBuf,
    current_date: String,
    writer: Option<BufWriter<File>>,
}

impl JsonlLogger {
    fn new() -> std::io::Result<Self> {
        let dir = default_log_dir();
        fs::create_dir_all(&dir)?;
        Ok(Self {
            dir,
            current_date: String::new(),
            writer: None,
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn ensure_writer(&mut self, date: &str) -> std::io::Result<&mut BufWriter<File>> {
        if self.current_date != date || self.writer.is_none() {
            if let Some(mut old) = self.writer.take() {
                let _ = old.flush();
            }
            let path = self.dir.join(format!("{date}.jsonl"));
            let file = OpenOptions::new().create(true).append(true).open(path)?;
            self.writer = Some(BufWriter::new(file));
            self.current_date = date.to_owned();
        }
        Ok(self.writer.as_mut().expect("writer initialized"))
    }

    pub fn write_entry(&mut self, entry: LogEntry<'_>, date: &str) {
        if let Ok(writer) = self.ensure_writer(date) {
            if let Ok(line) = serde_json::to_string(&entry) {
                let _ = writeln!(writer, "{line}");
                let _ = writer.flush();
            }
        }
    }

    fn flush(&mut self) {
        if let Some(writer) = self.writer.as_mut() {
            let _ = writer.flush();
        }
    }
}

pub fn default_log_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("timerust")
}

struct TrackerState {
    logger: Arc<Mutex<JsonlLogger>>,
    log_dir: PathBuf,
    last_app: String,
    last_title: String,
    last_namechange_tick: u32,
    last_input_dwtime: u32,
    cadence_total_ticks: u32,
    cadence_active_ticks: u32,
    is_idle: bool,
    is_locked: bool,
    is_paused: bool,
    taskbar_created_msg: u32,
}

impl TrackerState {
    fn new(logger: Arc<Mutex<JsonlLogger>>, log_dir: PathBuf, taskbar_created_msg: u32) -> Self {
        Self {
            logger,
            log_dir,
            last_app: String::new(),
            last_title: String::new(),
            last_namechange_tick: 0,
            last_input_dwtime: get_last_input_time(),
            cadence_total_ticks: 0,
            cadence_active_ticks: 0,
            is_idle: false,
            is_locked: false,
            is_paused: false,
            taskbar_created_msg,
        }
    }

    fn flush_cadence(&mut self) {
        if self.cadence_total_ticks == 0 {
            return;
        }
        let ratio = (self.cadence_active_ticks as f32 / self.cadence_total_ticks as f32 * 100.0)
            .round()
            / 100.0;
        let ticks = self.cadence_total_ticks;
        self.cadence_total_ticks = 0;
        self.cadence_active_ticks = 0;
        let (ts, date) = now_ts_and_date();
        if let Ok(mut guard) = self.logger.lock() {
            guard.write_entry(LogEntry::Cadence { ts: &ts, ratio, ticks }, &date);
        }
    }

    fn log_state(&mut self, event: &str) {
        let (ts, date) = now_ts_and_date();
        if let Ok(mut guard) = self.logger.lock() {
            guard.write_entry(LogEntry::State { ts: &ts, event }, &date);
        }
    }

    fn flush(&mut self) {
        if let Ok(mut guard) = self.logger.lock() {
            guard.flush();
        }
    }

    fn record_foreground(&mut self, hwnd: HWND, force: bool) {
        if hwnd.is_null() || self.is_locked || self.is_paused {
            return;
        }
        let app = get_process_name(hwnd).unwrap_or_default();
        let title = get_window_title(hwnd);
        if app.is_empty() && title.is_empty() {
            return;
        }
        if !force && app == self.last_app && title == self.last_title {
            return;
        }
        if app != self.last_app && !self.last_app.is_empty() {
            self.flush_cadence();
        }
        let fullscreen = if is_window_fullscreen(hwnd) {
            Some(true)
        } else {
            None
        };
        let (ts, date) = now_ts_and_date();
        if let Ok(mut guard) = self.logger.lock() {
            guard.write_entry(
                LogEntry::Win {
                    ts: &ts,
                    app: &app,
                    title: &title,
                    fullscreen,
                },
                &date,
            );
        }
        self.last_app = app;
        self.last_title = title;
    }

    fn check_idle(&mut self) {
        if self.is_locked || self.is_paused {
            return;
        }
        let cur_dwtime = get_last_input_time();
        let input_changed = cur_dwtime != self.last_input_dwtime;
        self.last_input_dwtime = cur_dwtime;

        let idle_ms = unsafe { GetTickCount().wrapping_sub(cur_dwtime) };
        if !self.is_idle && idle_ms >= IDLE_THRESHOLD_MS {
            self.flush_cadence();
            self.is_idle = true;
            self.log_state("idle_start");
        } else if self.is_idle && idle_ms < IDLE_THRESHOLD_MS {
            self.is_idle = false;
            self.log_state("idle_end");
            let fg = unsafe { GetForegroundWindow() };
            self.record_foreground(fg, true);
        } else if !self.is_idle {
            self.cadence_total_ticks += 1;
            if input_changed {
                self.cadence_active_ticks += 1;
            }
            if self.cadence_total_ticks >= CADENCE_FLUSH_TICKS {
                self.flush_cadence();
            }
        }
    }
}

thread_local! {
    static STATE: RefCell<Option<TrackerState>> = const { RefCell::new(None) };
}

pub fn now_ts_and_date() -> (String, String) {
    let now = OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc());
    let ts = now
        .replace_nanosecond((now.nanosecond() / 1_000_000) * 1_000_000)
        .unwrap_or(now)
        .format(&Rfc3339)
        .unwrap_or_default();
    let date = format!("{:04}-{:02}-{:02}", now.year(), u8::from(now.month()), now.day());
    (ts, date)
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn add_tray_icon(hwnd: HWND) {
    unsafe {
        let mut nid: NOTIFYICONDATAW = zeroed();
        nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = TRAY_UID;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_TRAYICON;
        let hinst = GetModuleHandleW(null_mut());
        let app_icon = LoadIconW(hinst, 1usize as *const u16);
        nid.hIcon = if !app_icon.is_null() {
            app_icon
        } else {
            LoadIconW(null_mut(), IDI_APPLICATION)
        };
        let tip = format!("TimeRust v{}", env!("CARGO_PKG_VERSION"));
        let wide: Vec<u16> = tip.encode_utf16().collect();
        let copy_len = wide.len().min(nid.szTip.len() - 1);
        nid.szTip[..copy_len].copy_from_slice(&wide[..copy_len]);
        Shell_NotifyIconW(NIM_ADD, &nid);
    }
}

fn remove_tray_icon(hwnd: HWND) {
    unsafe {
        let mut nid: NOTIFYICONDATAW = zeroed();
        nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = TRAY_UID;
        Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

fn show_tray_menu(hwnd: HWND, is_paused: bool) {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        let header = to_wide_null(&format!("TimeRust v{}", env!("CARGO_PKG_VERSION")));
        let toggle = to_wide_null(if is_paused { "Resume Tracking" } else { "Pause Tracking" });
        let summarize = to_wide_null("Summarize Today");
        let open_logs = to_wide_null("Open Logs Folder");
        let check_update = to_wide_null("Check for Updates");
        let quit = to_wide_null("Quit");

        AppendMenuW(menu, MF_STRING | MF_GRAYED, IDM_HEADER, header.as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, null_mut());
        AppendMenuW(menu, MF_STRING, IDM_TOGGLE_PAUSE, toggle.as_ptr());
        AppendMenuW(menu, MF_STRING, IDM_SUMMARIZE, summarize.as_ptr());
        AppendMenuW(menu, MF_STRING, IDM_OPEN_LOGS, open_logs.as_ptr());
        AppendMenuW(menu, MF_STRING, IDM_CHECK_UPDATE, check_update.as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, null_mut());
        AppendMenuW(menu, MF_STRING, IDM_QUIT, quit.as_ptr());

        let mut pt: POINT = zeroed();
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
        TrackPopupMenu(menu, TPM_LEFTALIGN | TPM_BOTTOMALIGN, pt.x, pt.y, 0, hwnd, null_mut());
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
    }
}

fn show_message_box(hwnd: HWND, text: &str, title: &str, flags: u32) -> i32 {
    let wtext = to_wide_null(text);
    let wtitle = to_wide_null(title);
    unsafe { MessageBoxW(hwnd, wtext.as_ptr(), wtitle.as_ptr(), flags) }
}

fn spawn_update_check(hwnd: HWND) {
    let hwnd_raw = hwnd as usize;
    std::thread::spawn(move || {
        let hwnd = hwnd_raw as HWND;
        match updater::check_latest_release() {
            updater::UpdateStatus::UpToDate { latest } => {
                show_message_box(
                    hwnd,
                    &format!(
                        "TimeRust v{} is up to date (latest: v{}).",
                        updater::CURRENT_VERSION,
                        latest
                    ),
                    "TimeRust Update",
                    MB_OK | MB_ICONINFORMATION,
                );
            }
            updater::UpdateStatus::Available {
                version,
                html_url,
                installer_url,
            } => {
                let prompt = if installer_url.is_some() {
                    format!(
                        "TimeRust v{} is available (current: v{}).\n\nDownload and run the installer now?",
                        version,
                        updater::CURRENT_VERSION
                    )
                } else {
                    format!(
                        "TimeRust v{} is available (current: v{}).\n\nOpen the GitHub release page?",
                        version,
                        updater::CURRENT_VERSION
                    )
                };
                if show_message_box(hwnd, &prompt, "TimeRust Update", MB_YESNO | MB_ICONQUESTION)
                    == IDYES
                {
                    if let Some(url) = installer_url {
                        match updater::download_installer(&url, &version) {
                            Ok(path) => {
                                open_path(&path);
                                unsafe {
                                    PostMessageW(hwnd, WM_COMMAND, IDM_QUIT, 0);
                                }
                            }
                            Err(err) => {
                                show_message_box(
                                    hwnd,
                                    &format!("{err}\n\nOpening release page instead."),
                                    "TimeRust Update",
                                    MB_OK | MB_ICONERROR,
                                );
                                open_path(Path::new(&html_url));
                            }
                        }
                    } else {
                        open_path(Path::new(&html_url));
                    }
                }
            }
            updater::UpdateStatus::Error(err) => {
                show_message_box(hwnd, &err, "TimeRust Update", MB_OK | MB_ICONERROR);
            }
        }
    });
}

fn open_path(path: &Path) {
    let wide = to_wide_null(&path.to_string_lossy());
    let op = to_wide_null("open");
    unsafe {
        ShellExecuteW(null_mut(), op.as_ptr(), wide.as_ptr(), null_mut(), null_mut(), SW_SHOWNORMAL);
    }
}

fn get_last_input_time() -> u32 {
    unsafe {
        let mut lii = LASTINPUTINFO {
            cbSize: size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        if GetLastInputInfo(&mut lii) == 0 {
            return GetTickCount();
        }
        lii.dwTime
    }
}

fn is_window_fullscreen(hwnd: HWND) -> bool {
    unsafe {
        let mut wr: RECT = zeroed();
        if GetWindowRect(hwnd, &mut wr) == 0 {
            return false;
        }
        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if hmon.is_null() {
            return false;
        }
        let mut mi: MONITORINFO = zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(hmon, &mut mi) == 0 {
            return false;
        }
        let mr = mi.rcMonitor;
        wr.left <= mr.left && wr.top <= mr.top && wr.right >= mr.right && wr.bottom >= mr.bottom
    }
}

fn get_window_title(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len as usize) + 1];
        let copied = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        if copied <= 0 {
            return String::new();
        }
        OsString::from_wide(&buf[..copied as usize])
            .to_string_lossy()
            .into_owned()
    }
}

fn get_window_class(hwnd: HWND) -> String {
    unsafe {
        let mut buf = [0u16; 128];
        let copied = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        if copied <= 0 {
            return String::new();
        }
        OsString::from_wide(&buf[..copied as usize])
            .to_string_lossy()
            .into_owned()
    }
}

fn exe_name_for_pid(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut size);
        CloseHandle(handle);
        if ok == 0 || size == 0 {
            return None;
        }
        let full = OsString::from_wide(&buf[..size as usize]);
        Path::new(&full)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
    }
}

struct ChildSearchCtx {
    parent_pid: u32,
    found_pid: u32,
}

unsafe extern "system" fn enum_uwp_child_proc(hwnd: HWND, lparam: LPARAM) -> i32 {
    let ctx = unsafe { &mut *(lparam as *mut ChildSearchCtx) };
    let class = get_window_class(hwnd);
    if class == "Windows.UI.Core.CoreWindow" {
        let mut pid: u32 = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
        }
        if pid != 0 && pid != ctx.parent_pid {
            ctx.found_pid = pid;
            return 0;
        }
    }
    1
}

fn get_process_name(hwnd: HWND) -> Option<String> {
    let mut pid: u32 = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    let name = exe_name_for_pid(pid)?;
    if name.eq_ignore_ascii_case("ApplicationFrameHost.exe") {
        let mut ctx = ChildSearchCtx {
            parent_pid: pid,
            found_pid: 0,
        };
        unsafe {
            EnumChildWindows(
                hwnd,
                Some(enum_uwp_child_proc),
                (&mut ctx as *mut ChildSearchCtx) as LPARAM,
            );
        }
        if ctx.found_pid != 0 {
            if let Some(child_name) = exe_name_for_pid(ctx.found_pid) {
                return Some(child_name);
            }
        }
    }
    Some(name)
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    _id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if hwnd.is_null() {
        return;
    }
    STATE.with(|cell| {
        let Ok(mut opt) = cell.try_borrow_mut() else {
            return;
        };
        let Some(state) = opt.as_mut() else {
            return;
        };
        match event {
            EVENT_SYSTEM_FOREGROUND => {
                state.record_foreground(hwnd, false);
            }
            EVENT_OBJECT_NAMECHANGE if id_object == OBJID_WINDOW => {
                let fg = unsafe { GetForegroundWindow() };
                if hwnd != fg {
                    return;
                }
                let now = unsafe { GetTickCount() };
                if now.wrapping_sub(state.last_namechange_tick) < NAMECHANGE_DEBOUNCE_MS {
                    return;
                }
                state.last_namechange_tick = now;
                state.record_foreground(hwnd, false);
            }
            _ => {}
        }
    });
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let taskbar_created = STATE.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|o| o.as_ref().map(|s| s.taskbar_created_msg))
            .unwrap_or(0)
    });
    if taskbar_created != 0 && msg == taskbar_created {
        add_tray_icon(hwnd);
        return 0;
    }

    match msg {
        WM_TRAYICON if lparam as u32 == WM_RBUTTONUP => {
            let paused = STATE.with(|cell| {
                cell.try_borrow()
                    .ok()
                    .and_then(|o| o.as_ref().map(|s| s.is_paused))
                    .unwrap_or(false)
            });
            show_tray_menu(hwnd, paused);
            0
        }
        WM_COMMAND => {
            match wparam & 0xFFFF {
                IDM_TOGGLE_PAUSE => {
                    STATE.with(|cell| {
                        if let Ok(mut opt) = cell.try_borrow_mut() {
                            if let Some(state) = opt.as_mut() {
                                state.is_paused = !state.is_paused;
                                if state.is_paused {
                                    state.log_state("pause");
                                } else {
                                    state.log_state("resume");
                                    let fg = unsafe { GetForegroundWindow() };
                                    state.record_foreground(fg, true);
                                }
                            }
                        }
                    });
                }
                IDM_SUMMARIZE => {
                    let log_dir = STATE.with(|cell| {
                        cell.try_borrow()
                            .ok()
                            .and_then(|o| o.as_ref().map(|s| s.log_dir.clone()))
                    });
                    if let Some(dir) = log_dir {
                        let (_, today) = now_ts_and_date();
                        if let Ok((_, out_path)) = summarize::summarize_day(&dir, &today) {
                            open_path(&out_path);
                        }
                    }
                }
                IDM_OPEN_LOGS => {
                    let log_dir = STATE.with(|cell| {
                        cell.try_borrow()
                            .ok()
                            .and_then(|o| o.as_ref().map(|s| s.log_dir.clone()))
                    });
                    if let Some(dir) = log_dir {
                        open_path(&dir);
                    }
                }
                IDM_CHECK_UPDATE => {
                    spawn_update_check(hwnd);
                }
                IDM_QUIT => {
                    unsafe {
                        PostQuitMessage(0);
                    }
                }
                _ => {}
            }
            0
        }
        WM_TIMER if wparam == TIMER_ID => {
            STATE.with(|cell| {
                if let Ok(mut opt) = cell.try_borrow_mut() {
                    if let Some(state) = opt.as_mut() {
                        state.check_idle();
                        state.flush();
                    }
                }
            });
            0
        }
        WM_WTSSESSION_CHANGE => {
            STATE.with(|cell| {
                if let Ok(mut opt) = cell.try_borrow_mut() {
                    if let Some(state) = opt.as_mut() {
                        match wparam as u32 {
                            WTS_SESSION_LOCK => {
                                state.is_locked = true;
                                state.log_state("lock");
                            }
                            WTS_SESSION_UNLOCK => {
                                state.is_locked = false;
                                state.is_idle = false;
                                state.log_state("unlock");
                                let fg = unsafe { GetForegroundWindow() };
                                state.record_foreground(fg, true);
                            }
                            _ => {}
                        }
                    }
                }
            });
            0
        }
        WM_POWERBROADCAST => {
            STATE.with(|cell| {
                if let Ok(mut opt) = cell.try_borrow_mut() {
                    if let Some(state) = opt.as_mut() {
                        match wparam as u32 {
                            PBT_APMSUSPEND => {
                                state.log_state("suspend");
                                state.flush();
                            }
                            PBT_APMRESUMEAUTOMATIC => {
                                state.is_idle = false;
                                state.log_state("resume");
                                let fg = unsafe { GetForegroundWindow() };
                                state.record_foreground(fg, true);
                            }
                            _ => {}
                        }
                    }
                }
            });
            1
        }
        WM_DESTROY => {
            unsafe {
                PostQuitMessage(0);
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn handle_cli(args: &[String]) -> bool {
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("timerust {}", env!("CARGO_PKG_VERSION"));
        return true;
    }

    if args.get(1).map(String::as_str) == Some("update") {
        let check_only = args.iter().any(|a| a == "--check");
        match updater::check_latest_release() {
            updater::UpdateStatus::UpToDate { latest } => {
                println!("Up to date: v{} (latest: v{})", updater::CURRENT_VERSION, latest);
            }
            updater::UpdateStatus::Available {
                version,
                html_url,
                installer_url,
            } => {
                println!("Update available: v{} -> v{}", updater::CURRENT_VERSION, version);
                if check_only {
                    println!("Release: {html_url}");
                    return true;
                }
                if let Some(url) = installer_url {
                    println!("Downloading installer...");
                    match updater::download_installer(&url, &version) {
                        Ok(path) => {
                            println!("Launching {}", path.display());
                            open_path(&path);
                        }
                        Err(err) => {
                            eprintln!("Error: {err}");
                            std::process::exit(1);
                        }
                    }
                } else {
                    println!("Opening {html_url}");
                    open_path(Path::new(&html_url));
                }
            }
            updater::UpdateStatus::Error(err) => {
                eprintln!("Error: {err}");
                std::process::exit(1);
            }
        }
        return true;
    }

    if args.get(1).map(String::as_str) == Some("summarize") {
        let log_dir = default_log_dir();
        let out_override = args
            .windows(2)
            .find(|w| w[0] == "--out")
            .map(|w| PathBuf::from(&w[1]));

        let is_week = args.iter().any(|a| a == "--week");
        let result = if is_week {
            let today = OffsetDateTime::now_local()
                .unwrap_or_else(|_| OffsetDateTime::now_utc())
                .date();
            summarize::summarize_week(&log_dir, today)
        } else {
            let day_arg = args
                .windows(2)
                .find(|w| w[0] == "--day")
                .map(|w| w[1].as_str())
                .unwrap_or("today");
            let date_str = if day_arg == "today" {
                now_ts_and_date().1
            } else {
                day_arg.to_owned()
            };
            summarize::summarize_day(&log_dir, &date_str)
        };

        match result {
            Ok((md, path)) => {
                if let Some(custom_out) = out_override {
                    if let Some(parent) = custom_out.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    let _ = fs::write(&custom_out, &md);
                    eprintln!("Wrote summary to {}", custom_out.display());
                } else {
                    eprintln!("Wrote summary to {}", path.display());
                }
                print!("{md}");
            }
            Err(e) => {
                eprintln!("Error: {e}");
                std::process::exit(1);
            }
        }
        return true;
    }

    false
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if handle_cli(&args) {
        return;
    }

    unsafe {
        let mutex_name = to_wide_null("Local\\TimeRustDaemon");
        let mutex = CreateMutexW(null_mut(), 0, mutex_name.as_ptr());
        if mutex.is_null() || GetLastError() == ERROR_ALREADY_EXISTS {
            if !mutex.is_null() {
                CloseHandle(mutex);
            }
            return;
        }

        let raw_logger = match JsonlLogger::new() {
            Ok(l) => l,
            Err(_) => {
                CloseHandle(mutex);
                return;
            }
        };
        let log_dir = raw_logger.dir().to_path_buf();

        let token = http::load_or_create_token(&log_dir).ok();
        let shared_logger = Arc::new(Mutex::new(raw_logger));
        if let Some(tok) = token {
            http::spawn_bridge(Arc::clone(&shared_logger), tok);
        }

        let taskbar_msg_name = to_wide_null("TaskbarCreated");
        let taskbar_created_msg = RegisterWindowMessageW(taskbar_msg_name.as_ptr());

        let mut tracker = TrackerState::new(Arc::clone(&shared_logger), log_dir, taskbar_created_msg);
        tracker.log_state("start");
        let fg = GetForegroundWindow();
        tracker.record_foreground(fg, true);

        STATE.with(|cell| {
            *cell.borrow_mut() = Some(tracker);
        });

        let hinstance = GetModuleHandleW(null_mut());
        let class_name = to_wide_null("TimeRustHiddenWindow");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance,
            lpszClassName: class_name.as_ptr(),
            ..zeroed()
        };
        RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            class_name.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            hinstance,
            null_mut(),
        );

        add_tray_icon(hwnd);
        let _ = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION);
        SetTimer(hwnd, TIMER_ID, TIMER_INTERVAL_MS, None);

        let hook_fg = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            null_mut(),
            Some(win_event_proc),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );
        let hook_name = SetWinEventHook(
            EVENT_OBJECT_NAMECHANGE,
            EVENT_OBJECT_NAMECHANGE,
            null_mut(),
            Some(win_event_proc),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );

        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        if !hook_fg.is_null() {
            UnhookWinEvent(hook_fg);
        }
        if !hook_name.is_null() {
            UnhookWinEvent(hook_name);
        }
        KillTimer(hwnd, TIMER_ID);
        let _ = WTSUnRegisterSessionNotification(hwnd);
        remove_tray_icon(hwnd);

        STATE.with(|cell| {
            if let Some(state) = cell.borrow_mut().as_mut() {
                state.log_state("stop");
                state.flush();
            }
        });

        CloseHandle(mutex);
    }
}
