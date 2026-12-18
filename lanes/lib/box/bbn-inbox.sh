#!/bin/bash
# Inside the model's box (neutral-turn.js starts it): the bridge to the proxy, then the neutral harness itself (exec, so it is
# the box's first process: when it ends, the box and every job the model left behind end with it). The prompt is on stdin.
node /opt/lane/bridge.js "${BB_BRIDGE_PORT:-8377}" /run/proxy/proxy.sock &
for _ in $(seq 50); do (exec 3<>"/dev/tcp/127.0.0.1/${BB_BRIDGE_PORT:-8377}") 2>/dev/null && break; sleep 0.1; done
unset BB_BRIDGE_PORT
exec node /opt/bbn/bbn.js
