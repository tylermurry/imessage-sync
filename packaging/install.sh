#!/bin/bash
# imessage-sync installer / LaunchAgent manager. No sudo required.
#
#   install.sh            install or update, then (re)start the LaunchAgent
#   install.sh install    same as above
#   install.sh uninstall  stop the agent and remove its plist (keeps all data)
#   install.sh status     show installation and agent status
#
# Run it from the extracted .imessage-sync folder or from ~/.imessage-sync.
# Never overwrites config.toml or state.json and never deletes exported files.
set -euo pipefail

LABEL="com.local.imessage-sync"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
LAUNCHCTL="${IMESSAGE_SYNC_LAUNCHCTL:-launchctl}"

say()  { printf '%s\n' "$*"; }
fail() { printf 'error: %s\n' "$*" >&2; exit 1; }

resolve_home() {
    if [[ -n "${HOME:-}" && -d "${HOME}" ]]; then
        (cd "$HOME" && pwd -P)
        return
    fi
    local h
    h="$(dscl . -read "/Users/$(id -un)" NFSHomeDirectory 2>/dev/null | awk '{print $2}')"
    [[ -n "$h" && -d "$h" ]] || fail "cannot determine your home directory"
    (cd "$h" && pwd -P)
}

REAL_HOME="$(resolve_home)"
APP_DIR="${IMESSAGE_SYNC_DIR:-$REAL_HOME/.imessage-sync}"
BINARY="$APP_DIR/imessage-sync"
PLIST_DIR="$REAL_HOME/Library/LaunchAgents"
PLIST="$PLIST_DIR/$LABEL.plist"
DOMAIN="gui/$(id -u)"
SERVICE="$DOMAIN/$LABEL"

is_loaded() { "$LAUNCHCTL" print "$SERVICE" >/dev/null 2>&1; }

xml_escape() {
    local s="$1"
    s="${s//&/&amp;}"; s="${s//</&lt;}"; s="${s//>/&gt;}"
    printf '%s' "$s"
}

stop_agent() {
    if is_loaded; then
        say "Stopping the running agent..."
        "$LAUNCHCTL" bootout "$SERVICE" 2>/dev/null || "$LAUNCHCTL" bootout "$DOMAIN" "$PLIST" 2>/dev/null || true
        for _ in $(seq 1 20); do
            is_loaded || return 0
            sleep 0.5
        done
        is_loaded && fail "the agent did not stop; try: launchctl bootout $SERVICE"
    fi
    return 0
}

copy_files() {
    local src="$SCRIPT_DIR"
    local app_real=""
    [[ -d "$APP_DIR" ]] && app_real="$(cd "$APP_DIR" && pwd -P)"
    if [[ "$src" == "$app_real" ]]; then
        return 0
    fi
    [[ -f "$src/imessage-sync" ]] || fail "imessage-sync executable not found in $src"
    say "Copying application files from $src to $APP_DIR ..."
    mkdir -p "$APP_DIR"
    local f
    for f in imessage-sync install.sh uninstall.sh launchd.plist.template README.md LICENSE; do
        if [[ -f "$src/$f" ]]; then
            cp -f "$src/$f" "$APP_DIR/$f.new.$$"
            mv -f "$APP_DIR/$f.new.$$" "$APP_DIR/$f"
        fi
    done
    if [[ ! -f "$APP_DIR/config.toml" && -f "$src/config.toml" ]]; then
        cp "$src/config.toml" "$APP_DIR/config.toml"
        say "Installed default config.toml (edit output_dir before the agent can export)."
    else
        say "Kept existing config.toml."
    fi
}

fix_permissions() {
    chmod 700 "$APP_DIR"
    chmod 755 "$BINARY"
    local f
    for f in install.sh uninstall.sh; do [[ -f "$APP_DIR/$f" ]] && chmod 755 "$APP_DIR/$f"; done
    for f in config.toml state.json; do [[ -f "$APP_DIR/$f" ]] && chmod 600 "$APP_DIR/$f"; done
    for f in launchd.plist.template README.md LICENSE; do [[ -f "$APP_DIR/$f" ]] && chmod 644 "$APP_DIR/$f"; done
    return 0
}

write_plist() {
    local template="$APP_DIR/launchd.plist.template"
    [[ -f "$template" ]] || template="$SCRIPT_DIR/launchd.plist.template"
    [[ -f "$template" ]] || fail "launchd.plist.template not found"
    mkdir -p "$PLIST_DIR"
    local bin app home tmp line
    bin="$(xml_escape "$BINARY")"; app="$(xml_escape "$APP_DIR")"; home="$(xml_escape "$REAL_HOME")"
    tmp="$PLIST.tmp.$$"
    : > "$tmp"
    while IFS= read -r line || [[ -n "$line" ]]; do
        line="${line//__BINARY_PATH__/$bin}"
        line="${line//__APP_DIR__/$app}"
        line="${line//__HOME__/$home}"
        printf '%s\n' "$line" >> "$tmp"
    done < "$template"
    if command -v plutil >/dev/null 2>&1; then
        plutil -lint -s "$tmp" || { rm -f "$tmp"; fail "generated plist is invalid"; }
    fi
    chmod 644 "$tmp"
    mv -f "$tmp" "$PLIST"
    say "Wrote $PLIST"
}

do_install() {
    stop_agent
    copy_files
    [[ -x "$BINARY" || -f "$BINARY" ]] || fail "$BINARY not found"
    fix_permissions
    if [[ "${1:-}" != "--force" ]]; then
        if ! "$BINARY" check-config; then
            fail "config.toml is not ready. Edit $APP_DIR/config.toml (set output_dir), then rerun this installer."
        fi
    fi
    write_plist
    say "Starting the agent..."
    if ! "$LAUNCHCTL" bootstrap "$DOMAIN" "$PLIST"; then
        fail "launchctl bootstrap failed. See README \"Troubleshooting\"."
    fi
    "$LAUNCHCTL" kickstart -k "$SERVICE" || fail "launchctl kickstart failed"
    say "Installed and started $LABEL."
    say "Check it with: \"$BINARY\" status"
}

do_uninstall() {
    stop_agent
    if [[ -f "$PLIST" ]]; then
        rm -f "$PLIST"
        say "Removed $PLIST"
    else
        say "LaunchAgent plist not present; nothing to remove."
    fi
    say "The agent is stopped. Your configuration, state, executable and exported files were not deleted."
}

do_status() {
    say "App directory: $APP_DIR"
    if [[ -f "$PLIST" ]]; then say "Plist:         $PLIST"; else say "Plist:         not installed"; fi
    if is_loaded; then
        say "Agent:         loaded"
        "$LAUNCHCTL" print "$SERVICE" 2>/dev/null | grep -E '^\s*(state|pid|last exit code) =' || true
    else
        say "Agent:         not loaded"
    fi
}

case "${1:-install}" in
    install)   do_install "${2:-}" ;;
    uninstall) do_uninstall ;;
    status)    do_status ;;
    -h|--help|help) sed -n '2,10p' "$0" ;;
    *) fail "unknown action '$1' (use install, uninstall or status)" ;;
esac
