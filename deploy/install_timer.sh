#!/usr/bin/env bash
# 一键安装 Linux 每日自动同步定时任务（自动使用当前目录、.venv 和 .env 中的 AUTO_SYNC_TIME）。
# 用法：
#   bash deploy/install_timer.sh --user     # 推荐：当前用户 systemd timer（无需 sudo）
#   bash deploy/install_timer.sh --system   # 服务器系统级 systemd timer（需要 sudo）
#   bash deploy/install_timer.sh --cron     # 无 systemd 环境时写入 crontab
#   bash deploy/install_timer.sh --remove   # 卸载用户级 systemd timer

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
PYTHON_BIN="${PROJECT_DIR}/.venv/bin/python"
if [[ ! -x "${PYTHON_BIN}" ]]; then
  PYTHON_BIN="$(command -v python3)"
fi

MODE="${1:---user}"

if [[ "${MODE}" == "--remove" ]]; then
  systemctl --user disable --now netease2apple.timer 2>/dev/null || true
  rm -f "${HOME}/.config/systemd/user/netease2apple.service" \
        "${HOME}/.config/systemd/user/netease2apple.timer"
  systemctl --user daemon-reload 2>/dev/null || true
  echo "已卸载用户级 netease2apple.timer。"
  exit 0
fi

SYNC_TIME="$("${PYTHON_BIN}" -c "
from pathlib import Path
import sys
sys.path.insert(0, '${PROJECT_DIR}')
from config import load_config
cfg = load_config(Path('${PROJECT_DIR}/.env'))
print(cfg.auto_sync_time)
")"

if [[ ! "${SYNC_TIME}" =~ ^([01][0-9]|2[0-3]):([0-5][0-9])$ ]]; then
  echo "错误：AUTO_SYNC_TIME=${SYNC_TIME} 格式无效，请改为 HH:MM（如 06:10）。" >&2
  exit 1
fi

HOUR="${SYNC_TIME%%:*}"
MINUTE="${SYNC_TIME##*:}"

if [[ "${MODE}" == "--cron" ]]; then
  LINE="$((10#${MINUTE})) $((10#${HOUR})) * * * cd ${PROJECT_DIR} && ${PYTHON_BIN} sync.py >> ${PROJECT_DIR}/sync.log 2>&1 # 163music2Apple"
  (crontab -l 2>/dev/null | grep -v "163music2Apple" || true; echo "${LINE}") | crontab -
  echo "已写入 crontab：每天 ${SYNC_TIME} 自动执行（日志：${PROJECT_DIR}/sync.log）"
  crontab -l | grep "163music2Apple"
  exit 0
fi

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "${TMP_DIR}"' EXIT

"${PYTHON_BIN}" -c "
from pathlib import Path
import sys
sys.path.insert(0, '${PROJECT_DIR}')
from scheduler import format_systemd_unit
svc, tmr = format_systemd_unit(Path('${PROJECT_DIR}'), Path('${PYTHON_BIN}'), '${SYNC_TIME}')
Path('${TMP_DIR}/netease2apple.service').write_text(svc, encoding='utf-8')
Path('${TMP_DIR}/netease2apple.timer').write_text(tmr, encoding='utf-8')
"

if [[ "${MODE}" == "--system" ]]; then
  sudo cp "${TMP_DIR}/netease2apple.service" /etc/systemd/system/netease2apple.service
  sudo cp "${TMP_DIR}/netease2apple.timer" /etc/systemd/system/netease2apple.timer
  sudo systemctl daemon-reload
  sudo systemctl enable --now netease2apple.timer
  echo "已启用系统级定时器（每天 ${SYNC_TIME}，含错过自动补跑 Persistent=true）："
  systemctl list-timers netease2apple.timer --no-pager
elif [[ "${MODE}" == "--user" ]]; then
  USER_DIR="${HOME}/.config/systemd/user"
  mkdir -p "${USER_DIR}"
  cp "${TMP_DIR}/netease2apple.service" "${USER_DIR}/netease2apple.service"
  cp "${TMP_DIR}/netease2apple.timer" "${USER_DIR}/netease2apple.timer"
  systemctl --user daemon-reload
  systemctl --user enable --now netease2apple.timer
  echo "已启用用户级定时器（每天 ${SYNC_TIME}，含错过自动补跑 Persistent=true）："
  systemctl --user list-timers netease2apple.timer --no-pager
  echo "提示：如需服务器注销登录后仍运行，可执行：loginctl enable-linger ${USER}"
else
  echo "未知参数: ${MODE}（可选：--user | --system | --cron | --remove）" >&2
  exit 1
fi
