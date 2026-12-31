pub mod apple_music;
pub mod config;
pub mod controller;
pub mod error;
pub mod logging;
pub mod matcher;
pub mod models;
pub mod netease;
pub mod qqmusic;
pub mod scheduler;
pub mod sync;

pub use config::{clear_cache_files, get_app_dir, load_config, mask_secret, save_env_updates, Config, PublicConfig};
pub use controller::{AppController, ConfigUpdatePayload, StatusSnapshot};
pub use error::{AppError, Result};
pub use logging::{LogBuffer, LogEntry, LogLevel};
pub use models::{
    AppleCheckInfo, AppleTrack, CheckReport, MatchResult, NetEaseCheckInfo, PlaylistDetail,
    PlaylistSummary, SerializedMatchRow, SourceTrack, SyncReport, SyncState,
};

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::Path;

    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine;
    use chrono::NaiveDate;
    use serde_json::json;
    use tempfile::TempDir;

    use crate::apple_music::{extract_developer_token_from_js, find_index_js_paths};
    use crate::config::{clear_cache_files, mask_secret, save_env_updates, Config};
    use crate::matcher::score_candidate;
    use crate::models::{AppleTrack, SourceTrack, SyncState};
    use crate::netease::{
        parse_cookie_string, parse_daily_songs, parse_playlist_id_sync, parse_user_playlists,
        weapi_encrypt,
    };
    use crate::scheduler::{compute_next_run, evaluate_auto_sync, format_systemd_unit};
    use crate::sync::{compute_fingerprint, dedupe_keep_order};

    #[test]
    fn test_parse_cookie_full_string() {
        let cookies = parse_cookie_string("os=pc; MUSIC_U=abc123; __csrf=xyz").unwrap();
        assert_eq!(cookies.get("MUSIC_U").map(String::as_str), Some("abc123"));
        assert_eq!(cookies.get("__csrf").map(String::as_str), Some("xyz"));
    }

    #[test]
    fn test_parse_cookie_bare_music_u() {
        let cookies = parse_cookie_string("raw_token_value").unwrap();
        assert_eq!(cookies.len(), 1);
        assert_eq!(
            cookies.get("MUSIC_U").map(String::as_str),
            Some("raw_token_value")
        );
    }

    #[test]
    fn test_parse_cookie_missing_music_u() {
        let err = parse_cookie_string("os=pc; __csrf=xyz").unwrap_err();
        assert!(err.is_auth_error());
    }

    #[test]
    fn test_parse_daily_songs() {
        let payload = json!({
            "code": 200,
            "data": {
                "dailySongs": [{
                    "id": 12345,
                    "name": "晴天",
                    "ar": [{"name": "周杰伦"}],
                    "al": {"name": "叶惠美"},
                    "dt": 269000,
                    "reason": "超80%人播放"
                }]
            }
        });
        let tracks = parse_daily_songs(&payload).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].track_id, "12345");
        assert_eq!(tracks[0].artists, vec!["周杰伦"]);
        assert_eq!(tracks[0].duration_ms, 269000);
    }

    #[test]
    fn test_weapi_encrypt_shape() {
        let encrypted = weapi_encrypt(&json!({"id": 1}), "abc").unwrap();
        assert!(!encrypted.params.is_empty());
        assert_eq!(encrypted.enc_sec_key.len(), 256);
        assert!(encrypted.enc_sec_key.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn test_find_index_js_paths() {
        let html = r#"<script src="/assets/index~abc123.js"></script><script src="/assets/index~abc123.js"></script>"#;
        assert_eq!(find_index_js_paths(html), vec!["/assets/index~abc123.js"]);
    }

    #[test]
    fn test_extract_developer_token_prefers_amp_web_play() {
        let b64 = |v: serde_json::Value| URL_SAFE_NO_PAD.encode(serde_json::to_vec(&v).unwrap());
        let other = format!(
            "{}.{}.sig1",
            b64(json!({"typ": "JWT", "alg": "ES256", "kid": "OTHER"})),
            b64(json!({"iss": "OTHER", "exp": 2000000000}))
        );
        let webplay = format!(
            "{}.{}.sig2",
            b64(json!({"typ": "JWT", "alg": "ES256", "kid": "WebPlayKid"})),
            b64(json!({"iss": "AMPWebPlay", "exp": 2000000000}))
        );
        let js = format!(r#"const a="{other}"; const b="{webplay}";"#);
        assert_eq!(extract_developer_token_from_js(&js), Some(webplay));
    }

    #[test]
    fn test_prefers_original_over_instrumental_and_live() {
        let src = SourceTrack {
            track_id: "1".into(),
            name: "青花瓷".into(),
            artists: vec!["周杰伦".into()],
            album: "我很忙".into(),
            duration_ms: 239000,
            reason: String::new(),
        };
        let original = AppleTrack {
            song_id: "10".into(),
            name: "青花瓷".into(),
            artist: "周杰伦".into(),
            album: "我很忙".into(),
            duration_ms: 239500,
            url: String::new(),
        };
        let inst = AppleTrack {
            song_id: "11".into(),
            name: "青花瓷 (Instrumental)".into(),
            artist: "周杰伦".into(),
            album: "我很忙".into(),
            duration_ms: 239500,
            url: String::new(),
        };
        let live = AppleTrack {
            song_id: "12".into(),
            name: "青花瓷 (Live)".into(),
            artist: "周杰伦".into(),
            album: "演唱会".into(),
            duration_ms: 260000,
            url: String::new(),
        };

        let (s_orig, _) = score_candidate(&src, &original);
        let (s_inst, _) = score_candidate(&src, &inst);
        let (s_live, _) = score_candidate(&src, &live);

        assert!(s_orig > 90.0);
        assert!(s_orig > s_inst + 25.0);
        assert!(s_orig > s_live + 20.0);
    }

    #[test]
    fn test_rejects_same_title_different_artist() {
        let src = SourceTrack {
            track_id: "1".into(),
            name: "美人蕉".into(),
            artists: vec!["李琳".into(), "李凯年".into()],
            album: "美人蕉".into(),
            duration_ms: 210000,
            reason: String::new(),
        };
        let wrong = AppleTrack {
            song_id: "2".into(),
            name: "美人蕉".into(),
            artist: "邓辉".into(),
            album: "单曲".into(),
            duration_ms: 210000,
            url: String::new(),
        };
        let (score, note) = score_candidate(&src, &wrong);
        assert!(score < 55.0);
        assert!(note.contains("歌手不匹配"));
    }

    #[test]
    fn test_rejects_different_title_same_artist_and_live() {
        let src = SourceTrack {
            track_id: "1".into(),
            name: "像个孩子 (Live)".into(),
            artists: vec!["汪峰".into()],
            album: "巡回演唱会".into(),
            duration_ms: 240000,
            reason: String::new(),
        };
        let wrong = AppleTrack {
            song_id: "2".into(),
            name: "大桥上 (LIVE)".into(),
            artist: "汪峰".into(),
            album: "巡回演唱会".into(),
            duration_ms: 240000,
            url: String::new(),
        };
        let (score, note) = score_candidate(&src, &wrong);
        assert!(score < 55.0);
        assert!(note.contains("歌名不匹配"));
    }

    #[test]
    fn test_rejects_single_char_substring_title_match() {
        let src = SourceTrack {
            track_id: "1".into(),
            name: "爱你的方式 (Live)".into(),
            artists: vec!["汪峰".into()],
            album: "巡回演唱会".into(),
            duration_ms: 240000,
            reason: String::new(),
        };
        let wrong = AppleTrack {
            song_id: "2".into(),
            name: "你".into(),
            artist: "汪峰".into(),
            album: "其他专辑".into(),
            duration_ms: 240000,
            url: String::new(),
        };
        let (score, _) = score_candidate(&src, &wrong);
        assert!(score < 55.0);
    }

    #[test]
    fn test_mask_secret() {
        assert_eq!(mask_secret(""), "");
        assert_eq!(mask_secret("short123"), "********");
        let masked = mask_secret("MUSIC_U=1234567890abcdef");
        assert!(masked.starts_with("MUSIC_"));
        assert!(masked.contains("..."));
        assert!(!masked.contains("1234567890"));
    }

    #[test]
    fn test_save_env_updates_preserves_comments() {
        let dir = TempDir::new().unwrap();
        let env_path = dir.path().join(".env");
        fs::write(&env_path, "# comment\nAPPLE_STOREFRONT=cn\nOTHER=keep\n").unwrap();

        let mut updates = BTreeMap::new();
        updates.insert("APPLE_STOREFRONT".into(), "us".into());
        updates.insert("AUTO_SYNC_TIME".into(), "07:30".into());

        save_env_updates(&updates, Some(&env_path)).unwrap();
        let text = fs::read_to_string(&env_path).unwrap();
        assert!(text.contains("# comment"));
        assert!(text.contains("OTHER=keep"));
        assert!(text.contains("APPLE_STOREFRONT=us"));
        assert!(text.contains("AUTO_SYNC_TIME=07:30"));
    }

    #[test]
    fn test_scheduler_behavior() {
        let now_before = NaiveDate::from_ymd_opt(2026, 12, 29)
            .unwrap()
            .and_hms_opt(5, 50, 0)
            .unwrap();
        let d_wait = evaluate_auto_sync(
            true,
            "06:10",
            &SyncState::default(),
            None,
            0,
            "",
            now_before,
            true,
        );
        assert!(!d_wait.should_run);
        assert_eq!(d_wait.reason, "等待到点");

        let now_late = NaiveDate::from_ymd_opt(2026, 12, 29)
            .unwrap()
            .and_hms_opt(10, 30, 0)
            .unwrap();
        let prev_state = SyncState {
            date: "2026-12-28".into(),
            updated_at: "2026-12-28T06:11:00".into(),
            ..Default::default()
        };
        let d_catch = evaluate_auto_sync(true, "06:10", &prev_state, None, 0, "", now_late, true);
        assert!(d_catch.should_run);
        assert!(d_catch.reason.contains("补跑"));

        let now_done = NaiveDate::from_ymd_opt(2026, 12, 29)
            .unwrap()
            .and_hms_opt(6, 15, 0)
            .unwrap();
        let today_state = SyncState {
            date: "2026-12-29".into(),
            updated_at: "2026-12-29T06:10:30".into(),
            ..Default::default()
        };
        let d_done = evaluate_auto_sync(true, "06:10", &today_state, None, 0, "", now_done, true);
        assert!(!d_done.should_run);
        assert_eq!(d_done.reason, "今日已完成");
        let nxt = compute_next_run(true, "06:10", &today_state, now_done).unwrap();
        assert_eq!(
            nxt,
            NaiveDate::from_ymd_opt(2026, 12, 30)
                .unwrap()
                .and_hms_opt(6, 10, 0)
                .unwrap()
        );

        let last = NaiveDate::from_ymd_opt(2026, 12, 29)
            .unwrap()
            .and_hms_opt(6, 10, 0)
            .unwrap();
        let d_cool = evaluate_auto_sync(
            true,
            "06:10",
            &SyncState::default(),
            Some(last),
            1,
            "2026-12-29",
            NaiveDate::from_ymd_opt(2026, 12, 29)
                .unwrap()
                .and_hms_opt(6, 12, 0)
                .unwrap(),
            true,
        );
        assert!(!d_cool.should_run);
        assert_eq!(d_cool.reason, "等待重试");

        let d_retry = evaluate_auto_sync(
            true,
            "06:10",
            &SyncState::default(),
            Some(last),
            1,
            "2026-12-29",
            NaiveDate::from_ymd_opt(2026, 12, 29)
                .unwrap()
                .and_hms_opt(6, 16, 0)
                .unwrap(),
            true,
        );
        assert!(d_retry.should_run);

        let d_max = evaluate_auto_sync(
            true,
            "06:10",
            &SyncState::default(),
            Some(last),
            3,
            "2026-12-29",
            NaiveDate::from_ymd_opt(2026, 12, 29)
                .unwrap()
                .and_hms_opt(7, 0, 0)
                .unwrap(),
            true,
        );
        assert!(!d_max.should_run);
        assert!(d_max.reason.contains("上限"));
    }

    #[test]
    fn test_format_systemd_unit() {
        let (svc, tmr) =
            format_systemd_unit(Path::new("/srv/app"), Path::new("/srv/app/163music2Apple-cli"), "06:15")
                .unwrap();
        assert!(svc.contains("WorkingDirectory=/srv/app"));
        assert!(svc.contains("ExecStart=/srv/app/163music2Apple-cli"));
        assert!(tmr.contains("OnCalendar=*-*-* 06:15:00"));
        assert!(tmr.contains("Persistent=true"));
    }

    #[test]
    fn test_parse_playlist_id_variants() {
        assert_eq!(parse_playlist_id_sync("123456789").unwrap(), "123456789");
        assert_eq!(
            parse_playlist_id_sync("https://music.163.com/#/playlist?id=987654321").unwrap(),
            "987654321"
        );
        assert_eq!(
            parse_playlist_id_sync(
                "分享歌单《通勤必听》 https://y.music.163.com/m/playlist?id=55667788&userid=1 (来自@网易云音乐)"
            )
            .unwrap(),
            "55667788"
        );
        assert_eq!(
            parse_playlist_id_sync("https://music.163.com/playlist/24681357").unwrap(),
            "24681357"
        );
    }

    #[test]
    fn test_parse_user_playlists_created_and_subscribed() {
        let payload = json!({
            "code": 200,
            "playlist": [
                {
                    "id": 1001,
                    "name": "我创建的歌单",
                    "trackCount": 25,
                    "subscribed": false,
                    "creator": {"userId": 42, "nickname": "我自己"}
                },
                {
                    "id": 1002,
                    "name": "收藏的歌单",
                    "trackCount": 88,
                    "subscribed": true,
                    "creator": {"userId": 99, "nickname": "别人"}
                }
            ]
        });
        let items = parse_user_playlists(&payload, "42").unwrap();
        assert_eq!(items.len(), 2);
        assert!(!items[0].subscribed);
        assert_eq!(items[0].track_count, 25);
        assert!(items[1].subscribed);
        assert_eq!(items[1].creator_name, "别人");
    }

    #[test]
    fn test_clear_cache_files_preserves_state() {
        let dir = TempDir::new().unwrap();
        let match_f = dir.path().join("match_cache.json");
        let token_f = dir.path().join("dev_token_cache.json");
        let state_f = dir.path().join("state.json");
        fs::write(&match_f, r#"{"a": 1}"#).unwrap();
        fs::write(&token_f, r#"{"t": 2}"#).unwrap();
        fs::write(&state_f, r#"{"ok": true}"#).unwrap();

        let cfg = Config {
            match_cache_file: match_f.clone(),
            dev_token_cache_file: token_f.clone(),
            state_file: state_f.clone(),
            ..Default::default()
        };

        let (removed, freed) = clear_cache_files(&cfg, "match").unwrap();
        assert_eq!(removed, 1);
        assert!(freed > 0);
        assert!(!match_f.exists());
        assert!(token_f.exists());
        assert!(state_f.exists());

        let (removed2, _) = clear_cache_files(&cfg, "all").unwrap();
        assert_eq!(removed2, 1);
        assert!(!token_f.exists());
        assert!(state_f.exists());
    }

    #[test]
    fn test_fingerprint_and_dedupe() {
        let fp1 = compute_fingerprint(&["1".into(), "2".into(), "3".into()]);
        let fp2 = compute_fingerprint(&["1".into(), "2".into(), "3".into()]);
        let fp3 = compute_fingerprint(&["1".into(), "3".into(), "2".into()]);
        assert_eq!(fp1.len(), 16);
        assert_eq!(fp1, fp2);
        assert_ne!(fp1, fp3);

        let deduped = dedupe_keep_order(vec!["a".into(), "b".into(), "a".into(), "c".into(), "b".into()]);
        assert_eq!(deduped, vec!["a", "b", "c"]);
    }

    #[test]
    fn test_qq_cookie_and_gtk() {
        use crate::qqmusic::{compute_qq_gtk, parse_qq_cookie};

        let parsed = parse_qq_cookie("uin=o0123456789; qm_keyst=Q_H_L_5abc123; foo=bar").unwrap();
        assert_eq!(parsed.uin, "123456789");
        assert_eq!(parsed.auth_key, "Q_H_L_5abc123");
        assert_eq!(parsed.g_tk, compute_qq_gtk("Q_H_L_5abc123"));

        assert!(parse_qq_cookie("uin=12345").is_err());
        assert!(parse_qq_cookie("qm_keyst=abc").is_err());
    }

    #[test]
    fn test_qq_playlist_id_and_daily30_extraction() {
        use crate::qqmusic::{extract_daily_30_playlist_id, parse_qq_playlist_id_sync, parse_qq_song};

        assert_eq!(
            parse_qq_playlist_id_sync("3602407677").as_deref(),
            Some("3602407677")
        );
        assert_eq!(
            parse_qq_playlist_id_sync("https://y.qq.com/n/ryqq/playlist/8939448853").as_deref(),
            Some("8939448853")
        );
        assert_eq!(
            parse_qq_playlist_id_sync("分享歌单 https://i.y.qq.com/n2/m/share/details/taoge.html?id=7123456789 快来听").as_deref(),
            Some("7123456789")
        );

        let feed = json!({
            "recommend": {
                "data": {
                    "v_shelf": [{
                        "v_niche": [{
                            "v_card": [
                                {"title": "随便听听", "id": "111"},
                                {"title": "每日30首", "id": "9876543210", "subtype": 510}
                            ]
                        }]
                    }]
                }
            }
        });
        assert_eq!(extract_daily_30_playlist_id(&feed).as_deref(), Some("9876543210"));

        let song = parse_qq_song(&json!({
            "id": 102030,
            "title": "晴天",
            "singer": [{"name": "周杰伦"}],
            "album": {"name": "叶惠美"},
            "interval": 269
        }))
        .unwrap();
        assert_eq!(song.track_id, "102030");
        assert_eq!(song.name, "晴天");
        assert_eq!(song.artists, vec!["周杰伦"]);
        assert_eq!(song.album, "叶惠美");
        assert_eq!(song.duration_ms, 269_000);
    }
}
