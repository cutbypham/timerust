# TimeRust

Ultra-lightweight Windows activity & Chrome time logger written in Rust.

## Goals
- Near-zero resource footprint (Win32 API polling — no Electron, no Python web server, no heavy dashboard).
- Tracks foreground app, window title, and idle state via Win32 (`GetForegroundWindow` + `GetLastInputInfo`).
- Optional tiny Chrome extension bridge for exact URL & domain timestamps.
- Local-first JSONL storage (`%LOCALAPPDATA%\timerust\YYYY-MM-DD.jsonl`) plus compact daily/weekly Markdown summaries for AI workspace context.

## License
MIT — see [LICENSE](LICENSE).
