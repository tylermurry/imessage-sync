# Security and privacy

## Reporting a vulnerability

Please report security or privacy problems privately using GitHub's **"Report a vulnerability"** button (Security tab → Advisories). If that's not available, open a minimal public issue asking a maintainer to contact you, and leave the details out of the issue.

**Never include real message content.** Do not attach `chat.db` files, exported Markdown, screenshots of conversations, phone numbers or contact names. Describe the problem, or reproduce it with synthetic data built from `tests/fixtures/`.

## What the project promises

- No network access, telemetry or cloud integration.
- Apple's Messages database is opened read-only and never modified.
- Message content is written only to the configured output folder. It never goes to `~/.imessage-sync`, `/tmp`, logs or diagnostics.
- `state.json` contains identifiers, hashes and timestamps only.

If any of these doesn't hold, please report it as a vulnerability.
