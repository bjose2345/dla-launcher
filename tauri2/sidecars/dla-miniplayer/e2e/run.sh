#!/bin/sh
# The mini player's window checks (ADR 0114) in a throwaway Ubuntu 24.04
# container: a dummy X server at 60 Hz, mutter, openbox or no window manager,
# software graphics only, a private D-Bus session and no network. Nothing
# reaches the host's display or session. Run it on the host after
# scripts/build-miniplayer.sh.
#
#   sh run.sh [program] [results folder] [scenario ...]
#
# Scenarios: main captions reopen deck marquee look cost pictures close openbox nowm
# opengl nographics protocol rootx nofont (all by default). Screens, logs and
# results.json go to the results folder; the pictures scenario leaves the bar's
# pictures, with made-up text only, in its pictures folder.
set -eu
here="$(cd "$(dirname "$0")" && pwd)"
program="${1:-$here/../target/x86_64-unknown-linux-gnu/release/dla-miniplayer}"
results="${2:-${XDG_CACHE_HOME:-$HOME/.cache}/dla-miniplayer-e2e/$(date +%Y%m%d-%H%M%S)}"
[ "$#" -ge 2 ] && shift 2 || shift "$#"
image=dla-miniplayer-e2e:local

program="$(realpath "$program")"
mkdir -p "$results"
nice -n 10 docker build -q -t "$image" "$here" >/dev/null
docker run --rm --network none --memory=3g --memory-swap=3g --oom-score-adj=1000 --cpus=4 \
  -v "$program:/opt/dla-miniplayer:ro" \
  -v "$here:/e2e:ro" \
  -v "$results:/out" \
  "$image" sh /e2e/container.sh "$@"
echo "results in $results"
