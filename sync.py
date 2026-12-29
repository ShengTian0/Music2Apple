"""网易云每日推荐 -> Apple Music 固定歌单自动同步主程序。"""

from __future__ import annotations

import argparse
import hashlib
import json
import logging
import sys
from datetime import datetime
from pathlib import Path
from typing import Any

from apple_music import AppleMusicAuthError, AppleMusicClient, AppleMusicError
from config import Config, load_config
from matcher import SongMatcher
from netease import (
    NetEaseAPIError,
    NetEaseAuthError,
    check_login_status,
    fetch_daily_recommend_songs,
    fetch_playlist_detail,
    fetch_user_playlists,
)

logger = logging.getLogger("netease2apple")


def setup_logging(verbose: bool = False) -> None:
    level = logging.DEBUG if verbose else logging.INFO
    logging.basicConfig(
        level=level,
        format="%(asctime)s [%(levelname)s] %(message)s",
        datefmt="%Y-%m-%d %H:%M:%S",
    )


def load_state(state_file: Path) -> dict[str, Any]:
    if not state_file.exists():
        return {}
    try:
        data = json.loads(state_file.read_text(encoding="utf-8"))
        return data if isinstance(data, dict) else {}
    except Exception as exc:  # noqa: BLE001
        logger.warning("读取状态文件失败，将忽略: %s", exc)
        return {}


def save_state(state_file: Path, state: dict[str, Any]) -> None:
    state_file.write_text(
        json.dumps(state, ensure_ascii=False, indent=2),
        encoding="utf-8",
    )


def compute_fingerprint(song_ids: list[str]) -> str:
    return hashlib.sha256(",".join(song_ids).encode("utf-8")).hexdigest()[:16]


def dedupe_keep_order(song_ids: list[str]) -> list[str]:
    return list(dict.fromkeys(song_ids))


def run_check_report(config: Config) -> dict[str, Any]:
    """校验网易云与 Apple Music 凭证，返回结构化结果。"""
    logger.info("开始检查网易云与 Apple Music 凭证...")
    report: dict[str, Any] = {
        "ok": True,
        "netease": {"ok": False, "message": "", "nickname": "", "user_id": ""},
        "apple": {"ok": False, "message": "", "playlist_count": 0, "matching_playlists": []},
    }

    try:
        profile = check_login_status(config.ncm_cookie)
        nickname = str(profile.get("nickname") or "未知")
        user_id = str(profile.get("userId") or "未知")
        logger.info("网易云登录正常: %s (uid=%s)", nickname, user_id)
        report["netease"] = {
            "ok": True,
            "message": f"登录正常：{nickname} (uid={user_id})",
            "nickname": nickname,
            "user_id": user_id,
        }
    except Exception as exc:  # noqa: BLE001
        logger.error("网易云检查失败: %s", exc)
        report["netease"]["message"] = str(exc)
        report["ok"] = False

    apple = AppleMusicClient(
        media_user_token=config.apple_media_user_token,
        storefront=config.apple_storefront,
        developer_token=config.apple_developer_token,
        dev_token_cache_file=config.dev_token_cache_file,
        request_delay=config.request_delay,
    )
    try:
        count = apple.check_user_token()
        logger.info(
            "Apple Music 凭证正常 (storefront=%s, 当前资料库歌单数=%d)",
            config.apple_storefront,
            count,
        )
        matched_playlists = apple.find_playlists_by_name(config.apple_playlist_name)
        ids = [str(p.get("id")) for p in matched_playlists if p.get("id")]
        if ids:
            logger.info(
                "检测到已存在同名歌单「%s」: %s",
                config.apple_playlist_name,
                ", ".join(ids),
            )
        report["apple"] = {
            "ok": True,
            "message": f"凭证正常（{config.apple_storefront} 区，共 {count} 个歌单）",
            "playlist_count": count,
            "matching_playlists": ids,
        }
    except Exception as exc:  # noqa: BLE001
        logger.error("Apple Music 检查失败: %s", exc)
        report["apple"]["message"] = str(exc)
        report["ok"] = False

    return report


def run_check(config: Config) -> int:
    report = run_check_report(config)
    return 0 if report["ok"] else 1


