use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use crate::apple_music::AppleMusicClient;
use crate::error::{AppError, Result};
use crate::logging::LogBuffer;
use crate::models::{AppleTrack, MatchResult, SourceTrack};

/// Cache schema version: bump when scoring logic changes to invalidate old cached matches.
pub const MATCHER_VERSION: i64 = 4;

const VERSION_KEYWORDS: &[&str] = &[
    "instrumental",
    "karaoke",
    "backing track",
    "off vocal",
    "acappella",
    "a cappella",
    "伴奏",
    "纯音乐",
    "消音",
    "卡拉ok",
    "live",
    "演唱会",
    "现场",
    "remix",
    "mix",
    "dj",
    "cover",
    "翻唱",
    "demo",
    "acoustic",
    "unplugged",
    "钢琴版",
    "吉他版",
    "slowed",
    "sped up",
    "nightcore",
    "8d",
    "inst",
];

const STRICT_VERSION_KEYWORDS: &[&str] = &[
    "instrumental",
    "karaoke",
    "backing track",
    "off vocal",
    "伴奏",
    "消音",
    "卡拉ok",
    "inst",
];

fn bracket_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"[\(\[（【《<].*?[\)\]）】》>]").expect("valid bracket regex")
    })
}

fn punct_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"[^\w\u{4e00}-\u{9fff}\u{3040}-\u{30ff}\u{ac00}-\u{d7af}]+")
            .expect("valid punct regex")
    })
}

fn whitespace_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\s+").expect("valid whitespace regex"))
}

fn artist_split_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\s*(?:/|&|,|，|、|×|\bfeat\.?|\bft\.?|\bx\b)\s*")
            .expect("valid artist split regex")
    })
}

fn ascii_keyword_regexes() -> &'static Vec<(&'static str, Regex)> {
    static LIST: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    LIST.get_or_init(|| {
        VERSION_KEYWORDS
            .iter()
            .filter(|kw| kw.is_ascii())
            .map(|kw| {
                let re = Regex::new(&format!(r"\b{}\b", regex::escape(kw)))
                    .expect("valid keyword regex");
                (*kw, re)
            })
            .collect()
    })
}

/// Normalize text with NFKC, lowercasing, optional bracket stripping, and punctuation cleanup.
pub fn normalize_text(text: &str, strip_brackets: bool) -> String {
    let mut value: String = text.nfkc().collect::<String>().to_lowercase();
    if strip_brackets {
        value = bracket_re().replace_all(&value, " ").into_owned();
    }
    let cleaned = punct_re().replace_all(&value, " ");
    whitespace_re()
        .replace_all(&cleaned, " ")
        .trim()
        .to_string()
}

/// Split a combined artist string (e.g. `"A / B feat. C"`) into individual lowercase names.
pub fn split_artists(text: &str) -> Vec<String> {
    let normalized: String = text.nfkc().collect();
    let parts: Vec<String> = artist_split_re()
        .split(&normalized)
        .map(|p| p.trim().to_lowercase())
        .filter(|p| !p.is_empty())
        .collect();
    if parts.is_empty() {
        vec![normalized.trim().to_lowercase()]
    } else {
        parts
    }
}

fn extract_version_tags(text: &str) -> BTreeSet<&'static str> {
    let lowered: String = text.nfkc().collect::<String>().to_lowercase();
    let mut tags = BTreeSet::new();
    for (kw, re) in ascii_keyword_regexes() {
        if re.is_match(&lowered) {
            tags.insert(*kw);
        }
    }
    for kw in VERSION_KEYWORDS {
        if !kw.is_ascii() && lowered.contains(kw) {
            tags.insert(*kw);
        }
    }
    tags
}

