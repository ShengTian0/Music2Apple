"""核心逻辑单元测试（不依赖外网与真实账号）。"""

from __future__ import annotations

import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from apple_music import extract_developer_token_from_js, find_index_js_paths
from config import Config, save_env_updates
from matcher import score_candidate
from models import AppleTrack, MatchResult, SourceTrack
from netease import (
    NetEaseAuthError,
    PlaylistDetail,
    parse_cookie_string,
    parse_daily_songs,
    parse_playlist_id,
    parse_user_playlists,
    weapi_encrypt,
)
from scheduler import compute_next_run, evaluate_auto_sync, format_systemd_unit
import sync
from web_app import AppController, make_handler, mask_secret


class TestNetEaseHelpers(unittest.TestCase):
    def test_parse_cookie_full_string(self) -> None:
        cookies = parse_cookie_string("os=pc; MUSIC_U=abc123; __csrf=xyz")
        self.assertEqual(cookies["MUSIC_U"], "abc123")
        self.assertEqual(cookies["__csrf"], "xyz")

    def test_parse_cookie_bare_music_u(self) -> None:
        cookies = parse_cookie_string("raw_token_value")
        self.assertEqual(cookies, {"MUSIC_U": "raw_token_value"})

    def test_parse_cookie_missing_music_u(self) -> None:
        with self.assertRaises(NetEaseAuthError):
            parse_cookie_string("os=pc; __csrf=xyz")

    def test_parse_daily_songs(self) -> None:
        payload = {
            "code": 200,
            "data": {
                "dailySongs": [
                    {
                        "id": 12345,
                        "name": "晴天",
                        "ar": [{"name": "周杰伦"}],
                        "al": {"name": "叶惠美"},
                        "dt": 269000,
                        "reason": "超80%人播放",
                    }
                ]
            },
        }
        tracks = parse_daily_songs(payload)
        self.assertEqual(len(tracks), 1)
        self.assertEqual(tracks[0].track_id, "12345")
        self.assertEqual(tracks[0].artists, ("周杰伦",))
        self.assertEqual(tracks[0].duration_ms, 269000)

    def test_weapi_encrypt_shape(self) -> None:
        encrypted = weapi_encrypt({"id": 1}, csrf_token="abc")
        self.assertIn("params", encrypted)
        self.assertIn("encSecKey", encrypted)
        self.assertTrue(len(encrypted["params"]) > 0)
        self.assertEqual(len(encrypted["encSecKey"]), 256)
        int(encrypted["encSecKey"], 16)  # 确认是合法十六进制


class TestAppleHelpers(unittest.TestCase):
    def test_find_index_js_paths(self) -> None:
        html = '<script src="/assets/index~abc123.js"></script><script src="/assets/index~abc123.js"></script>'
        self.assertEqual(find_index_js_paths(html), ["/assets/index~abc123.js"])

    def test_extract_developer_token(self) -> None:
        import base64

        def b64(obj: dict) -> str:
            return base64.urlsafe_b64encode(json.dumps(obj).encode()).decode().rstrip("=")

        other_jwt = f"{b64({'typ': 'JWT', 'alg': 'ES256', 'kid': 'OTHER'})}.{b64({'iss': 'OTHER', 'exp': 2000000000})}.sig1"
        webplay_jwt = f"{b64({'typ': 'JWT', 'alg': 'ES256', 'kid': 'WebPlayKid'})}.{b64({'iss': 'AMPWebPlay', 'exp': 2000000000})}.sig2"
        js = f'const a="{other_jwt}"; const b="{webplay_jwt}";'
        self.assertEqual(extract_developer_token_from_js(js), webplay_jwt)