def _serialize_match_results(results: list[Any]) -> list[dict[str, Any]]:
    items: list[dict[str, Any]] = []
    for idx, res in enumerate(results, 1):
        items.append(
            {
                "index": idx,
                "source_name": res.source.name,
                "source_artist": res.source.artist_display,
                "source_album": res.source.album,
                "matched": res.matched is not None,
                "apple_name": res.matched.name if res.matched else "",
                "apple_artist": res.matched.artist if res.matched else "",
                "apple_url": res.matched.url if res.matched else "",
                "score": res.score,
                "from_cache": res.from_cache,
                "note": res.note,
            }
        )
    return items


def run_sync_report(
    config: Config, dry_run: bool = False, force: bool = False
) -> dict[str, Any]:
    today_str = datetime.now().strftime("%Y-%m-%d")
    logger.info(
        "开始同步网易云每日推荐 -> Apple Music「%s」(storefront=%s, dry_run=%s)",
        config.apple_playlist_name,
        config.apple_storefront,
        dry_run,
    )

    source_tracks = fetch_daily_recommend_songs(config.ncm_cookie)
    logger.info("已抓取网易云每日推荐共 %d 首。", len(source_tracks))

    state = load_state(config.state_file)
    source_fingerprint = compute_fingerprint([t.track_id for t in source_tracks])
    if (
        not dry_run
        and not force
        and state.get("playlist_name") == config.apple_playlist_name
        and state.get("source_fingerprint") == source_fingerprint
        and state.get("date") == today_str
    ):
        logger.info("今日日推列表与上次同步完全一致，跳过更新（可用 --force 强制重建）。")
        return {
            "skipped": True,
            "dry_run": dry_run,
            "date": today_str,
            "playlist_id": state.get("playlist_id", ""),
            "source_count": len(source_tracks),
            "matched_count": state.get("matched_count", 0),
            "missed_count": state.get("missed_count", 0),
            "deleted_count": 0,
            "results": [],
        }

    apple = AppleMusicClient(
        media_user_token=config.apple_media_user_token,
        storefront=config.apple_storefront,
        developer_token=config.apple_developer_token,
        dev_token_cache_file=config.dev_token_cache_file,
        request_delay=config.request_delay,
    )
    matcher = SongMatcher(
        apple_client=apple,
        storefront=config.apple_storefront,
        min_score=config.min_match_score,
        cache_file=config.match_cache_file,
    )

    results = matcher.match_all(source_tracks)
    matched_ids = dedupe_keep_order(
        [r.matched.song_id for r in results if r.matched is not None]
    )
    missed = [r for r in results if r.matched is None]
    serialized_results = _serialize_match_results(results)

    logger.info(
        "匹配汇总：共 %d 首，成功匹配 %d 首（去重后 %d 首），未匹配 %d 首。",
        len(source_tracks),
        len(results) - len(missed),
        len(matched_ids),
        len(missed),
    )

    if not matched_ids:
        raise AppleMusicError("没有任何歌曲成功匹配到 Apple Music，已中止替换以保护旧歌单。")

    if dry_run:
        logger.info("dry-run 模式：不执行 Apple Music 歌单创建/删除操作。")
        return {
            "skipped": False,
            "dry_run": True,
            "date": today_str,
            "playlist_id": state.get("playlist_id", ""),
            "source_count": len(source_tracks),
            "matched_count": len(matched_ids),
            "missed_count": len(missed),
            "deleted_count": 0,
            "results": serialized_results,
        }

    # 先创建新歌单并写入当天全部歌曲，确认成功后才删除旧歌单，避免接口异常导致歌单丢失
    base_desc = config.apple_playlist_description.format(date=today_str).strip()
    stats_suffix = f"导入成功 {len(matched_ids)} 首，失败 {len(missed)} 首"
    description = f"{base_desc} | {stats_suffix}" if base_desc else stats_suffix
    old_same_name_ids = {
        str(pl.get("id"))
        for pl in apple.find_playlists_by_name(config.apple_playlist_name)
        if pl.get("id")
    }
    previous_id = str(state.get("playlist_id") or "").strip()
    if previous_id:
        old_same_name_ids.add(previous_id)

    new_playlist_id = apple.create_playlist_with_tracks(
        name=config.apple_playlist_name,
        song_ids=matched_ids,
        description=description,
    )

    # 清理所有旧歌单（排除刚创建的新歌单），确保第二天没有任何上一天的歌残留
    old_same_name_ids.discard(new_playlist_id)
    deleted_count = 0
    for old_id in sorted(old_same_name_ids):
        try:
            if apple.delete_playlist(old_id):
                deleted_count += 1
        except Exception as exc:  # noqa: BLE001
            logger.error("删除旧歌单 %s 失败（新歌单已创建，请检查是否存在同名重复）: %s", old_id, exc)

    save_state(
        config.state_file,
        {
            "date": today_str,
            "playlist_name": config.apple_playlist_name,
            "playlist_id": new_playlist_id,
            "source_fingerprint": source_fingerprint,
            "source_count": len(source_tracks),
            "matched_count": len(matched_ids),
            "missed_count": len(missed),
            "updated_at": datetime.now().isoformat(timespec="seconds"),
        },
    )
    logger.info(
        "同步完成！新歌单 ID=%s（%d 首），已清理旧歌单 %d 个。",
        new_playlist_id,
        len(matched_ids),
        deleted_count,
    )
    return {
        "skipped": False,
        "dry_run": False,
        "date": today_str,
        "playlist_id": new_playlist_id,
        "source_count": len(source_tracks),
        "matched_count": len(matched_ids),
        "missed_count": len(missed),
        "deleted_count": deleted_count,
        "results": serialized_results,
    }