/// Pure-Rust equivalent of Python's `difflib.SequenceMatcher(None, a, b).ratio()`.
pub fn similarity(a: &str, b: &str) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    if a == b {
        return 1.0;
    }
    let ca: Vec<char> = a.chars().collect();
    let cb: Vec<char> = b.chars().collect();
    let total = ca.len() + cb.len();
    if total == 0 {
        return 0.0;
    }

    let mut b2j: HashMap<char, Vec<usize>> = HashMap::new();
    for (j, &ch) in cb.iter().enumerate() {
        b2j.entry(ch).or_default().push(j);
    }

    let mut queue: Vec<(usize, usize, usize, usize)> = vec![(0, ca.len(), 0, cb.len())];
    let mut matched = 0usize;

    while let Some((alo, ahi, blo, bhi)) = queue.pop() {
        let mut best_i = alo;
        let mut best_j = blo;
        let mut best_size = 0usize;
        let mut j2len: HashMap<usize, usize> = HashMap::new();

        for i in alo..ahi {
            let mut new_j2len: HashMap<usize, usize> = HashMap::new();
            if let Some(indices) = b2j.get(&ca[i]) {
                for &j in indices {
                    if j < blo {
                        continue;
                    }
                    if j >= bhi {
                        break;
                    }
                    let k = if j > 0 {
                        j2len.get(&(j - 1)).copied().unwrap_or(0) + 1
                    } else {
                        1
                    };
                    new_j2len.insert(j, k);
                    if k > best_size {
                        best_i = i + 1 - k;
                        best_j = j + 1 - k;
                        best_size = k;
                    }
                }
            }
            j2len = new_j2len;
        }

        if best_size > 0 {
            matched += best_size;
            if alo < best_i && blo < best_j {
                queue.push((alo, best_i, blo, best_j));
            }
            if best_i + best_size < ahi && best_j + best_size < bhi {
                queue.push((best_i + best_size, ahi, best_j + best_size, bhi));
            }
        }
    }

    (2.0 * matched as f64) / (total as f64)
}

/// Compute strict artist-to-artist similarity (0.0..=1.0), avoiding false-positive
/// character overlap between unrelated Latin/ASCII artist names (e.g. "mking" vs "arkins",
/// "bb diamond" vs "bigbang").
fn artist_pair_similarity(sa: &str, ca: &str) -> f64 {
    if sa.is_empty() || ca.is_empty() {
        return 0.0;
    }
    if sa == ca {
        return 1.0;
    }

    let sa_compact: String = sa.chars().filter(|c| !c.is_whitespace()).collect();
    let ca_compact: String = ca.chars().filter(|c| !c.is_whitespace()).collect();
    if sa_compact == ca_compact {
        return 0.98;
    }

    let sa_tokens: Vec<&str> = sa.split_whitespace().collect();
    let ca_tokens: Vec<&str> = ca.split_whitespace().collect();
    let sa_is_ascii = sa.is_ascii();
    let ca_is_ascii = ca.is_ascii();

    // Whole-token subset match (e.g. "g e m" in "g e m 邓紫棋", "jay chou" in "周杰伦 jay chou")
    if !sa_tokens.is_empty() && !ca_tokens.is_empty() {
        let (shorter_t, longer_t) = if sa_tokens.len() <= ca_tokens.len() {
            (&sa_tokens, &ca_tokens)
        } else {
            (&ca_tokens, &sa_tokens)
        };
        let shorter_char_len: usize = shorter_t.iter().map(|t| t.chars().count()).sum();
        if shorter_char_len >= 2 && shorter_t.iter().all(|t| longer_t.contains(t)) {
            return 0.92;
        }
    }

    // CJK substring containment (e.g. "邓紫棋" in "g e m 邓紫棋", "周杰伦" in "周杰伦 jay chou")
    if (!sa_is_ascii || !ca_is_ascii)
        && sa_compact.chars().count().min(ca_compact.chars().count()) >= 2
        && (ca_compact.contains(&sa_compact) || sa_compact.contains(&ca_compact))
    {
        return 0.92;
    }

    let sim = similarity(&sa_compact, &ca_compact);
    if sa_is_ascii && ca_is_ascii {
        // Pure ASCII names must have high edit similarity (>= 0.72) or share a meaningful token
        if sim >= 0.72 {
            return sim;
        }
        let shared_meaningful_token = sa_tokens
            .iter()
            .any(|t| t.len() >= 3 && ca_tokens.contains(t));
        if shared_meaningful_token && sim >= 0.55 {
            return sim;
        }
        return 0.0;
    }

    // Non-ASCII (CJK / Japanese / Korean) handles Traditional/Simplified variants like 周杰倫 vs 周杰伦 (0.67)
    if sim >= 0.55 {
        sim
    } else {
        0.0
    }
}

