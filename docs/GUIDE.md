# iMessage Sync — Detailed Guide

> Most people only need the short [README](../README.md). This guide covers every step by hand, plus configuration, recovery and troubleshooting details.

iMessage Sync is a small command-line program for Macs with Apple Silicon. It watches the Messages database on your Mac and copies each **new** message into plain Markdown files in a folder you choose. Each check writes at most one file per conversation, and it never changes a file once it is written.

It does not talk to any cloud service. If you want the files somewhere else, point your own sync software (Google Drive for desktop, Dropbox, iCloud Drive, Syncthing, …) at the output folder. Using that software is your choice; iMessage Sync neither needs it nor manages it.

- **Platform:** macOS on Apple Silicon (M1 or later). Intel Macs are not supported yet.
- **No accounts:** you don't need a GitHub account, Git, Rust, Homebrew or Python to install it.
- **No network:** no network calls and no telemetry.

## Contents

- [What is exported, and what is not](#what-is-exported-and-what-is-not)
- [Privacy model](#privacy-model)
- [Installation walkthrough](#installation-walkthrough)
  1. [Download](#1-download)
  2. [Unzip](#2-unzip)
  3. [Place it in your home folder](#3-place-it-in-your-home-folder)
  4. [Choose the output folder](#4-choose-the-output-folder)
  5. [Messages prerequisites](#5-messages-prerequisites)
  6. [Permissions (Full Disk Access)](#6-permissions-full-disk-access)
  7. [Validate](#7-validate)
  8. [Install and start the background agent](#8-install-and-start-the-background-agent)
  9. [Check that it is working](#9-check-that-it-is-working)
  10. [Stop or uninstall](#10-stop-or-uninstall)
  11. [Upgrade](#11-upgrade)
  12. [Privacy and limitations](#12-privacy-and-limitations)
- [Output format](#output-format)
- [Configuration reference](#configuration-reference)
- [Commands](#commands)
- [Recovery and reset](#recovery-and-reset)
- [Troubleshooting](#troubleshooting)
- [Building from source](#building-from-source)
- [License, security, contributing](#license-security-contributing)

## What is exported, and what is not

Exported for each new message, when the Mac's Messages database has it:

- the text, including Unicode, emoji, multi-line text and Markdown characters, kept exactly as written
- the timestamp, in UTC ISO 8601 format (for example `2026-12-05T16:42:00Z`)
- the sender or `Me`, and whether the message was incoming or outgoing. Senders and participants show by name when they are in this Mac's Contacts (for example `Jane Doe (+15550100001)`); everyone else shows as their phone number or email. The participants list shows both name and number.
- the conversation: its ID, name, type (direct or group) and participants

Not exported, or only partly (see [Limitations](#12-privacy-and-limitations)):

- **Attachments:** only the file name and type are written, for example `` - Attachment: `IMG_0001.HEIC` (image/heic; not exported) ``. Photos, videos and other files are never copied.
- **Edits, unsends and deletions:** changes made after a message was exported are **not** reflected. Deleting a message in Messages does not delete exported files.
- **Reactions (tapbacks):** written as a normal entry marked `"kind":"reaction"` with whatever text Apple stored. There is no special formatting.
- **Rich text:** on recent macOS versions, some text is stored in a binary format. iMessage Sync decodes the common layout. If it can't decode a message, it writes `_[Text unavailable: …]_` and does not output raw binary data.
- **History:** by default nothing from before installation is exported (see `initial_sync`).
- **Messages that never reached this Mac.** Only messages present in the Mac's local database can be exported.

## Privacy model

- Message content is stored in **only one place the app manages: the Markdown files in your output folder.** Treat that folder as sensitive, and if you sync it to a cloud service, think about who can access that service.
- `~/.imessage-sync/` holds the program, `config.toml`, `state.json`, the install scripts and an empty lock file. `state.json` holds only message ROW IDs, message GUIDs, hashed conversation keys and timestamps. It holds no text, names, phone numbers, participants or attachment information.
- Logs (on stderr) contain only counts and status. They never contain message text, previews, senders, phone numbers or attachment names. No log files are written by default.
- Contact names (when `use_contacts` is on) are read **read-only** from `~/Library/Application Support/AddressBook/` and written only into the exported Markdown, never into `state.json`, logs or file names.
- Apple's database at `~/Library/Messages/chat.db` is opened **read-only** and is never modified. The program creates no extra files next to it.
- Temporary export files are created only inside your output folder. They are never placed in `/tmp`.

---

## Installation walkthrough

Commands below go in the **Terminal** app (Applications → Utilities → Terminal). Paste one command at a time and press Return. Text like `vX.Y.Z` or `<macOS-username>` stands for your own value and is labelled where it appears. Every other command can be copied exactly as written.

### 1. Download

1. Open this project's **Releases** page on GitHub (the "Releases" link on the right side of the repository page).
2. Under the latest release's **Assets**, download **`imessage-sync-vX.Y.Z-macos-arm64.zip`**, where `vX.Y.Z` is the version number, for example `v0.1.0`.
3. Optionally download `SHA256SUMS` as well, then check the ZIP from the folder you downloaded it to:
   ```sh
   cd ~/Downloads
   shasum -a 256 -c SHA256SUMS
   ```

> **Important:** GitHub also shows **"Source code (zip)"** and **"Source code (tar.gz)"**. Those archives hold the source code, **not** the compiled app. Don't download them unless you want to build from source.

### 2. Unzip

Double-click the downloaded ZIP in Finder. It creates a folder named **`.imessage-sync`**.

Folder names that start with a dot are **hidden in Finder**. To see them, press **`Command + Shift + .`** (Command, Shift and the period key) in a Finder window. Press the same keys again to hide them.

### 3. Place it in your home folder

The app must end up at **`/Users/<macOS-username>/.imessage-sync/`**, where `<macOS-username>` is your Mac account's short name. The commands below write it as `~/.imessage-sync` or `"$HOME/.imessage-sync"`.

**Using Finder:**

1. Show hidden files with `Command + Shift + .`.
2. Open your home folder with **`Shift + Command + H`**.
3. Drag the extracted `.imessage-sync` folder into your home folder.

**Or using Terminal**, as an alternative to Finder. You don't need this if you already moved the folder in Finder.

```sh
# Run from the directory containing the extracted .imessage-sync folder:
mv .imessage-sync "$HOME/"
```

For example, if it was extracted in Downloads, run `cd ~/Downloads` first.

**If you already have an installation:** don't replace the folder. Follow [Upgrade](#11-upgrade) instead, which keeps your `config.toml` and `state.json`.

When this step is done, the layout is:

```text
/Users/<macOS-username>/
└── .imessage-sync/              ← hidden folder (dot prefix)
    ├── imessage-sync            ← the program
    ├── config.toml              ← your settings (edit in step 4)
    ├── install.sh               ← installs/starts the background agent
    ├── uninstall.sh             ← stops/removes the background agent
    ├── launchd.plist.template   ← used by install.sh
    ├── README.md
    ├── LICENSE
    ├── state.json               ← created automatically on first run
    └── imessage-sync.lock       ← empty lock file, created automatically
```

### 4. Choose the output folder

Pick a **local** folder where the Markdown files should go. This example uses `~/Documents/iMessageSyncOutput`. If you want those files synced to a cloud service, install and set up that service's own desktop app first. For example, choose a folder that Google Drive for desktop syncs. **Google Drive is only an example. iMessage Sync does not need it and does not manage it.**

Open the configuration file in TextEdit:

```sh
open -e "$HOME/.imessage-sync/config.toml"
```

(In Finder: show hidden files, open your home folder, open `.imessage-sync`, then right-click `config.toml` → Open With → TextEdit.)

Find this line:

```toml
output_dir = "~/CHANGE_ME/iMessageSyncOutput"
```

Replace it with your folder, for example:

```toml
output_dir = "~/Documents/iMessageSyncOutput"
```

Save the file. The folder is created automatically if it doesn't exist. **Until `output_dir` is changed, iMessage Sync refuses to run.** The output folder can't be inside `~/.imessage-sync` or `~/Library/Messages`.

### 5. Messages prerequisites

iMessage Sync can only export messages that already exist on this Mac.

1. Open **Messages** on the Mac and sign in with your Apple Account (Messages → Settings → iMessage).
2. Turn on **Enable Messages in iCloud** on the Mac (Messages → Settings → iMessage) and on your iPhone (Settings → [your name] → iCloud → Messages, or Settings → Apps → Messages on newer iOS versions).
3. To get **SMS/RCS** (green-bubble) messages on the Mac, turn on **Text Message Forwarding** for this Mac on the iPhone: Settings → Apps → Messages → Text Message Forwarding (on older iOS: Settings → Messages → Text Message Forwarding).
4. Check that the Mac's Messages app shows recent incoming and outgoing iMessages, and SMS/RCS if you use them.

Apple controls this syncing, and it has **no guaranteed timing**. Messages can arrive on the Mac late, out of order or not at all, for example when the iPhone is off or offline.

### 6. Permissions (Full Disk Access)

macOS protects `~/Library/Messages/chat.db`. Reading it requires **Full Disk Access**, and macOS grants that **separately for each program**:

- **For the background agent**, add **`/Users/<macOS-username>/.imessage-sync/imessage-sync`** itself. Allowing Terminal does **not** cover the background agent.
- **For manual commands in Terminal** (step 7), Terminal also needs Full Disk Access, because commands you run there use Terminal's permissions.

Steps (names vary slightly between macOS versions):

1. Open **System Settings → Privacy & Security → Full Disk Access**. On older macOS this is System Preferences → Security & Privacy → Privacy → Full Disk Access.
2. Click **+** at the bottom of the list and authenticate if asked.
3. In the file dialog, press **`Command + Shift + G`**, type `~/.imessage-sync/imessage-sync`, press Return, then click **Open**. Alternatively, press `Command + Shift + .` to show hidden folders and browse to it.
4. Make sure the switch next to **imessage-sync** is on.
5. Repeat with **Terminal**, found in Applications → Utilities, if you'll run commands manually.
6. Quit and reopen Terminal after changing its access.

**If `imessage-sync` doesn't show in the list after adding it:** try adding it again with `Command + Shift + G` as above. Or drag `imessage-sync` from a Finder window (with hidden files shown) onto the Full Disk Access list. If a newer version replaced the program, remove the old entry with **−** and add it again. macOS may tie the permission to the exact file.

Run `doctor` (next step) to check access. It reports **"operation not permitted"** when access is missing.

### 7. Validate

```sh
"$HOME/.imessage-sync/imessage-sync" doctor
"$HOME/.imessage-sync/imessage-sync" export-once
```

- `doctor` checks the configuration, the output folder, access to the Messages database, the database layout, the saved state and the background agent. Fix every `FAIL` line. Before step 8, it's normal to see `warn` lines about the LaunchAgent and the missing state.
- The first `export-once` prints **"First run: baseline established…"** and **exports nothing**. This is intentional (`initial_sync = "from_now"`): history isn't exported unless you opt in.

To confirm it works end to end, **send yourself (or a friend) a new message**. Make sure it shows up in Messages on the Mac, then run:

```sh
"$HOME/.imessage-sync/imessage-sync" export-once
```

It should report `Exported 1 message(s) in 1 file(s)`, and a new `.md` file should appear in your output folder:

```sh
open "$HOME/Documents/iMessageSyncOutput"
```

(Replace the path if you chose a different `output_dir`.)

### 8. Install and start the background agent

```sh
"$HOME/.imessage-sync/install.sh"
```

The installer:

- asks for the output folder if `config.toml` still has the placeholder (run from Terminal), or refuses to continue when it can't ask
- removes the download quarantine flag from `~/.imessage-sync` only, so the unsigned program can run
- sets private permissions on the folder and files
- writes `~/Library/LaunchAgents/com.local.imessage-sync.plist` with your actual paths filled in
- starts the agent, and if macOS denies it access to Messages, opens the Full Disk Access settings and walks you through allowing it
- If the agent is already running, the installer stops it first (`bootout`), then runs:

```sh
launchctl bootstrap "gui/$(id -u)" "$HOME/Library/LaunchAgents/com.local.imessage-sync.plist"
launchctl kickstart "gui/$(id -u)/com.local.imessage-sync"
```

**You don't need to run these two `launchctl` commands yourself** when `install.sh` succeeds. They're shown for troubleshooting only. The installer doesn't need `sudo`, and it's safe to run more than once.

The agent runs whenever you're logged in. It starts at login, checks for new messages every `poll_interval_seconds` (60 by default), and restarts automatically after a crash, waiting at least 10 seconds first.

### 9. Check that it is working

```sh
"$HOME/.imessage-sync/imessage-sync" status
launchctl print "gui/$(id -u)/com.local.imessage-sync"
```

Normally, `status` shows `Config: valid`, a checkpoint, and `LaunchAgent: loaded and running (pid …)`. In the `launchctl print` output, `state = running` is good.

To confirm, send a new message, wait about a minute (or your `poll_interval_seconds`), and look for a new `chat-…md` file in the output folder. `status` also shows **Last export** time.

If nothing appears, see [Troubleshooting](#troubleshooting), especially Full Disk Access for the **imessage-sync** program itself (step 6).

### 10. Stop or uninstall

```sh
"$HOME/.imessage-sync/uninstall.sh"
```

This stops the agent and removes `~/Library/LaunchAgents/com.local.imessage-sync.plist`. It **does not** delete your configuration, state, the program or any exported messages. Run `install.sh` again to restart.

To remove the app completely after uninstalling:

```sh
rm -rf "$HOME/.imessage-sync"
```

This also deletes `state.json`. If you install again later, the next first run sets a new baseline: messages that arrived while it was removed are **not** exported, unless you use `initial_sync = "all_history"`, which exports everything again. Exported Markdown files in your output folder are never touched. Delete them yourself if you want. Also remove **imessage-sync** from System Settings → Privacy & Security → Full Disk Access.

### 11. Upgrade

1. Download and unzip the new release (steps 1–2). **Don't** move the new `.imessage-sync` folder over the old one.
2. Run the **new** installer from where it was extracted. For example, if it's in Downloads:
   ```sh
   cd ~/Downloads
   ./.imessage-sync/install.sh
   ```
   It stops the agent, copies the new program, scripts, template, README and LICENSE into `~/.imessage-sync`, **keeps your `config.toml` and `state.json`**, and restarts the agent.

   To do it by hand instead: run `"$HOME/.imessage-sync/uninstall.sh"`, copy the new `imessage-sync`, `install.sh`, `uninstall.sh`, `launchd.plist.template`, `README.md` and `LICENSE` over the old ones (not `config.toml` or `state.json`), then run `"$HOME/.imessage-sync/install.sh"`.
3. If macOS asks again, re-check Full Disk Access for the new program (step 6). Remove the old entry with **−** and add it again if needed.

**State migrations:** `state.json` has a `schema_version`. A newer release may upgrade the file automatically. An older release **refuses** to read a state file written by a newer one, rather than guessing. To **roll back**, either keep a copy of `state.json` from before the upgrade and restore it along with the older program, or run `imessage-sync recover --rebaseline` with the older program. Rebaselining skips messages that arrived in between.

### 12. Privacy and limitations

- In the storage iMessage Sync manages, **only the exported Markdown files contain message content.** Apple's original Messages database stays untouched.
- **Cloud sync services may keep copies** (version history, trash, backups) after you or another program deletes a file. Deleting a file only removes it from view; it **doesn't securely erase it**, especially on APFS or synced storage.
- **Messages on the Mac may be incomplete or late.** iMessage, SMS and RCS reach the Mac only through Apple's sync (step 5). Messages Apple never delivers to the Mac can't be exported.
- **Not real time:** new messages are picked up on the next check (every 60 seconds by default) after they reach the Mac's database, and only while you're logged in.
- **Edits, unsends and reactions** are limited in v1 (see [What is exported](#what-is-exported-and-what-is-not)). **Attachments** are recorded by name only.
- **At least once, not exactly once:** in rare failures (see [Recovery](#recovery-and-reset)) a message can be exported twice. It's never silently skipped. A duplicate has the same timestamp, sender and text as the original.
- **Messages in more than one conversation:** a message linked to several conversations is written into **each** of those conversations' files. A message the database links to no conversation goes into a conversation with ID `unassigned:<sender>`.
- **Deleted exports are not recreated.** Another program may process and delete files in the output folder. iMessage Sync won't write them again.

---

## Output format

Each file is named `chat-<16 hex characters>_<UTC time>_<random UUID>.md`. The hex part is a hash of the conversation ID, so names never include phone numbers or contact names. Example:

````markdown
# Conversation: Family

## Participants
- Jane Doe (+15550100001)
- +15550100002

## Messages

### 2026-12-05T16:42:00Z — Jane Doe

```text
Message text.
```

### 2026-12-05T16:43:00Z — Me

```text
Reply text.
```
````

How the format works:

- Files are plain transcripts: a title, the participants, then each message. There's no hidden metadata.
- Each message has a `###` heading with its UTC time and sender (`Me` for messages you sent).
- Message text sits **verbatim** inside a fenced code block. The fence is always longer than any run of backticks in the text, so message content can't break the file's structure.
- Within a file, messages are sorted by timestamp, then by database row.
- Group chats and direct chats are always separate conversations, even with the same people, and get different file-name prefixes. If Apple doesn't record a conversation's participants, the Participants section is left out.
- The file-name prefix is a hash of Apple's conversation ID (`chat.guid`, or `chat-rowid:<n>` if that's missing), so every file from the same conversation starts with the same `chat-…` prefix.

## Configuration reference

`~/.imessage-sync/config.toml`:

| Key | Default | Meaning |
| --- | --- | --- |
| `output_dir` | (required) | Local folder for Markdown files. `~` expands to your home folder. Must not be inside `~/.imessage-sync` or `~/Library/Messages`. |
| `poll_interval_seconds` | `60` | Time between checks (5–86400). |
| `recent_guid_limit` | `100` | How many recently exported message IDs to remember, so a retry after an interrupted cycle skips them. |
| `reconciliation_window_hours` | `24` | Reserved. v1 exports only newly added messages (edits aren't re-exported). |
| `initial_sync` | `"from_now"` | `"from_now"`: the first run records a baseline only. `"all_history"`: the first run exports every message already on this Mac. |
| `use_contacts` | `true` | Look up names in this Mac's Contacts (read-only, covered by the same Full Disk Access). Numbers are matched on their digits, ignoring formatting and a missing country code; a number that matches two different names is left as a number. |
| `log_level` | `"info"` | `error`, `warn`, `info`, `debug` or `trace`. Logs never contain message content. |
| `messages_db_path` | `~/Library/Messages/chat.db` | Advanced/testing only. |

Unknown keys are rejected so typos are caught.

## Commands

```text
imessage-sync run            Poll continuously (what the LaunchAgent runs)
imessage-sync export-once    One collection cycle, then exit
imessage-sync status         Config, checkpoint, last export, agent status (no message content)
imessage-sync doctor         Diagnose Full Disk Access, schema, output folder, agent setup
imessage-sync install        Same as running install.sh
imessage-sync uninstall      Same as running uninstall.sh
imessage-sync check-config   Validate config.toml
imessage-sync recover --rebaseline | --all-history
imessage-sync --version
```

Only one instance can run at a time. If a second one starts (for example `export-once` while the agent is running), it exits with *"another imessage-sync process is already running"*. To run commands by hand, stop the agent first with `uninstall.sh`.

## Recovery and reset

How the checkpoint works:

- The **checkpoint** is the highest Messages database row ID already handled. It moves forward **only after** every file of a cycle has been fully written to disk.
- **If writing a file fails** (disk full, output folder unavailable): the checkpoint doesn't move and the messages are retried on the next check.
- **If the program is stopped or crashes mid-write:** only a hidden temporary file (`.imessage-sync-tmp-…`, never `.md`) can be left behind. It's removed on the next run. Files that were already published are recorded by ID, so they aren't written again.
- **If files were written but `state.json` couldn't be updated:** the same messages are exported again on the next run. That gives duplicates, never loss. The bounded list of recent IDs (`recent_guid_limit`) can't prevent duplicates after long delays, database rebuilds or some crashes, so delivery is *at least once*, not exactly once.

**Database reset or rebuild** (for example after restoring a Mac or resetting Messages in iCloud): iMessage Sync checks a one-way hash of the database's internal identifier and makes sure row IDs never go backwards. If either check fails, it **stops exporting** and reports *"the Messages database appears to have been reset or rebuilt"*. It doesn't guess. Choose one of these:

```sh
# Continue from the newest message currently on the Mac (exports nothing older):
"$HOME/.imessage-sync/imessage-sync" recover --rebaseline
```

```sh
# Or export every message currently on the Mac again (may create many files and duplicates):
"$HOME/.imessage-sync/imessage-sync" recover --all-history
```

Stop the agent with `uninstall.sh` before running `recover`, then run `install.sh` again afterwards.

**Corrupt `state.json`:** iMessage Sync refuses to run rather than starting over silently. Restore the file from a backup, or use `recover --rebaseline`.

## Troubleshooting

**`permission denied` when running a command:**
The file may have lost its executable permission, for example after copying with another tool. Fix it with:
```sh
chmod 755 "$HOME/.imessage-sync/imessage-sync" "$HOME/.imessage-sync/install.sh" "$HOME/.imessage-sync/uninstall.sh"
```

**`operation not permitted` or `access … was denied`:**
Full Disk Access is missing. Grant it to Terminal for manual commands and to `~/.imessage-sync/imessage-sync` for the background agent (step 6), then run `doctor` again. After changing Terminal's access, quit and reopen Terminal.

**"cannot be opened because the developer cannot be verified" (unsigned binary / Gatekeeper):**
Releases are **not signed or notarized by Apple** yet, so macOS may block the program the first time. Allow **only this program**; don't turn off Gatekeeper system-wide.
- Either: open System Settings → Privacy & Security, scroll to the message about "imessage-sync", and click **Open Anyway**. Then run the command again and confirm.
- Or remove the download quarantine flag from just this folder:
  ```sh
  xattr -dr com.apple.quarantine "$HOME/.imessage-sync"
  ```
Only do this for a ZIP downloaded from this project's official Releases page, ideally after checking `SHA256SUMS`.

**Invalid config:**
Run `"$HOME/.imessage-sync/imessage-sync" check-config`. The message names the problem. Common causes: the `CHANGE_ME` placeholder is still there, the path doesn't start with `/` or `~/`, quotes are missing around the path, or a key is misspelled.

**SMS/RCS (green bubbles) are missing:**
They have to show up in the Mac's Messages app first. Check Text Message Forwarding on the iPhone (step 5), keep the iPhone on, unlocked and online, and look in Messages on the Mac. If they're not there, iMessage Sync can't export them.

**The service isn't running:**
```sh
"$HOME/.imessage-sync/imessage-sync" status
launchctl print "gui/$(id -u)/com.local.imessage-sync"
```
- *Not installed:* run `"$HOME/.imessage-sync/install.sh"`.
- *Loaded, not running, last exit code 77:* the program has no Full Disk Access (step 6). Grant it, then run `install.sh` again.
- *Loaded, not running, other last exit code:* usually missing Full Disk Access for the `imessage-sync` program, or a config problem. To see live logs, run `"$HOME/.imessage-sync/uninstall.sh"`, then `"$HOME/.imessage-sync/imessage-sync" run` in Terminal (press Control-C to stop), then run `install.sh` again.
- *Bootstrap failed: 5: Input/output error:* the agent was probably still loaded. Run `uninstall.sh`, then `install.sh`.

**No output files appear:**
1. The first run only sets a baseline, so send a **new** message after it.
2. Check the message is visible in Messages on the Mac.
3. Check `status` for **Checkpoint**, **Last export** and the output folder path.
4. Run `doctor` and fix any `FAIL` lines.
5. Make sure no other program deletes files from the output folder right away. Files deleted downstream are intentionally not recreated.

## Building from source

Requires Rust stable on an Apple Silicon Mac.

```sh
cargo test                       # synthetic fixtures only; never reads your Messages
cargo build --release
packaging/build-release.sh       # creates dist/imessage-sync-vX.Y.Z-macos-arm64.zip and SHA256SUMS
packaging/verify-release.sh dist/imessage-sync-v*-macos-arm64.zip
```

Source layout: `src/db.rs` reads the database read-only and adapts to its layout, `src/export.rs` runs one collection cycle, `src/markdown.rs` writes the output format, `src/state.rs` handles the checkpoint, and `packaging/` holds the installer and LaunchAgent template. Releases come from `.github/workflows/release.yml` when a tag `vX.Y.Z` matching the version in `Cargo.toml` is pushed.

## License, security, contributing

- License: [MIT](../LICENSE).
- Security and privacy issues: see [SECURITY.md](../SECURITY.md). **Never attach real messages, `chat.db` files or exported Markdown to issues.**
- Contributions: see [CONTRIBUTING.md](../CONTRIBUTING.md).
