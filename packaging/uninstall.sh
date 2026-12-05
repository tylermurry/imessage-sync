#!/bin/bash
# Stop and unregister the imessage-sync LaunchAgent and remove its plist.
# Does NOT delete config.toml, state.json, the executable, or exported files.
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
exec /bin/bash "$SCRIPT_DIR/install.sh" uninstall
