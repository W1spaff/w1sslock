#!/bin/bash
# Opens NewsLab. If it already runs in the background (autostart), just opens the page.
cd "$(dirname "$0")"
if lsof -nP -iTCP:4600 -sTCP:LISTEN >/dev/null 2>&1; then
  open http://localhost:4600
  exit 0
fi
(sleep 2; open http://localhost:4600) &
caffeinate -i ruby server.rb
