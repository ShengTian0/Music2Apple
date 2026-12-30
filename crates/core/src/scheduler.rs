use std::path::Path;
use std::sync::OnceLock;

use chrono::{Duration, NaiveDateTime, NaiveTime};
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::error::{AppError, Result};
use crate::models::SyncState;

pub const RETRY_COOLDOWN_MINUTES: i64 = 5;
pub const MAX_DAILY_RETRIES: u32 = 3;

fn time_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^([01]\d|2[0-3]):([0-5]\d)$").expect("valid HH:MM regex"))
}

/// Decision returned by `evaluate_auto_sync`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleDecision {
    pub should_run: bool,
    pub reason: String,
    pub next_run_text: String,
}

/// Validate and parse `"HH:MM"` (24-hour format).
pub fn parse_hhmm(time_str: &str) -> Option<(u32, u32)> {
    let caps = time_re().captures(time_str.trim())?;
    let hh = caps[1].parse::<u32>().ok()?;
    let mm = caps[2].parse::<u32>().ok()?;
    Some((hh, mm))
}

/// Compute the next scheduled execution time based on current state.
pub fn compute_next_run(
    enabled: bool,
    time_str: &str,
    state: &SyncState,
    now: NaiveDateTime,
) -> Option<NaiveDateTime> {
    if !enabled {
        return None;
    }
    let (hh, mm) = parse_hhmm(time_str)?;
    let target_time = NaiveTime::from_hms_opt(hh, mm, 0)?;
    let target = now.date().and_time(target_time);
    let today = now.format("%Y-%m-%d").to_string();
    let already_done_today = state.date == today && !state.updated_at.is_empty();
    if already_done_today || target <= now {
        Some(target + Duration::days(1))
    } else {
        Some(target)
    }
}

/// Determine whether auto-sync should trigger right now (supports catch-up and retry backoff).
#[allow(clippy::too_many_arguments)]
pub fn evaluate_auto_sync(
    enabled: bool,
    time_str: &str,
    state: &SyncState,
    last_attempt_at: Option<NaiveDateTime>,
    attempts_today: u32,
    attempt_date: &str,
    now: NaiveDateTime,
    catch_up: bool,
) -> ScheduleDecision {
    if !enabled {
        return ScheduleDecision {
            should_run: false,
            reason: "未开启".to_string(),
            next_run_text: "关闭窗口可最小化到托盘".to_string(),
        };
    }

    let Some((hh, mm)) = parse_hhmm(time_str) else {
        return ScheduleDecision {
            should_run: false,
            reason: "时间格式错误".to_string(),
            next_run_text: "请设置 HH:MM".to_string(),
        };
    };

    let today = now.format("%Y-%m-%d").to_string();
    let target_time = NaiveTime::from_hms_opt(hh, mm, 0).expect("valid time");
    let target = now.date().and_time(target_time);
    let tomorrow_target = target + Duration::days(1);

    let already_done_today = state.date == today && !state.updated_at.is_empty();
    if already_done_today {
        return ScheduleDecision {
            should_run: false,
            reason: "今日已完成".to_string(),
            next_run_text: format!("下次：{}", tomorrow_target.format("%Y-%m-%d %H:%M")),
        };
    }

    if now < target {
        return ScheduleDecision {
            should_run: false,
            reason: "等待到点".to_string(),
            next_run_text: format!("今日：{}", target.format("%H:%M")),
        };
    }

    if !catch_up && now >= target + Duration::minutes(30) {
        return ScheduleDecision {
            should_run: false,
            reason: "已过今日窗口".to_string(),
            next_run_text: format!("下次：{}", tomorrow_target.format("%Y-%m-%d %H:%M")),
        };
    }

    let eff_attempts = if attempt_date == today {
        attempts_today
    } else {
        0
    };
    if eff_attempts >= MAX_DAILY_RETRIES {
        return ScheduleDecision {
            should_run: false,
            reason: format!("今日重试已达上限({MAX_DAILY_RETRIES}次)"),
            next_run_text: format!("下次：{}", tomorrow_target.format("%Y-%m-%d %H:%M")),
        };
    }

    if let Some(last) = last_attempt_at {
        if attempt_date == today {
            let cooldown = Duration::minutes(RETRY_COOLDOWN_MINUTES);
            if now - last < cooldown {
                let retry_at = last + cooldown;
                return ScheduleDecision {
                    should_run: false,
                    reason: "等待重试".to_string(),
                    next_run_text: format!("将于 {} 重试", retry_at.format("%H:%M")),
                };
            }
        }
    }

    let reason = if now < target + Duration::minutes(30) {
        "到点触发".to_string()
    } else {
        "错过时间，自动补跑".to_string()
    };
    ScheduleDecision {
        should_run: true,
        reason,
        next_run_text: "即将执行".to_string(),
    }
}

/// Generate Linux systemd `.service` and `.timer` unit file contents.
pub fn format_systemd_unit(
    project_dir: &Path,
    binary_path: &Path,
    time_str: &str,
) -> Result<(String, String)> {
    let Some((hh, mm)) = parse_hhmm(time_str) else {
        return Err(AppError::Config(format!(
            "时间格式无效: {time_str}，应为 HH:MM"
        )));
    };
    let on_calendar = format!("*-*-* {hh:02}:{mm:02}:00");
    let proj_posix = project_dir.to_string_lossy().replace('\\', "/");
    let bin_posix = binary_path.to_string_lossy().replace('\\', "/");

    let service = format!(
        "[Unit]\n\
Description=Sync NetEase Cloud Music Daily Recommend to Apple Music\n\
After=network-online.target\n\
Wants=network-online.target\n\
\n\
[Service]\n\
Type=oneshot\n\
WorkingDirectory={proj_posix}\n\
ExecStart={bin_posix}\n\
StandardOutput=journal\n\
StandardError=journal\n\
TimeoutStartSec=300\n"
    );

    let timer = format!(
        "[Unit]\n\
Description=Run NetEase -> Apple Music Daily Sync at {hh:02}:{mm:02} every day\n\
\n\
[Timer]\n\
OnCalendar={on_calendar}\n\
RandomizedDelaySec=120\n\
Persistent=true\n\
Unit=netease2apple.service\n\
\n\
[Install]\n\
WantedBy=timers.target\n"
    );
    Ok((service, timer))
}
