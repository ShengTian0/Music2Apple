use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};

/// Live per-track matching progress shared with the UI while a sync/import task is running.
#[derive(Debug, Clone, Default)]
pub struct LiveMatchState {
    pub total: usize,
    pub playlist_name: String,
    pub dry_run: bool,
    pub rows: Vec<SerializedMatchRow>,
}

pub type LiveMatchHandle = Arc<Mutex<LiveMatchState>>;

use chrono::Local;
use sha2::{Digest, Sha256};

use crate::apple_music::AppleMusicClient;
use crate::config::Config;
use crate::error::{AppError, Result};
use crate::logging::LogBuffer;
use crate::matcher::SongMatcher;
use crate::models::{
    AppleCheckInfo, CheckReport, FavoriteSyncReport, FavoriteSyncRow, FavoritesLedger, MatchResult,
    NetEaseCheckInfo, SerializedMatchRow, SyncReport, SyncState, SyncedPlaylistLedgerEntry,
    SyncedTrackRef,
};
use crate::netease::NetEaseClient;
use crate::qqmusic::QQMusicClient;

/// Load persisted sync state from `state.json`.
pub fn load_state(state_file: &Path) -> SyncState {
    if !state_file.exists() {
        return SyncState::default();
    }
    let Ok(raw) = fs::read_to_string(state_file) else {
        return SyncState::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

/// Persist sync state to `state.json`.
pub fn save_state(state_file: &Path, state: &SyncState) -> Result<()> {
    if let Some(parent) = state_file.parent() {
        fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(state)?;
    fs::write(state_file, text)?;
    Ok(())
}

/// Load persisted favorites ledger (`favorites_ledger.json`).
pub fn load_favorites_ledger(ledger_file: &Path) -> FavoritesLedger {
    if !ledger_file.exists() {
        return FavoritesLedger::default();
    }
    let Ok(raw) = fs::read_to_string(ledger_file) else {
        return FavoritesLedger::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

/// Persist favorites ledger (`favorites_ledger.json`).
pub fn save_favorites_ledger(ledger_file: &Path, ledger: &FavoritesLedger) -> Result<()> {
    if let Some(parent) = ledger_file.parent() {
        fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(ledger)?;
    fs::write(ledger_file, text)?;
    Ok(())
}

/// Record a newly created Apple Music playlist and its exact `apple_song_id -> source_track`
/// mapping in `favorites_ledger.json`.
pub fn record_synced_playlist(
    cfg: &Config,
    apple_playlist_id: &str,
    playlist_name: &str,
    results: &[MatchResult],
) {
    let mut ledger = load_favorites_ledger(&cfg.favorites_ledger_file);
    let source_mode = if cfg.is_qq_mode() { "qq" } else { "netease" }.to_string();
    let mut tracks = HashMap::new();
    for r in results {
        if let Some(ref apple) = r.matched {
            tracks.insert(
                apple.song_id.clone(),
                SyncedTrackRef {
                    track_id: r.source.track_id.clone(),
                    song_mid: r.source.song_mid.clone(),
                    name: r.source.name.clone(),
                    artist: r.source.artist_display(),
                },
            );
        }
    }
    ledger.playlists.insert(
        apple_playlist_id.to_string(),
        SyncedPlaylistLedgerEntry {
            apple_playlist_id: apple_playlist_id.to_string(),
            playlist_name: playlist_name.to_string(),
            source_mode,
            updated_at: Local::now().format("%Y-%m-%dT%H:%M:%S").to_string(),
            tracks,
        },
    );
    let _ = save_favorites_ledger(&cfg.favorites_ledger_file, &ledger);
}

/// Build a fallback reverse map (`apple_song_id -> SyncedTrackRef`) from `match_cache.json`
/// so playlists created before `favorites_ledger.json` existed can still be reverse-synced.
fn load_reverse_match_cache(cfg: &Config) -> HashMap<String, SyncedTrackRef> {
    let mut rev = HashMap::new();
    let Ok(raw) = fs::read_to_string(&cfg.match_cache_file) else {
        return rev;
    };
    let Ok(map) = serde_json::from_str::<HashMap<String, serde_json::Value>>(&raw) else {
        return rev;
    };
    for (cache_key, val) in map {
        let Some((_, track_id)) = cache_key.split_once(':') else {
            continue;
        };
        let Some(song_id) = val.get("song_id").and_then(|v| v.as_str()) else {
            continue;
        };
        if song_id.is_empty() || track_id.is_empty() {
            continue;
        }
        let name = val
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let artist = val
            .get("artist")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        rev.entry(song_id.to_string()).or_insert(SyncedTrackRef {
            track_id: track_id.to_string(),
            song_mid: String::new(),
            name,
            artist,
        });
    }
    rev
}

/// Compute the 16-hex-char SHA-256 fingerprint of ordered track IDs.
pub fn compute_fingerprint(song_ids: &[String]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(song_ids.join(",").as_bytes());
    let digest = hasher.finalize();
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    hex[..16].to_string()
}

/// Deduplicate strings while preserving first-seen order.
pub fn dedupe_keep_order(song_ids: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    song_ids
        .into_iter()
        .filter(|id| seen.insert(id.clone()))
        .collect()
}

pub fn serialize_match_results(results: &[MatchResult]) -> Vec<SerializedMatchRow> {
    results
        .iter()
        .enumerate()
        .map(|(i, r)| SerializedMatchRow::from_match(i + 1, r))
        .collect()
}

/// Validate active source (NetEase or QQ Music) and Apple Music credentials.
pub async fn run_check_report(cfg: &Config, log: &LogBuffer) -> CheckReport {
    let is_qq = cfg.is_qq_mode();
    let source_label = if is_qq { "QQ音乐" } else { "网易云" };
    log.info(format!("开始检查{source_label}与 Apple Music 凭证..."));

    let netease = if is_qq {
        let qq = QQMusicClient::new(log.clone());
        match qq.check_login_status(&cfg.qq_cookie).await {
            Ok((nickname, uin, _)) => {
                log.info(format!("QQ音乐登录正常: {nickname} (uin={uin})"));
                NetEaseCheckInfo {
                    ok: true,
                    message: format!("登录正常：{nickname} (uin={uin})"),
                    nickname,
                    user_id: uin,
                }
            }
            Err(err) => {
                log.error(format!("QQ音乐检查失败: {err}"));
                NetEaseCheckInfo {
                    ok: false,
                    message: err.to_string(),
                    nickname: String::new(),
                    user_id: String::new(),
                }
            }
        }
    } else {
        let ncm = NetEaseClient::new(log.clone());
        match ncm.check_login_status(&cfg.ncm_cookie).await {
            Ok(profile) => {
                let nickname = profile
                    .get("nickname")
                    .and_then(|v| v.as_str())
                    .unwrap_or("未知")
                    .to_string();
                let user_id = profile
                    .get("userId")
                    .map(|v| match v {
                        serde_json::Value::String(s) => s.clone(),
                        serde_json::Value::Number(n) => n.to_string(),
                        _ => "未知".to_string(),
                    })
                    .unwrap_or_else(|| "未知".to_string());
                log.info(format!("网易云登录正常: {nickname} (uid={user_id})"));
                NetEaseCheckInfo {
                    ok: true,
                    message: format!("登录正常：{nickname} (uid={user_id})"),
                    nickname,
                    user_id,
                }
            }
            Err(err) => {
                log.error(format!("网易云检查失败: {err}"));
                NetEaseCheckInfo {
                    ok: false,
                    message: err.to_string(),
                    nickname: String::new(),
                    user_id: String::new(),
                }
            }
        }
    };

    let target_playlist = cfg.active_playlist_name();
    let apple_client = AppleMusicClient::new(
        &cfg.apple_media_user_token,
        &cfg.apple_storefront,
        &cfg.apple_developer_token,
        Some(cfg.dev_token_cache_file.clone()),
        cfg.request_delay,
        20,
        log.clone(),
    );

    let apple = match apple_client.check_user_token().await {
        Ok(count) => {
            log.info(format!(
                "Apple Music 凭证正常 (storefront={}, 当前资料库歌单数={count})",
                cfg.apple_storefront
            ));
            let matching_ids: Vec<String> = apple_client
                .find_playlists_by_name(target_playlist)
                .await
                .unwrap_or_default()
                .into_iter()
                .filter_map(|p| p.get("id").and_then(|v| v.as_str()).map(ToOwned::to_owned))
                .collect();
            if !matching_ids.is_empty() {
                log.info(format!(
                    "检测到已存在同名歌单「{}」: {}",
                    target_playlist,
                    matching_ids.join(", ")
                ));
            }
            AppleCheckInfo {
                ok: true,
                message: format!("凭证正常（{} 区，共 {count} 个歌单）", cfg.apple_storefront),
                playlist_count: count,
                matching_playlists: matching_ids,
            }
        }
        Err(err) => {
            log.error(format!("Apple Music 检查失败: {err}"));
            AppleCheckInfo {
                ok: false,
                message: err.to_string(),
                playlist_count: 0,
                matching_playlists: Vec::new(),
            }
        }
    };

    CheckReport {
        ok: netease.ok && apple.ok,
        netease,
        apple,
    }
}

/// Sync daily recommended songs (NetEase daily recommend or QQ Music daily 30) into Apple Music.
///
/// Strategy: **create new playlist first, delete old playlists only after creation succeeds**.
pub async fn run_sync_report(
    cfg: &Config,
    dry_run: bool,
    force: bool,
    log: &LogBuffer,
) -> Result<SyncReport> {
    run_sync_report_with_progress(cfg, dry_run, force, log, None).await
}

/// Run a daily recommend sync (or dry-run), streaming each matched track to `live` if provided.
pub async fn run_sync_report_with_progress(
    cfg: &Config,
    dry_run: bool,
    force: bool,
    log: &LogBuffer,
    live: Option<&LiveMatchHandle>,
) -> Result<SyncReport> {
    let today_str = Local::now().format("%Y-%m-%d").to_string();
    let is_qq = cfg.is_qq_mode();
    let playlist_name = cfg.active_playlist_name().to_string();
    let playlist_desc_tpl = cfg.active_playlist_description().to_string();
    let state_file = cfg.active_state_file().to_path_buf();
    let daily_label = if is_qq {
        "QQ音乐每日30首"
    } else {
        "网易云每日推荐"
    };

    log.info(format!(
        "开始同步{daily_label} -> Apple Music「{playlist_name}」(storefront={}, dry_run={dry_run})",
        cfg.apple_storefront
    ));

    let source_tracks = if is_qq {
        let qq = QQMusicClient::new(log.clone());
        qq.fetch_daily_recommend_songs(&cfg.qq_cookie).await?
    } else {
        let ncm = NetEaseClient::new(log.clone());
        ncm.fetch_daily_recommend_songs(&cfg.ncm_cookie).await?
    };
    log.info(format!(
        "已抓取{daily_label}共 {} 首。",
        source_tracks.len()
    ));

    let state = load_state(&state_file);
    let track_ids: Vec<String> = source_tracks.iter().map(|t| t.track_id.clone()).collect();
    let fingerprint = compute_fingerprint(&track_ids);

    if !dry_run
        && !force
        && state.playlist_name == playlist_name
        && state.source_fingerprint == fingerprint
        && state.date == today_str
    {
        log.info("今日日推列表与上次同步完全一致，跳过更新（可用 --force 强制重建）。");
        return Ok(SyncReport {
            skipped: true,
            dry_run,
            date: today_str,
            playlist_name,
            playlist_id: state.playlist_id,
            source_playlist_id: None,
            source_playlist_name: None,
            source_count: source_tracks.len(),
            matched_count: state.matched_count,
            missed_count: state.missed_count,
            deleted_count: 0,
            results: Vec::new(),
        });
    }

    let apple = AppleMusicClient::new(
        &cfg.apple_media_user_token,
        &cfg.apple_storefront,
        &cfg.apple_developer_token,
        Some(cfg.dev_token_cache_file.clone()),
        cfg.request_delay,
        20,
        log.clone(),
    );
    let mut matcher = SongMatcher::new(
        apple.clone(),
        &cfg.apple_storefront,
        cfg.min_match_score,
        Some(cfg.match_cache_file.clone()),
        log.clone(),
    );

    if let Some(handle) = live {
        if let Ok(mut guard) = handle.lock() {
            guard.total = source_tracks.len();
            guard.playlist_name = playlist_name.clone();
            guard.dry_run = dry_run;
            guard.rows.clear();
        }
    }

    let results = matcher
        .match_all_with_progress(&source_tracks, |idx, _total, res| {
            if let Some(handle) = live {
                if let Ok(mut guard) = handle.lock() {
                    guard.rows.push(SerializedMatchRow::from_match(idx, res));
                }
            }
        })
        .await?;
    let matched_ids = dedupe_keep_order(
        results
            .iter()
            .filter_map(|r| r.matched.as_ref().map(|m| m.song_id.clone()))
            .collect(),
    );
    let missed_count = results.iter().filter(|r| r.matched.is_none()).count();
    let serialized = serialize_match_results(&results);

    log.info(format!(
        "匹配汇总：共 {} 首，成功匹配 {} 首（去重后 {} 首），未匹配 {missed_count} 首。",
        source_tracks.len(),
        results.len() - missed_count,
        matched_ids.len()
    ));

    if matched_ids.is_empty() {
        return Err(AppError::AppleApi(
            "没有任何歌曲成功匹配到 Apple Music，已中止替换以保护旧歌单。".to_string(),
        ));
    }

    if dry_run {
        log.info("dry-run 模式：不执行 Apple Music 歌单创建/删除操作。");
        return Ok(SyncReport {
            skipped: false,
            dry_run: true,
            date: today_str,
            playlist_name,
            playlist_id: state.playlist_id,
            source_playlist_id: None,
            source_playlist_name: None,
            source_count: source_tracks.len(),
            matched_count: matched_ids.len(),
            missed_count,
            deleted_count: 0,
            results: serialized,
        });
    }

    let base_desc = playlist_desc_tpl
        .replace("{date}", &today_str)
        .trim()
        .to_string();
    let stats_suffix = format!("导入成功 {} 首，失败 {missed_count} 首", matched_ids.len());
    let description = if base_desc.is_empty() {
        stats_suffix
    } else {
        format!("{base_desc} | {stats_suffix}")
    };

    let library_pls = apple.list_library_playlists().await?;
    let mut existing_ids: HashSet<String> = HashSet::new();
    let mut old_ids: BTreeSet<String> = BTreeSet::new();
    for pl in &library_pls {
        if let Some(pid) = pl.get("id").and_then(|v| v.as_str()) {
            existing_ids.insert(pid.to_string());
            let name = pl
                .pointer("/attributes/name")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .trim();
            if name == playlist_name.trim() {
                old_ids.insert(pid.to_string());
            }
        }
    }
    let state_pid = state.playlist_id.trim();
    if !state_pid.is_empty() && existing_ids.contains(state_pid) {
        old_ids.insert(state_pid.to_string());
    }

    // Create first, delete old only after success!
    let new_playlist_id = apple
        .create_playlist_with_tracks(&playlist_name, &matched_ids, &description)
        .await?;
    record_synced_playlist(cfg, &new_playlist_id, &playlist_name, &results);

    old_ids.remove(&new_playlist_id);
    if cfg.auto_sync_favorites && !old_ids.is_empty() {
        let old_vec: Vec<String> = old_ids.iter().cloned().collect();
        log.info("删旧歌单前自动扫描旧歌单内的「已喜爱」歌曲并回传...");
        match run_sync_favorites_report(cfg, false, Some(&old_vec), log).await {
            Ok(fav_report) => {
                if fav_report.synced_count > 0 {
                    log.info(format!(
                        "删旧前已自动回传 {} 首喜爱歌曲到{}「我喜欢」。",
                        fav_report.synced_count,
                        if is_qq { "QQ音乐" } else { "网易云" }
                    ));
                }
            }
            Err(exc) => {
                log.warn(format!("删旧前自动回传喜爱歌曲失败（不影响继续更新歌单）: {exc}"));
            }
        }
    }

    let mut deleted_count = 0usize;
    for old_id in old_ids {
        match apple.delete_playlist(&old_id).await {
            Ok(true) => {
                deleted_count += 1;
                let mut ledger = load_favorites_ledger(&cfg.favorites_ledger_file);
                if ledger.playlists.remove(&old_id).is_some() {
                    let _ = save_favorites_ledger(&cfg.favorites_ledger_file, &ledger);
                }
            }
            Ok(false) => {}
            Err(exc) => {
                log.error(format!(
                    "删除旧歌单 {old_id} 失败（新歌单已创建，请检查是否存在同名重复）: {exc}"
                ));
            }
        }
    }

    save_state(
        &state_file,
        &SyncState {
            date: today_str.clone(),
            playlist_name: playlist_name.clone(),
            playlist_id: new_playlist_id.clone(),
            source_fingerprint: fingerprint,
            source_count: source_tracks.len(),
            matched_count: matched_ids.len(),
            missed_count,
            updated_at: Local::now().format("%Y-%m-%dT%H:%M:%S").to_string(),
        },
    )?;

    log.info(format!(
        "同步完成！新歌单 ID={new_playlist_id}（{} 首），已清理旧歌单 {deleted_count} 个。",
        matched_ids.len()
    ));

    Ok(SyncReport {
        skipped: false,
        dry_run: false,
        date: today_str,
        playlist_name,
        playlist_id: new_playlist_id,
        source_playlist_id: None,
        source_playlist_name: None,
        source_count: source_tracks.len(),
        matched_count: matched_ids.len(),
        missed_count,
        deleted_count,
        results: serialized,
    })
}

/// Import a specific NetEase or QQ Music playlist (share URL / short URL / ID) into Apple Music.
pub async fn run_import_playlist_report(
    cfg: &Config,
    playlist_ref: &str,
    target_name: &str,
    dry_run: bool,
    replace_existing: bool,
    log: &LogBuffer,
) -> Result<SyncReport> {
    run_import_playlist_report_with_progress(
        cfg,
        playlist_ref,
        target_name,
        dry_run,
        replace_existing,
        log,
        None,
    )
    .await
}

/// Import a specific NetEase or QQ Music playlist, streaming each matched track to `live` if provided.
pub async fn run_import_playlist_report_with_progress(
    cfg: &Config,
    playlist_ref: &str,
    target_name: &str,
    dry_run: bool,
    replace_existing: bool,
    log: &LogBuffer,
    live: Option<&LiveMatchHandle>,
) -> Result<SyncReport> {
    let today_str = Local::now().format("%Y-%m-%d").to_string();
    let is_qq = cfg.is_qq_mode();
    let source_label = if is_qq { "QQ音乐" } else { "网易云" };
    let detail = if is_qq {
        let qq = QQMusicClient::new(log.clone());
        qq.fetch_playlist_detail(playlist_ref, &cfg.qq_cookie).await?
    } else {
        let ncm = NetEaseClient::new(log.clone());
        ncm.fetch_playlist_detail(playlist_ref, &cfg.ncm_cookie).await?
    };
    let final_name = if target_name.trim().is_empty() {
        detail.name.clone()
    } else {
        target_name.trim().to_string()
    };

    log.info(format!(
        "开始导入{source_label}歌单「{}」(id={}, 共 {} 首) -> Apple Music「{final_name}」(dry_run={dry_run}, replace={replace_existing})",
        detail.name,
        detail.playlist_id,
        detail.tracks.len()
    ));

    let apple = AppleMusicClient::new(
        &cfg.apple_media_user_token,
        &cfg.apple_storefront,
        &cfg.apple_developer_token,
        Some(cfg.dev_token_cache_file.clone()),
        cfg.request_delay,
        20,
        log.clone(),
    );
    let mut matcher = SongMatcher::new(
        apple.clone(),
        &cfg.apple_storefront,
        cfg.min_match_score,
        Some(cfg.match_cache_file.clone()),
        log.clone(),
    );

    if let Some(handle) = live {
        if let Ok(mut guard) = handle.lock() {
            guard.total = detail.tracks.len();
            guard.playlist_name = final_name.clone();
            guard.dry_run = dry_run;
            guard.rows.clear();
        }
    }

    let results = matcher
        .match_all_with_progress(&detail.tracks, |idx, _total, res| {
            if let Some(handle) = live {
                if let Ok(mut guard) = handle.lock() {
                    guard.rows.push(SerializedMatchRow::from_match(idx, res));
                }
            }
        })
        .await?;
    let matched_ids = dedupe_keep_order(
        results
            .iter()
            .filter_map(|r| r.matched.as_ref().map(|m| m.song_id.clone()))
            .collect(),
    );
    let missed_count = results.iter().filter(|r| r.matched.is_none()).count();
    let serialized = serialize_match_results(&results);

    log.info(format!(
        "歌单「{}」匹配汇总：共 {} 首，成功匹配 {} 首（去重后 {} 首），未匹配 {missed_count} 首。",
        detail.name,
        detail.tracks.len(),
        results.len() - missed_count,
        matched_ids.len()
    ));

    if matched_ids.is_empty() {
        return Err(AppError::AppleApi(
            "没有任何歌曲成功匹配到 Apple Music，已取消创建播放列表。".to_string(),
        ));
    }

    if dry_run {
        log.info("dry-run 模式：不创建 Apple Music 播放列表。");
        return Ok(SyncReport {
            skipped: false,
            dry_run: true,
            date: today_str,
            playlist_name: final_name,
            playlist_id: String::new(),
            source_playlist_id: Some(detail.playlist_id),
            source_playlist_name: Some(detail.name),
            source_count: detail.tracks.len(),
            matched_count: matched_ids.len(),
            missed_count,
            deleted_count: 0,
            results: serialized,
        });
    }

    let mut old_ids: BTreeSet<String> = if replace_existing {
        apple
            .find_playlists_by_name(&final_name)
            .await?
            .into_iter()
            .filter_map(|pl| pl.get("id").and_then(|v| v.as_str()).map(ToOwned::to_owned))
            .collect()
    } else {
        BTreeSet::new()
    };

    let description = format!(
        "从{source_label}歌单「{}」导入（ID: {}，导入日期：{today_str}） | 导入成功 {} 首，失败 {missed_count} 首",
        detail.name,
        detail.playlist_id,
        matched_ids.len()
    );
    let new_playlist_id = apple
        .create_playlist_with_tracks(&final_name, &matched_ids, &description)
        .await?;
    record_synced_playlist(cfg, &new_playlist_id, &final_name, &results);

    let mut deleted_count = 0usize;
    if replace_existing {
        old_ids.remove(&new_playlist_id);
        for old_id in old_ids {
            match apple.delete_playlist(&old_id).await {
                Ok(true) => {
                    deleted_count += 1;
                    let mut ledger = load_favorites_ledger(&cfg.favorites_ledger_file);
                    if ledger.playlists.remove(&old_id).is_some() {
                        let _ = save_favorites_ledger(&cfg.favorites_ledger_file, &ledger);
                    }
                }
                Ok(false) => {}
                Err(exc) => {
                    log.error(format!("删除旧同名歌单 {old_id} 失败: {exc}"));
                }
            }
        }
    }

    let replace_note = if replace_existing {
        format!("，已替换旧歌单 {deleted_count} 个。")
    } else {
        "。".to_string()
    };
    log.info(format!(
        "导入完成！已新增 Apple Music 播放列表「{final_name}」(id={new_playlist_id}, {} 首){replace_note}",
        matched_ids.len()
    ));

    Ok(SyncReport {
        skipped: false,
        dry_run: false,
        date: today_str,
        playlist_name: final_name,
        playlist_id: new_playlist_id,
        source_playlist_id: Some(detail.playlist_id),
        source_playlist_name: Some(detail.name),
        source_count: detail.tracks.len(),
        matched_count: matched_ids.len(),
        missed_count,
        deleted_count,
        results: serialized,
    })
}

/// Scan Music2Apple-created playlists in Apple Music for tracks marked as Favorite (`inFavorites`),
/// and sync them back to NetEase Cloud Music or QQ Music "我喜欢" (incremental, append-only).
pub async fn run_sync_favorites_report(
    cfg: &Config,
    dry_run: bool,
    only_playlist_ids: Option<&[String]>,
    log: &LogBuffer,
) -> Result<FavoriteSyncReport> {
    let is_qq = cfg.is_qq_mode();
    let source_mode = if is_qq { "qq" } else { "netease" }.to_string();
    let source_label = if is_qq { "QQ音乐" } else { "网易云" };

    log.info(format!(
        "开始扫描 Apple Music 中由 Music2Apple 创建的{source_label}歌单「已喜爱」曲目 (dry_run={dry_run})..."
    ));

    let apple = AppleMusicClient::new(
        &cfg.apple_media_user_token,
        &cfg.apple_storefront,
        &cfg.apple_developer_token,
        Some(cfg.dev_token_cache_file.clone()),
        cfg.request_delay,
        20,
        log.clone(),
    );

    let mut ledger = load_favorites_ledger(&cfg.favorites_ledger_file);
    let reverse_cache = load_reverse_match_cache(cfg);

    // Build list of (apple_playlist_id, playlist_name) to scan
    let mut targets: Vec<(String, String)> = Vec::new();
    let mut seen_pids: HashSet<String> = HashSet::new();

    if let Some(filter_ids) = only_playlist_ids {
        for pid in filter_ids {
            if seen_pids.insert(pid.clone()) {
                let name = ledger
                    .playlists
                    .get(pid)
                    .map(|e| e.playlist_name.clone())
                    .unwrap_or_else(|| cfg.active_playlist_name().to_string());
                targets.push((pid.clone(), name));
            }
        }
    } else {
        for entry in ledger.playlists.values() {
            if entry.source_mode == source_mode && seen_pids.insert(entry.apple_playlist_id.clone())
            {
                targets.push((entry.apple_playlist_id.clone(), entry.playlist_name.clone()));
            }
        }
        // Also include the active daily playlist (by state or by name) if not yet in ledger
        let state = load_state(cfg.active_state_file());
        if !state.playlist_id.trim().is_empty() && seen_pids.insert(state.playlist_id.clone()) {
            targets.push((state.playlist_id, state.playlist_name));
        }
        if let Ok(all_pls) = apple.list_library_playlists().await {
            let desc_marker = if is_qq { "由QQ音乐" } else { "由网易云音乐" };
            let target_name = cfg.active_playlist_name();
            for pl in all_pls {
                let Some(pid) = pl.get("id").and_then(|v| v.as_str()) else {
                    continue;
                };
                let pname = pl
                    .pointer("/attributes/name")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default();
                let desc = pl
                    .pointer("/attributes/description/standard")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default();
                if (pname == target_name || desc.contains(desc_marker))
                    && seen_pids.insert(pid.to_string())
                {
                    targets.push((pid.to_string(), pname.to_string()));
                }
            }
        }
    }

    if targets.is_empty() {
        log.info("未找到可扫描的 Music2Apple 歌单，请先同步或导入至少一个歌单。");
        return Ok(FavoriteSyncReport {
            dry_run,
            source_mode,
            ..Default::default()
        });
    }

    let ncm = NetEaseClient::new(log.clone());
    let qq = QQMusicClient::new(log.clone());

    let mut rows = Vec::new();
    let mut favorited_count = 0usize;
    let mut synced_count = 0usize;
    let mut already_synced_count = 0usize;
    let mut unmapped_count = 0usize;
    let mut failed_count = 0usize;
    let mut ledger_dirty = false;
    let mut seen_apple_songs: HashSet<String> = HashSet::new();

    for (pid, pname) in &targets {
        let fav_tracks = apple.fetch_playlist_favorited_tracks(pid).await?;
        for fav in fav_tracks {
            if !fav.song_id.is_empty() && !seen_apple_songs.insert(fav.song_id.clone()) {
                continue;
            }
            favorited_count += 1;
            let idx = rows.len() + 1;

            let mapped = ledger
                .playlists
                .get(pid)
                .and_then(|e| e.tracks.get(&fav.song_id))
                .or_else(|| reverse_cache.get(&fav.song_id))
                .cloned();

            let Some(track_ref) = mapped else {
                unmapped_count += 1;
                rows.push(FavoriteSyncRow {
                    index: idx,
                    playlist_name: pname.clone(),
                    apple_song_id: fav.song_id,
                    source_track_id: String::new(),
                    name: fav.name,
                    artist: fav.artist,
                    status: "unmapped".to_string(),
                    note: "历史歌单缺少源 ID 映射，下次重新同步/导入后可自动识别".to_string(),
                });
                continue;
            };

            let dedupe_key = format!("{source_mode}:{}", track_ref.track_id);
            if ledger.synced_keys.contains(&dedupe_key) {
                already_synced_count += 1;
                rows.push(FavoriteSyncRow {
                    index: idx,
                    playlist_name: pname.clone(),
                    apple_song_id: fav.song_id,
                    source_track_id: track_ref.track_id,
                    name: fav.name,
                    artist: fav.artist,
                    status: "already_synced".to_string(),
                    note: "此前已回传".to_string(),
                });
                continue;
            }

            if dry_run {
                rows.push(FavoriteSyncRow {
                    index: idx,
                    playlist_name: pname.clone(),
                    apple_song_id: fav.song_id,
                    source_track_id: track_ref.track_id,
                    name: fav.name,
                    artist: fav.artist,
                    status: "preview".to_string(),
                    note: format!("待回传至{source_label}「我喜欢」"),
                });
                continue;
            }

            let res = if is_qq {
                qq.like_song(&track_ref.track_id, &track_ref.song_mid, &cfg.qq_cookie)
                    .await
            } else {
                ncm.like_song(&track_ref.track_id, &cfg.ncm_cookie).await
            };

            match res {
                Ok(()) => {
                    synced_count += 1;
                    ledger.synced_keys.insert(dedupe_key);
                    ledger_dirty = true;
                    log.info(format!(
                        "♥ 已回传至{source_label}「我喜欢」: {} - {}",
                        fav.name, fav.artist
                    ));
                    rows.push(FavoriteSyncRow {
                        index: idx,
                        playlist_name: pname.clone(),
                        apple_song_id: fav.song_id,
                        source_track_id: track_ref.track_id,
                        name: fav.name,
                        artist: fav.artist,
                        status: "synced".to_string(),
                        note: format!("已加入{source_label}「我喜欢」"),
                    });
                }
                Err(exc) => {
                    failed_count += 1;
                    log.warn(format!(
                        "回传喜爱失败 ({} - {}): {exc}",
                        fav.name, fav.artist
                    ));
                    rows.push(FavoriteSyncRow {
                        index: idx,
                        playlist_name: pname.clone(),
                        apple_song_id: fav.song_id,
                        source_track_id: track_ref.track_id,
                        name: fav.name,
                        artist: fav.artist,
                        status: "failed".to_string(),
                        note: exc.to_string(),
                    });
                }
            }
        }
    }

    if ledger_dirty {
        let _ = save_favorites_ledger(&cfg.favorites_ledger_file, &ledger);
    }

    log.info(format!(
        "喜爱回传扫描完成：共扫描 {} 个歌单，发现已喜爱 {favorited_count} 首，本次回传 {synced_count} 首，已跳过 {already_synced_count} 首，未映射 {unmapped_count} 首，失败 {failed_count} 首。",
        targets.len()
    ));

    Ok(FavoriteSyncReport {
        dry_run,
        source_mode,
        scanned_playlists: targets.len(),
        favorited_count,
        synced_count,
        already_synced_count,
        unmapped_count,
        failed_count,
        rows,
    })
}
