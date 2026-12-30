# 163music2Apple Rust 重构说明

当前 `rust-rewrite` 分支已完成 **163music2Apple** 的完整 Rust 工作区重构，同时保留原有 Python 实现作为对照参考。

## 架构总览

| Crate | 类型 | 对应原 Python 模块 | 说明 |
| --- | --- | --- | --- |
| `crates/core` (`music2apple-core`) | Library | `models.py` / `config.py` / `netease.py` / `apple_music.py` / `matcher.py` / `scheduler.py` / `sync.py` | 零 GUI 依赖的核心库：weapi 加密（AES-128-CBC + RSA）、Apple Music JWT 抓取与缓存、防限流重试、跨平台曲目评分与缓存、先建新后删旧同步策略、内置调度器与共享 `AppController` |
| `crates/cli` (`163music2Apple-cli`) | Binary | `sync.py` | 完整兼容原命令行参数与退出码（`0` 成功、`1` 异常、`2` 凭证错误） |
| `crates/web` (`163music2Apple-web`) | Binary | `web_app.py` | Axum 0.8 Web 控制台，编译期内嵌 `web/index.html`（单文件部署），并新增歌单导入与缓存清理 API |
| `src-tauri` (`163music2Apple`) | Desktop | `desktop_app.py` | Tauri v2 原生桌面端，复用 `web/index.html` 并通过 IPC 直接调用 `AppController`（零监听端口），支持系统托盘、关闭最小化到托盘、`--minimized` 启动及跨平台开机自启 |

## 本地构建与测试

> 注：本机尚未安装 Rust 工具链，以下命令在安装 `rustup`（及平台对应链接器 / Tauri 系统依赖）后执行。

```bash
# 1. 运行核心库单元测试（无需 GUI 依赖）
cargo test -p music2apple-core

# 2. 编译 CLI 与 Web 控制台
cargo build --release -p music2apple-cli -p music2apple-web

# 3. 使用 CLI
./target/release/163music2Apple-cli --check
./target/release/163music2Apple-cli --dry-run
./target/release/163music2Apple-cli
./target/release/163music2Apple-cli --list-playlists
./target/release/163music2Apple-cli --playlist "分享链接或ID" --dry-run

# 4. 启动 Web 控制台
./target/release/163music2Apple-web --host 127.0.0.1 --port 8787

# 5. 构建 Tauri v2 桌面端（需安装 tauri-cli）
cargo install tauri-cli --version "^2"
cargo tauri build
```

### Linux Tauri 系统依赖（Ubuntu / Debian）

```bash
sudo apt-get update
sudo apt-get install -y \
  libwebkit2gtk-4.1-dev \
  libappindicator3-dev \
  librsvg2-dev \
  patchelf \
  libssl-dev \
  libgtk-3-dev
```

## CI 自动构建

已新增 [.github/workflows/rust-build.yml](.github/workflows/rust-build.yml)，推送到 `rust-rewrite` 分支或创建 `rust-v*` 标签即可在 Linux / Windows / macOS 三端运行单元测试并构建 CLI、Web 和 Tauri 桌面安装包。

## 与 Python 版本的兼容性

- 共用同一份 `.env`、`state.json`、`match_cache.json`、`dev_token_cache.json` 格式与默认目录解析策略（`APP_DATA_DIR` > Windows 注册表 > 便携模式 > 系统用户配置目录）。
- `web/index.html` 自动识别运行环境：在 Tauri 桌面端走 `invoke` IPC（零端口），在浏览器中走 REST `/api/*`（兼容原 `web_app.py`）。
- `matcher.rs` 实现与 Python `difflib.SequenceMatcher.ratio()` 一致的匹配算法，保持 `MATCHER_VERSION = 3` 缓存格式完全互通。
