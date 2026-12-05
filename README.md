# iMessage Sync

Saves your new iMessages and texts as Markdown files in a folder on your Mac.

- Runs in the background and checks for new messages every minute.
- Writes one file per conversation each time it finds something new.
- Read-only: it never changes your messages. No accounts, no cloud, no tracking.

Requires a Mac with Apple Silicon (M1 or later) and Messages signed in on that Mac.

## Install

1. **Download** `imessage-sync-vX.Y.Z-macos-arm64.zip` (`vX.Y.Z` is the version number) from the [latest release](https://github.com/tylermurry/imessage-sync/releases/latest). Don't use the "Source code" downloads.
2. **Double-click** the ZIP in your Downloads folder to unzip it. (If your browser already unzipped it, skip this.)
3. **Open Terminal** (press `Command + Space`, type `Terminal`, press Return), then paste this and press Return:

   ```sh
   ~/Downloads/.imessage-sync/install.sh
   ```

4. **Answer two prompts:**
   - **Where to save messages:** press Return to use `~/Documents/iMessageSyncOutput`, or drag in a different folder.
   - **Permission:** System Settings opens to **Full Disk Access**. Drag `imessage-sync` from the Finder window that pops up into the list, make sure its switch is on, then press Return in Terminal.

That's it. Send yourself a message, and a new `.md` file will show up in your folder within a minute.

> Old messages aren't copied, only messages that arrive after you install.

## Everyday use

You don't need to do anything. It starts automatically when you log in.

To check that it's running:

```sh
~/.imessage-sync/imessage-sync status
```

To stop it:

```sh
~/.imessage-sync/uninstall.sh
```

Stopping keeps your settings and saved files. To start it again, run `~/.imessage-sync/install.sh`.

To update, download and unzip the new version, then run step 3 again. Your settings are kept.

## Good to know

- **Only messages on your Mac are saved.** To get texts from your iPhone (green bubbles), turn on Messages in iCloud and Text Message Forwarding on the iPhone.
- **Your saved files are private.** If the folder syncs to a cloud service, that service has a copy too.
- **Names come from your Mac's Contacts.** People in your contacts show by name; everyone else shows as their number. Set `use_contacts = false` in `~/.imessage-sync/config.toml` to always show numbers.
- **Photos and attachments aren't copied.** Only their names are listed.
- **Edits, unsends and deleted messages aren't updated** after a message is saved.
- **You can delete or move the saved files freely.** They won't be recreated.

## Something not working?

Run this and follow what it says:

```sh
~/.imessage-sync/imessage-sync doctor
```

Common fixes:

- **"Operation not permitted":** `imessage-sync` needs Full Disk Access. Run `~/.imessage-sync/install.sh` again and follow the permission prompt.
- **No files appear:** make sure the message shows up in Messages on your Mac first.

For more detail, see the [detailed guide](docs/GUIDE.md). It covers manual setup, settings, recovery and troubleshooting.

## License

[MIT](LICENSE). Found a security issue? See [SECURITY.md](SECURITY.md). Please never share real messages in bug reports.
