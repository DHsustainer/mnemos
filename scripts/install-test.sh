#!/usr/bin/env bash
# Test de regresión de `scripts/install.sh`.
#
# El instalador solo se ejecuta de una forma en el mundo real —`curl … | bash`— y esa
# es justamente la que nunca se probaba. Los dos fallos que motivaron este fichero solo
# aparecen ahí:
#
#   1. `read` leía del pipe (es decir, del propio script) en vez de del terminal, así que
#      cada pregunta se comía la línea siguiente del instalador.
#   2. Sin release publicada, `set -euo pipefail` mataba el script en silencio absoluto
#      justo donde había un mensaje de error escrito para ese caso.
#
# Los dos se ven ejecutando el instalador **por un pipe y sin terminal**, que es lo que
# hace este test. No descarga nada: `curl` se sustituye por un doble.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
INSTALLER="${HERE}/install.sh"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

fail() { printf '  ✗ %s\n' "$*" >&2; exit 1; }
pass() { printf '  ✓ %s\n' "$*"; }

# `curl` de mentira: contesta vacío a todo, como si no hubiera red ni releases.
mkdir -p "$WORK/bin"
cat > "$WORK/bin/curl" <<'STUB'
#!/usr/bin/env bash
exit 22
STUB
chmod +x "$WORK/bin/curl"

run_piped() { # run_piped <HOME> — ejecuta el instalador por un pipe, sin tty
  cat "$INSTALLER" | env -i \
    HOME="$1" PATH="$WORK/bin:/usr/bin:/bin" TERM=dumb \
    bash 2>&1 || true
}

# ── 1. Sin release publicada, el fallo se explica ─────────────────────────────
mkdir -p "$WORK/home-limpio"
out=$(run_piped "$WORK/home-limpio")
grep -q "Could not fetch latest release tag" <<<"$out" \
  || fail $'sin release, el instalador debe decir por qué falla y no morir mudo. Salida:\n'"$out"
pass "sin release publicada, falla con un mensaje"

# ── 2. Las preguntas no se comen el script ────────────────────────────────────
# Con un `mnemos` ya instalado el instalador pregunta "Overwrite?" ANTES de descargar
# nada. Si esa pregunta lee del pipe se traga la línea que decide qué hacer con la
# respuesta, y "Aborted." no se imprime jamás: el instalador sigue adelante y sobrescribe
# sin permiso. Que aparezca "Aborted." es la prueba de que la pregunta fue a /dev/tty.
mkdir -p "$WORK/home-con-mnemos/.local/bin"
cat > "$WORK/home-con-mnemos/.local/bin/mnemos" <<'STUB'
#!/usr/bin/env bash
echo "mnemos 0.0.0-test"
STUB
chmod +x "$WORK/home-con-mnemos/.local/bin/mnemos"
out=$(cat "$INSTALLER" | env -i \
        HOME="$WORK/home-con-mnemos" \
        PATH="$WORK/home-con-mnemos/.local/bin:$WORK/bin:/usr/bin:/bin" \
        TERM=dumb bash 2>&1 || true)
grep -q "Existing install detected" <<<"$out" \
  || fail $'no detectó la instalación previa. Salida:\n'"$out"
grep -q "Aborted." <<<"$out" \
  || fail $'la pregunta "Overwrite?" se comió la línea siguiente del script: sin tty debe abortar. Salida:\n'"$out"
grep -q "Downloading" <<<"$out" \
  && fail $'abortó pero siguió descargando. Salida:\n'"$out"
pass "las preguntas no consumen el propio script"

# ── 3. Instalación completa, sin red ──────────────────────────────────────────
# Los dos casos anteriores fallan antes de llegar al asistente, y el asistente es donde
# está el problema de verdad: sus preguntas están a nivel superior del script, así que un
# `read` que lea del pipe se traga la línea que va justo detrás —`IDENTITY="${IDENTITY:-mnemos}"`,
# por ejemplo— y el instalador escribe un config con basura o directamente no lo escribe.
# (En la pregunta "Overwrite?" no se nota: está dentro de un `if`, que bash parsea entero
# antes de ejecutarlo, así que ahí las líneas ya están a salvo. Por eso hace falta llegar
# hasta aquí para verlo.)
#
# Este caso instala de principio a fin con `curl` y `mnemos` de mentira: sin red, sin
# release y sin binario real. Es la única prueba de que el camino que anuncia el README
# —`curl … | bash`— termina en un Mnemos configurado.
HOME3="$WORK/home-instalacion"
mkdir -p "$HOME3"

