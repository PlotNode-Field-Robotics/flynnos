#!/bin/sh
# Runs the flynnos-anchor binary for a Claude Code hook (stdin is the event).
# Looks for the binary in the plugin's own bin/ folder first, then on PATH.
# If it is not installed, say so out loud (a one-line message to the user)
# instead of failing silently, and exit 0 so the work is never blocked.
bin="${CLAUDE_PLUGIN_ROOT:-.}/bin/flynnos-anchor"
if [ ! -x "$bin" ]; then
  bin=$(command -v flynnos-anchor) || {
    echo '{"systemMessage":"FlynnOS anchor: the flynnos-anchor binary is not installed, so no brief reminder was added. Install it (see the plugin README)."}'
    exit 0
  }
fi
exec "$bin" hook