class TestMatcherScoring(unittest.TestCase):
    def test_prefers_original_over_instrumental_and_live(self) -> None:
        src = SourceTrack(
            track_id="1",
            name="青花瓷",
            artists=("周杰伦",),
            album="我很忙",
            duration_ms=239000,
        )
        original = AppleTrack("10", "青花瓷", "周杰伦", "我很忙", 239500)
        inst = AppleTrack("11", "青花瓷 (Instrumental)", "周杰伦", "我很忙", 239500)
        live = AppleTrack("12", "青花瓷 (Live)", "周杰伦", "演唱会", 260000)

        s_orig, _ = score_candidate(src, original)
        s_inst, _ = score_candidate(src, inst)
        s_live, _ = score_candidate(src, live)

        self.assertGreater(s_orig, 90.0)
        self.assertGreater(s_orig, s_inst + 25.0)
        self.assertGreater(s_orig, s_live + 20.0)

    def test_rejects_same_title_different_artist(self) -> None:
        src = SourceTrack("1", "美人蕉", ("李琳", "李凯年"), "美人蕉", 210000)
        wrong_artist = AppleTrack("2", "美人蕉", "邓辉", "单曲", 210000)
        score, note = score_candidate(src, wrong_artist)
        self.assertLess(score, 55.0)
        self.assertIn("歌手不匹配", note)

    def test_rejects_different_title_same_artist_and_live(self) -> None:
        src = SourceTrack("1", "像个孩子 (Live)", ("汪峰",), "巡回演唱会", 240000)
        wrong_song = AppleTrack("2", "大桥上 (LIVE)", "汪峰", "巡回演唱会", 240000)
        score, note = score_candidate(src, wrong_song)
        self.assertLess(score, 55.0)
        self.assertIn("歌名不匹配", note)

    def test_rejects_single_char_substring_title_match(self) -> None:
        src = SourceTrack("1", "爱你的方式 (Live)", ("汪峰",), "巡回演唱会", 240000)
        wrong_song = AppleTrack("2", "你", "汪峰", "其他专辑", 240000)
        score, _ = score_candidate(src, wrong_song)
        self.assertLess(score, 55.0)

    def test_apple_request_retries_on_ssl_eof(self) -> None:
        import requests
        from apple_music import AppleMusicClient

        client = AppleMusicClient(media_user_token="m", developer_token="d", request_delay=0.0)
        fake_resp = unittest.mock.MagicMock()
        fake_resp.status_code = 200
        calls = {"n": 0}

        def flaky(*args, **kwargs):
            calls["n"] += 1
            if calls["n"] == 1:
                raise requests.exceptions.SSLError("UNEXPECTED_EOF_WHILE_READING")
            return fake_resp

        with (
            patch.object(client, "_reset_session") as mock_reset,
            patch.object(client.session, "request", side_effect=flaky),
            patch("apple_music.time.sleep"),
        ):
            resp = client._request("GET", "/v1/catalog/cn/search", require_user_token=False)
        self.assertEqual(resp.status_code, 200)
        self.assertEqual(calls["n"], 2)
        mock_reset.assert_called_once()


class TestSyncReplacementOrder(unittest.TestCase):
    def test_creates_new_playlist_before_deleting_old(self) -> None:
        events: list[tuple[str, str]] = []

        class FakeApple:
            def __init__(self, **kwargs):
                pass

            def find_playlists_by_name(self, name: str):
                return [{"id": "p.old_same_name"}]

            def create_playlist_with_tracks(self, name: str, song_ids: list[str], description: str = ""):
                events.append(("create", ",".join(song_ids)))
                events.append(("desc", description))
                return "p.new_today"

            def delete_playlist(self, playlist_id: str) -> bool:
                events.append(("delete", playlist_id))
                return True

        src_tracks = [
            SourceTrack("1", "晴天", ("周杰伦",), "叶惠美", 269000),
            SourceTrack("2", "七里香", ("周杰伦",), "七里香", 299000),
        ]

        class FakeMatcher:
            def __init__(self, **kwargs):
                pass

            def match_all(self, sources):
                return [
                    MatchResult(sources[0], AppleTrack("a1", "晴天", "周杰伦", "叶惠美", 269000), 99.0),
                    MatchResult(sources[1], AppleTrack("a2", "七里香", "周杰伦", "七里香", 299000), 99.0),
                ]

        with tempfile.TemporaryDirectory() as tmp:
            state_file = Path(tmp) / "state.json"
            state_file.write_text(json.dumps({"playlist_id": "p.prev_state"}), encoding="utf-8")
            cfg = Config(
                ncm_cookie="MUSIC_U=ok",
                apple_media_user_token="mut",
                apple_storefront="cn",
                apple_playlist_name="网易云每日推荐",
                apple_playlist_description="同步日期 {date}",
                apple_developer_token="dev",
                request_delay=0.0,
                min_match_score=55.0,
                match_cache_file=Path(tmp) / "cache.json",
                state_file=state_file,
                dev_token_cache_file=Path(tmp) / "dev.json",
            )

            with (
                patch.object(sync, "fetch_daily_recommend_songs", return_value=src_tracks),
                patch.object(sync, "AppleMusicClient", FakeApple),
                patch.object(sync, "SongMatcher", FakeMatcher),
            ):
                rc = sync.run_sync(cfg)

            self.assertEqual(rc, 0)
            self.assertEqual(events[0], ("create", "a1,a2"))
            self.assertEqual(events[1][0], "desc")
            self.assertIn("导入成功 2 首，失败 0 首", events[1][1])
            self.assertEqual(
                set(events[2:]),
                {("delete", "p.old_same_name"), ("delete", "p.prev_state")},
            )
            saved = json.loads(state_file.read_text(encoding="utf-8"))
            self.assertEqual(saved["playlist_id"], "p.new_today")
            self.assertEqual(saved["matched_count"], 2)