/// Score a candidate Apple Music track against a source track (0.0..=100.0).
///
/// Weighting prioritizes Title (48) + Artist (40) = 88 pts, with Duration (8) + Album (4)
/// as secondary signals, plus hard rejection gates when core title or artist does not match.
pub fn score_candidate(source: &SourceTrack, candidate: &AppleTrack) -> (f64, String) {
    let mut notes: Vec<String> = Vec::new();
    let mut hard_reject = false;

    let src_title_full = normalize_text(&source.name, false);
    let cand_title_full = normalize_text(&candidate.name, false);
    let src_title_base = {
        let s = normalize_text(&source.name, true);
        if s.is_empty() {
            src_title_full.clone()
        } else {
            s
        }
    };
    let cand_title_base = {
        let s = normalize_text(&candidate.name, true);
        if s.is_empty() {
            cand_title_full.clone()
        } else {
            s
        }
    };

    let mut base_title_sim = similarity(&src_title_base, &cand_title_base);
    if !src_title_base.is_empty() && !cand_title_base.is_empty() {
        let src_len = src_title_base.chars().count();
        let cand_len = cand_title_base.chars().count();
        let shorter = src_len.min(cand_len);
        let longer = src_len.max(cand_len);
        // Only grant containment floor when the shorter title covers >= 50% and has >= 2 chars.
        if shorter >= 2
            && (shorter as f64 / longer as f64) >= 0.50
            && (cand_title_base.contains(&src_title_base)
                || src_title_base.contains(&cand_title_base))
        {
            base_title_sim = base_title_sim.max(0.85);
        }
    }

    let title_sim = similarity(&src_title_full, &cand_title_full).max(base_title_sim);
    let mut score = title_sim * 48.0;

    // Hard-reject unrelated core titles (e.g. "像个孩子 (Live)" vs "大桥上 (LIVE)").
    if !src_title_base.is_empty() && !cand_title_base.is_empty() && base_title_sim < 0.45 {
        hard_reject = true;
        score -= 40.0;
        notes.push("歌名不匹配".to_string());
    }

    if src_title_full != cand_title_full
        && (src_title_full.contains("remix") || src_title_full.contains("edit"))
    {
        let full_sim = similarity(&src_title_full, &cand_title_full);
        if full_sim < 0.85 {
            score -= (1.0 - full_sim) * 25.0;
            notes.push("版本细分差异".to_string());
        }
    }

    // Artist matching (up to 40 pts) with strict hard-rejection when artists do not match
    let src_artists: Vec<String> = source
        .artists
        .iter()
        .flat_map(|a| split_artists(a))
        .map(|a| normalize_text(&a, false))
        .filter(|a| !a.is_empty())
        .collect();
    let cand_artists: Vec<String> = split_artists(&candidate.artist)
        .into_iter()
        .map(|a| normalize_text(&a, false))
        .filter(|a| !a.is_empty())
        .collect();
    let cand_artist_joined = normalize_text(&candidate.artist, false);

    if !src_artists.is_empty() && !cand_artist_joined.is_empty() {
        let mut matched_scores = Vec::with_capacity(src_artists.len());
        for sa in &src_artists {
            let mut best_a = cand_artists
                .iter()
                .map(|ca| artist_pair_similarity(sa, ca))
                .fold(0.0_f64, f64::max);
            best_a = best_a.max(artist_pair_similarity(sa, &cand_artist_joined));
            matched_scores.push(best_a);
        }
        let max_artist_sim = matched_scores.iter().copied().fold(0.0_f64, f64::max);
        let mut artist_sim = max_artist_sim;
        if matched_scores.len() > 1 {
            let avg_sim: f64 = matched_scores.iter().sum::<f64>() / matched_scores.len() as f64;
            artist_sim = max_artist_sim * 0.70 + avg_sim * 0.30;
        }
        score += artist_sim * 40.0;
        if max_artist_sim < 0.55 {
            hard_reject = true;
            score -= 40.0;
            notes.push("歌手不匹配".to_string());
        }
    }

    // Duration matching (up to 8 pts — secondary signal only)
    if source.duration_ms > 0 && candidate.duration_ms > 0 {
        let diff_sec = (source.duration_ms - candidate.duration_ms).abs() as f64 / 1000.0;
        if diff_sec <= 2.5 {
            score += 8.0;
        } else if diff_sec <= 6.0 {
            score += 5.0;
        } else if diff_sec <= 12.0 {
            score += 2.0;
        } else if diff_sec <= 25.0 {
            score -= 5.0;
            notes.push(format!("时长差{diff_sec:.0}s"));
        } else {
            score -= 15.0;
            notes.push(format!("时长差{diff_sec:.0}s"));
        }
    }

    // Album matching (up to 4 pts — secondary signal only)
    let src_album = normalize_text(&source.album, true);
    let cand_album = normalize_text(&candidate.album, true);
    if !src_album.is_empty() && !cand_album.is_empty() {
        score += similarity(&src_album, &cand_album) * 4.0;
    }

    // Version keyword protection
    let src_tags = extract_version_tags(&format!("{} {}", source.name, source.album));
    let cand_tags = extract_version_tags(&format!("{} {}", candidate.name, candidate.album));
    let extra_tags: Vec<&str> = cand_tags.difference(&src_tags).copied().collect();
    let missing_tags: Vec<&str> = src_tags.difference(&cand_tags).copied().collect();

    if !extra_tags.is_empty() {
        let penalty = if extra_tags
            .iter()
            .any(|t| STRICT_VERSION_KEYWORDS.contains(t))
        {
            35.0
        } else {
            22.0
        };
        score -= penalty;
        notes.push(format!("多出版本词:{}", extra_tags.join(",")));
    }
    if !missing_tags.is_empty() {
        score -= 10.0;
        notes.push(format!("缺少版本词:{}", missing_tags.join(",")));
    }

    // Hard rejection cap: completely mismatched title or artist can never pass match threshold
    if hard_reject {
        score = score.min(25.0);
    }

    let clamped = score.clamp(0.0, 100.0);
    let rounded = (clamped * 100.0).round() / 100.0;
    (rounded, notes.join(" "))
}

