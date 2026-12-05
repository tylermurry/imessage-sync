#!/bin/bash
# Verify a release ZIP: contents, permissions, checksum, version, and a fresh
# install into a throwaway HOME using a fake launchctl (no real agent is
# touched). Usage: packaging/verify-release.sh dist/imessage-sync-vX.Y.Z-macos-arm64.zip
set -euo pipefail
ZIP="$(cd "$(dirname "$1")" && pwd -P)/$(basename "$1")"
DIST="$(dirname "$ZIP")"
VERSION="$(basename "$ZIP" | sed -n 's/^imessage-sync-v\(.*\)-macos-arm64\.zip$/\1/p')"
[[ -n "$VERSION" ]] || { echo "unexpected ZIP name" >&2; exit 1; }
fail() { echo "verify: $*" >&2; exit 1; }

(cd "$DIST" && shasum -a 256 -c SHA256SUMS) || fail "checksum mismatch"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$WORK/extract" "$WORK/home"
ditto -x -k "$ZIP" "$WORK/extract"
APP="$WORK/extract/.imessage-sync"
[[ -d "$APP" ]] || fail "ZIP root is not .imessage-sync"

EXPECTED="LICENSE README.md config.toml imessage-sync install.sh launchd.plist.template uninstall.sh"
ACTUAL="$(cd "$APP" && ls -A | sort | tr '\n' ' ' | sed 's/ $//')"
[[ "$ACTUAL" == "$EXPECTED" ]] || fail "unexpected contents: $ACTUAL"
[[ "$(ls -A "$WORK/extract")" == ".imessage-sync" ]] || fail "extra top-level entries"

for f in imessage-sync install.sh uninstall.sh; do
    [[ -x "$APP/$f" ]] || fail "$f is not executable"
done
grep -q CHANGE_ME "$APP/config.toml" || fail "config.toml lacks the placeholder output_dir"
[[ "$(lipo -archs "$APP/imessage-sync")" == "arm64" ]] || fail "binary is not arm64-only"
[[ "$("$APP/imessage-sync" --version)" == "imessage-sync $VERSION" ]] || fail "version mismatch"

# Fresh install with a fake launchctl.
cat > "$WORK/launchctl" <<'FAKE'
#!/bin/bash
case "$1" in
  print) [[ -f "$FAKE_STATE" ]] ;;
  bootstrap) touch "$FAKE_STATE" ;;
  bootout) rm -f "$FAKE_STATE" ;;
  kickstart) [[ -f "$FAKE_STATE" ]] ;;
esac
FAKE
chmod 755 "$WORK/launchctl"
export HOME="$WORK/home" IMESSAGE_SYNC_LAUNCHCTL="$WORK/launchctl" FAKE_STATE="$WORK/loaded"
unset IMESSAGE_SYNC_DIR

mv "$APP" "$HOME/"
INSTALLED="$HOME/.imessage-sync"
if "$INSTALLED/install.sh" >/dev/null 2>&1; then fail "installer accepted the placeholder config"; fi
"$INSTALLED/imessage-sync" export-once >/dev/null 2>&1 && fail "export-once ran with placeholder config"
printf 'output_dir = "~/Documents/iMessageSyncOutput"\n' > "$INSTALLED/config.toml"
"$INSTALLED/install.sh" >/dev/null || fail "fresh install failed"
[[ -f "$HOME/Library/LaunchAgents/com.local.imessage-sync.plist" ]] || fail "plist missing"
[[ -f "$WORK/loaded" ]] || fail "agent not bootstrapped"
[[ ! -e "$INSTALLED/state.json" ]] || fail "installer created state.json"
"$INSTALLED/uninstall.sh" >/dev/null || fail "uninstall failed"
[[ ! -f "$HOME/Library/LaunchAgents/com.local.imessage-sync.plist" ]] || fail "plist not removed"
[[ -f "$INSTALLED/config.toml" ]] || fail "uninstall removed config"
echo "verify: OK ($(basename "$ZIP"))"
