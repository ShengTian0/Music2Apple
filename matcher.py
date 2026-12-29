"""跨平台歌曲匹配与评分模块。"""

from __future__ import annotations

import json
import logging
import re
import unicodedata
from difflib import SequenceMatcher
from pathlib import Path

from apple_music import AppleMusicAuthError, AppleMusicClient, AppleMusicError
from models import AppleTrack, MatchResult, SourceTrack

logger = logging.getLogger(__name__)

# 匹配规则版本号：升级打分逻辑后自动忽略旧的误配缓存
MATCHER_VERSION = 3

# 版本关键词：源歌没有但候选歌有时严重扣分，防止误匹配伴奏/Live/翻唱/Remix
VERSION_KEYWORDS = (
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
)

BRACKET_RE = re.compile(r"[\(\[（【《<].*?[\)\]）】》>]")
PUNCT_RE = re.compile(r"[^\w\u4e00-\u9fff\u3040-\u30ff\uac00-\ud7af]+")
ARTIST_SPLIT_RE = re.compile(r"\s*(?:/|&|,|，|、|feat\.?|ft\.?|×|x)\s*", re.IGNORECASE)


def normalize_text(text: str, strip_brackets: bool = False) -> str:
    value = unicodedata.normalize("NFKC", text).lower()
    if strip_brackets:
        value = BRACKET_RE.sub(" ", value)
    value = PUNCT_RE.sub(" ", value)
    return re.sub(r"\s+", " ", value).strip()


def split_artists(text: str) -> list[str]:
    normalized = unicodedata.normalize("NFKC", text)
    parts = [p.strip().lower() for p in ARTIST_SPLIT_RE.split(normalized) if p.strip()]
    return parts or [normalized.strip().lower()]


def _extract_version_tags(text: str) -> set[str]:
    lowered = unicodedata.normalize("NFKC", text).lower()
    tags: set[str] = set()
    for kw in VERSION_KEYWORDS:
        if kw.isascii():
            if re.search(rf"\b{re.escape(kw)}\b", lowered):
                tags.add(kw)
        else:
            if kw in lowered:
                tags.add(kw)
    return tags


def _similarity(a: str, b: str) -> float:
    if not a or not b:
        return 0.0
    if a == b:
        return 1.0
    return SequenceMatcher(None, a, b).ratio()


