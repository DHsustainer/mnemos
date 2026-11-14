# Mnemos para Hermes

Graba cada mensaje y cada respuesta de Hermes en tu memoria local, como hace Claude Code.

1. Copia el script y hazlo ejecutable (necesita `jq`):

   ```bash
   mkdir -p ~/.hermes/agent-hooks
   cp mnemos-hook.sh ~/.hermes/agent-hooks/ && chmod +x ~/.hermes/agent-hooks/mnemos-hook.sh
   ```

2. Añade a `~/.hermes/config.yaml`:

   ```yaml
   hooks:
     pre_llm_call:
       - command: "~/.hermes/agent-hooks/mnemos-hook.sh"
         timeout: 15
     post_llm_call:
       - command: "~/.hermes/agent-hooks/mnemos-hook.sh"
         timeout: 15
   ```

3. Hermes pide permiso la primera vez que ejecuta cada hook. Abre Hermes en una
   terminal y acéptalo, o compruébalo con `hermes hooks doctor`.

Solo se graban los turnos completos: uno interrumpido no llega a `post_llm_call`.
