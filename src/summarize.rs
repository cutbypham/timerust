use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use time::format_description::well_known::Rfc3339;
use time::{Date, Duration, OffsetDateTime};

const NOISE_APPS: &[&str] = &[
    "lockapp.exe",
    "searchhost.exe",
    "shellexperiencehost.exe",
    "startmenuexperiencehost.exe",
];

const REDACT_KEYWORDS: &[&str] = &[
    "password",
    "bitwarden",
    "1password",
    "lastpass",
    "keepass",
    "bank",
    "vietcombank",
    "techcombank",
    "mbbank",
    "paypal",
];

const MIN_SPAN_SECS: i64 = 2;
const MAX_SINGLE_SPAN_SECS: i64 = 4 * 3600;
const BLOCK_GAP_SECS: i64 = 10 * 60;

#[derive(Deserialize)]
#[serde(tag = "src", rename_all = "lowercase")]
enum RawEvent {
    Win {
        ts: String,
        app: String,
        #[serde(default)]
        #[allow(dead_code)]
        title: String,
    },
    Chrome {
        ts: String,
        domain: String,
        #[serde(default)]
        #[allow(dead_code)]
        url: String,
        #[serde(default)]
        #[allow(dead_code)]
        title: String,
    },
    State {
        ts: String,
        event: String,
    },
}

struct ParsedEvent {
    ts: OffsetDateTime,
    kind: EventKind,
}

enum EventKind {
    Win(String),
    Chrome(String),
    Pause,
    Resume,
}

pub fn summarize_day(log_dir: &Path, date_str: &str) -> std::io::Result<(String, PathBuf)> {
    let md = build_summary_for_dates(log_dir, &[date_str.to_owned()], date_str)?;
    let out_dir = log_dir.join("summaries");
    fs::create_dir_all(&out_dir)?;
    let out_path = out_dir.join(format!("{date_str}.md"));
    fs::write(&out_path, &md)?;
    Ok((md, out_path))
}

pub fn summarize_week(log_dir: &Path, end_date: Date) -> std::io::Result<(String, PathBuf)> {
    let mut dates = Vec::with_capacity(7);
    for offset in (0..7).rev() {
        let d = end_date - Duration::days(offset);
        dates.push(format!("{:04}-{:02}-{:02}", d.year(), u8::from(d.month()), d.day()));
    }
    let label = format!("{} to {}", dates[0], dates[6]);
    let md = build_summary_for_dates(log_dir, &dates, &label)?;
    let out_dir = log_dir.join("summaries");
    fs::create_dir_all(&out_dir)?;
    let out_path = out_dir.join(format!("week-{}.md", dates[6]));
    fs::write(&out_path, &md)?;
    Ok((md, out_path))
}

fn is_noise_app(app: &str) -> bool {
    let lower = app.to_ascii_lowercase();
    NOISE_APPS.iter().any(|n| *n == lower)
}

fn is_redacted(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    REDACT_KEYWORDS.iter().any(|k| lower.contains(k))
}

