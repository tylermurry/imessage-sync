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
    say "Installing to $APP_DIR ..."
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
    fi
    COPIED_FROM="$src"
}

# After installing from an unzipped download, remove that copy so the next
# download unzips to the same place. Only our own files are removed; the folder
# itself is kept if anything else is in it.
remove_extracted_copy() {
    local src="${COPIED_FROM:-}"
    [[ -n "$src" && "$(basename "$src")" == ".imessage-sync" ]] || return 0
    local f
    for f in imessage-sync install.sh uninstall.sh launchd.plist.template README.md LICENSE config.toml; do
        rm -f "$src/$f"
    done
    rm -f "$src/.DS_Store"
    rmdir "$src" 2>/dev/null || true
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
}

# Ask for the output folder when config.toml still has the placeholder
# (interactive runs only).
configure_output_dir() {
    local cfg="$APP_DIR/config.toml"
    [[ -f "$cfg" ]] && grep -q 'CHANGE_ME' "$cfg" || return 0
    [[ -t 0 ]] || return 0
    local default="~/Documents/iMessageSyncOutput" answer
    say ""
    say "Where should your messages be saved?"
    read -r -p "Press Return for $default, or type/drag a folder here: " answer || answer=""
    # Trim whitespace, surrounding quotes, and Finder drag-and-drop escapes.
    answer="${answer#"${answer%%[![:space:]]*}"}"
    answer="${answer%"${answer##*[![:space:]]}"}"
    answer="${answer#[\"\']}"; answer="${answer%[\"\']}"
    answer="${answer//\\ / }"
    answer="${answer:-$default}"
    if [[ "$answer" == *'"'* || "$answer" == *'\'* ]]; then
        fail "folder names containing quotes or backslashes are not supported; edit $cfg by hand"
    fi
    local tmp="$cfg.tmp.$$"
    ANSWER="$answer" awk '/^output_dir[[:space:]]*=/ { print "output_dir = \"" ENVIRON["ANSWER"] "\""; next } { print }' "$cfg" > "$tmp"
    chmod 600 "$tmp"
    mv -f "$tmp" "$cfg"
    say "Messages will be saved to $answer"
}

# The agent exits with code 77 when macOS denies access to the Messages
# database (missing Full Disk Access).
agent_lacks_access() {
    local info
    info="$("$LAUNCHCTL" print "$SERVICE" 2>/dev/null)" || return 1
    grep -Eq 'pid = [0-9]+' <<<"$info" && return 1
    grep -Eq 'last exit code = 77' <<<"$info"
}

ensure_full_disk_access() {
    sleep 3
    agent_lacks_access || return 0
    if [[ ! -t 0 ]]; then
        say "WARNING: imessage-sync cannot read your messages yet. Give it Full Disk Access (see README)."
        return 0
    fi
    local attempt
    for attempt in 1 2 3; do
        say ""
        say "One last step: macOS needs your permission for imessage-sync to read Messages."
        say "  1. In the System Settings window that just opened (Full Disk Access),"
        say "     drag 'imessage-sync' from the Finder window into the list."
        say "  2. Make sure its switch is turned on."
        open "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles" >/dev/null 2>&1 || true
        open -R "$BINARY" >/dev/null 2>&1 || true
        read -r -p "Press Return when done... " _ || true
        "$LAUNCHCTL" kickstart "$SERVICE" >/dev/null 2>&1 || true
        sleep 3
        agent_lacks_access || { say "Access granted."; return 0; }
        say "Still no access."
    done
    say "imessage-sync still cannot read Messages. Run: \"$BINARY\" doctor"
}

do_install() {
    stop_agent
    copy_files
    [[ -x "$BINARY" || -f "$BINARY" ]] || fail "$BINARY not found"
    fix_permissions
    # Downloaded files are quarantined; unblock only this app's own folder so
    # the unsigned (not notarized) binary can run.
    xattr -dr com.apple.quarantine "$APP_DIR" 2>/dev/null || true
    configure_output_dir
    if [[ "${1:-}" != "--force" ]]; then
        if ! "$BINARY" check-config >/dev/null; then
            "$BINARY" check-config || true
            fail "config.toml is not ready. Edit $APP_DIR/config.toml (set output_dir), then rerun this installer."
        fi
    fi
    write_plist
    say "Starting imessage-sync..."
    if ! "$LAUNCHCTL" bootstrap "$DOMAIN" "$PLIST"; then
        fail "launchctl bootstrap failed. See README \"Troubleshooting\"."
    fi
    # bootstrap already starts the agent (RunAtLoad). Plain kickstart (no -k)
    # only starts it if it is not running; -k would kill the fresh process and
    # then wait out launchd's restart throttle.
    "$LAUNCHCTL" kickstart "$SERVICE" || fail "launchctl kickstart failed"
    ensure_full_disk_access
    remove_extracted_copy
    say ""
    say "Done. imessage-sync is running in the background and starts automatically when you log in."
    say "New messages will appear as .md files in your chosen folder within about a minute."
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
