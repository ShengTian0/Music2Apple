"""通用数据结构。"""

from __future__ import annotations

from dataclasses import dataclass


@dataclass(frozen=True)
class SourceTrack:
    track_id: str
    name: str
    artists: tuple[str, ...]
    album: str
    duration_ms: int
    reason: str = ""

    @property
    def artist_display(self) -> str:
        return " / ".join(self.artists) if self.artists else "未知歌手"


@dataclass(frozen=True)
class AppleTrack:
    song_id: str
    name: str
    artist: str
    album: str
    duration_ms: int
    url: str = ""


@dataclass(frozen=True)
class MatchResult:
    source: SourceTrack
    matched: AppleTrack | None
    score: float
    from_cache: bool = False
    note: str = ""
