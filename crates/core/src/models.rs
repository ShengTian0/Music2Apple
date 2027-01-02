use std::collections::{BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

/// A track fetched from NetEase Cloud Music or QQ Music.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceTrack {
    pub track_id: String,
    #[serde(default)]
    pub song_mid: String,
    pub name: String,
    pub artists: Vec<String>,
    pub album: String,
    pub duration_ms: i64,
    #[serde(default)]
    pub reason: String,
}

impl SourceTrack {
    pub fn artist_display(&self) -> String {
        if self.artists.is_empty() {
            "未知歌手".to_string()
        } else {
            self.artists.join(" / ")
        }
    }
}

/// A song returned by the Apple Music catalog API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppleTrack {
    pub song_id: String,
    pub name: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: i64,
    #[serde(default)]
    pub url: String,
}

/// Match result pairing a source track with an optional Apple Music match.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MatchResult {
    pub source: SourceTrack,
    pub matched: Option<AppleTrack>,
    pub score: f64,
    #[serde(default)]
    pub from_cache: bool,
    #[serde(default)]
    pub note: String,
}

/// Summary metadata of a NetEase user playlist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistSummary {
    pub playlist_id: String,
    pub name: String,
    pub track_count: i64,
    pub creator_name: String,
    /// `true` = subscribed (collected), `false` = created by the user.
    pub subscribed: bool,
    #[serde(default)]
    pub description: String,
}

/// Full NetEase playlist metadata and tracks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistDetail {
    pub playlist_id: String,
    pub name: String,
    pub description: String,
    pub creator_name: String,
    pub tracks: Vec<SourceTrack>,
}

/// Serialized row used by Web/Desktop match tables.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SerializedMatchRow {
    pub index: usize,
    pub source_name: String,
    pub source_artist: String,
    pub source_album: String,
    pub matched: bool,
    pub apple_name: String,
    pub apple_artist: String,
    pub apple_url: String,
    pub score: f64,
    pub from_cache: bool,
    pub note: String,
}

impl SerializedMatchRow {
    pub fn from_match(index: usize, res: &MatchResult) -> Self {
        let (apple_name, apple_artist, apple_url) = match &res.matched {
            Some(a) => (a.name.clone(), a.artist.clone(), a.url.clone()),
            None => (String::new(), String::new(), String::new()),
        };
        Self {
            index,
            source_name: res.source.name.clone(),
            source_artist: res.source.artist_display(),
            source_album: res.source.album.clone(),
            matched: res.matched.is_some(),
            apple_name,
            apple_artist,
            apple_url,
            score: res.score,
            from_cache: res.from_cache,
            note: res.note.clone(),
        }
    }
}

/// NetEase section of the credential check report.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NetEaseCheckInfo {
    pub ok: bool,
    pub message: String,
    pub nickname: String,
    pub user_id: String,
}

/// Apple Music section of the credential check report.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AppleCheckInfo {
    pub ok: bool,
    pub message: String,
    pub playlist_count: usize,
    pub matching_playlists: Vec<String>,
}

/// Credential check report returned by `run_check_report`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CheckReport {
    pub ok: bool,
    pub netease: NetEaseCheckInfo,
    pub apple: AppleCheckInfo,
}

/// Result returned by daily sync or playlist import operations.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SyncReport {
    pub skipped: bool,
    pub dry_run: bool,
    pub date: String,
    #[serde(default)]
    pub playlist_name: String,
    pub playlist_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_playlist_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_playlist_name: Option<String>,
    pub source_count: usize,
    pub matched_count: usize,
    pub missed_count: usize,
    pub deleted_count: usize,
    pub results: Vec<SerializedMatchRow>,
}

/// Persisted state saved to `state.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SyncState {
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub playlist_name: String,
    #[serde(default)]
    pub playlist_id: String,
    #[serde(default)]
    pub source_fingerprint: String,
    #[serde(default)]
    pub source_count: usize,
    #[serde(default)]
    pub matched_count: usize,
    #[serde(default)]
    pub missed_count: usize,
    #[serde(default)]
    pub updated_at: String,
}

/// Compact reference mapping an Apple Music song ID back to its original NetEase/QQ track.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SyncedTrackRef {
    pub track_id: String,
    #[serde(default)]
    pub song_mid: String,
    pub name: String,
    pub artist: String,
}

/// Ledger entry recording a playlist created by Music2Apple for reverse-syncing favorites.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SyncedPlaylistLedgerEntry {
    pub apple_playlist_id: String,
    pub playlist_name: String,
    pub source_mode: String,
    pub updated_at: String,
    /// Map of `apple_song_id -> SyncedTrackRef`.
    #[serde(default)]
    pub tracks: HashMap<String, SyncedTrackRef>,
}

/// Persisted ledger (`favorites_ledger.json`) of Music2Apple-created playlists & synced favorites.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FavoritesLedger {
    /// Map of `apple_playlist_id -> SyncedPlaylistLedgerEntry`.
    #[serde(default)]
    pub playlists: HashMap<String, SyncedPlaylistLedgerEntry>,
    /// Deduplication set of `"{source_mode}:{track_id}"` already liked back on source platform.
    #[serde(default)]
    pub synced_keys: BTreeSet<String>,
}

/// Single row in a favorites reverse-sync report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FavoriteSyncRow {
    pub index: usize,
    pub playlist_name: String,
    pub apple_song_id: String,
    pub source_track_id: String,
    pub name: String,
    pub artist: String,
    /// `"synced"` | `"preview"` | `"already_synced"` | `"unmapped"` | `"failed"`
    pub status: String,
    pub note: String,
}

/// Result report of reverse-syncing Apple Music favorites back to NetEase / QQ Music.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FavoriteSyncReport {
    pub dry_run: bool,
    pub source_mode: String,
    pub scanned_playlists: usize,
    pub favorited_count: usize,
    pub synced_count: usize,
    pub already_synced_count: usize,
    pub unmapped_count: usize,
    pub failed_count: usize,
    pub rows: Vec<FavoriteSyncRow>,
}
