# Music2Apple

基于 **Rust + Tauri v2** 构建的跨平台音乐迁移与同步工具，支持将 **网易云音乐** 与 **QQ 音乐** 的**歌单**与**每日推荐**高效匹配并同步/导入到 **Apple Music**（支持国区 `cn`、美区 `us`、港区 `hk`、台区 `tw`、日区 `jp`、新加坡 `sg` 等多地区资料库）。

## 界面预览

### 网易云音乐模式
![Music2Apple 网易云音乐模式](docs/screenshot-netease.jpg)

### QQ 音乐模式（一键切换，自动记忆默认模式）
![Music2Apple QQ音乐模式](docs/screenshot-qq.jpg)

## 功能亮点

### 1. 双平台一键切换（网易云音乐 ↔ QQ 音乐）
- 点击顶部右侧按钮即可在 **网易云音乐（品牌红）** 与 **QQ 音乐（品牌绿）** 之间即时切换，界面配色、标题、引导教程与窗口/托盘图标自动联动。
- **自动记忆默认模式**：切换后写入 `.env`（`APP_MODE`），下次打开自动恢复上次使用的模式。
- **共用 Apple Music 凭证**：在任一模式下配置过 `APPLE_MEDIA_USER_TOKEN` 后，切换到另一平台无需重复填写；两侧的固定日推歌单与同步状态（`state.json` / `qq_state.json`）各自独立，互不覆盖。

### 2. 多种方式导入歌单到 Apple Music
不仅限于每日推荐，支持随时将任意歌单迁移到 Apple Music：
- **通过分享链接 / 短链 / ID 导入**：直接粘贴网易云分享链接、`163cn.tv` 短链、完整分享文案、纯数字 ID，或 QQ 音乐 `y.qq.com` 链接、`c6.y.qq.com` 短链、数字 ID，自动解析并抓取全部曲目（支持长歌单分页补全）。
- **读取账号歌单列表一键导入**：一键拉取网易云或 QQ 音乐账号下**已创建（含「我喜欢」）**与**已收藏**的全部歌单，支持实时关键词搜索与分类筛选，点击任意行自动填充歌单 ID 与名称。
- **灵活导入选项**：支持先「**预览匹配**（试运行）」查看逐首匹配得分再决定是否写入；支持自定义 Apple Music 新播放列表名称，默认新建播放列表，也可勾选「**同名时替换旧歌单**」。

### 3. 每日推荐自动同步 & 定时任务
- 支持 **网易云音乐每日推荐** 与 **QQ 音乐每日30首** 一键同步至 Apple Music 固定同名歌单。
- **「先建新、再删旧」安全替换策略**：每天同步时先创建新歌单并写入当天全部匹配曲目，确认成功后再删除旧同名歌单——既保证第二天**绝不残留上一天的歌曲**，也能在网络异常时避免把旧歌单删空；歌单描述自动附带 `导入成功 X 首，失败 Y 首` 统计。
- **内置每日调度器 + 托盘驻留**：开启「启用每日自动同步」后关闭窗口自动最小化到系统托盘，支持跨平台开机自启（`--minimized`）、开机/唤醒错过时间自动补跑、以及网络波动 5 分钟退避重试（最多 3 次）。

### 4. Apple Music「已喜爱」歌曲回传网易云 / QQ 音乐
- **日推更新自动回传**：每次每日推荐同步删除旧歌单前，默认自动扫描旧歌单中在 Apple Music 点了「喜爱」（★）的歌曲，精准映射回源曲目并追加收藏到网易云「我喜欢的音乐」或 QQ 音乐「我喜欢」（可在设置中开关）。
- **独立「回传日推已喜爱」子页面**：支持随时手动「预览待回传」或「立即回传到『我喜欢』」；基于本地台账（`favorites_ledger.json`）实现**仅追加、幂等去重**，绝不取消原平台已有的红心收藏。

