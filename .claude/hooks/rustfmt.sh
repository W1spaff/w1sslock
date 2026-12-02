#!/bin/sh
# PostToolUse hook: format a Rust file right after Claude edits it.
# Settings come from app/src-tauri/rustfmt.toml (rustfmt finds it from the file's folder).
f=$(jq -r '.tool_input.file_path // empty')
case "$f" in
  *.rs) [ -f "$f" ] && rustfmt --edition 2021 "$f" 2>&1 >/dev/null | head -5 >&2 ;;
esac
exit 0
