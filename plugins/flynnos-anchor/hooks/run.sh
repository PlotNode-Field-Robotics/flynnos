#!/bin/sh
# Runs the flynnos-anchor binary for a Claude Code hook (stdin is the event).
# Looks for the binary in the plugin's own bin/ folder first (only when Claude
# Code names the plugin root, never a folder relative to the working directory,
# which could be an untrusted repo), then on PATH. If it is not installed, say
# so once in a one-line message (not on Stop: pass "quiet") and exit 0 so the
# work is never blocked.
bin=""
if [ -n "${CLAUDE_PLUGIN_ROOT:-}" ] && [ -x "${CLAUDE_PLUGIN_ROOT}/bin/flynnos-anchor" ]; then
  bin="${CLAUDE_PLUGIN_ROOT}/bin/flynnos-anchor"
else
  bin=$(command -v flynnos-anchor) || bin=""
fi
if [ -z "$bin" ]; then
  if [ "${1:-}" != "quiet" ]; then
    echo '{"systemMessage":"FlynnOS anchor: the flynnos-anchor binary is not installed, so no brief reminder was added. Install it (see the plugin README)."}'
  fi
  exit 0
fi
exec "$bin" hook
