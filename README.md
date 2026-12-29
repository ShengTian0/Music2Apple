# 163music2Apple

将 **网易云音乐每日推荐歌曲**（约 30 首）自动同步到 **Apple Music 固定同名歌单**（默认国区 `cn`），也支持通过 **网易云歌单分享链接 / ID** 或 **账号已创建/已收藏歌单列表** 导入为 Apple Music 新播放列表。

每日推荐同步采用 **「先建新歌单写入当天歌曲 → 成功后删除旧歌单」** 策略，确保：
- 第二天歌单里**不会残留任何上一天的歌**；
- 万一接口中途异常，**不会把昨天歌单删空**。

## 1. 安装依赖

```bash
# 推荐（已安装 uv）：
uv venv .venv && uv pip install --python .venv/bin/python -r requirements.txt
# 或者使用标准 venv（需系统已安装 python3-venv）：
# python3 -m venv .venv && .venv/bin/pip install -r requirements.txt

cp .env.example .env
```

## 2. 使用图形界面配置与导入

### 方式 A：PySide6 / Qt 6 原生桌面版（推荐，无 Web 服务、无监听端口）

```bash
uv pip install --python .venv/bin/python -r requirements-desktop.txt
.venv/bin/python desktop_app.py
```

桌面版特点：
- **零 Web 服务 / 零端口**，直接调用核心同步逻辑
- **支持系统托盘与开机自启**：开启「启用每日自动同步」后关闭窗口会最小化到托盘；勾选「开机自动启动（静默驻留托盘）」后会按系统方式自启（`--minimized`）
- **歌单导入标签页**：支持粘贴网易云分享链接 / 短链（`163cn.tv`）/ 分享文案 / 纯数字 ID，或读取账号内已创建/已收藏歌单后一键导入为 Apple Music 新播放列表（默认不删旧歌单）
- 掩码配置 `NCM_COOKIE` 与 `APPLE_MEDIA_USER_TOKEN`（写同目录 `.env`，权限 `0600`）
- 后台线程执行「检测凭证」「试运行」「立即同步」「歌单导入」，含匹配明细表与实时日志

### 方式 B：轻量 Web 控制台（适合无界面 Linux 服务器远程配置）

```bash
.venv/bin/python web_app.py
# Linux 服务器无界面模式（建议设置访问口令，或用 SSH 端口转发访问）
.venv/bin/python web_app.py --host 0.0.0.0 --port 8787 --no-browser
```

## 3. 命令行使用（可选）

如果偏好手动编辑 `.env`（复制自 `.env.example`）：

1. **`NCM_COOKIE`（网易云音乐）**
   - 浏览器登录 <https://music.163.com> → `F12` → 「应用程序」→「Cookie」→ `https://music.163.com` → 复制 `MUSIC_U` 的值（约 150～300 字符），填入 `MUSIC_U=...`
2. **`APPLE_MEDIA_USER_TOKEN`（Apple Music）**
   - 浏览器登录 <https://music.apple.com> → `F12` → 「应用程序」→「Cookie」→ `https://music.apple.com` → 复制 `media-user-token` 的值

```bash
# ① 验证两端凭证是否有效
.venv/bin/python sync.py --check

# ② 试运行：抓取日推并测试匹配，不改动 Apple Music 歌单
.venv/bin/python sync.py --dry-run

# ③ 正式同步日推：创建新歌单并清理旧同名歌单
.venv/bin/python sync.py

# ④ 查看账号已创建/已收藏歌单，或导入指定歌单为 Apple Music 新播放列表
.venv/bin/python sync.py --list-playlists
.venv/bin/python sync.py --playlist "网易云分享链接或ID" --dry-run
.venv/bin/python sync.py --playlist "网易云分享链接或ID" --playlist-name "自定义新歌单名"
```

## 4. 打包为单文件程序（兼容 Windows / Ubuntu / macOS）

打包后的程序会自动把 `.env`、`state.json`、`match_cache.json` 保存在**可执行文件所在目录**，双击即可打开控制台。

