# Test fixtures

These SQL scripts build **synthetic** Messages-style SQLite databases at test
time (see `tests/common/mod.rs`). They contain only invented identifiers in the
reserved `555-01xx` range and `example.com`. Never add real Messages data here.

- `modern_schema.sql` – macOS 13+ style: nanosecond dates, `attributedBody`,
  AUTOINCREMENT, `_SqliteDatabaseProperties` identifier, attachment tables.
- `legacy_schema.sql` – older style: second-precision dates, no rich text,
  no attachment tables, no database identifier.
- `unsupported_schema.sql` – missing required columns; must be rejected.
