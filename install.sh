#!/usr/bin/env bash
# OpenCode Unlimited installer for Debian / Ubuntu Linux.
# Desktop session: installs the tray window app.
# Headless server: installs a systemd user service (or a background process fallback).
set -euo pipefail

REPO="ndaju/opencode-unlimited"
INSTALL_DIR="${OPENCODE_UNLIMITED_HOME:-$HOME/.local/share/opencode-unlimited}"
BIN_DIR="$HOME/.local/bin"
MODE="${1:-auto}"

say() { printf '\033[1;36m==>\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33m[warn]\033[0m %s\n' "$*"; }
die() { printf '\033[1;31m[error]\033[0m %s\n' "$*" >&2; exit 1; }

if [ "$(uname -s)" != "Linux" ]; then
  die "This installer is for Linux (Debian/Ubuntu)."
fi

SUDO=""
if [ "$(id -u)" -ne 0 ]; then
  if command -v sudo >/dev/null 2>&1; then SUDO="sudo"; fi
fi

apt_install() {
  if command -v apt-get >/dev/null 2>&1; then
    $SUDO apt-get update -qq >/dev/null 2>&1 || true
    for pkg in "$@"; do
      $SUDO apt-get install -y -qq "$pkg" >/dev/null 2>&1 || true
    done
  fi
}

say "Checking prerequisites"
if ! command -v curl >/dev/null 2>&1; then
  apt_install curl ca-certificates
fi
command -v curl >/dev/null 2>&1 || die "curl is required."

if ! command -v unzip >/dev/null 2>&1 && [ ! -x "$HOME/.bun/bin/bun" ] && ! command -v bun >/dev/null 2>&1; then
  say "Installing unzip (needed by the Bun installer)"
  apt_install unzip
fi

if ! command -v bun >/dev/null 2>&1 && [ ! -x "$HOME/.bun/bin/bun" ]; then
  say "Installing Bun"
  curl -fsSL https://bun.sh/install | bash
  export BUN_INSTALL="${BUN_INSTALL:-$HOME/.bun}"
  export PATH="$BUN_INSTALL/bin:$PATH"
fi
command -v bun >/dev/null 2>&1 || [ -x "$HOME/.bun/bin/bun" ] || die "Bun install failed."

say "Downloading OpenCode Unlimited"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
URL="https://github.com/$REPO/releases/latest/download/opencode-unlimited-linux-x64.tar.gz"
curl -fsSL "$URL" -o "$TMP/pkg.tar.gz" || die "Download failed: $URL"
tar -xzf "$TMP/pkg.tar.gz" -C "$TMP"

mkdir -p "$INSTALL_DIR" "$BIN_DIR"
cp "$TMP/unlimited-ui" "$TMP/unlimited-ui-server" "$TMP/opencode-limit-proxy.mjs" "$TMP/opencode.json" "$INSTALL_DIR/"
chmod +x "$INSTALL_DIR/unlimited-ui" "$INSTALL_DIR/unlimited-ui-server"
# Keep existing user config on reinstall.
[ -f "$INSTALL_DIR/keys.json" ] || printf '[]\n' > "$INSTALL_DIR/keys.json"
[ -f "$INSTALL_DIR/proxies.json" ] || printf '[]\n' > "$INSTALL_DIR/proxies.json"

# Launcher
cat > "$BIN_DIR/opencode-unlimited" <<EOF
#!/usr/bin/env bash
DIR="$INSTALL_DIR"
if [ "\${1:-}" = "--server" ] || [ -z "\${DISPLAY:-}\${WAYLAND_DISPLAY:-}" ]; then
  exec "\$DIR/unlimited-ui-server" "\$@"
fi
exec "\$DIR/unlimited-ui" "\$@"
EOF
chmod +x "$BIN_DIR/opencode-unlimited"

# Decide desktop vs headless.
IS_DESKTOP=0
case "$MODE" in
  desktop) IS_DESKTOP=1 ;;
  headless|server) IS_DESKTOP=0 ;;
  auto)
    if [ -n "${DISPLAY:-}" ] || [ -n "${WAYLAND_DISPLAY:-}" ]; then IS_DESKTOP=1; fi
    ;;
  *) die "Usage: install.sh [auto|desktop|headless]" ;;
esac

if [ "$IS_DESKTOP" = "1" ]; then
  say "Installing desktop autostart entry"
  # GUI binary needs WebKitGTK / GTK / AppIndicator at runtime.
  missing="$(ldd "$INSTALL_DIR/unlimited-ui" 2>/dev/null | grep 'not found' || true)"
  if [ -n "$missing" ]; then
    say "Installing WebView runtime libraries"
    apt_install libwebkit2gtk-4.1-0 libgtk-3-0 libayatana-appindicator3-1 librsvg2-2
  fi
  mkdir -p "$HOME/.config/autostart"
  cat > "$HOME/.config/autostart/opencode-unlimited.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=OpenCode Unlimited
Comment=Local OpenCode Zen proxy panel
Exec="$INSTALL_DIR/unlimited-ui"
Terminal=false
X-GNOME-Autostart-enabled=true
EOF
  say "Starting OpenCode Unlimited"
  nohup "$INSTALL_DIR/unlimited-ui" >/dev/null 2>&1 &
  say "Done. A window and tray icon should appear."
  say "Close the window to keep it running in the tray."
else
  say "Installing headless server service"
  UNIT_DIR="$HOME/.config/systemd/user"
  mkdir -p "$UNIT_DIR"
  cat > "$UNIT_DIR/opencode-unlimited.service" <<EOF
[Unit]
Description=OpenCode Unlimited proxy + panel API
After=network-online.target

[Service]
Type=simple
WorkingDirectory=$INSTALL_DIR
ExecStart=$INSTALL_DIR/unlimited-ui-server --server --no-browser
Restart=always
RestartSec=3
Environment=PATH=$HOME/.bun/bin:/usr/local/bin:/usr/bin:/bin

[Install]
WantedBy=default.target
EOF
  if command -v systemctl >/dev/null 2>&1 && systemctl --user show-environment >/dev/null 2>&1; then
    systemctl --user daemon-reload
    systemctl --user enable --now opencode-unlimited.service
    loginctl enable-linger "$USER" >/dev/null 2>&1 || true
    say "systemd user service enabled: opencode-unlimited.service"
  else
    warn "systemd --user is not available here; starting in the background."
    pkill -f "$INSTALL_DIR/unlimited-ui-server" >/dev/null 2>&1 || true
    nohup "$INSTALL_DIR/unlimited-ui-server" --server --no-browser >/dev/null 2>&1 &
  fi
  say "Done. Control panel API: http://127.0.0.1:8790"
  say "From your PC use an SSH tunnel: ssh -L 8790:127.0.0.1:8790 $USER@<server>"
  say "Then open http://127.0.0.1:8790 in your browser."
fi

say "Proxy endpoint: http://127.0.0.1:8787"
say "Installed to: $INSTALL_DIR"
