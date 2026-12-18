#!/usr/bin/env bash
# Removes OpenCode Unlimited for the current user.
set -euo pipefail

INSTALL_DIR="${OPENCODE_UNLIMITED_HOME:-$HOME/.local/share/opencode-unlimited}"

if command -v systemctl >/dev/null 2>&1 && systemctl --user show-environment >/dev/null 2>&1; then
  systemctl --user disable --now opencode-unlimited.service >/dev/null 2>&1 || true
fi
pkill -f "$INSTALL_DIR/unlimited-ui" >/dev/null 2>&1 || true

rm -f "$HOME/.local/bin/opencode-unlimited"
rm -f "$HOME/.config/autostart/opencode-unlimited.desktop"
rm -f "$HOME/.config/systemd/user/opencode-unlimited.service"
if command -v systemctl >/dev/null 2>&1 && systemctl --user show-environment >/dev/null 2>&1; then
  systemctl --user daemon-reload >/dev/null 2>&1 || true
fi
rm -rf "$INSTALL_DIR"

echo "OpenCode Unlimited removed."
