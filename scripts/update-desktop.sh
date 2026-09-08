#!/usr/bin/env bash
# Mantiene la app de escritorio de Mnemos en la última versión publicada.
#
# ¿Por qué esto y no el auto-updater de Tauri? Porque con el repositorio privado el
# updater no puede funcionar: su endpoint es
# `https://github.com/<repo>/releases/latest/download/latest.json`, y en un repo privado
# eso es un 404 sin token — que es exactamente lo mismo que rompe `install.sh`. Un binario
# no puede llevar dentro una credencial, así que la actualización automática de verdad
# necesita releases públicas (o servidas desde otro sitio). Mientras tanto, este script
# hace el mismo trabajo usando `gh`, que sí tiene tu token.
#
#   scripts/update-desktop.sh            # actualiza si hay algo nuevo
#   scripts/update-desktop.sh --check    # solo mira y dice; no toca nada
#
# No necesita root: instala en ~/.local/bin, que es lo que lanza el menú.
set -euo pipefail

REPO="${MNEMOS_REPO:-DHsustainer/mnemos}"
BIN_DIR="${HOME}/.local/bin"
DESKTOP_BIN="${BIN_DIR}/mnemos-desktop"
# La app es una GUI: `--version` abriría una ventana en vez de contestar, así que la
# versión instalada se anota aquí al instalarla. Es el marcador, no una fuente de verdad
# sobre el binario — si alguien lo sustituye a mano, esto se queda desfasado.
STATE_DIR="${HOME}/.local/share/mnemos"
VERSION_FILE="${STATE_DIR}/desktop-version"

if [ -t 1 ]; then
  BOLD="\033[1m"; GREEN="\033[32m"; YELLOW="\033[33m"; RED="\033[31m"; DIM="\033[2m"; RESET="\033[0m"
else
  BOLD=""; GREEN=""; YELLOW=""; RED=""; DIM=""; RESET=""
fi
info()  { printf "  → %s\n" "$*"; }
ok()    { printf "${GREEN}  ✓${RESET} %s\n" "$*"; }
warn()  { printf "${YELLOW}  ⚠${RESET} %s\n" "$*"; }
fatal() { printf "${RED}  ✗${RESET} %s\n" "$*" >&2; exit 1; }

CHECK_ONLY=no
[ "${1:-}" = "--check" ] && CHECK_ONLY=yes

command -v gh >/dev/null 2>&1 || fatal "hace falta el CLI \`gh\` (el repo es privado, así que la descarga necesita tu token)"
gh auth status >/dev/null 2>&1 || fatal "\`gh\` no está autenticado — ejecuta: gh auth login"

LATEST=$(gh release view --repo "$REPO" --json tagName -q .tagName 2>/dev/null || true)
[ -n "$LATEST" ] || fatal "no hay ninguna release publicada en $REPO"
INSTALLED=$(cat "$VERSION_FILE" 2>/dev/null || echo "")

printf "\n${BOLD}  Mnemos escritorio${RESET}\n"
info "instalada: ${INSTALLED:-desconocida}"
info "última:    ${LATEST}"

if [ "$INSTALLED" = "$LATEST" ]; then
  ok "ya está al día"
  exit 0
fi

if [ "$CHECK_ONLY" = yes ]; then
  warn "hay una versión nueva (${LATEST}) — ejecuta este script sin --check para instalarla"
  exit 0
fi

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

# El .deb es el paquete oficial de Linux; se extrae en vez de instalarse con dpkg para no
# necesitar root ni pelearse con el paquete del sistema.
info "descargando el paquete de ${LATEST}…"
gh release download "$LATEST" --repo "$REPO" -p '*_amd64.deb' -D "$TMP" >/dev/null 2>&1 \
  || fatal "no se pudo descargar el .deb de ${LATEST}"
DEB=$(find "$TMP" -maxdepth 1 -name '*_amd64.deb' | head -1)
[ -n "$DEB" ] || fatal "la release ${LATEST} no trae ningún .deb de Linux"

dpkg-deb -x "$DEB" "$TMP/x" || fatal "no se pudo extraer $DEB"
NEW="$TMP/x/usr/bin/mnemos-desktop"
[ -f "$NEW" ] || fatal "el paquete no contiene usr/bin/mnemos-desktop"

# Nada se sustituye sin dejar el anterior a mano: si la versión nueva no arranca, el
# rollback es un `mv`.
mkdir -p "$BIN_DIR" "$STATE_DIR"
if [ -f "$DESKTOP_BIN" ]; then
  cp "$DESKTOP_BIN" "${DESKTOP_BIN}.previa"
  info "la versión anterior queda en ${DESKTOP_BIN}.previa"
fi
install -m 755 "$NEW" "$DESKTOP_BIN"
printf '%s\n' "$LATEST" > "$VERSION_FILE"
ok "instalada ${LATEST} en ${DESKTOP_BIN}"

if ldd "$DESKTOP_BIN" 2>/dev/null | grep -q "not found"; then
  warn "faltan bibliotecas del sistema — mira: ldd ${DESKTOP_BIN} | grep 'not found'"
fi

# La app y el CLI comparten la misma base de datos. Que se separen es justo cómo se llega
# a una app de julio abriendo la base de un binario de septiembre.
CLI_VER=$("${BIN_DIR}/mnemos" --version 2>/dev/null | awk '{print $2}' || true)
if [ -n "$CLI_VER" ] && [ "v${CLI_VER}" != "$LATEST" ]; then
  warn "el CLI está en ${CLI_VER} y la app en ${LATEST}: comparten base de datos, conviene alinearlos."
  printf "    ${DIM}cargo build --release -p mnemos-cli --features fastembed${RESET}\n"
fi

printf "\n  ${DIM}Reinicia la app para usar la versión nueva.${RESET}\n\n"
