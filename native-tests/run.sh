#!/usr/bin/env bash
# Run one native UI scenario against the packaged Bench.app, launched through
# LaunchServices (`open`, as Finder does) with an isolated data directory.
#   native-tests/run.sh <scenario.js> <data-dir> [timeout-seconds] [--keep-running]
set -uo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
APP="${BENCH_APP:-$here/src-tauri/target/release/bundle/macos/Bench.app}"
scenario="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"; data="$2"; timeout="${3:-300}"; keep="${4:-}"
out="$data/../$(basename "$scenario" .js)-$(date +%H%M%S)"; mkdir -p "$out" "$data"
# Single-instance app: if any Bench is already running (for example your own
# window), a test copy would just hand over to it and the runner would later
# quit YOUR app. Refuse instead.
if pgrep -f "Bench.app/Contents/MacOS/bench" >/dev/null; then
  echo "!!! A Bench instance is already running (pid $(pgrep -f 'Bench.app/Contents/MacOS/bench' | tr '\n' ' ')). Quit it first; the runner will not touch it."
  exit 3
fi
before=$(ls ~/Library/Logs/DiagnosticReports | grep -c '^bench' || true)
# EXTRA_ENV="A=1 B=2" adds environment variables to the app launch.
extra=(); for kv in ${EXTRA_ENV:-}; do extra+=(--env "$kv"); done
# PICK_FILES (newline-separated paths, may contain spaces) stands in for the macOS open panel.
if [ -n "${PICK_FILES:-}" ]; then extra+=(--env "BENCH_TEST_PICK_FILES=$PICK_FILES"); fi
open -n "$APP" ${extra[@]+"${extra[@]}"} --env BENCH_DATA_DIR="$data" --env BENCH_UI_SCRIPT="$scenario" --env BENCH_UI_REPORT="$out/report.txt" \
  --stdout "$out/stdout.txt" --stderr "$out/stderr.txt"
sleep 2
pid=$(pgrep -nf "$APP/Contents/MacOS/bench")
echo "app pid=$pid  (report: $out/report.txt)"
peak_b=0; peak_o=0; peak_w=0; worst=1; t=0; exited=0
while [ $t -lt "$timeout" ]; do
  if ! kill -0 "$pid" 2>/dev/null; then exited=1; break; fi
  grep -qE " (DONE|QUIT_NOW)$| SCENARIO_FAIL " "$out/report.txt" 2>/dev/null && break
  b=$(ps -o rss= -p "$pid" 2>/dev/null | tr -d ' '); b=${b:-0}
  o=$(ps -Ao rss=,comm= | awk '/ollama|llama-server/ {s+=$1} END {print s+0}')
  w=$(ps -Ao rss=,comm= | awk '/WebKit.WebContent|WebKit.Networking|WebKit.GPU/ {s+=$1} END {print s+0}')
  p=$(sysctl -n kern.memorystatus_vm_pressure_level 2>/dev/null || echo 1)
  [ "$b" -gt "$peak_b" ] && peak_b=$b; [ "$o" -gt "$peak_o" ] && peak_o=$o; [ "$w" -gt "$peak_w" ] && peak_w=$w; [ "$p" -gt "$worst" ] && worst=$p
  sleep 1; t=$((t+1))
done
echo "--- report"; cat "$out/report.txt" 2>/dev/null
if [ $exited = 1 ]; then echo "!!! APP EXITED DURING SCENARIO"; else echo "app alive at end of scenario: yes"; fi
echo "--- peak RSS: bench=$((peak_b/1024))MB webkit=$((peak_w/1024))MB ollama+model=$((peak_o/1024))MB swap: $(sysctl -n vm.swapusage | sed -E "s/.*used = ([0-9.]+M).*/\1/") used  worst memory pressure level=$worst (1 normal, 2 warn, 4 critical)"
if [ -z "$keep" ] && [ $exited = 0 ]; then
  osascript -e "tell application id \"dev.bench.harness\" to quit" >/dev/null 2>&1 || kill -TERM "$pid"
  for i in $(seq 1 20); do kill -0 "$pid" 2>/dev/null || break; sleep 0.5; done
  kill -0 "$pid" 2>/dev/null && echo "!!! app did not quit" || echo "app quit cleanly"
  # Bench workers are the only claude processes started with --json-schema + stream-json.
  # -ww: without it macOS truncates long command lines and the match silently fails.
  # Every Bench worker is started with `--name bench:<project>:<role>`.
  sleep 2
  left=$(ps -Aww -o args= | grep -c -- "--name [b]ench:" | tr -d ' ')
  left=$((left))
  ps -Aww -o pid=,ppid=,args= | grep -- "--name [b]ench:" | cut -c1-120
  echo "Bench Claude worker processes still running: $left"
fi
echo "--- stderr (tail)"; tail -5 "$out/stderr.txt" 2>/dev/null
echo "--- panics in bench.log: $(grep -c PANIC "$data/bench.log" 2>/dev/null || echo 0)"
echo "--- new crash reports: $(( $(ls ~/Library/Logs/DiagnosticReports | grep -c '^bench' || true) - before ))"
