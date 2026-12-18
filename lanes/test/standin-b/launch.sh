#!/usr/bin/env bash
# The stand-in lane with a second harness (lane.json): it writes the lane-info a real lane writes (the version it ran),
# then plays the stand-in's plan.
set -u
printf '{"cli":"standin-b","version":"2.0.1"}\n' > "$BB_STATE/lane-info.json"
exec "$(cd "$(dirname "$0")" && pwd)/../standin/launch.sh"
