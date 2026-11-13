#!/usr/bin/env bash
# Builds Folio and installs it for the current user (no root needed).
#   ./install.sh            build + install
#   ./install.sh uninstall  remove everything this script installed
set -euo pipefail

cd "$(dirname "$0")"

BIN_DIR="${XDG_BIN_HOME:-$HOME/.local/bin}"
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}"
APP_DIR="$DATA_DIR/applications"
ICON_DIR="$DATA_DIR/icons/hicolor"

refresh() {
    update-desktop-database "$APP_DIR" 2>/dev/null || true
    gtk-update-icon-cache -q -t "$ICON_DIR" 2>/dev/null || true
    kbuildsycoca6 --noincremental >/dev/null 2>&1 || true
}

if [[ "${1:-}" == "uninstall" ]]; then
    rm -f "$BIN_DIR/folio" "$APP_DIR/folio.desktop" \
        "$ICON_DIR/scalable/apps/folio.svg" "$ICON_DIR/256x256/apps/folio.png"
    refresh
    echo "Folio uninstalled."
    exit 0
fi

cargo build --release

install -Dm755 target/release/folio "$BIN_DIR/folio"
install -Dm644 assets/folio.svg "$ICON_DIR/scalable/apps/folio.svg"
install -Dm644 assets/folio.png "$ICON_DIR/256x256/apps/folio.png"
install -Dm644 /dev/stdin "$APP_DIR/folio.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Folio
GenericName=Markdown Reader
Comment=Read Markdown documents with diagrams, outline and live reload
Exec=$BIN_DIR/folio %f
Icon=folio
Terminal=false
Categories=Office;Viewer;
MimeType=text/markdown;text/x-markdown;inode/directory;
Keywords=markdown;md;reader;viewer;mermaid;
StartupWMClass=folio
EOF

refresh
echo "Installed Folio to $BIN_DIR/folio"
