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
const DEEP_WORK_SECS: i64 = 20 * 60;

#[derive(Deserialize)]
#[serde(tag = "src", rename_all = "lowercase")]
enum RawEvent {
    Win {
        ts: String,
        app: String,
        #[serde(default)]
        #[allow(dead_code)]
        title: String,
        #[serde(default)]
        fullscreen: Option<bool>,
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
        #[serde(default)]
        audible: Option<bool>,
        #[serde(default)]
        #[allow(dead_code)]
        muted: Option<bool>,
        #[serde(default)]
        tabs: Option<u32>,
    },
    Cadence {
        #[allow(dead_code)]
        ts: String,
        ratio: f32,
        ticks: u32,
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
    Win { app: String, fullscreen: bool },
    Chrome { domain: String, audible: bool, tabs: Option<u32> },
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
    let mut cadence_weighted_sum: f64 = 0.0;
    let mut cadence_ticks_total: u64 = 0;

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
                RawEvent::Win { app, ts, fullscreen, .. } => (
                    ts,
                    EventKind::Win {
                        app,
                        fullscreen: fullscreen.unwrap_or(false),
                    },
                ),
                RawEvent::Chrome { domain, ts, audible, tabs, .. } => (
                    ts,
                    EventKind::Chrome {
                        domain,
                        audible: audible.unwrap_or(false),
                        tabs,
                    },
                ),
                RawEvent::Cadence { ratio, ticks, .. } => {
                    cadence_weighted_sum += (ratio as f64) * (ticks as f64);
                    cadence_ticks_total += ticks as u64;
                    continue;
                }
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
    let mut fullscreen_secs: i64 = 0;
    let mut chrome_audible_secs: i64 = 0;
    let mut max_tabs: u32 = 0;

    let mut switches: u64 = 0;
    let mut streak_app: Option<String> = None;
    let mut streak_secs: i64 = 0;
    let mut longest_streak: (String, i64) = (String::new(), 0);
    let mut deep_work_blocks: u32 = 0;

    let mut first_active: Option<OffsetDateTime> = None;
    let mut last_active: Option<OffsetDateTime> = None;

    let mut current_app: Option<String> = None;
    let mut current_fullscreen = false;
    let mut current_domain: Option<String> = None;
    let mut current_audible = false;
    let mut paused = false;
    let mut prev_ts: Option<OffsetDateTime> = None;

    let mut finalize_streak = |app_opt: &mut Option<String>, secs: &mut i64| {
        if let Some(a) = app_opt.take() {
            if *secs >= DEEP_WORK_SECS {
                deep_work_blocks += 1;
            }
            if *secs > longest_streak.1 {
                longest_streak = (a, *secs);
            }
        }
        *secs = 0;
    };

    for ev in events {
        if let Some(last_ts) = prev_ts {
            let delta = (ev.ts - last_ts).whole_seconds();
            if delta > 0 && delta <= MAX_SINGLE_SPAN_SECS {
                if paused {
                    total_idle += delta;
                    finalize_streak(&mut streak_app, &mut streak_secs);
                } else if let Some(ref app) = current_app {
                    if !is_noise_app(app) && delta >= MIN_SPAN_SECS {
                        total_active += delta;
                        *app_secs.entry(app.clone()).or_insert(0) += delta;
                        if current_fullscreen {
                            fullscreen_secs += delta;
                        }
                        if first_active.is_none() {
                            first_active = Some(last_ts);
                        }
                        last_active = Some(ev.ts);

                        if streak_app.as_deref() == Some(app.as_str()) {
                            streak_secs += delta;
                        } else {
                            if streak_app.is_some() {
                                switches += 1;
                            }
                            finalize_streak(&mut streak_app, &mut streak_secs);
                            streak_app = Some(app.clone());
                            streak_secs = delta;
                        }

                        if app.eq_ignore_ascii_case("chrome.exe") {
                            if current_audible {
                                chrome_audible_secs += delta;
                            }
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
            EventKind::Win { app, fullscreen } => {
                paused = false;
                current_app = Some(app);
                current_fullscreen = fullscreen;
            }
            EventKind::Chrome { domain, audible, tabs } => {
                current_domain = Some(domain);
                current_audible = audible;
                if let Some(t) = tabs {
                    if t > max_tabs {
                        max_tabs = t;
                    }
                }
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
    finalize_streak(&mut streak_app, &mut streak_secs);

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

    if let (Some(fa), Some(la)) = (first_active, last_active) {
        out.push_str(&format!(
            "- **Window:** {:02}:{:02}–{:02}:{:02}\n",
            fa.hour(),
            fa.minute(),
            la.hour(),
            la.minute()
        ));
    }

    if total_active > 0 {
        let switches_per_hr = switches as f64 / (total_active as f64 / 3600.0).max(0.05);
        out.push_str(&format!(
            "- **Focus:** {:.0} switches/hr | {} deep blocks (>=20m)",
            switches_per_hr, deep_work_blocks
        ));
        if longest_streak.1 > 0 {
            out.push_str(&format!(
                " | longest streak `{}` ({})",
                longest_streak.0,
                fmt_dur(longest_streak.1)
            ));
        }
        out.push('\n');
    }

    let mut extras: Vec<String> = Vec::new();
    if cadence_ticks_total > 0 {
        let avg_pct = (cadence_weighted_sum / cadence_ticks_total as f64) * 100.0;
        extras.push(format!("**Input cadence:** {avg_pct:.0}% active"));
    }
    if fullscreen_secs > 0 {
        extras.push(format!("**Fullscreen:** {}", fmt_dur(fullscreen_secs)));
    }
    if chrome_audible_secs > 0 {
        extras.push(format!("**Chrome audio:** {}", fmt_dur(chrome_audible_secs)));
    }
    if max_tabs > 0 {
        extras.push(format!("**Max tabs:** {max_tabs}"));
    }
    if !extras.is_empty() {
        out.push_str(&format!("- {}\n", extras.join(" | ")));
    }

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