### 5. 智能曲目匹配引擎（v4）、实时明细视图与运行日志
- **高权重歌名/歌手评分与硬拦截**：核心歌名与歌手双高权重校验，歌手完全不匹配或核心歌名不匹配时直接拦截，彻底杜绝同名异唱误匹配；同时兼顾版本词（Live / 伴奏 / Remix 等）与曲目时长。
- **本地缓存复用**：匹配结果自动增量持久化到 `match_cache.json`（网易云与 QQ 模式共享复用），再次同步或导入相同曲目几乎秒级完成；可在「设置」菜单按需清理匹配缓存、Token 缓存或一键全清。
- **匹配明细实时逐首输出 & 终端日志**：同步或导入长歌单时，「匹配明细」表格实时逐首流式展示匹配分数条、缓存命中标记与未匹配原因，支持关键词实时搜索、状态筛选与点击直达 Apple Music；运行日志支持级别过滤、搜索与一键复制。

### 6. 安全凭证管理与现代交互体验
- **先检测、通过才保存**：凭证配置界面联网同时校验源平台与 Apple Music 凭证，仅当两项全部通过时才写入本地 `.env`（POSIX 权限 `0600`），避免误存失效凭证；所有接口均在本地直连调用，绝不上传个人账号信息。
- **浅色 / 深色双主题 & 快捷键**：支持一键切换浅色/深色主题并持久化记忆；支持 `Ctrl/Cmd+,`（凭证配置）、`Ctrl/Cmd+S`（保存）、`Ctrl/Cmd+1~5`（切换标签页）、`Esc`（关闭弹窗）。
- **多形态部署**：除零监听端口的 **Tauri v2 原生桌面端** 外，还提供单文件 **CLI 命令行工具** 与单文件 **Web 控制台**（适合无界面 Linux 服务器远程管理，支持访问口令保护）。

## 1. 下载安装（推荐）

