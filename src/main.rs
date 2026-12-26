#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod http;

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
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, WPARAM,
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
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, EVENT_OBJECT_NAMECHANGE,
    EVENT_SYSTEM_FOREGROUND, EnumChildWindows, GetClassNameW, GetForegroundWindow, GetMessageW,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, HWND_MESSAGE, KillTimer, MSG,
    PBT_APMRESUMEAUTOMATIC, PBT_APMSUSPEND, PostQuitMessage, RegisterClassW, SetTimer,
    TranslateMessage, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_DESTROY,
    WM_POWERBROADCAST, WM_TIMER, WM_WTSSESSION_CHANGE, WNDCLASSW, WTS_SESSION_LOCK,
    WTS_SESSION_UNLOCK,
};

const TIMER_ID: usize = 1;
const TIMER_INTERVAL_MS: u32 = 5_000;
const IDLE_THRESHOLD_MS: u32 = 180_000; // 3 minutes
const NAMECHANGE_DEBOUNCE_MS: u32 = 500;
const OBJID_WINDOW: i32 = 0;

#[derive(Serialize)]
#[serde(tag = "src", rename_all = "lowercase")]
pub enum LogEntry<'a> {
    Win {
        ts: &'a str,
        app: &'a str,
        title: &'a str,
    },
    Chrome {
        ts: &'a str,
        domain: &'a str,
        url: &'a str,
        title: &'a str,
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
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let dir = base.join("timerust");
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

struct TrackerState {
    logger: Arc<Mutex<JsonlLogger>>,
    last_app: String,
    last_title: String,
    last_hwnd: HWND,
    last_namechange_tick: u32,
    is_idle: bool,
    is_locked: bool,
}

impl TrackerState {
    fn new(logger: Arc<Mutex<JsonlLogger>>) -> Self {
        Self {
            logger,
            last_app: String::new(),
            last_title: String::new(),
            last_hwnd: null_mut(),
            last_namechange_tick: 0,
            is_idle: false,
            is_locked: false,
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
        if hwnd.is_null() || self.is_locked {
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
        let (ts, date) = now_ts_and_date();
        if let Ok(mut guard) = self.logger.lock() {
            guard.write_entry(
                LogEntry::Win {
                    ts: &ts,
                    app: &app,
                    title: &title,
                },
                &date,
            );
        }
        self.last_app = app;
        self.last_title = title;
        self.last_hwnd = hwnd;
    }

    fn check_idle(&mut self) {
        if self.is_locked {
            return;
        }
        let idle_ms = get_idle_ms();
        if !self.is_idle && idle_ms >= IDLE_THRESHOLD_MS {
            self.is_idle = true;
            self.log_state("idle_start");
        } else if self.is_idle && idle_ms < IDLE_THRESHOLD_MS {
            self.is_idle = false;
            self.log_state("idle_end");
            let fg = unsafe { GetForegroundWindow() };
            self.record_foreground(fg, true);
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

fn get_idle_ms() -> u32 {
    unsafe {
        let mut lii = LASTINPUTINFO {
            cbSize: size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        if GetLastInputInfo(&mut lii) == 0 {
            return 0;
        }
        GetTickCount().wrapping_sub(lii.dwTime)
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
    match msg {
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

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("timerust {}", env!("CARGO_PKG_VERSION"));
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

        let token = http::load_or_create_token(raw_logger.dir()).ok();
        let shared_logger = Arc::new(Mutex::new(raw_logger));
        if let Some(tok) = token {
            http::spawn_bridge(Arc::clone(&shared_logger), tok);
        }

        let mut tracker = TrackerState::new(Arc::clone(&shared_logger));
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
            HWND_MESSAGE,
            null_mut(),
            hinstance,
            null_mut(),
        );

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

        STATE.with(|cell| {
            if let Some(state) = cell.borrow_mut().as_mut() {
                state.log_state("stop");
                state.flush();
            }
        });

        CloseHandle(mutex);
    }
}
