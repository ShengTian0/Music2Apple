use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{AppError, Result};

/// Loaded application configuration mirroring Python's `config.Config`,
/// extended with dual-mode (`netease` / `qq`) support.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub app_mode: String,
    pub ncm_cookie: String,
    pub qq_cookie: String,
    pub apple_media_user_token: String,
    pub apple_storefront: String,
    pub apple_playlist_name: String,
    pub apple_playlist_description: String,
    pub qq_apple_playlist_name: String,
    pub qq_apple_playlist_description: String,
    pub apple_developer_token: String,
    pub request_delay: f64,
    pub min_match_score: f64,
    pub match_cache_file: PathBuf,
    pub state_file: PathBuf,
    pub qq_state_file: PathBuf,
    pub favorites_ledger_file: PathBuf,
    pub dev_token_cache_file: PathBuf,
    pub auto_sync_enabled: bool,
    pub auto_sync_time: String,
    pub auto_sync_favorites: bool,
    pub web_access_token: String,
}

impl Config {
    pub fn is_qq_mode(&self) -> bool {
        self.app_mode.eq_ignore_ascii_case("qq")
    }

    pub fn active_playlist_name(&self) -> &str {
        if self.is_qq_mode() {
            &self.qq_apple_playlist_name
        } else {
            &self.apple_playlist_name
        }
    }

    pub fn active_playlist_description(&self) -> &str {
        if self.is_qq_mode() {
            &self.qq_apple_playlist_description
        } else {
            &self.apple_playlist_description
        }
    }

    pub fn active_state_file(&self) -> &Path {
        if self.is_qq_mode() {
            &self.qq_state_file
        } else {
            &self.state_file
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        let root = get_app_dir();
        Self {
            app_mode: "netease".to_string(),
            ncm_cookie: String::new(),
            qq_cookie: String::new(),
            apple_media_user_token: String::new(),
            apple_storefront: "cn".to_string(),
            apple_playlist_name: "网易云每日推荐".to_string(),
            apple_playlist_description: "由网易云音乐每日推荐自动同步（更新时间：{date}）"
                .to_string(),
            qq_apple_playlist_name: "QQ音乐每日30首".to_string(),
            qq_apple_playlist_description: "由QQ音乐每日30首自动同步（更新时间：{date}）"
                .to_string(),
            apple_developer_token: String::new(),
            request_delay: 0.8,
            min_match_score: 55.0,
            match_cache_file: root.join("match_cache.json"),
            state_file: root.join("state.json"),
            qq_state_file: root.join("qq_state.json"),
            favorites_ledger_file: root.join("favorites_ledger.json"),
            dev_token_cache_file: root.join("dev_token_cache.json"),
            auto_sync_enabled: false,
            auto_sync_time: "06:10".to_string(),
            auto_sync_favorites: true,
            web_access_token: String::new(),
        }
    }
}

/// Public (masked) configuration exposed to Web and Tauri UIs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PublicConfig {
    pub app_mode: String,
    pub has_ncm_cookie: bool,
    pub ncm_cookie_mask: String,
    pub has_qq_cookie: bool,
    pub qq_cookie_mask: String,
    pub has_apple_token: bool,
    pub apple_token_mask: String,
    pub apple_storefront: String,
    pub apple_playlist_name: String,
    pub apple_playlist_description: String,
    pub qq_apple_playlist_name: String,
    pub qq_apple_playlist_description: String,
    pub request_delay: f64,
    pub min_match_score: f64,
    pub auto_sync_enabled: bool,
    pub auto_sync_time: String,
    pub auto_sync_favorites: bool,
    pub has_web_access_token: bool,
    pub next_auto_run: String,
    pub data_dir: String,
}