def score_candidate(source: SourceTrack, candidate: AppleTrack) -> tuple[float, str]:
    """给候选歌曲打分（0~100），并返回扣分/加分说明。"""
    notes: list[str] = []

    src_title_full = normalize_text(source.name, strip_brackets=False)
    cand_title_full = normalize_text(candidate.name, strip_brackets=False)
    src_title_base = normalize_text(source.name, strip_brackets=True) or src_title_full
    cand_title_base = normalize_text(candidate.name, strip_brackets=True) or cand_title_full

    base_title_sim = _similarity(src_title_base, cand_title_base)
    if src_title_base and cand_title_base:
        shorter = min(len(src_title_base), len(cand_title_base))
        longer = max(len(src_title_base), len(cand_title_base))
        # 只有较短标题至少 2 个字符且覆盖较长标题 50% 以上才给包含保底分，避免「你」误配「爱你的方式」
        if (
            shorter >= 2
            and (shorter / longer) >= 0.50
            and (src_title_base in cand_title_base or cand_title_base in src_title_base)
        ):
            base_title_sim = max(base_title_sim, 0.85)
    title_sim = max(
        _similarity(src_title_full, cand_title_full),
        base_title_sim,
    )
    score = title_sim * 50.0

    # 核心歌名完全不同时重罚，防止同歌手+同(Live)后缀+相近时长造成误配（如「像个孩子 (Live)」误配「大桥上 (LIVE)」）
    if src_title_base and cand_title_base and base_title_sim < 0.30:
        score -= 35.0
        notes.append("歌名不匹配")

    # 若源歌名含 remix/edit 等版本限定且完整歌名不同，略扣分以区分不同 Remix 版本
    if src_title_full != cand_title_full and (
        "remix" in src_title_full or "edit" in src_title_full
    ):
        full_sim = _similarity(src_title_full, cand_title_full)
        if full_sim < 0.85:
            score -= (1.0 - full_sim) * 25.0
            notes.append("版本细分差异")

    # 歌手匹配（满分 30）
    src_artists = [normalize_text(a) for a in source.artists if normalize_text(a)]
    cand_artists = [normalize_text(a) for a in split_artists(candidate.artist) if normalize_text(a)]
    cand_artist_joined = normalize_text(candidate.artist)

    if src_artists and cand_artist_joined:
        matched_scores: list[float] = []
        for sa in src_artists:
            best_a = max((_similarity(sa, ca) for ca in cand_artists), default=0.0)
            if sa in cand_artist_joined or cand_artist_joined in sa:
                best_a = max(best_a, 0.92)
            matched_scores.append(best_a)
        artist_sim = max(matched_scores)
        if len(matched_scores) > 1:
            avg_sim = sum(matched_scores) / len(matched_scores)
            artist_sim = artist_sim * 0.65 + avg_sim * 0.35
        score += artist_sim * 30.0
        # 歌手完全不匹配时重罚，防止同名同长度歌曲误配（如不同歌手翻唱/同名曲）
        if artist_sim < 0.35:
            score -= 30.0
            notes.append("歌手不匹配")
    else:
        artist_sim = 0.0

    # 时长匹配（满分 15，误差越大越扣分）
    if source.duration_ms > 0 and candidate.duration_ms > 0:
        diff_sec = abs(source.duration_ms - candidate.duration_ms) / 1000.0
        if diff_sec <= 2.5:
            score += 15.0
        elif diff_sec <= 6.0:
            score += 10.0
        elif diff_sec <= 12.0:
            score += 4.0
        elif diff_sec <= 25.0:
            score -= 5.0
            notes.append(f"时长差{diff_sec:.0f}s")
        else:
            score -= 18.0
            notes.append(f"时长差{diff_sec:.0f}s")

    # 专辑匹配（满分 5）
    src_album = normalize_text(source.album, strip_brackets=True)
    cand_album = normalize_text(candidate.album, strip_brackets=True)
    if src_album and cand_album:
        score += _similarity(src_album, cand_album) * 5.0

    # 版本保护：候选曲多出敏感版本词则重罚
    src_tags = _extract_version_tags(f"{source.name} {source.album}")
    cand_tags = _extract_version_tags(f"{candidate.name} {candidate.album}")
    extra_tags = cand_tags - src_tags
    missing_tags = src_tags - cand_tags
    if extra_tags:
        penalty = 35.0 if any(t in ("instrumental", "karaoke", "backing track", "off vocal", "伴奏", "消音", "卡拉ok", "inst") for t in extra_tags) else 22.0
        score -= penalty
        notes.append(f"多出版本词:{','.join(sorted(extra_tags))}")
    if missing_tags:
        score -= 10.0
        notes.append(f"缺少版本词:{','.join(sorted(missing_tags))}")

    final_score = max(0.0, min(100.0, score))
    return round(final_score, 2), " ".join(notes)


def build_search_queries(source: SourceTrack) -> list[str]:
    clean_title = BRACKET_RE.sub(" ", source.name).strip() or source.name.strip()
    queries: list[str] = []
    if source.artists:
        primary = source.artists[0]
        queries.append(f"{clean_title} {primary}".strip())
        if source.name.strip() != clean_title:
            queries.append(f"{source.name.strip()} {primary}".strip())
    queries.append(clean_title)
    return list(dict.fromkeys(q for q in queries if q))