class TestConfigAndWebHelpers(unittest.TestCase):
    def test_mask_secret(self) -> None:
        self.assertEqual(mask_secret(""), "")
        self.assertEqual(mask_secret("short123"), "********")
        masked = mask_secret("MUSIC_U=1234567890abcdef")
        self.assertTrue(masked.startswith("MUSIC_"))
        self.assertIn("...", masked)
        self.assertNotIn("1234567890", masked)

    def test_save_env_updates_preserves_comments(self) -> None:
        import os

        with tempfile.TemporaryDirectory() as tmp:
            env_path = Path(tmp) / ".env"
            env_path.write_text("# comment\nAPPLE_STOREFRONT=cn\nOTHER=keep\n", encoding="utf-8")
            old_sf = os.environ.get("APPLE_STOREFRONT")
            old_new = os.environ.get("AUTO_SYNC_TIME")
            try:
                save_env_updates(
                    {"APPLE_STOREFRONT": "us", "AUTO_SYNC_TIME": "07:30"},
                    env_path=env_path,
                )
                text = env_path.read_text(encoding="utf-8")
                self.assertIn("# comment", text)
                self.assertIn("OTHER=keep", text)
                self.assertIn("APPLE_STOREFRONT=us", text)
                self.assertIn("AUTO_SYNC_TIME=07:30", text)
            finally:
                if old_sf is None:
                    os.environ.pop("APPLE_STOREFRONT", None)
                else:
                    os.environ["APPLE_STOREFRONT"] = old_sf
                if old_new is None:
                    os.environ.pop("AUTO_SYNC_TIME", None)
                else:
                    os.environ["AUTO_SYNC_TIME"] = old_new

    def test_web_server_serves_ui_and_masks_config(self) -> None:
        import threading
        import urllib.request
        from http.server import ThreadingHTTPServer

        ctrl = AppController()
        server = ThreadingHTTPServer(("127.0.0.1", 0), make_handler(ctrl))
        port = server.server_address[1]
        t = threading.Thread(target=server.serve_forever, daemon=True)
        t.start()
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{port}/", timeout=5) as resp:
                self.assertEqual(resp.status, 200)
                html = resp.read().decode("utf-8")
                self.assertIn("163music2Apple 控制台", html)
                self.assertIn("NCM_COOKIE", html)
                self.assertIn("APPLE_MEDIA_USER_TOKEN", html)

            with patch.object(
                ctrl,
                "get_config",
                return_value=Config(
                    ncm_cookie="MUSIC_U=supersecretvalue123456",
                    apple_media_user_token="appletokenvalue987654321",
                    apple_storefront="cn",
                    apple_playlist_name="网易云每日推荐",
                    apple_playlist_description="desc",
                    apple_developer_token="",
                    request_delay=0.25,
                    min_match_score=55.0,
                    match_cache_file=Path("match_cache.json"),
                    state_file=Path("state.json"),
                    dev_token_cache_file=Path("dev_token_cache.json"),
                    auto_sync_enabled=True,
                    auto_sync_time="06:10",
                    web_access_token="",
                ),
            ):
                with urllib.request.urlopen(f"http://127.0.0.1:{port}/api/config", timeout=5) as resp:
                    data = json.loads(resp.read().decode("utf-8"))
                    self.assertTrue(data["has_ncm_cookie"])
                    self.assertNotIn("supersecretvalue123456", json.dumps(data))
                    self.assertNotIn("appletokenvalue987654321", json.dumps(data))
        finally:
            server.shutdown()
            server.server_close()


