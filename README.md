# Music2Apple

基于 **Rust + Tauri v2** 构建的跨平台音乐同步工具，支持将 **网易云音乐** 与 **QQ 音乐** 的每日推荐（日推 / 每日30首）自动同步到 **Apple Music** 固定歌单，并支持通过分享链接或账号歌单列表一键导入播放列表。

每日推荐同步采用 **「先建新歌单写入当天歌曲 → 成功后删除旧歌单」** 策略，确保：
- 第二天歌单里**不会残留任何上一天的歌**；
- 万一接口中途异常，**不会把昨天歌单删空**。

## 界面预览

### 网易云音乐模式
![Music2Apple 网易云音乐模式](docs/screenshot-netease.jpg)

### QQ 音乐模式（一键切换，自动记忆默认模式）
![Music2Apple QQ音乐模式](docs/screenshot-qq.jpg)

## 核心特性

- **双平台一键切换**：内置网易云音乐（品牌红）与 QQ 音乐（品牌绿）双主题模式，支持持久化记忆上次模式，并在切换时自动联动窗口/托盘图标；两个模式**共用同一份 Apple Music 凭证**，配置一次即可无缝切换。
- **每日推荐自动同步 & 定时**：内置每日调度器，支持系统托盘驻留、开机自启（`--minimized`）、开机错过时间自动补跑与失败退避重试；网易云与 QQ 音乐的固定歌单及同步状态（`state.json` / `qq_state.json`）相互隔离。
- **歌单导入**：支持粘贴分享链接 / 短链（`163cn.tv`、`c6.y.qq.com`）/ 纯数字 ID，或直接读取账号已创建/已收藏歌单列表一键预览匹配与导入 Apple Music（默认新建，可选同名替换）。
- **先检测后保存**：凭证配置界面先联网校验双端凭证，仅在验证通过后才写入本地 `.env`（POSIX 权限 `0600`），绝不上传任何账号信息。
- **轻量高性能**：基于 Rust 工作区（`core` / `cli` / `web` / `Tauri v2`），Windows 安装包仅约 **4 MB**，CLI 冷启动约 **1.6 ms**，Web 控制台待机内存仅约 **6 MB**。

## 1. 下载安装（推荐）

前往 [GitHub Releases](https://github.com/ShengTian0/Music2Apple/releases) 下载对应平台的原生安装包：

- **Windows**：`Music2Apple_<版本>_x64-setup.exe`（简体中文安装向导，可选安装路径）或 `.msi`
- **Ubuntu / Debian**：`Music2Apple_<版本>_amd64.deb`（`sudo apt install ./Music2Apple_*.deb`）或 `.AppImage`
- **macOS**：`Music2Apple_<版本>_*.dmg`（拖入「应用程序」即可使用）

## 2. 凭证获取方式

打开应用后点击顶部 **「设置 → 凭证配置...」**（快捷键 `Ctrl+,`）：

1. **网易云音乐（`NCM_COOKIE`）**
   - 浏览器登录 <https://music.163.com> → 按 `F12` →「应用程序」→「Cookie」→ `https://music.163.com` → 筛选 `MUSIC_U` 复制值，填入 `MUSIC_U=你的值`。
2. **QQ 音乐（`uin` + `qm_keyst`）**
   - 浏览器登录 <https://y.qq.com> → 按 `F12` →「应用程序」→「Cookie」→ `https://y.qq.com` → 分别筛选 `uin`（微信登录搜 `wxuin`）和 `qm_keyst`（或 `qqmusic_key`），粘贴到对应两个输入框。
3. **Apple Music（`APPLE_MEDIA_USER_TOKEN`）**
   - 浏览器登录 <https://music.apple.com> → 按 `F12` →「应用程序」→「Cookie」→ `https://music.apple.com` → 筛选 `media-user-token` 并复制值（网易云与 QQ 模式共用，填写一次即可）。

## 3. 从源码构建与命令行使用

需要安装 Rust 工具链（`rustup`）；Linux 构建 Tauri 桌面端需安装 `libwebkit2gtk-4.1-dev`、`libappindicator3-dev`、`librsvg2-dev`、`libssl-dev`、`libgtk-3-dev`。

```bash
# 运行核心库单元测试
cargo test --workspace --exclude music2apple-desktop

# 编译 CLI、Web 控制台与桌面端
cargo build --release --workspace

# CLI 常用命令
./target/release/Music2Apple-cli --check
./target/release/Music2Apple-cli --dry-run
./target/release/Music2Apple-cli
./target/release/Music2Apple-cli --list-playlists
./target/release/Music2Apple-cli --playlist "分享链接或ID" --dry-run

# 启动单文件 Web 控制台（适合 Linux 服务器远程配置）
./target/release/Music2Apple-web --host 127.0.0.1 --port 8787
```

## 4. macOS 安装提示「无法验证开发者 / 无法验证是否包含恶意软件」

因为本项目是免费开源工具，未使用付费的 Apple Developer ID 证书进行签名与公证（Notarization），macOS 的 Gatekeeper 安全机制会对从网络下载的 `.dmg` / `.app` 默认拦截。按下面**任一方式**放行一次即可（之后不会再提示）：

### 方式一：终端一键解除隔离属性（最快捷，推荐）
先把 `Music2Apple.app` 拖进「应用程序」目录，然后打开「终端」执行：

```bash
xattr -rd com.apple.quarantine /Applications/Music2Apple.app
```

> 若提示权限不足，前面加上 `sudo` 再执行一次。

### 方式二：图形界面放行（无需敲命令）
1. 首次打开弹出警告时，点击 **「完成」**（**不要**点「移到废纸篓」）。
2. 打开 **「系统设置」→「隐私与安全性」**。
3. 向下滚动到「安全性」区域，找到关于 `Music2Apple` 的提示，点击 **「仍要打开」** 并输入开机密码确认。

> 注：macOS 14 及更早版本也可在「应用程序」中按住 `Control` 键（或右键）点击图标 → 选择 **「打开」** → 在弹窗中再点 **「打开」**。

## 5. 注意事项

- 服务器系统时区需为 `Asia/Shanghai`（否则 `06:10` 会按 UTC 执行）。
- `music.apple.com` 的 `amp-api` 属于网页端非官方接口，若苹果调整前端结构导致无法自动抓取 Developer Token，可在 `.env` 中手动填写 `APPLE_DEVELOPER_TOKEN`（从浏览器 F12 请求 `amp-api.music.apple.com` 的 `Authorization: Bearer ...` 复制）。

## 开源协议

本项目基于 [GNU GPL-3.0](LICENSE) 开源。
