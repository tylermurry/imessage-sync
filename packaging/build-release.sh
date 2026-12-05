#!/bin/bash
# Build the arm64 release binary and assemble
#   dist/imessage-sync-vX.Y.Z-macos-arm64.zip  and  dist/SHA256SUMS
# Usage: packaging/build-release.sh [vX.Y.Z]
# If a tag is given it must match the Cargo package version.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$ROOT"
TARGET="aarch64-apple-darwin"
VERSION="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n1)"
[[ -n "$VERSION" ]] || { echo "cannot read version from Cargo.toml" >&2; exit 1; }
if [[ -n "${1:-}" && "$1" != "v$VERSION" ]]; then
    echo "tag $1 does not match Cargo.toml version v$VERSION" >&2
    exit 1
fi

cargo build --release --locked --target "$TARGET"
BIN="target/$TARGET/release/imessage-sync"
ARCHS="$(lipo -archs "$BIN")"
[[ "$ARCHS" == "arm64" ]] || { echo "unexpected architectures: $ARCHS" >&2; exit 1; }

rm -rf dist
STAGE="dist/stage/.imessage-sync"
mkdir -p "$STAGE"
install -m 755 "$BIN" "$STAGE/imessage-sync"
install -m 755 packaging/install.sh "$STAGE/install.sh"
install -m 755 packaging/uninstall.sh "$STAGE/uninstall.sh"
install -m 644 packaging/launchd.plist.template "$STAGE/launchd.plist.template"
install -m 600 config.example.toml "$STAGE/config.toml"
install -m 644 README.md "$STAGE/README.md"
install -m 644 LICENSE "$STAGE/LICENSE"
chmod 700 "$STAGE"

ZIP="imessage-sync-v$VERSION-macos-arm64.zip"
# ditto keeps Unix permissions and the .imessage-sync root folder.
(cd dist/stage && ditto -c -k --norsrc --noextattr --keepParent .imessage-sync "../$ZIP")
(cd dist && shasum -a 256 "$ZIP" > SHA256SUMS)
rm -rf dist/stage
echo "Built dist/$ZIP"
cat dist/SHA256SUMS