前往 [GitHub Releases](https://github.com/ShengTian0/Music2Apple/releases) 下载对应平台的原生安装包：

- **Windows**：`Music2Apple_<版本>_x64-setup.exe`（简体中文安装向导，可选安装路径与用户范围）或 `.msi`
- **Ubuntu / Debian**：`Music2Apple_<版本>_amd64.deb`（`sudo apt install ./Music2Apple_*.deb`）
- **Fedora / RHEL**：`Music2Apple-<版本>-1.x86_64.rpm`
- **Linux 通用便携版**：`Music2Apple_<版本>_amd64.AppImage`
- **macOS**：`Music2Apple_<版本>_aarch64.dmg`（拖入「应用程序」即可使用）

## 2. 凭证获取方式

打开应用后点击顶部 **「设置 → 凭证配置...」**（快捷键 `Ctrl+,`）：

1. **网易云音乐（`NCM_COOKIE`）**
   - 浏览器登录 <https://music.163.com> → 按 `F12` →「应用程序」→「Cookie」→ `https://music.163.com` → 筛选 `MUSIC_U` 并复制值，填入 `MUSIC_U=你的值`。
2. **QQ 音乐（`uin` + `qm_keyst`）**
   - 浏览器登录 <https://y.qq.com> → 按 `F12` →「应用程序」→「Cookie」→ `https://y.qq.com` → 分别筛选 `uin`（微信登录搜 `wxuin`）和 `qm_keyst`（或 `qqmusic_key`），分别粘贴到对应两个输入框。
3. **Apple Music（`APPLE_MEDIA_USER_TOKEN`）**
   - 浏览器登录 <https://music.apple.com> → 按 `F12` →「应用程序」→「Cookie」→ `https://music.apple.com` → 筛选 `media-user-token` 并复制值（网易云与 QQ 模式共用，填写一次即可）。

> 提示：如果在 Chrome / Edge 开发者工具顶部看不到「应用程序」，可点击标签栏右侧的 `»` 展开。

## 3. 从源码构建与命令行 / 服务器使用

需要安装 Rust 工具链（`rustup`）；Linux 构建 Tauri 桌面端需安装 `libwebkit2gtk-4.1-dev`、`libappindicator3-dev`、`librsvg2-dev`、`libssl-dev`、`libgtk-3-dev`。

```bash
# 运行核心库单元测试
cargo test --workspace --exclude music2apple-desktop

# 编译 CLI、Web 控制台与桌面端
cargo build --release --workspace

# CLI 常用命令（自动按 .env 中的 APP_MODE 执行网易云或 QQ 音乐）
./target/release/Music2Apple-cli --check
./target/release/Music2Apple-cli --dry-run
./target/release/Music2Apple-cli
./target/release/Music2Apple-cli --list-playlists
./target/release/Music2Apple-cli --playlist "分享链接或ID" --dry-run
./target/release/Music2Apple-cli --playlist "分享链接或ID" --playlist-name "自定义新歌单名"

# 启动单文件 Web 控制台（适合无界面 Linux 服务器远程配置）
./target/release/Music2Apple-web --host 127.0.0.1 --port 8787
```

## 4. macOS 安装提示「已损坏，无法打开」或「无法验证开发者」

因为本项目是免费开源工具，未使用付费的 Apple Developer ID 证书进行签名与公证（Notarization），macOS 的 Gatekeeper 安全机制会对从网络下载的 `.dmg` / `.app` 打上隔离属性 `com.apple.quarantine`：
- **Apple Silicon（M1/M2/M3/M4）芯片 Mac** 上通常会直接提示 **「Music2Apple 已损坏，无法打开，你应该将它移到废纸篓」**（文件并未损坏）；
- **Intel Mac** 上通常会提示 **「无法验证开发者 / 无法验证是否包含恶意软件」**。

按下面**任一方式**放行一次即可（之后不会再提示）：

### 方式一：终端一键解除隔离属性（最快捷，推荐，适用「已损坏」提示）
先把 `Music2Apple.app` 拖进「应用程序」目录，然后打开「终端」执行：

```bash
sudo xattr -cr /Applications/Music2Apple.app
```

执行后直接双击打开即可。如极少数情况下仍提示无法打开，补执行一条本地临时签名：

```bash
codesign --force --deep --sign - /Applications/Music2Apple.app
```

### 方式二：图形界面放行（适用于「无法验证开发者」提示）
1. 首次打开弹出警告时，点击 **「完成」**（**不要**点「移到废纸篓」）。
2. 打开 **「系统设置」→「隐私与安全性」**。
3. 向下滚动到「安全性」区域，找到关于 `Music2Apple` 的提示，点击 **「仍要打开」** 并输入开机密码确认。

> 注：macOS 14 及更早版本也可在「应用程序」中按住 `Control` 键（或右键）点击图标 → 选择 **「打开」** → 在弹窗中再点 **「打开」**。

## 5. 旧版 Python / Qt 分支与 Rust 重构性能对比

本项目最初基于 **Python + PySide6 (Qt 6)** 开发（对应 `v1.0.x`）。为了保留完整参考记录，原 Qt 版本代码已归档保留在 **[`legacy-qt`](https://github.com/ShengTian0/Music2Apple/tree/legacy-qt)** 分支（以及 [`v1.0.1`](https://github.com/ShengTian0/Music2Apple/releases/tag/v1.0.1) Release）。

当前 `main` 分支已全面重构为 **Rust + Tauri v2**（`v2.0+`），相比旧版 Python / Qt 分支在安装包体积、启动速度、服务端常驻资源占用与功能完整度上均有显著提升：

| 对比维度 | 旧版 `legacy-qt`（Python + PySide6） | 现行 `main`（Rust + Tauri v2） | 提升说明 |
| --- | --- | --- | --- |
| **Windows 安装包体积** | ~60–90 MB（捆绑 Python 与 Qt6 库） | **3.88 MB**（NSIS `.exe`） | **体积缩减约 94%** |
| **Ubuntu / macOS 安装包** | ~60–80 MB | **5.56 MB** (`.deb`) / **5.23 MB** (`.dmg`) | **体积缩减约 90%+** |
| **CLI 冷启动耗时** | ~120 ms | **1.6 ms** | **快约 75 倍** |
| **Web 后台常驻内存（RSS）** | ~30.4 MB | **6.1 MB** | **内存下降约 80%** |
| **部署依赖** | 需 Python 环境或大体积打包 | 零运行时依赖单文件二进制 | 开箱即用 |
| **支持音源** | 仅网易云音乐 | **网易云音乐 + QQ 音乐双模式** | 功能更完整 |

## 6. 注意事项

- 服务器系统时区需为 `Asia/Shanghai`（否则 `06:10` 会按 UTC 执行）。
- `music.apple.com` 的 `amp-api` 属于网页端非官方接口，若苹果调整前端结构导致无法自动抓取 Developer Token，可在 `.env` 中手动填写 `APPLE_DEVELOPER_TOKEN`（从浏览器 F12 请求 `amp-api.music.apple.com` 的 `Authorization: Bearer ...` 复制）。

## 开源协议

本项目基于 [GNU GPL-3.0](LICENSE) 开源。
