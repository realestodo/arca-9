#!/usr/bin/env bash
set -euo pipefail

MODE="${1:-run}"
case "$MODE" in
  run|--debug|debug|--logs|logs|--telemetry|telemetry|--verify|verify)
    ;;
  *)
    echo "usage: $0 [run|--debug|--logs|--telemetry|--verify]" >&2
    exit 2
    ;;
esac

APP_NAME="Arca9Utility"
APP_DISPLAY_NAME="Arca-9 Utility"
BUNDLE_ID="dev.arca9.utility"
APP_SHORT_VERSION="0.1.0-alpha.10"
APP_BUNDLE_VERSION="1"
MIN_SYSTEM_VERSION="26.0"

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_DIR="$ROOT_DIR/apps/Arca9Utility"
DIST_DIR="$ROOT_DIR/dist"
APP_BUNDLE="$DIST_DIR/$APP_DISPLAY_NAME.app"
APP_CONTENTS="$APP_BUNDLE/Contents"
APP_MACOS="$APP_CONTENTS/MacOS"
APP_RESOURCES="$APP_CONTENTS/Resources"
APP_BINARY="$APP_MACOS/$APP_NAME"
INFO_PLIST="$APP_CONTENTS/Info.plist"
APP_ICON_NAME="AppIcon"
APP_ICON_SOURCE="$APP_DIR/$APP_ICON_NAME.icon"

python3 "$ROOT_DIR/tools/build_apple_xcframework.py"

cargo build \
  --manifest-path "$ROOT_DIR/runtime/Cargo.toml" \
  --locked \
  -p collab-ws --bin arca9-relay \
  -p collab-debugger --bin arca9-replay

(
  cd "$APP_DIR"
  swift build
)

SWIFT_BINARY="$(
  cd "$APP_DIR"
  swift build --show-bin-path
)/$APP_NAME"
REPLAY_BINARY="$ROOT_DIR/runtime/target/debug/arca9-replay"
RELAY_BINARY="$ROOT_DIR/runtime/target/debug/arca9-relay"

rm -rf "$APP_BUNDLE"
mkdir -p "$APP_MACOS" "$APP_RESOURCES"
cp "$SWIFT_BINARY" "$APP_BINARY"
cp "$REPLAY_BINARY" "$APP_RESOURCES/arca9-replay"
cp "$RELAY_BINARY" "$APP_RESOURCES/arca9-relay"
chmod +x "$APP_BINARY" "$APP_RESOURCES/arca9-replay" "$APP_RESOURCES/arca9-relay"

ICON_PLIST_ENTRIES=""
if [[ -d "$APP_ICON_SOURCE" ]]; then
  PARTIAL_PLIST="$(mktemp "${TMPDIR:-/tmp}/arca9-actool-XXXXXX.plist")"
  trap 'rm -f "$PARTIAL_PLIST"' EXIT
  xcrun actool "$APP_ICON_SOURCE" \
    --compile "$APP_RESOURCES" \
    --output-format human-readable-text \
    --notices --warnings --errors \
    --output-partial-info-plist "$PARTIAL_PLIST" \
    --app-icon "$APP_ICON_NAME" \
    --include-all-app-icons \
    --enable-on-demand-resources NO \
    --development-region en \
    --target-device mac \
    --minimum-deployment-target "$MIN_SYSTEM_VERSION" \
    --platform macosx
  rm -f "$PARTIAL_PLIST"
  trap - EXIT
  ICON_PLIST_ENTRIES=$(cat <<ICONPLIST
  <key>CFBundleIconFile</key>
  <string>$APP_ICON_NAME</string>
  <key>CFBundleIconName</key>
  <string>$APP_ICON_NAME</string>
ICONPLIST
)
fi

cat >"$INFO_PLIST" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDisplayName</key>
  <string>$APP_DISPLAY_NAME</string>
  <key>CFBundleExecutable</key>
  <string>$APP_NAME</string>
  <key>CFBundleIdentifier</key>
  <string>$BUNDLE_ID</string>
  <key>CFBundleName</key>
  <string>$APP_DISPLAY_NAME</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>$APP_SHORT_VERSION</string>
  <key>CFBundleVersion</key>
  <string>$APP_BUNDLE_VERSION</string>
${ICON_PLIST_ENTRIES}
  <key>LSMinimumSystemVersion</key>
  <string>$MIN_SYSTEM_VERSION</string>
  <key>NSPrincipalClass</key>
  <string>NSApplication</string>
</dict>
</plist>
PLIST
touch "$APP_BUNDLE"

stop_previous_instance() {
  if ! pgrep -x "$APP_NAME" >/dev/null 2>&1; then
    return 0
  fi
  # Stop a previously running interactive instance cleanly only once the
  # rebuilt bundle is ready to launch. Never invoked in --verify mode.
  pkill -TERM -x "$APP_NAME" >/dev/null 2>&1 || true
  for _ in 1 2 3 4 5 6 7 8 9 10; do
    if ! pgrep -x "$APP_NAME" >/dev/null 2>&1; then
      return 0
    fi
    sleep 0.1
  done
}

open_app() {
  /usr/bin/open -n "$APP_BUNDLE"
}

case "$MODE" in
  run)
    stop_previous_instance
    open_app
    ;;
  --debug|debug)
    lldb -- "$APP_BINARY"
    ;;
  --logs|logs)
    stop_previous_instance
    open_app
    /usr/bin/log stream --info --style compact --predicate "process == \"$APP_NAME\""
    ;;
  --telemetry|telemetry)
    stop_previous_instance
    open_app
    /usr/bin/log stream --info --style compact --predicate "subsystem == \"$BUNDLE_ID\""
    ;;
  --verify|verify)
    before_pids="$(pgrep -x "$APP_NAME" 2>/dev/null | LC_ALL=C sort || true)"
    open_app
    sleep 1
    after_pids="$(pgrep -x "$APP_NAME" 2>/dev/null | LC_ALL=C sort || true)"
    new_pids="$(LC_ALL=C comm -13 \
      <(printf '%s\n' "$before_pids" | sed '/^$/d') \
      <(printf '%s\n' "$after_pids" | sed '/^$/d'))"
    test -n "$new_pids"
    ;;
  *)
    echo "usage: $0 [run|--debug|--logs|--telemetry|--verify]" >&2
    exit 2
    ;;
esac
