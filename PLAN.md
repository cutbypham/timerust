# TimeRust Plan (from Gemini Task / Neon)

## Architecture (~1–2 MB RAM, 0% CPU/GPU)
- Single native Win32 GUI-subsystem binary (`windows_subsystem = "windows"` in release), no `tokio`, no web framework, no GPU/GUI libraries.
- Event-driven Win32 tracking via `SetWinEventHook` (`EVENT_SYSTEM_FOREGROUND`, `EVENT_OBJECT_NAMECHANGE` debounced) + single `WM_TIMER` (5s) for `GetLastInputInfo` idle detection, midnight rotation, and flush.
- Append-only JSONL storage in `%LOCALAPPDATA%\timerust\YYYY-MM-DD.jsonl` (never committed to Git).
- Single-instance named mutex (`Local\TimeRustDaemon`).

## Milestones
- **v0.1 — Core Win32 Daemon:** `SetWinEventHook` + `GetLastInputInfo` (`wrapping_sub`), exe resolution (`PROCESS_QUERY_LIMITED_INFORMATION` + UWP `ApplicationFrameHost` child lookup), session lock/unlock & sleep/resume hooks, `YYYY-MM-DD.jsonl` logger with midnight rotation, single-instance mutex.
- **v0.2 — Chrome MV3 Bridge:** Raw `std::net::TcpListener` on `127.0.0.1:<port>` with token auth + `Origin: chrome-extension://` check; minimal MV3 extension (`tabs` permission only, no `<all_urls>`, skips incognito); foreground-gated domain duration attribution.
- **v0.3 — Summarizer, Tray & Startup:** `timerust summarize --day today | --week` producing compact Markdown (~300–500 tokens) with privacy/noise filtering (`config.toml`); raw `Shell_NotifyIconW` tray menu (`TaskbarCreated` recovery); `HKCU\...\Run` startup toggle; per-user install script to `%LOCALAPPDATA%\Programs\TimeRust\`.