class TestScheduler(unittest.TestCase):
    def test_waits_before_target_time(self) -> None:
        from datetime import datetime

        now = datetime(2026, 12, 29, 5, 50)
        d = evaluate_auto_sync(enabled=True, time_str="06:10", state={}, now=now)
        self.assertFalse(d.should_run)
        self.assertEqual(d.reason, "等待到点")

    def test_catches_up_when_missed_window(self) -> None:
        from datetime import datetime

        now = datetime(2026, 12, 29, 10, 30)
        d = evaluate_auto_sync(
            enabled=True,
            time_str="06:10",
            state={"date": "2026-12-28", "updated_at": "2026-12-28T06:11:00"},
            now=now,
            catch_up=True,
        )
        self.assertTrue(d.should_run)
        self.assertIn("补跑", d.reason)

    def test_skips_when_already_synced_today(self) -> None:
        from datetime import datetime

        now = datetime(2026, 12, 29, 6, 15)
        d = evaluate_auto_sync(
            enabled=True,
            time_str="06:10",
            state={"date": "2026-12-29", "updated_at": "2026-12-29T06:10:30"},
            now=now,
        )
        self.assertFalse(d.should_run)
        self.assertEqual(d.reason, "今日已完成")
        nxt = compute_next_run(True, "06:10", {"date": "2026-12-29", "updated_at": "x"}, now=now)
        self.assertEqual(nxt, datetime(2026, 12, 30, 6, 10))

    def test_retry_cooldown_and_max_attempts(self) -> None:
        from datetime import datetime

        last = datetime(2026, 12, 29, 6, 10)
        # 2 分钟内应等待重试冷却
        d1 = evaluate_auto_sync(
            enabled=True,
            time_str="06:10",
            state={},
            last_attempt_at=last,
            attempts_today=1,
            attempt_date="2026-12-29",
            now=datetime(2026, 12, 29, 6, 12),
        )
        self.assertFalse(d1.should_run)
        self.assertEqual(d1.reason, "等待重试")

        # 超过 5 分钟冷却后允许重试
        d2 = evaluate_auto_sync(
            enabled=True,
            time_str="06:10",
            state={},
            last_attempt_at=last,
            attempts_today=1,
            attempt_date="2026-12-29",
            now=datetime(2026, 12, 29, 6, 16),
        )
        self.assertTrue(d2.should_run)

        # 达到上限后停止当天重试
        d3 = evaluate_auto_sync(
            enabled=True,
            time_str="06:10",
            state={},
            last_attempt_at=last,
            attempts_today=3,
            attempt_date="2026-12-29",
            now=datetime(2026, 12, 29, 7, 0),
        )
        self.assertFalse(d3.should_run)
        self.assertIn("上限", d3.reason)

    def test_format_systemd_unit(self) -> None:
        svc, tmr = format_systemd_unit(Path("/srv/app"), Path("/srv/app/.venv/bin/python"), "06:15")
        self.assertIn("WorkingDirectory=/srv/app", svc)
        self.assertIn("ExecStart=/srv/app/.venv/bin/python /srv/app/sync.py", svc)
        self.assertIn("OnCalendar=*-*-* 06:15:00", tmr)
        self.assertIn("Persistent=true", tmr)


class TestAppDataDir(unittest.TestCase):
    def test_app_data_dir_env_override(self) -> None:
        import os
        from config import get_app_dir

        with tempfile.TemporaryDirectory() as tmp:
            target = Path(tmp) / "custom_cache"
            old = os.environ.get("APP_DATA_DIR")
            try:
                os.environ["APP_DATA_DIR"] = str(target)
                resolved = get_app_dir()
                self.assertEqual(resolved, target)
                self.assertTrue(target.exists())
            finally:
                if old is None:
                    os.environ.pop("APP_DATA_DIR", None)
                else:
                    os.environ["APP_DATA_DIR"] = old