/// Build deduplicated search queries for a NetEase source track.
pub fn build_search_queries(source: &SourceTrack) -> Vec<String> {
    let stripped = bracket_re().replace_all(&source.name, " ");
    let clean_title = if stripped.trim().is_empty() {
        source.name.trim().to_string()
    } else {
        stripped.trim().to_string()
    };

    let mut queries = Vec::new();
    if let Some(primary) = source.artists.first() {
        queries.push(format!("{clean_title} {primary}").trim().to_string());
        if source.name.trim() != clean_title {
            queries.push(format!("{} {primary}", source.name.trim()).trim().to_string());
        }
    }
    queries.push(clean_title);

    let mut seen = HashSet::new();
    queries
        .into_iter()
        .filter(|q| !q.is_empty() && seen.insert(q.clone()))
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedMatch {
    #[serde(default = "default_cache_version")]
    v: i64,
    song_id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    artist: String,
    #[serde(default)]
    album: String,
    #[serde(default)]
    duration_ms: i64,
    #[serde(default)]
    url: String,
    #[serde(default)]
    score: f64,
}

fn default_cache_version() -> i64 {
    1
}

/// Cross-platform song matcher with persistent disk cache and per-run query cache.
pub struct SongMatcher {
    apple_client: AppleMusicClient,
    storefront: String,
    min_score: f64,
    cache_file: Option<PathBuf>,
    cache: HashMap<String, CachedMatch>,
    query_cache: HashMap<String, Vec<AppleTrack>>,
    log: LogBuffer,
}

impl SongMatcher {
    pub fn new(
        apple_client: AppleMusicClient,
        storefront: impl Into<String>,
        min_score: f64,
        cache_file: Option<PathBuf>,
        log: LogBuffer,
    ) -> Self {
        let cache = Self::load_cache(cache_file.as_deref());
        Self {
            apple_client,
            storefront: storefront.into().trim().to_ascii_lowercase(),
            min_score,
            cache_file,
            cache,
            query_cache: HashMap::new(),
            log,
        }
    }

    fn cache_key(&self, source: &SourceTrack) -> String {
        format!("{}:{}", self.storefront, source.track_id)
    }

    fn load_cache(path: Option<&std::path::Path>) -> HashMap<String, CachedMatch> {
        let Some(p) = path else {
            return HashMap::new();
        };
        if !p.exists() {
            return HashMap::new();
        }
        let Ok(raw) = fs::read_to_string(p) else {
            return HashMap::new();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save_cache(&self) {
        let Some(path) = &self.cache_file else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        match serde_json::to_string_pretty(&self.cache) {
            Ok(text) => {
                if let Err(e) = fs::write(path, text) {
                    self.log.warn(format!("保存匹配缓存失败: {e}"));
                }
            }
            Err(e) => {
                self.log.warn(format!("序列化匹配缓存失败: {e}"));
            }
        }
    }

    pub async fn match_one(&mut self, source: &SourceTrack) -> Result<MatchResult> {
        let key = self.cache_key(source);
        if let Some(cached) = self.cache.get(&key) {
            if !cached.song_id.is_empty()
                && cached.v >= MATCHER_VERSION
                && cached.score >= self.min_score
            {
                return Ok(MatchResult {
                    source: source.clone(),
                    matched: Some(AppleTrack {
                        song_id: cached.song_id.clone(),
                        name: cached.name.clone(),
                        artist: cached.artist.clone(),
                        album: cached.album.clone(),
                        duration_ms: cached.duration_ms,
                        url: cached.url.clone(),
                    }),
                    score: cached.score,
                    from_cache: true,
                    note: "缓存命中".to_string(),
                });
            }
        }

        let mut best_track: Option<AppleTrack> = None;
        let mut best_score = -1.0_f64;
        let mut best_note = String::new();
        let mut seen_ids = HashSet::new();
        let mut search_failed = false;

        for query in build_search_queries(source) {
            let candidates = if let Some(cached) = self.query_cache.get(&query) {
                cached.clone()
            } else {
                match self.apple_client.search_songs(&query, 10).await {
                    Ok(list) => {
                        self.query_cache.insert(query.clone(), list.clone());
                        list
                    }
                    Err(err @ AppError::AppleAuth(_)) => return Err(err),
                    Err(err) => {
                        self.log.warn(format!(
                            "搜索「{query}」失败，中止该曲目后续重试查询: {err}"
                        ));
                        search_failed = true;
                        break;
                    }
                }
            };

            for cand in candidates {
                if !seen_ids.insert(cand.song_id.clone()) {
                    continue;
                }
                let (sc, note) = score_candidate(source, &cand);
                if sc > best_score {
                    best_score = sc;
                    best_track = Some(cand);
                    best_note = note;
                }
            }

            if best_score >= (self.min_score + 5.0).max(62.0) {
                break;
            }
        }

        if let Some(best) = best_track {
            if best_score >= self.min_score {
                self.cache.insert(
                    key,
                    CachedMatch {
                        v: MATCHER_VERSION,
                        song_id: best.song_id.clone(),
                        name: best.name.clone(),
                        artist: best.artist.clone(),
                        album: best.album.clone(),
                        duration_ms: best.duration_ms,
                        url: best.url.clone(),
                        score: best_score,
                    },
                );
                return Ok(MatchResult {
                    source: source.clone(),
                    matched: Some(best),
                    score: best_score,
                    from_cache: false,
                    note: best_note,
                });
            }
            return Ok(MatchResult {
                source: source.clone(),
                matched: None,
                score: best_score.max(0.0),
                from_cache: false,
                note: format!(
                    "最高候选「{} - {}」得分 {best_score:.1} < {}",
                    best.name, best.artist, self.min_score
                ),
            });
        }

        let miss_note = if search_failed {
            "搜索请求失败（可能触发限流或网络波动）".to_string()
        } else {
            "Apple Music 无搜索结果".to_string()
        };
        Ok(MatchResult {
            source: source.clone(),
            matched: None,
            score: 0.0,
            from_cache: false,
            note: miss_note,
        })
    }

    pub async fn match_all(&mut self, sources: &[SourceTrack]) -> Result<Vec<MatchResult>> {
        self.match_all_with_progress(sources, |_, _, _| {}).await
    }

    pub async fn match_all_with_progress<F>(
        &mut self,
        sources: &[SourceTrack],
        mut on_progress: F,
    ) -> Result<Vec<MatchResult>>
    where
        F: FnMut(usize, usize, &MatchResult),
    {
        let total = sources.len();
        let mut results = Vec::with_capacity(total);
        for (i, source) in sources.iter().enumerate() {
            let idx = i + 1;
            let res = self.match_one(source).await?;
            if let Some(ref matched) = res.matched {
                let tag = if res.from_cache {
                    "缓存".to_string()
                } else {
                    format!("{:.1}", res.score)
                };
                let extra = if !res.note.is_empty() && !res.from_cache {
                    format!(" [{}]", res.note)
                } else {
                    String::new()
                };
                self.log.info(format!(
                    "[{idx:02}/{total:02}] ✓ ({tag}) {} - {}  ==>  {} - {}{extra}",
                    source.name,
                    source.artist_display(),
                    matched.name,
                    matched.artist
                ));
            } else {
                self.log.warn(format!(
                    "[{idx:02}/{total:02}] ✗ 未匹配: {} - {} ({})",
                    source.name,
                    source.artist_display(),
                    res.note
                ));
            }
            on_progress(idx, total, &res);
            results.push(res);
            if idx % 10 == 0 {
                self.save_cache();
            }
        }
        self.save_cache();
        Ok(results)
    }
}
