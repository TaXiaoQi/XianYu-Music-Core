#!/usr/bin/env bash
# ============================================================
#   弦予音乐 Core · 一键清理脚本（Linux/macOS）
#   用法：
#     bash 清理构建缓存.sh          # 清理构建缓存
#     bash 清理构建缓存.sh --yes    # 跳过确认，直接执行
#   说明：
#     - 只清理 cargo target（构建产物，自动重建），源码/.git 不动
# ============================================================
set -u

cd "$(dirname "$0")" || exit 1
ROOT="$(pwd)"

ASSUME_YES=0
for arg in "$@"; do
  case "$arg" in
    --yes|-y) ASSUME_YES=1 ;;
    -h|--help)
      sed -n '2,10p' "$0" | sed 's/^# \{0,2\}//'
      exit 0
      ;;
  esac
done

size_of() {
  if [ -e "$1" ]; then du -sh "$1" 2>/dev/null | cut -f1; else echo "-"; fi
}

echo "============================================"
echo "  弦予音乐 Core · 一键清理"
echo "  项目目录：$ROOT"
echo "============================================"
echo

ITEMS=()
[ -d "$ROOT/target" ]      && ITEMS+=("$ROOT/target|Rust 构建缓存（cargo target，各 profile 产物）")
for d in "$ROOT"/target/flycheck* "$ROOT/target/tmp"; do
  [ -d "$d" ] && ITEMS+=("$d|rust-analyzer 检查暂存")
done

if [ ${#ITEMS[@]} -eq 0 ]; then
  echo "没有发现可清理的内容，环境已是干净状态。"
  exit 0
fi

echo "将清理以下内容："
echo
for item in "${ITEMS[@]}"; do
  path="${item%%|*}"; desc="${item#*|}"
  printf "  · %-14s %s\n" "$(size_of "$path")" "$desc"
done
echo
echo "保留不动：src/、examples/、tests/、.git"
echo

if [ "$ASSUME_YES" -ne 1 ]; then
  printf "确认清理？[y/N] "
  read -r answer
  case "$answer" in
    y|Y|yes|YES) ;;
    *) echo "已取消。"; exit 0 ;;
  esac
  echo
fi

STEP=0
TOTAL=${#ITEMS[@]}
for item in "${ITEMS[@]}"; do
  STEP=$((STEP + 1))
  path="${item%%|*}"; desc="${item#*|}"
  echo "[$STEP/$TOTAL] 清理：$desc"
  rm -rf "$path"
  echo "      完成"
done

echo
echo "============================================"
echo "  清理完成！cargo build 重新构建。"
echo "============================================"