def run_sync(config: Config, dry_run: bool = False, force: bool = False) -> int:
    run_sync_report(config, dry_run=dry_run, force=force)
    return 0


def run_import_playlist_report(
    config: Config,
    playlist_ref: str,
    *,
    target_name: str = "",
    dry_run: bool = False,
    replace_existing: bool = False,
) -> dict[str, Any]:
    """将指定网易云歌单（分享链接或 ID）导入 Apple Music 作为新播放列表。"""
    today_str = datetime.now().strftime("%Y-%m-%d")
    detail = fetch_playlist_detail(playlist_ref, raw_cookie=config.ncm_cookie)
    final_name = target_name.strip() or detail.name
    logger.info(
        "开始导入网易云歌单「%s」(id=%s, 共 %d 首) -> Apple Music「%s」(dry_run=%s, replace=%s)",
        detail.name,
        detail.playlist_id,
        len(detail.tracks),
        final_name,
        dry_run,
        replace_existing,
    )

    apple = AppleMusicClient(
        media_user_token=config.apple_media_user_token,
        storefront=config.apple_storefront,
        developer_token=config.apple_developer_token,
        dev_token_cache_file=config.dev_token_cache_file,
        request_delay=config.request_delay,
    )
    matcher = SongMatcher(
        apple_client=apple,
        storefront=config.apple_storefront,
        min_score=config.min_match_score,
        cache_file=config.match_cache_file,
    )

    results = matcher.match_all(detail.tracks)
    matched_ids = dedupe_keep_order(
        [r.matched.song_id for r in results if r.matched is not None]
    )
    missed = [r for r in results if r.matched is None]
    serialized_results = _serialize_match_results(results)

    logger.info(
        "歌单「%s」匹配汇总：共 %d 首，成功匹配 %d 首（去重后 %d 首），未匹配 %d 首。",
        detail.name,
        len(detail.tracks),
        len(results) - len(missed),
        len(matched_ids),
        len(missed),
    )

    if not matched_ids:
        raise AppleMusicError("没有任何歌曲成功匹配到 Apple Music，已取消创建播放列表。")

    if dry_run:
        logger.info("dry-run 模式：不创建 Apple Music 播放列表。")
        return {
            "skipped": False,
            "dry_run": True,
            "date": today_str,
            "playlist_name": final_name,
            "playlist_id": "",
            "source_playlist_id": detail.playlist_id,
            "source_playlist_name": detail.name,
            "source_count": len(detail.tracks),
            "matched_count": len(matched_ids),
            "missed_count": len(missed),
            "deleted_count": 0,
            "results": serialized_results,
        }

    old_same_name_ids: set[str] = set()
    if replace_existing:
        old_same_name_ids = {
            str(pl.get("id"))
            for pl in apple.find_playlists_by_name(final_name)
            if pl.get("id")
        }

    stats_suffix = f"导入成功 {len(matched_ids)} 首，失败 {len(missed)} 首"
    description = (
        f"从网易云歌单「{detail.name}」导入（ID: {detail.playlist_id}，导入日期：{today_str}）"
        f" | {stats_suffix}"
    )
    new_playlist_id = apple.create_playlist_with_tracks(
        name=final_name,
        song_ids=matched_ids,
        description=description,
    )

    deleted_count = 0
    if replace_existing:
        old_same_name_ids.discard(new_playlist_id)
        for old_id in sorted(old_same_name_ids):
            try:
                if apple.delete_playlist(old_id):
                    deleted_count += 1
            except Exception as exc:  # noqa: BLE001
                logger.error("删除旧同名歌单 %s 失败: %s", old_id, exc)

    logger.info(
        "导入完成！已新增 Apple Music 播放列表「%s」(id=%s, %d 首)%s",
        final_name,
        new_playlist_id,
        len(matched_ids),
        f"，已替换旧歌单 {deleted_count} 个。" if replace_existing else "。",
    )
    return {
        "skipped": False,
        "dry_run": False,
        "date": today_str,
        "playlist_name": final_name,
        "playlist_id": new_playlist_id,
        "source_playlist_id": detail.playlist_id,
        "source_playlist_name": detail.name,
        "source_count": len(detail.tracks),
        "matched_count": len(matched_ids),
        "missed_count": len(missed),
        "deleted_count": deleted_count,
        "results": serialized_results,
    }


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="将网易云音乐每日推荐或指定歌单同步/导入到 Apple Music"
    )
    parser.add_argument(
        "--check",
        action="store_true",
        help="仅检查网易云 Cookie 和 Apple Music media-user-token 是否有效",
    )
    parser.add_argument(
        "--list-playlists",
        action="store_true",
        help="列出网易云账号中已创建与已收藏的歌单",
    )
    parser.add_argument(
        "--playlist",
        default="",
        help="导入指定网易云歌单（支持分享链接、163cn.tv 短链、分享文本或数字 ID）",
    )
    parser.add_argument(
        "--playlist-name",
        default="",
        help="导入时自定义 Apple Music 新播放列表名称（默认沿用网易云歌单名）",
    )
    parser.add_argument(
        "--replace-existing",
        action="store_true",
        help="导入歌单时若 Apple Music 已存在同名歌单则替换旧歌单（默认新建）",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="只抓取歌曲并测试 Apple Music 曲目匹配，不修改资料库歌单",
    )
    parser.add_argument(
        "--force",
        action="store_true",
        help="即使当天日推指纹未变化也强制重建歌单",
    )
    parser.add_argument(
        "--env",
        type=Path,
        default=None,
        help="指定 .env 配置文件路径（默认读取项目根目录 .env）",
    )
    parser.add_argument(
        "-v",
        "--verbose",
        action="store_true",
        help="输出调试日志",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    setup_logging(verbose=args.verbose)
    config = load_config(args.env)

    try:
        if args.check:
            return run_check(config)
        if args.list_playlists:
            playlists = fetch_user_playlists(config.ncm_cookie)
            for idx, pl in enumerate(playlists, 1):
                tag = "收藏" if pl.subscribed else "创建"
                print(f"{idx:02d}. [{tag}] {pl.name} ({pl.track_count} 首) - id={pl.playlist_id}")
            return 0
        if args.playlist:
            run_import_playlist_report(
                config,
                args.playlist,
                target_name=args.playlist_name,
                dry_run=args.dry_run,
                replace_existing=args.replace_existing,
            )
            return 0
        return run_sync(config, dry_run=args.dry_run, force=args.force)
    except (NetEaseAuthError, AppleMusicAuthError) as exc:
        logger.error("凭证错误: %s", exc)
        return 2
    except (NetEaseAPIError, AppleMusicError) as exc:
        logger.error("同步失败: %s", exc)
        return 1
    except Exception as exc:  # noqa: BLE001
        logger.exception("未预期异常: %s", exc)
        return 1


if __name__ == "__main__":
    sys.exit(main())
