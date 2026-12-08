#!/usr/bin/env bash
set -euo pipefail

: "${RUNNER_TEMP:?RUNNER_TEMP is required}"
: "${GITHUB_ENV:?GITHUB_ENV is required}"
archive="$RUNNER_TEMP/binaryen-version_134.a-x86_64-linux.tar.gz"
install_dir="$(mktemp -d "$RUNNER_TEMP/binaryen-134.XXXXXX")"
curl --fail --location --retry 3 \
  https://github.com/WebAssembly/binaryen/releases/download/version_134.a/binaryen-version_134.a-x86_64-linux.tar.gz \
  --output "$archive"
printf '%s  %s\n' '1d36402f83ccef82f7d53ed5cc4a1f55b73b4e9e141e469397cdcdc33d46f6dd' "$archive" | sha256sum --check
tar -xzf "$archive" -C "$install_dir" --strip-components=1
wasm_opt="$install_dir/bin/wasm-opt"
version="$("$wasm_opt" --version)"
printf '%s\n' "$version"
[[ "$version" == 'wasm-opt version 134' ]]
printf 'WASM_OPT=%s\n' "$wasm_opt" >> "$GITHUB_ENV"
