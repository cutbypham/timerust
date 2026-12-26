# TimeRust

Ultra-lightweight Windows activity & Chrome time logger written in Rust.

## Features (v0.3.1)
- **Win32 daemon (~1.8 MB RAM, ~0% CPU):** Event-driven `SetWinEventHook` + 5s `WM_TIMER` idle detection (`wrapping_sub`), `PROCESS_QUERY_LIMITED_INFORMATION` for elevated windows, UWP `ApplicationFrameHost.exe` child lookup, lock/unlock & sleep/resume handling.
- **System tray (`Shell_NotifyIconW`):** Right-click menu for Pause/Resume, Summarize Today, Open Logs Folder, Check for Updates, and Quit (with `TaskbarCreated` recovery).
- **GitHub Release updater:** Checks `releases/latest` via built-in `curl.exe` (zero extra crates), downloads `TimeRust-Setup-v*.exe`, launches the installer, and exits cleanly. Also available via `timerust update --check`.
- **Chrome MV3 bridge (`extension/`):** Token-authenticated `127.0.0.1:47621` HTTP bridge, strips query strings & fragments, skips incognito.
- **Compact AI-context summarizer:** `timerust summarize --day today` or `--week` (optional `--out path.md`) with noise filtering & banking/password keyword redaction.
- **Local-first storage:** `%LOCALAPPDATA%\timerust\YYYY-MM-DD.jsonl` + summaries under `%LOCALAPPDATA%\timerust\summaries\` (never committed to Git).

## Build & Install (Per-User, No Admin)
```powershell
cargo build --release
.\install.ps1 -Launch
```
Installs to `%LOCALAPPDATA%\Programs\TimeRust\timerust.exe` and adds `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\TimeRust` (pass `-NoStartup` to skip auto-start).

## Chrome Extension Setup
1. Launch `timerust.exe` once so it creates `%LOCALAPPDATA%\timerust\token.txt`.
2. Open `chrome://extensions`, enable **Developer mode**, click **Load unpacked**, and select `extension/`.
3. Click the **TimeRust Bridge** icon, paste the token from `%LOCALAPPDATA%\timerust\token.txt`, and click **Save & Check**.

## Summarize CLI
```powershell
timerust summarize --day today
timerust summarize --week
timerust summarize --day 2026-12-26 --out C:\path\to\time-summary.md
```

## License
MIT — see [LICENSE](LICENSE).
