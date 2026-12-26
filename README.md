# TimeRust

Ultra-lightweight Windows activity & Chrome time logger written in Rust.

## Goals
- Near-zero resource footprint (Win32 API hooks — no Electron, no Python web server, no heavy dashboard).
- Tracks foreground app, window title, idle state, lock/unlock, and sleep/resume via Win32.
- Optional tiny Chrome MV3 extension bridge over `127.0.0.1:47621` (token-authenticated, strips query strings & fragments, skips incognito).
- Local-first JSONL storage (`%LOCALAPPDATA%\timerust\YYYY-MM-DD.jsonl`) plus compact daily/weekly Markdown summaries (coming in v0.3).

## Setup (Chrome Extension Bridge)
1. Run `timerust.exe` once so it creates `%LOCALAPPDATA%\timerust\token.txt`.
2. In Chrome, open `chrome://extensions`, enable **Developer mode**, click **Load unpacked**, and select the `extension/` folder.
3. Click the **TimeRust Bridge** icon, paste the token from `%LOCALAPPDATA%\timerust\token.txt`, and hit **Save & Check**.

## License
MIT — see [LICENSE](LICENSE).