fn build_summary_for_dates(
    log_dir: &Path,
    dates: &[String],
    label: &str,
) -> std::io::Result<String> {
    let mut events: Vec<ParsedEvent> = Vec::new();

    for date in dates {
        let path = log_dir.join(format!("{date}.jsonl"));
        let Ok(content) = fs::read_to_string(&path) else {
            continue;
        };
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(raw) = serde_json::from_str::<RawEvent>(trimmed) else {
                continue;
            };
            let (ts_str, kind) = match raw {
                RawEvent::Win { ts, app, .. } => (ts, EventKind::Win(app)),
                RawEvent::Chrome { ts, domain, .. } => (ts, EventKind::Chrome(domain)),
                RawEvent::State { ts, event } => match event.as_str() {
                    "idle_start" | "lock" | "suspend" | "stop" | "pause" => (ts, EventKind::Pause),
                    "idle_end" | "unlock" | "resume" | "start" => (ts, EventKind::Resume),
                    _ => continue,
                },
            };
            let Ok(ts) = OffsetDateTime::parse(&ts_str, &Rfc3339) else {
                continue;
            };
            events.push(ParsedEvent { ts, kind });
        }
    }

    events.sort_by_key(|e| e.ts);

    let mut app_secs: HashMap<String, i64> = HashMap::new();
    let mut domain_secs: HashMap<String, i64> = HashMap::new();
    let mut active_blocks: Vec<(OffsetDateTime, OffsetDateTime)> = Vec::new();
    let mut total_active: i64 = 0;
    let mut total_idle: i64 = 0;

    let mut current_app: Option<String> = None;
    let mut current_domain: Option<String> = None;
    let mut paused = false;
    let mut prev_ts: Option<OffsetDateTime> = None;

    for ev in events {
        if let Some(last_ts) = prev_ts {
            let delta = (ev.ts - last_ts).whole_seconds();
            if delta > 0 && delta <= MAX_SINGLE_SPAN_SECS {
                if paused {
                    total_idle += delta;
                } else if let Some(ref app) = current_app {
                    if !is_noise_app(app) && delta >= MIN_SPAN_SECS {
                        total_active += delta;
                        *app_secs.entry(app.clone()).or_insert(0) += delta;

                        if app.eq_ignore_ascii_case("chrome.exe") {
                            if let Some(ref dom) = current_domain {
                                let label_dom = if is_redacted(dom) { "[redacted]" } else { dom.as_str() };
                                *domain_secs.entry(label_dom.to_owned()).or_insert(0) += delta;
                            }
                        }

                        match active_blocks.last_mut() {
                            Some(last) if (last_ts - last.1).whole_seconds() <= BLOCK_GAP_SECS => {
                                last.1 = ev.ts;
                            }
                            _ => active_blocks.push((last_ts, ev.ts)),
                        }
                    }
                }
            }
        }

        match ev.kind {
            EventKind::Win(app) => {
                paused = false;
                current_app = Some(app);
            }
            EventKind::Chrome(domain) => {
                current_domain = Some(domain);
            }
            EventKind::Pause => {
                paused = true;
            }
            EventKind::Resume => {
                paused = false;
            }
        }
        prev_ts = Some(ev.ts);
    }

    let mut apps: Vec<(String, i64)> = app_secs.into_iter().collect();
    apps.sort_by(|a, b| b.1.cmp(&a.1));

    let mut domains: Vec<(String, i64)> = domain_secs.into_iter().collect();
    domains.sort_by(|a, b| b.1.cmp(&a.1));

    let mut out = String::new();
    out.push_str(&format!("# TimeRust Summary — {label}\n\n"));
    out.push_str(&format!(
        "- **Active:** {} | **Idle/Paused:** {}\n",
        fmt_dur(total_active),
        fmt_dur(total_idle)
    ));

    if !active_blocks.is_empty() {
        let blocks: Vec<String> = active_blocks
            .iter()
            .take(8)
            .map(|(s, e)| {
                format!(
                    "{:02}:{:02}–{:02}:{:02}",
                    s.hour(),
                    s.minute(),
                    e.hour(),
                    e.minute()
                )
            })
            .collect();
        out.push_str(&format!("- **Active blocks:** {}\n", blocks.join(", ")));
    }

    out.push_str("\n## Top Apps\n");
    if apps.is_empty() {
        out.push_str("- _(no active intervals recorded yet)_\n");
    } else {
        for (app, secs) in apps.iter().take(10) {
            let pct = if total_active > 0 { (*secs as f64 / total_active as f64) * 100.0 } else { 0.0 };
            out.push_str(&format!("- `{app}` — {} ({pct:.0}%)\n", fmt_dur(*secs)));
        }
    }

    out.push_str("\n## Top Chrome Domains\n");
    if domains.is_empty() {
        out.push_str("- _(no Chrome domain intervals recorded yet)_\n");
    } else {
        let chrome_total: i64 = domains.iter().map(|(_, s)| *s).sum();
        for (dom, secs) in domains.iter().take(10) {
            let pct = if chrome_total > 0 { (*secs as f64 / chrome_total as f64) * 100.0 } else { 0.0 };
            out.push_str(&format!("- `{dom}` — {} ({pct:.0}%)\n", fmt_dur(*secs)));
        }
    }

    Ok(out)
}

fn fmt_dur(total_secs: i64) -> String {
    let h = total_secs / 3600;
    let m = (total_secs % 3600) / 60;
    let s = total_secs % 60;
    if h > 0 {
        format!("{h}h {m:02}m")
    } else if m > 0 {
        format!("{m}m {s:02}s")
    } else {
        format!("{s}s")
    }
}