impl PublicConfig {
    pub fn from_config(cfg: &Config, next_auto_run: String) -> Self {
        Self {
            app_mode: if cfg.is_qq_mode() {
                "qq".to_string()
            } else {
                "netease".to_string()
            },
            has_ncm_cookie: !cfg.ncm_cookie.is_empty(),
            ncm_cookie_mask: mask_secret(&cfg.ncm_cookie),
            has_qq_cookie: !cfg.qq_cookie.is_empty(),
            qq_cookie_mask: mask_secret(&cfg.qq_cookie),
            has_apple_token: !cfg.apple_media_user_token.is_empty(),
            apple_token_mask: mask_secret(&cfg.apple_media_user_token),
            apple_storefront: cfg.apple_storefront.clone(),
            apple_playlist_name: cfg.apple_playlist_name.clone(),
            apple_playlist_description: cfg.apple_playlist_description.clone(),
            qq_apple_playlist_name: cfg.qq_apple_playlist_name.clone(),
            qq_apple_playlist_description: cfg.qq_apple_playlist_description.clone(),
            request_delay: cfg.request_delay,
            min_match_score: cfg.min_match_score,
            auto_sync_enabled: cfg.auto_sync_enabled,
            auto_sync_time: cfg.auto_sync_time.clone(),
            auto_sync_favorites: cfg.auto_sync_favorites,
            has_web_access_token: !cfg.web_access_token.is_empty(),
            next_auto_run,
            data_dir: get_app_dir().to_string_lossy().into_owned(),
        }
    }
}

/// Mask a secret value for display while preserving prefix/suffix hints.
pub fn mask_secret(value: &str) -> String {
    let cleaned = value.trim();
    if cleaned.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = cleaned.chars().collect();
    if chars.len() <= 12 {
        return "*".repeat(chars.len());
    }
    let prefix: String = chars[..6].iter().collect();
    let suffix: String = chars[chars.len() - 4..].iter().collect();
    format!("{prefix}...{suffix}（共 {} 字符）", chars.len())
}

#[cfg(windows)]
fn read_windows_data_dir() -> Option<PathBuf> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let key = hkcu.open_subkey(r"Software\163music2Apple").ok()?;
    let raw: String = key.get_value("DataDir").ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(PathBuf::from(trimmed))
    }
}

#[cfg(not(windows))]
fn read_windows_data_dir() -> Option<PathBuf> {
    None
}

fn default_user_data_dir() -> PathBuf {
    if let Some(cfg_dir) = dirs::config_dir() {
        let legacy = cfg_dir.join("163music2Apple");
        if legacy.join(".env").exists() {
            return legacy;
        }
        return cfg_dir.join("Music2Apple");
    }
    if let Some(home) = dirs::home_dir() {
        #[cfg(target_os = "macos")]
        {
            let legacy = home
                .join("Library")
                .join("Application Support")
                .join("163music2Apple");
            if legacy.join(".env").exists() {
                return legacy;
            }
            return home
                .join("Library")
                .join("Application Support")
                .join("Music2Apple");
        }
        #[cfg(windows)]
        {
            let legacy = home
                .join("AppData")
                .join("Roaming")
                .join("163music2Apple");
            if legacy.join(".env").exists() {
                return legacy;
            }
            return home
                .join("AppData")
                .join("Roaming")
                .join("Music2Apple");
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let legacy = home.join(".config").join("163music2Apple");
            if legacy.join(".env").exists() {
                return legacy;
            }
            return home.join(".config").join("Music2Apple");
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn is_dir_writable(path: &Path) -> bool {
    if fs::create_dir_all(path).is_err() {
        return false;
    }
    let probe = path.join(".write_test");
    if fs::write(&probe, b"ok").is_ok() {
        let _ = fs::remove_file(&probe);
        true
    } else {
        false
    }
}

/// Resolve the writable data/cache directory (`.env`, `state.json`, match & token caches).
///
/// Priority:
/// 1. `APP_DATA_DIR` environment variable
/// 2. Windows registry `HKCU\Software\163music2Apple\DataDir`
/// 3. Portable mode (executable dir already has `.env` and is writable, outside system paths)
/// 4. Current working directory if it already contains `.env`
/// 5. Standard OS user config directory
pub fn get_app_dir() -> PathBuf {
    if let Ok(env_dir) = std::env::var("APP_DATA_DIR") {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            let expanded = expand_tilde(trimmed);
            let _ = fs::create_dir_all(&expanded);
            return expanded;
        }
    }

    if let Some(win_dir) = read_windows_data_dir() {
        let _ = fs::create_dir_all(&win_dir);
        return win_dir;
    }

    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            let posix = exe_dir.to_string_lossy().replace('\\', "/");
            let in_system = posix.contains(".app/Contents/MacOS")
                || posix.starts_with("/opt/")
                || posix.starts_with("/usr/");
            if !in_system && exe_dir.join(".env").exists() && is_dir_writable(exe_dir) {
                return exe_dir.to_path_buf();
            }
        }
    }

    if let Ok(cwd) = std::env::current_dir() {
        if cwd.join(".env").exists() && is_dir_writable(&cwd) {
            return cwd;
        }
    }

    let user_dir = default_user_data_dir();
    let _ = fs::create_dir_all(&user_dir);
    user_dir
}