class SongMatcher:
    def __init__(
        self,
        apple_client: AppleMusicClient,
        storefront: str,
        min_score: float = 55.0,
        cache_file: Path | None = None,
    ) -> None:
        self.apple_client = apple_client
        self.storefront = storefront.lower()
        self.min_score = min_score
        self.cache_file = cache_file
        self._cache: dict[str, dict] = self._load_cache()
        self._query_cache: dict[str, list[AppleTrack]] = {}

    def _cache_key(self, source: SourceTrack) -> str:
        return f"{self.storefront}:{source.track_id}"

    def _load_cache(self) -> dict[str, dict]:
        if not self.cache_file or not self.cache_file.exists():
            return {}
        try:
            data = json.loads(self.cache_file.read_text(encoding="utf-8"))
            if isinstance(data, dict):
                return data
        except Exception as exc:  # noqa: BLE001
            logger.debug("加载匹配缓存失败，将重建: %s", exc)
        return {}

    def save_cache(self) -> None:
        if not self.cache_file:
            return
        try:
            self.cache_file.write_text(
                json.dumps(self._cache, ensure_ascii=False, indent=2),
                encoding="utf-8",
            )
        except Exception as exc:  # noqa: BLE001
            logger.warning("保存匹配缓存失败: %s", exc)

    def match_one(self, source: SourceTrack) -> MatchResult:
        key = self._cache_key(source)
        cached = self._cache.get(key)
        if (
            isinstance(cached, dict)
            and cached.get("song_id")
            and int(cached.get("v") or 1) >= MATCHER_VERSION
        ):
            score = float(cached.get("score") or 0.0)
            if score >= self.min_score:
                return MatchResult(
                    source=source,
                    matched=AppleTrack(
                        song_id=str(cached["song_id"]),
                        name=str(cached.get("name") or ""),
                        artist=str(cached.get("artist") or ""),
                        album=str(cached.get("album") or ""),
                        duration_ms=int(cached.get("duration_ms") or 0),
                        url=str(cached.get("url") or ""),
                    ),
                    score=score,
                    from_cache=True,
                    note="缓存命中",
                )

        best_track: AppleTrack | None = None
        best_score = -1.0
        best_note = ""
        seen_ids: set[str] = set()

        search_failed = False
        for query in build_search_queries(source):
            if query in self._query_cache:
                candidates = self._query_cache[query]
            else:
                try:
                    candidates = self.apple_client.search_songs(query, limit=10)
                    self._query_cache[query] = candidates
                except AppleMusicAuthError:
                    raise
                except AppleMusicError as exc:
                    logger.warning("搜索「%s」失败，中止该曲目后续重试查询: %s", query, exc)
                    search_failed = True
                    break
            for cand in candidates:
                if cand.song_id in seen_ids:
                    continue
                seen_ids.add(cand.song_id)
                sc, note = score_candidate(source, cand)
                if sc > best_score:
                    best_score = sc
                    best_track = cand
                    best_note = note
            # 只要已经找到足够可靠的候选（如歌名+歌手已对上，仅时长差/Live 差异）就不再发额外搜索，显著降低 429 限流
            if best_score >= max(self.min_score + 5.0, 62.0):
                break

        if best_track and best_score >= self.min_score:
            self._cache[key] = {
                "v": MATCHER_VERSION,
                "song_id": best_track.song_id,
                "name": best_track.name,
                "artist": best_track.artist,
                "album": best_track.album,
                "duration_ms": best_track.duration_ms,
                "url": best_track.url,
                "score": best_score,
            }
            return MatchResult(
                source=source,
                matched=best_track,
                score=best_score,
                from_cache=False,
                note=best_note,
            )

        miss_note = (
            f"最高候选「{best_track.name} - {best_track.artist}」得分 {best_score:.1f} < {self.min_score}"
            if best_track
            else ("搜索请求失败（可能触发限流或网络波动）" if search_failed else "Apple Music 无搜索结果")
        )
        return MatchResult(
            source=source,
            matched=None,
            score=max(0.0, best_score),
            from_cache=False,
            note=miss_note,
        )

    def match_all(self, sources: list[SourceTrack]) -> list[MatchResult]:
        results: list[MatchResult] = []
        for idx, source in enumerate(sources, 1):
            res = self.match_one(source)
            results.append(res)
            if res.matched:
                tag = "缓存" if res.from_cache else f"{res.score:.1f}"
                extra = f" [{res.note}]" if res.note and not res.from_cache else ""
                logger.info(
                    "[%02d/%02d] ✓ (%s) %s - %s  ==>  %s - %s%s",
                    idx,
                    len(sources),
                    tag,
                    source.name,
                    source.artist_display,
                    res.matched.name,
                    res.matched.artist,
                    extra,
                )
            else:
                logger.warning(
                    "[%02d/%02d] ✗ 未匹配: %s - %s (%s)",
                    idx,
                    len(sources),
                    source.name,
                    source.artist_display,
                    res.note,
                )
            if idx % 10 == 0:
                self.save_cache()
        self.save_cache()
        return results
