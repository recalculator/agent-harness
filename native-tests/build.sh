#!/usr/bin/env bash
# Concatenate shared helpers + a scenario into one injectable script.
here="$(cd "$(dirname "$0")" && pwd)"; mkdir -p "$here/.built"
cat "$here/lib.js" "$here/$1" > "$here/.built/$1"; echo "$here/.built/$1"