class TestPlaylistImport(unittest.TestCase):
    def test_parse_playlist_id_variants(self) -> None:
        self.assertEqual(parse_playlist_id("123456789", resolve_short_url=False), "123456789")
        self.assertEqual(
            parse_playlist_id("https://music.163.com/#/playlist?id=987654321", resolve_short_url=False),
            "987654321",
        )
        self.assertEqual(
            parse_playlist_id(
                "分享歌单《通勤必听》 https://y.music.163.com/m/playlist?id=55667788&userid=1 (来自@网易云音乐)",
                resolve_short_url=False,
            ),
            "55667788",
        )
        self.assertEqual(
            parse_playlist_id("https://music.163.com/playlist/24681357", resolve_short_url=False),
            "24681357",
        )

    def test_parse_user_playlists_created_and_subscribed(self) -> None:
        payload = {
            "code": 200,
            "playlist": [
                {
                    "id": 1001,
                    "name": "我创建的歌单",
                    "trackCount": 25,
                    "subscribed": False,
                    "creator": {"userId": 42, "nickname": "我自己"},
                },
                {
                    "id": 1002,
                    "name": "收藏的歌单",
                    "trackCount": 88,
                    "subscribed": True,
                    "creator": {"userId": 99, "nickname": "别人"},
                },
            ],
        }
        items = parse_user_playlists(payload, user_id="42")
        self.assertEqual(len(items), 2)
        self.assertFalse(items[0].subscribed)
        self.assertEqual(items[0].track_count, 25)
        self.assertTrue(items[1].subscribed)
        self.assertEqual(items[1].creator_name, "别人")

    def test_import_creates_new_playlist_without_deleting_by_default(self) -> None:
        events: list[tuple[str, str]] = []

        class FakeApple:
            def __init__(self, **kwargs):
                pass

            def find_playlists_by_name(self, name: str):
                return [{"id": "p.existing"}]

            def create_playlist_with_tracks(self, name: str, song_ids: list[str], description: str = ""):
                events.append(("create", name))
                events.append(("desc", description))
                return "p.brand_new"

            def delete_playlist(self, playlist_id: str) -> bool:
                events.append(("delete", playlist_id))
                return True

        class FakeMatcher:
            def __init__(self, **kwargs):
                pass

            def match_all(self, sources):
                return [
                    MatchResult(sources[0], AppleTrack("a1", "晴天", "周杰伦", "叶惠美", 269000), 99.0),
                ]

        detail = PlaylistDetail(
            playlist_id="777",
            name="开车歌单",
            description="",
            creator_name="测试",
            tracks=[SourceTrack("1", "晴天", ("周杰伦",), "叶惠美", 269000)],
        )

        with tempfile.TemporaryDirectory() as tmp:
            cfg = Config(
                ncm_cookie="MUSIC_U=ok",
                apple_media_user_token="mut",
                apple_storefront="cn",
                apple_playlist_name="网易云每日推荐",
                apple_playlist_description="",
                apple_developer_token="dev",
                request_delay=0.0,
                min_match_score=55.0,
                match_cache_file=Path(tmp) / "cache.json",
                state_file=Path(tmp) / "state.json",
                dev_token_cache_file=Path(tmp) / "dev.json",
            )
            with (
                patch.object(sync, "fetch_playlist_detail", return_value=detail),
                patch.object(sync, "AppleMusicClient", FakeApple),
                patch.object(sync, "SongMatcher", FakeMatcher),
            ):
                res = sync.run_import_playlist_report(cfg, "777", replace_existing=False)

        self.assertEqual(events[0], ("create", "开车歌单"))
        self.assertIn("导入成功 1 首，失败 0 首", events[1][1])
        self.assertEqual(res["playlist_id"], "p.brand_new")
        self.assertEqual(res["deleted_count"], 0)

    def test_clear_cache_files_preserves_state(self) -> None:
        from desktop_app import clear_cache_files

        with tempfile.TemporaryDirectory() as tmp:
            t = Path(tmp)
            match_f = t / "match_cache.json"
            token_f = t / "dev_token_cache.json"
            state_f = t / "state.json"
            match_f.write_text('{"a": 1}', encoding="utf-8")
            token_f.write_text('{"t": 2}', encoding="utf-8")
            state_f.write_text('{"ok": true}', encoding="utf-8")
            cfg = Config(
                ncm_cookie="",
                apple_media_user_token="",
                apple_storefront="cn",
                apple_playlist_name="网易云每日推荐",
                apple_playlist_description="",
                apple_developer_token="",
                request_delay=0.8,
                min_match_score=55.0,
                match_cache_file=match_f,
                state_file=state_f,
                dev_token_cache_file=token_f,
            )
            removed, freed = clear_cache_files(cfg, target="match")
            self.assertEqual(removed, 1)
            self.assertGreater(freed, 0)
            self.assertFalse(match_f.exists())
            self.assertTrue(token_f.exists())
            self.assertTrue(state_f.exists())

            removed2, _ = clear_cache_files(cfg, target="all")
            self.assertEqual(removed2, 1)
            self.assertFalse(token_f.exists())
            self.assertTrue(state_f.exists())


if __name__ == "__main__":
    unittest.main()