### 本机打包当前系统
```bash
uv pip install --python .venv/bin/python -r requirements-desktop.txt pyinstaller
.venv/bin/python build.py        # 默认打包 Qt 原生桌面版（无黑框、无 Web 服务）
# .venv/bin/python build.py --web  # 如需打包 Web 控制台版
# 产物位于 dist/163music2Apple（Windows 为 dist/163music2Apple.exe）
```

### 一次构建三端安装包并发布 Release（GitHub Actions）
已内置 [.github/workflows/build.yml](.github/workflows/build.yml)，推送 `v*` 版本标签（如 `v1.0.0`）即可自动构建并发布到 **GitHub Releases**：

- **Windows**：`163music2Apple-<版本>-Setup-x64.exe`（Inno Setup 安装向导，支持**自定义安装路径**和**自定义数据/缓存路径**）+ 便携版 `.exe`
- **Ubuntu / Debian**：`163music2Apple-<版本>-linux-x64.deb`（`sudo apt install ./xxx.deb`）+ 便携单文件
- **macOS**：`163music2Apple-<版本>-macos.dmg`（拖入「应用程序」即可使用）

```bash
git tag v1.0.0
git push origin v1.0.0
```

## 5. Linux 服务器每日自动运行（一键脚本）

已提供 [deploy/install_timer.sh](deploy/install_timer.sh)，会自动识别项目路径、`.venv/bin/python` 与 `.env` 中的 `AUTO_SYNC_TIME`（默认 `06:10`）：

```bash
# 推荐：用户级 systemd timer（无需 sudo，支持开机补跑 Persistent=true）
bash deploy/install_timer.sh --user

# 服务器系统级 systemd timer（需要 sudo）
bash deploy/install_timer.sh --system

# 无 systemd 环境（如容器/WSL）写入 crontab
bash deploy/install_timer.sh --cron

# 查看日志（systemd 模式）
journalctl --user -u netease2apple.service -n 50 --no-pager

# 卸载用户级定时器
bash deploy/install_timer.sh --remove
```

> 桌面版（`desktop_app.py`）和 Web 版（`web_app.py`）也内置了同样的每日调度器：支持**开机/唤醒后错过时间自动补跑**与**网络失败 5 分钟退避重试（最多 3 次）**。

## 6. macOS 安装提示「无法验证开发者 / 无法验证是否包含恶意软件」

因为本项目是免费开源工具，未使用付费的 Apple Developer ID 证书进行签名与公证（Notarization），macOS 的 Gatekeeper 安全机制会对从网络下载的 `.dmg` / `.app` 默认拦截。按下面**任一方式**放行一次即可（之后不会再提示）：

### 方式一：终端一键解除隔离属性（最快捷，推荐）
先把 `163music2Apple.app` 拖进「应用程序」目录，然后打开「终端」执行：

```bash
xattr -rd com.apple.quarantine /Applications/163music2Apple.app
```

> 若提示权限不足，前面加上 `sudo` 再执行一次。

### 方式二：图形界面放行（无需敲命令）
1. 首次打开弹出警告时，点击 **「完成」**（**不要**点「移到废纸篓」）。
2. 打开 **「系统设置」→「隐私与安全性」**。
3. 向下滚动到「安全性」区域，找到关于 `163music2Apple` 的提示，点击 **「仍要打开」** 并输入开机密码确认。

> 注：macOS 14 及更早版本也可在「应用程序」中按住 `Control` 键（或右键）点击图标 → 选择 **「打开」** → 在弹窗中再点 **「打开」**。

## 7. 注意事项

- 服务器系统时区需为 `Asia/Shanghai`（否则 `06:10` 会按 UTC 执行）。
- `music.apple.com` 的 `amp-api` 属于网页端非官方接口，若苹果调整前端结构导致无法自动抓 Developer Token，可在 `.env` 中手动填写 `APPLE_DEVELOPER_TOKEN`（从浏览器 F12 请求 `amp-api.music.apple.com` 的 `Authorization: Bearer ...` 复制）。

## 开源协议

本项目基于 [GNU GPL-3.0](LICENSE) 开源。
