# Contributing

- Run `cargo fmt`, `cargo clippy --all-targets -- -D warnings` and `cargo test` before opening a pull request. CI runs the same checks on macOS.
- Tests must use **synthetic** fixtures only (`tests/fixtures/*.sql`, `tests/common`). Never commit or attach real Messages data or exports.
- Never log message text, previews, senders, phone numbers or attachment names. Log counts and status only.
- Keep the dependency list minimal and avoid anything that makes network calls.
- Changes to the database adapter (`src/db.rs`) need a fixture showing the schema variant they support.
