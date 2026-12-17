#!/bin/bash
# Inside the model's box (codex-turn.js starts it): the bridge to the proxy, then Codex itself (exec, so the lane finds
# it by its name, `codex`, when it ends the turn with SIGINT). Arguments: codex's own.
node /opt/lane/bridge.js "${BB_BRIDGE_PORT:-8377}" /run/proxy/proxy.sock &
for _ in $(seq 50); do (exec 3<>"/dev/tcp/127.0.0.1/${BB_BRIDGE_PORT:-8377}") 2>/dev/null && break; sleep 0.1; done
unset BB_BRIDGE_PORT
exec /opt/codex/bin/codex "$@"
