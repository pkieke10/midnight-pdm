#!/usr/bin/env bash
# Midnight PDM — user-level installer (Linux)
#
# Builds pdm-daemon / pdm-cli / pdm-ui in release mode and installs them to
# $PREFIX/bin (default ~/.local/bin), plus a .desktop entry so pdm-ui shows
# up in your application menu.
#
# Usage:
#   ./install.sh                 # user install (no sudo)
#   PREFIX=/usr/local ./install.sh   # system-wide (needs sudo for /usr/local)
#   SKIP_BUILD=1 ./install.sh    # reinstall binaries already built
set -euo pipefail

PREFIX="${PREFIX:-$HOME/.local}"
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$REPO_ROOT"

say() { printf '\033[1;34m==>\033[0m %s\n' "$*"; }

# --- build -----------------------------------------------------------------
# Build the web UI if Node is available and dist is missing — pdm-server
# embeds webui/dist at compile time (build.rs falls back to a stub page).
if [ ! -f webui/dist/index.html ] && command -v npm >/dev/null 2>&1; then
    say "Building web UI (webui/dist missing)"
    (cd webui && npm ci && npm run build)
elif [ ! -f webui/dist/index.html ]; then
    say "NOTE: webui/dist missing and npm not found — pdm-server will embed the stub UI page"
fi

if [ "${SKIP_BUILD:-0}" != "1" ]; then
    say "Building release binaries (pdm-daemon, pdm-cli, pdm-ui)"
    cargo build --release -p pdm-daemon -p pdm-cli -p pdm-ui
fi

# --- install binaries ------------------------------------------------------
BIN_DIR="$PREFIX/bin"
mkdir -p "$BIN_DIR"
for bin in pdm-daemon pdm-cli pdm-ui; do
    install -m 755 "target/release/$bin" "$BIN_DIR/$bin"
done
say "Installed binaries to $BIN_DIR"

# --- icons -----------------------------------------------------------------
ICON_SVG_DIR="$PREFIX/share/icons/hicolor/scalable/apps"
ICON_PNG_DIR="$PREFIX/share/icons/hicolor/256x256/apps"
mkdir -p "$ICON_SVG_DIR" "$ICON_PNG_DIR"
install -m 644 assets/midnight-pdm.svg "$ICON_SVG_DIR/midnight-pdm.svg"
install -m 644 assets/midnight-pdm-256.png "$ICON_PNG_DIR/midnight-pdm.png"

# --- .desktop entry ---------------------------------------------------------
APP_DIR="$PREFIX/share/applications"
mkdir -p "$APP_DIR"
cat > "$APP_DIR/midnight-pdm.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Midnight PDM
GenericName=CAD File Vault & Sync
Comment=File locking, versioning and sync for CAD project files
Exec=$BIN_DIR/pdm-ui
Icon=midnight-pdm
Terminal=false
Categories=Utility;FileTools;
Keywords=pdm;cad;solidworks;vault;sync;version;
StartupNotify=true
EOF
chmod 644 "$APP_DIR/midnight-pdm.desktop"

# refresh desktop database if available
command -v update-desktop-database >/dev/null 2>&1 && \
    update-desktop-database "$APP_DIR" 2>/dev/null || true

say "Installed desktop entry — 'Midnight PDM' should appear in your app menu."

# --- PATH check --------------------------------------------------------------
case ":$PATH:" in
    *":$BIN_DIR:"*) ;;
    *)
        say "NOTE: $BIN_DIR is not on your PATH."
        if [ "$PREFIX" = "$HOME/.local" ]; then
            say "Add this to your shell rc (~/.bashrc / ~/.zshrc / config.fish):"
            say "    export PATH=\"\$HOME/.local/bin:\$PATH\""
        else
            say "Add $BIN_DIR to PATH or invoke binaries by absolute path."
        fi
        ;;
esac

cat <<'EOF'

Done. Next steps:

  1. Launch 'Midnight PDM' from your app menu (or run: pdm-ui)
     — the setup wizard runs automatically on first launch.
  2. Or configure from CLI:
       pdm-cli setup --server https://your-server:8443 \
           --token <token> --username <you> --vault /path/to/vault
  3. Start the sync daemon:
       pdm-daemon &
     (or install deploy/pdm-daemon.service as a systemd user unit)

EOF