# `mnemos` de mentira: lo justo para que el instalador pueda terminar.
cat > "$WORK/bin/mnemos-fake" <<'FAKE'
#!/usr/bin/env bash
for arg in "$@"; do
  case "$arg" in
    --version) echo "mnemos 0.0.0-test"; exit 0 ;;
    generate)  echo "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"; exit 0 ;;
    init)      echo "initialised"; exit 0 ;;
  esac
done
exit 0
FAKE
chmod +x "$WORK/bin/mnemos-fake"

# `curl` de mentira: contesta la release, sirve el binario y niega todo lo demás.
cat > "$WORK/bin/curl" <<STUB
#!/usr/bin/env bash
out=""; url=""
while [ \$# -gt 0 ]; do
  case "\$1" in
    -o) out="\$2"; shift 2 ;;
    -*) shift ;;
    *)  url="\$1"; shift ;;
  esac
done
case "\$url" in
  *api.github.com*releases/latest) echo '{ "tag_name": "v0.0.0-test" }'; exit 0 ;;
  *.sha256)
    # Sin el fichero con-checksum, la release no publica checksum (caso 4).
    [ -f "$WORK/con-checksum" ] || exit 22
    sha256sum "$WORK/bin/mnemos-fake" | awk '{print \$1 "  mnemos"}' > "\$out"; exit 0 ;;
  *releases/download/*)            cp "$WORK/bin/mnemos-fake" "\$out"; exit 0 ;;
  *)                               exit 22 ;;
esac
STUB
chmod +x "$WORK/bin/curl"

touch "$WORK/con-checksum"
out=$(run_piped "$HOME3")
cfg="$HOME3/.mnemos/mnemos/config.yaml"

grep -q "Checksum verified" <<<"$out" \
  || fail $'no verificó el checksum de la descarga. Salida:\n'"$out"

grep -q "Mnemos is ready!" <<<"$out" \
  || fail $'la instalación no llegó al final. Salida:\n'"$out"
[ -x "$HOME3/.local/bin/mnemos" ] \
  || fail "el binario no quedó instalado en ~/.local/bin/mnemos"
[ -f "$cfg" ] \
  || fail $'no se escribió el config. Salida:\n'"$out"
grep -q '^identity: "mnemos"$' "$cfg" \
  || fail $'el config no tiene la identidad por defecto. Config:\n'"$(cat "$cfg")"
grep -q '^  kind: fastembed$' "$cfg" \
  || fail $'el config no activó el embedder por defecto. Config:\n'"$(cat "$cfg")"
grep -q '^  encryption_key: "0123456789abcdef' "$cfg" \
  || fail $'el config no guardó la clave de cifrado. Config:\n'"$(cat "$cfg")"
[ "$(stat -c '%a' "$cfg" 2>/dev/null || stat -f '%Lp' "$cfg")" = "600" ] \
  || fail "el config lleva la clave de cifrado y no quedó privado (600)"
pass "instalación completa por pipe: binario verificado, config privado y asistente"

# ── 4. Sin checksum no se instala ─────────────────────────────────────────────
# Antes se avisaba y se seguía, y eso anulaba la comprobación: a quien pudiera cambiar el
# binario de la release le bastaba con quitar también el .sha256.
rm -f "$WORK/con-checksum"
HOME4="$WORK/home-sin-checksum"
mkdir -p "$HOME4"
out=$(run_piped "$HOME4")
grep -q "cannot be verified" <<<"$out" \
  || fail $'sin checksum publicado debe negarse a instalar. Salida:\n'"$out"
[ ! -e "$HOME4/.local/bin/mnemos" ] \
  || fail "instaló un binario que no pudo verificar"
pass "sin checksum publicado, no instala"

printf '\n  install.sh: 4/4\n'