fn expand_tilde(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    } else if path == "~" {
        if let Some(home) = dirs::home_dir() {
            return home;
        }
    }
    PathBuf::from(path)
}

/// Parse a `.env` file into key-value pairs.
pub fn parse_env_content(content: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((raw_key, raw_val)) = line.split_once('=') else {
            continue;
        };
        let mut key = raw_key.trim();
        if let Some(stripped) = key.strip_prefix("export ") {
            key = stripped.trim();
        }
        if key.is_empty() {
            continue;
        }
        let mut value = raw_val.trim();
        if value.len() >= 2
            && ((value.starts_with('"') && value.ends_with('"'))
                || (value.starts_with('\'') && value.ends_with('\'')))
        {
            value = &value[1..value.len() - 1];
        }
        map.insert(key.to_string(), value.to_string());
    }
    map
}

fn parse_bool(raw: &str, default: bool) -> bool {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" => default,
        "1" | "true" | "yes" | "on" => true,
        _ => false,
    }
}

fn resolve_path(app_dir: &Path, raw: &str, default_name: &str) -> PathBuf {
    let s = if raw.trim().is_empty() {
        default_name
    } else {
        raw.trim()
    };
    let p = PathBuf::from(s);
    if p.is_absolute() {
        p
    } else {
        app_dir.join(p)
    }
}

fn format_env_value(value: &str) -> String {
    value.replace(['\r', '\n'], "").trim().to_string()
}

/// Safely update specific keys inside a `.env` file while preserving comments and other keys.
pub fn save_env_updates(
    updates: &BTreeMap<String, String>,
    env_path: Option<&Path>,
) -> Result<PathBuf> {
    let default_path = get_app_dir().join(".env");
    let target = env_path.unwrap_or(&default_path).to_path_buf();

    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }

    let existing_lines: Vec<String> = if target.exists() {
        fs::read_to_string(&target)?
            .lines()
            .map(ToOwned::to_owned)
            .collect()
    } else {
        Vec::new()
    };

    let mut remaining: BTreeMap<String, String> = updates
        .iter()
        .map(|(k, v)| (k.clone(), format_env_value(v)))
        .collect();

    let mut new_lines = Vec::with_capacity(existing_lines.len() + remaining.len() + 1);
    for line in &existing_lines {
        let stripped = line.trim();
        if !stripped.is_empty() && !stripped.starts_with('#') {
            if let Some((raw_key, _)) = line.split_once('=') {
                let key = raw_key.trim();
                if let Some(val) = remaining.remove(key) {
                    new_lines.push(format!("{key}={val}"));
                    continue;
                }
            }
        }
        new_lines.push(line.clone());
    }

    if !remaining.is_empty() {
        if let Some(last) = new_lines.last() {
            if !last.trim().is_empty() {
                new_lines.push(String::new());
            }
        }
        for (key, value) in &remaining {
            new_lines.push(format!("{key}={value}"));
        }
    }

    let mut content = new_lines.join("\n");
    content.push('\n');
    fs::write(&target, content)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&target, fs::Permissions::from_mode(0o600));
    }

    Ok(target)
}

