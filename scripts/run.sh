#!/bin/sh
set -eu

cd -- "$(dirname -- "$0")/.."
case "$(uname -s)" in
  Darwin) exec python3 scripts/dev.py "$@" ;;
  MINGW*|MSYS*)
    if command -v py >/dev/null 2>&1; then
      exec py -3 scripts/dev.py "$@"
    fi
    exec python scripts/dev.py "$@"
    ;;
  *) echo "Use macOS or Git Bash on Windows." >&2; exit 1 ;;
esac
