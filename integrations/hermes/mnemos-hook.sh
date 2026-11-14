#!/usr/bin/env bash
# Mnemos para Hermes: graba cada mensaje tuyo (pre_llm_call) y cada respuesta
# (post_llm_call) en tu memoria local. Hermes pasa un JSON por stdin con session_id, cwd
# y extra.user_message / extra.assistant_response. Nunca falla hacia fuera ni escribe
# en stdout: en pre_llm_call, lo que se imprime se inyectaría en el prompt.
#
# Instalación: ver integrations/hermes/README.md.
in=$(cat)
bin="${MNEMOS_BIN:-$HOME/.local/bin/mnemos}"
event=$(jq -r '.hook_event_name // empty' <<<"$in" 2>/dev/null)
case "$event" in
  pre_llm_call)  role=user;      field=.extra.user_message ;;
  post_llm_call) role=assistant; field=.extra.assistant_response ;;
  *) exit 0 ;;
esac
sid=$(jq -r '.session_id // empty' <<<"$in" 2>/dev/null)
cwd=$(jq -r '.cwd // empty' <<<"$in" 2>/dev/null)
[ -z "$sid" ] && exit 0
args=()
[ -n "$MNEMOS_RECORD_CONFIG" ] && args+=(--config "$MNEMOS_RECORD_CONFIG")
args+=(record --session "$sid" --role "$role" --client hermes)
[ -n "$cwd" ] && args+=(--cwd "$cwd")
jq -r "$field // empty" <<<"$in" 2>/dev/null | "$bin" "${args[@]}" >/dev/null 2>&1
exit 0