/// Load configuration from process environment and `.env` file without mutating global env.
///
/// When `override_with_file` is `true`, values in `.env` take precedence over process env
/// (matching Python's `load_config(override=True)` behavior after UI saves).
pub fn load_config(env_path: Option<&Path>, override_with_file: bool) -> Config {
    let app_dir = get_app_dir();
    let default_env = app_dir.join(".env");
    let path = env_path.unwrap_or(&default_env);

    let file_vars = fs::read_to_string(path)
        .map(|s| parse_env_content(&s))
        .unwrap_or_default();

    let get_var = |key: &str| -> String {
        if override_with_file {
            if let Some(v) = file_vars.get(key) {
                return v.clone();
            }
            return std::env::var(key).unwrap_or_default();
        }
        if let Ok(v) = std::env::var(key) {
            return v;
        }
        file_vars.get(key).cloned().unwrap_or_default()
    };

    let sf = get_var("APPLE_STOREFRONT").trim().to_ascii_lowercase();
    let raw_mode = get_var("APP_MODE").trim().to_ascii_lowercase();
    let app_mode = if raw_mode == "qq" {
        "qq".to_string()
    } else {
        "netease".to_string()
    };
    let playlist_name = get_var("APPLE_PLAYLIST_NAME").trim().to_string();
    let raw_desc = get_var("APPLE_PLAYLIST_DESCRIPTION");
    let desc = if raw_desc.is_empty()
        && !file_vars.contains_key("APPLE_PLAYLIST_DESCRIPTION")
        && std::env::var("APPLE_PLAYLIST_DESCRIPTION").is_err()
    {
        "由网易云音乐每日推荐自动同步（更新时间：{date}）".to_string()
    } else {
        raw_desc.trim().to_string()
    };
    let qq_playlist_name = get_var("QQ_APPLE_PLAYLIST_NAME").trim().to_string();
    let raw_qq_desc = get_var("QQ_APPLE_PLAYLIST_DESCRIPTION");
    let qq_desc = if raw_qq_desc.is_empty()
        && !file_vars.contains_key("QQ_APPLE_PLAYLIST_DESCRIPTION")
        && std::env::var("QQ_APPLE_PLAYLIST_DESCRIPTION").is_err()
    {
        "由QQ音乐每日30首自动同步（更新时间：{date}）".to_string()
    } else {
        raw_qq_desc.trim().to_string()
    };
    let auto_time = get_var("AUTO_SYNC_TIME").trim().to_string();

    let request_delay = get_var("REQUEST_DELAY")
        .trim()
        .parse::<f64>()
        .unwrap_or(0.8);
    let min_match_score = get_var("MIN_MATCH_SCORE")
        .trim()
        .parse::<f64>()
        .unwrap_or(55.0);

    Config {
        app_mode,
        ncm_cookie: get_var("NCM_COOKIE").trim().to_string(),
        qq_cookie: get_var("QQ_COOKIE").trim().to_string(),
        apple_media_user_token: get_var("APPLE_MEDIA_USER_TOKEN").trim().to_string(),
        apple_storefront: if sf.is_empty() { "cn".to_string() } else { sf },
        apple_playlist_name: if playlist_name.is_empty() {
            "网易云每日推荐".to_string()
        } else {
            playlist_name
        },
        apple_playlist_description: desc,
        qq_apple_playlist_name: if qq_playlist_name.is_empty() {
            "QQ音乐每日30首".to_string()
        } else {
            qq_playlist_name
        },
        qq_apple_playlist_description: qq_desc,
        apple_developer_token: get_var("APPLE_DEVELOPER_TOKEN").trim().to_string(),
        request_delay,
        min_match_score,
        match_cache_file: resolve_path(&app_dir, &get_var("MATCH_CACHE_FILE"), "match_cache.json"),
        state_file: resolve_path(&app_dir, &get_var("STATE_FILE"), "state.json"),
        qq_state_file: resolve_path(&app_dir, &get_var("QQ_STATE_FILE"), "qq_state.json"),
        favorites_ledger_file: resolve_path(
            &app_dir,
            &get_var("FAVORITES_LEDGER_FILE"),
            "favorites_ledger.json",
        ),
        dev_token_cache_file: resolve_path(
            &app_dir,
            &get_var("DEV_TOKEN_CACHE_FILE"),
            "dev_token_cache.json",
        ),
        auto_sync_enabled: parse_bool(&get_var("AUTO_SYNC_ENABLED"), false),
        auto_sync_time: if auto_time.is_empty() {
            "06:10".to_string()
        } else {
            auto_time
        },
        auto_sync_favorites: parse_bool(&get_var("AUTO_SYNC_FAVORITES"), true),
        web_access_token: get_var("WEB_ACCESS_TOKEN").trim().to_string(),
    }
}

/// Remove cache files while preserving `state.json`.
/// `target`: `"match"`, `"token"`, or `"all"`.
/// Returns `(removed_count, freed_bytes)`.
pub fn clear_cache_files(cfg: &Config, target: &str) -> Result<(usize, u64)> {
    let paths: Vec<&Path> = match target {
        "match" => vec![cfg.match_cache_file.as_path()],
        "token" => vec![cfg.dev_token_cache_file.as_path()],
        "all" => vec![
            cfg.match_cache_file.as_path(),
            cfg.dev_token_cache_file.as_path(),
        ],
        other => return Err(AppError::Config(format!("未知缓存清理目标: {other}"))),
    };

    let mut removed = 0usize;
    let mut freed = 0u64;
    for path in paths {
        if path.exists() {
            let size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
            fs::remove_file(path)?;
            removed += 1;
            freed += size;
        }
    }
    Ok((removed, freed))
}
