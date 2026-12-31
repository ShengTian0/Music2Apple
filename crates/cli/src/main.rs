use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use music2apple_core::config::load_config;
use music2apple_core::logging::{LogBuffer, LogLevel, MAX_LOG_LINES};
use music2apple_core::netease::NetEaseClient;
use music2apple_core::sync::{run_check_report, run_import_playlist_report, run_sync_report};

#[derive(Debug, Parser)]
#[command(
    name = "Music2Apple-cli",
    version,
    about = "将网易云音乐或 QQ 音乐每日推荐/指定歌单同步或导入到 Apple Music"
)]
struct Cli {
    /// 仅检查网易云 Cookie 和 Apple Music media-user-token 是否有效
    #[arg(long)]
    check: bool,

    /// 列出网易云账号中已创建与已收藏的歌单
    #[arg(long)]
    list_playlists: bool,

    /// 导入指定网易云歌单（支持分享链接、163cn.tv 短链、分享文本或数字 ID）
    #[arg(long, default_value = "")]
    playlist: String,

    /// 导入时自定义 Apple Music 新播放列表名称（默认沿用网易云歌单名）
    #[arg(long, default_value = "")]
    playlist_name: String,

    /// 导入歌单时若 Apple Music 已存在同名歌单则替换旧歌单（默认新建）
    #[arg(long)]
    replace_existing: bool,

    /// 只抓取歌曲并测试 Apple Music 曲目匹配，不修改资料库歌单
    #[arg(long)]
    dry_run: bool,

    /// 即使当天日推指纹未变化也强制重建歌单
    #[arg(long)]
    force: bool,

    /// 指定 .env 配置文件路径（默认自动定位）
    #[arg(long)]
    env: Option<PathBuf>,

    /// 输出调试日志
    #[arg(short, long)]
    verbose: bool,
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = Cli::parse();
    let level = if args.verbose {
        LogLevel::Debug
    } else {
        LogLevel::Info
    };
    let log = LogBuffer::new(MAX_LOG_LINES, true, level);
    let cfg = load_config(args.env.as_deref(), false);

    if args.check {
        let report = run_check_report(&cfg, &log).await;
        return if report.ok {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(1)
        };
    }

    if args.list_playlists {
        let ncm = NetEaseClient::new(log.clone());
        return match ncm.fetch_user_playlists(&cfg.ncm_cookie, 200).await {
            Ok(playlists) => {
                for (i, pl) in playlists.iter().enumerate() {
                    let tag = if pl.subscribed { "收藏" } else { "创建" };
                    println!(
                        "{:02}. [{tag}] {} ({} 首) - id={}",
                        i + 1,
                        pl.name,
                        pl.track_count,
                        pl.playlist_id
                    );
                }
                ExitCode::SUCCESS
            }
            Err(err) => {
                if err.is_auth_error() {
                    log.error(format!("凭证错误: {err}"));
                    ExitCode::from(2)
                } else {
                    log.error(format!("同步失败: {err}"));
                    ExitCode::from(1)
                }
            }
        };
    }

    let result = if !args.playlist.trim().is_empty() {
        run_import_playlist_report(
            &cfg,
            &args.playlist,
            &args.playlist_name,
            args.dry_run,
            args.replace_existing,
            &log,
        )
        .await
    } else {
        run_sync_report(&cfg, args.dry_run, args.force, &log).await
    };

    match result {
        Ok(_) => ExitCode::SUCCESS,
        Err(err) => {
            if err.is_auth_error() {
                log.error(format!("凭证错误: {err}"));
                ExitCode::from(2)
            } else {
                log.error(format!("同步失败: {err}"));
                ExitCode::from(1)
            }
        }
    }
}
