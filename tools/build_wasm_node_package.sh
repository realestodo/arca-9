#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR="$ROOT_DIR/connectors/typescript/generated"
WEB_OUT_DIR="$OUT_DIR/web"
RUST_TOOLCHAIN="${RUST_TOOLCHAIN:-stable}"
WASM_PROFILE="${ARCA9_WASM_PROFILE:-wasm-release}"
REQUIRE_WASM_OPT="${ARCA9_REQUIRE_WASM_OPT:-0}"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT_DIR/runtime/target}"
if [[ "$TARGET_DIR" != /* ]]; then
  TARGET_DIR="$(pwd)/$TARGET_DIR"
fi
export CARGO_TARGET_DIR="$TARGET_DIR"
if [[ "$WASM_PROFILE" == "dev" ]]; then
  CARGO_PROFILE_ARGS=()
  WASM_PATH="$TARGET_DIR/wasm32-unknown-unknown/debug/collab_wasm.wasm"
else
  CARGO_PROFILE_ARGS=(--profile "$WASM_PROFILE")
  WASM_PATH="$TARGET_DIR/wasm32-unknown-unknown/$WASM_PROFILE/collab_wasm.wasm"
fi

find_rustup() {
  if command -v rustup >/dev/null 2>&1; then
    command -v rustup
    return
  fi
  if [[ -x /opt/homebrew/opt/rustup/bin/rustup ]]; then
    printf '%s\n' /opt/homebrew/opt/rustup/bin/rustup
  fi
}

find_wasm_bindgen() {
  if [[ -n "${WASM_BINDGEN:-}" ]]; then
    printf '%s\n' "$WASM_BINDGEN"
    return
  fi
  if command -v wasm-bindgen >/dev/null 2>&1; then
    command -v wasm-bindgen
    return
  fi
  if [[ -x "$HOME/.cargo/bin/wasm-bindgen" ]]; then
    printf '%s\n' "$HOME/.cargo/bin/wasm-bindgen"
  fi
}

find_wasm_opt() {
  if [[ -n "${WASM_OPT:-}" ]]; then
    printf '%s\n' "$WASM_OPT"
    return
  fi
  if command -v wasm-opt >/dev/null 2>&1; then
    command -v wasm-opt
    return
  fi
  for candidate in /opt/homebrew/bin/wasm-opt /usr/local/bin/wasm-opt; do
    if [[ -x "$candidate" ]]; then
      printf '%s\n' "$candidate"
      return
    fi
  done
}

RUSTUP_COMMAND="$(find_rustup || true)"
if [[ -z "$RUSTUP_COMMAND" ]]; then
  echo "rustup is required to select one coherent Rust toolchain" >&2
  exit 1
fi

"$RUSTUP_COMMAND" target add \
  --toolchain "$RUST_TOOLCHAIN" \
  wasm32-unknown-unknown >/dev/null
CARGO_COMMAND="$("$RUSTUP_COMMAND" which --toolchain "$RUST_TOOLCHAIN" cargo 2>/dev/null || true)"
RUSTC_PATH="$("$RUSTUP_COMMAND" which --toolchain "$RUST_TOOLCHAIN" rustc 2>/dev/null || true)"
RUSTDOC_PATH="$("$RUSTUP_COMMAND" which --toolchain "$RUST_TOOLCHAIN" rustdoc 2>/dev/null || true)"
for tool_path in "$CARGO_COMMAND" "$RUSTC_PATH" "$RUSTDOC_PATH"; do
  if [[ -z "$tool_path" || ! -x "$tool_path" ]]; then
    printf 'Rust toolchain %s is incomplete; cargo, rustc, and rustdoc are required\n' \
      "$RUST_TOOLCHAIN" >&2
    exit 1
  fi
done
export RUSTC="$RUSTC_PATH"
export RUSTDOC="$RUSTDOC_PATH"

EXPECTED_WASM_BINDGEN_VERSION="$(awk '
  $0 == "name = \"wasm-bindgen\"" { found = 1; next }
  found && /^version = / {
    gsub(/\"/, "", $3)
    print $3
    exit
  }
' "$ROOT_DIR/runtime/Cargo.lock")"
if [[ -z "$EXPECTED_WASM_BINDGEN_VERSION" ]]; then
  echo "wasm-bindgen version is missing from runtime/Cargo.lock" >&2
  exit 1
fi

WASM_BINDGEN_COMMAND="$(find_wasm_bindgen || true)"
if [[ -z "$WASM_BINDGEN_COMMAND" || ! -x "$WASM_BINDGEN_COMMAND" ]]; then
  cat >&2 <<'EOF'
wasm-bindgen CLI is required to build the TypeScript connector.
EOF
  printf 'Install the version matching runtime/Cargo.lock:\n' >&2
  printf '  cargo install wasm-bindgen-cli --version %s --locked\n' \
    "$EXPECTED_WASM_BINDGEN_VERSION" >&2
  exit 1
fi

ACTUAL_WASM_BINDGEN_VERSION="$("$WASM_BINDGEN_COMMAND" --version)"
if [[ "$ACTUAL_WASM_BINDGEN_VERSION" != "wasm-bindgen $EXPECTED_WASM_BINDGEN_VERSION" ]]; then
  printf 'wasm-bindgen CLI version mismatch: expected %s, found %s\n' \
    "$EXPECTED_WASM_BINDGEN_VERSION" \
    "$ACTUAL_WASM_BINDGEN_VERSION" >&2
  exit 1
fi

"$CARGO_COMMAND" build \
  --manifest-path "$ROOT_DIR/runtime/Cargo.toml" \
  --locked \
  -p collab-wasm \
  --target wasm32-unknown-unknown \
  ${CARGO_PROFILE_ARGS[@]+"${CARGO_PROFILE_ARGS[@]}"}

if [[ ! -f "$WASM_PATH" ]]; then
  echo "expected WebAssembly artifact not found at $WASM_PATH" >&2
  exit 1
fi

rm -rf "$OUT_DIR"
mkdir -p "$OUT_DIR" "$WEB_OUT_DIR"
"$WASM_BINDGEN_COMMAND" \
  --target nodejs \
  --out-dir "$OUT_DIR" \
  "$WASM_PATH"
"$WASM_BINDGEN_COMMAND" \
  --target web \
  --out-dir "$WEB_OUT_DIR" \
  "$WASM_PATH"

WASM_OPT_COMMAND="$(find_wasm_opt || true)"
if [[ -n "$WASM_OPT_COMMAND" && -x "$WASM_OPT_COMMAND" ]]; then
  WASM_OPT_FLAGS=(
    -Oz
    --enable-bulk-memory
    --enable-nontrapping-float-to-int
    --enable-sign-ext
    --enable-mutable-globals
    --enable-reference-types
  )
  if cmp -s "$OUT_DIR/collab_wasm_bg.wasm" "$WEB_OUT_DIR/collab_wasm_bg.wasm"; then
    "$WASM_OPT_COMMAND" "${WASM_OPT_FLAGS[@]}" \
      -o "$OUT_DIR/collab_wasm_bg.wasm.opt" \
      "$OUT_DIR/collab_wasm_bg.wasm"
    mv "$OUT_DIR/collab_wasm_bg.wasm.opt" "$OUT_DIR/collab_wasm_bg.wasm"
    cp "$OUT_DIR/collab_wasm_bg.wasm" "$WEB_OUT_DIR/collab_wasm_bg.wasm"
  else
    for wasm_file in "$OUT_DIR/collab_wasm_bg.wasm" "$WEB_OUT_DIR/collab_wasm_bg.wasm"; do
      "$WASM_OPT_COMMAND" "${WASM_OPT_FLAGS[@]}" \
        -o "$wasm_file.opt" \
        "$wasm_file"
      mv "$wasm_file.opt" "$wasm_file"
    done
  fi
elif [[ "$REQUIRE_WASM_OPT" == "1" ]]; then
  cat >&2 <<'EOF'
wasm-opt (Binaryen) is required because ARCA9_REQUIRE_WASM_OPT=1 is set, but wasm-opt was not found on PATH.
Install Binaryen:
  macOS:  brew install binaryen
  Ubuntu CI: use Binaryen version 134 (tools/install_ci_binaryen.sh)
EOF
  exit 1
else
  echo "WARNING: wasm-opt not found on PATH; skipping Binaryen -Oz pass (set ARCA9_REQUIRE_WASM_OPT=1 to fail closed)." >&2
fi

cat > "$WEB_OUT_DIR/package.json" <<'EOF'
{
  "type": "module"
}
EOF

for target_dir in "$OUT_DIR" "$WEB_OUT_DIR"; do
  for expected_file in \
    "collab_wasm.js" \
    "collab_wasm.d.ts" \
    "collab_wasm_bg.wasm" \
    "collab_wasm_bg.wasm.d.ts"; do
    if [[ ! -s "$target_dir/$expected_file" ]]; then
      printf 'expected generated WebAssembly file missing or empty: %s/%s\n' \
        "$target_dir" \
        "$expected_file" >&2
      exit 1
    fi
  done
done

if [[ ! -s "$WEB_OUT_DIR/package.json" ]]; then
  printf 'expected generated web package.json missing or empty: %s/package.json\n' \
    "$WEB_OUT_DIR" >&2
  exit 1
fi

# Node.js is required to verify that both generated packages initialize successfully.
node -e 'require(process.argv[1])' "$OUT_DIR/collab_wasm.js"
node --input-type=module - "$WEB_OUT_DIR/collab_wasm.js" "$WEB_OUT_DIR/collab_wasm_bg.wasm" <<'EOF'
import fs from 'node:fs';
import { pathToFileURL } from 'node:url';
const { initSync } = await import(pathToFileURL(process.argv[2]).href);
initSync({ module: fs.readFileSync(process.argv[3]) });
EOF

FINAL_WASM_BYTES="$(wc -c < "$WEB_OUT_DIR/collab_wasm_bg.wasm" | tr -d '[:space:]')"
WASM_OPT_STATUS="skipped"
if [[ -n "$WASM_OPT_COMMAND" && -x "$WASM_OPT_COMMAND" ]]; then
  WASM_OPT_STATUS="enabled"
fi
printf 'collab_wasm_bg.wasm (profile=%s, wasm-opt=%s): %s bytes\n' \
  "$WASM_PROFILE" \
  "$WASM_OPT_STATUS" \
  "$FINAL_WASM_BYTES"
