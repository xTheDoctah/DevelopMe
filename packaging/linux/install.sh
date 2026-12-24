#!/bin/sh
# Compila Fucina e la installa per l'utente attuale, senza permessi di amministratore.
set -eu
cd "$(dirname "$0")/../.."
data="${XDG_DATA_HOME:-$HOME/.local/share}"
bin="$HOME/.local/bin"
target="${CARGO_TARGET_DIR:-target}"

cargo build --release --locked

install -Dm755 "$target/release/fucina" "$bin/fucina"
install -Dm644 packaging/linux/fucina.svg "$data/icons/hicolor/scalable/apps/fucina.svg"
# Il menu può non avere ~/.local/bin nel PATH: serve il percorso completo.
mkdir -p "$data/applications"
sed "s|^Exec=fucina|Exec=\"$bin/fucina\"|" packaging/linux/fucina.desktop > "$data/applications/fucina.desktop"
update-desktop-database "$data/applications" 2>/dev/null || true
gtk-update-icon-cache -qt "$data/icons/hicolor" 2>/dev/null || true
echo "Installata: $bin/fucina"
