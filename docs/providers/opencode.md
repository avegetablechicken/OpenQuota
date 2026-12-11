# OpenCode

OpenQuota combines OpenCode Go quota information with usage recorded by local OpenCode sessions.

## What it tracks

| Metric                           | Meaning                                        |
| -------------------------------- | ---------------------------------------------- |
| Session                          | OpenCode Go rolling-window usage               |
| Weekly                           | OpenCode Go weekly usage                       |
| Monthly                          | OpenCode Go monthly usage                      |
| Today / Yesterday / Last 30 Days | Hosted usage and spend, per device and account |
| Usage Trend                      | Recent usage over time, per device and account |

Go quota rows appear when a compatible OpenCode Go login is available. Local history can still be
shown when OpenCode has been used without that plan.

The Go meters come from OpenCode's account usage endpoint, so they include usage from all devices
and reflect the limits enforced by OpenCode. Local usage history remains separate and is read from
the OpenCode data directory. OpenCode-hosted requests remain on the OpenCode card; direct Anthropic
requests are attributed to Claude, while direct OpenAI and OpenAI Codex requests are attributed to
Codex.

## Account history

With an OpenCode Go key, OpenQuota also reads the workspace's
[usage export](https://opencode.ai/docs/console/api/usage-export) with the same key and shows it as
the card's **Account** history. It covers every device and client that uses the workspace, and
its costs are the ones OpenCode reports. Only OpenCode-hosted rows (Go and Zen) are counted;
requests through your own Claude, Codex or other subscriptions belong on those cards. The export
counts whole UTC days, so each day is shown on its UTC date.

If the export cannot be read, the quotas still refresh and OpenQuota keeps the last history
for the same Go key. Switching or rotating keys starts a separate reading. OpenQuota checks a
digest of the key before reusing cached account data. Device history remains available across
key changes. Members of a shared workspace who cannot read its usage see no account history.

The Session window starts on first use. Until then the dashboard shows 0% used and **Not started**
instead of a reset countdown, and the menu bar omits the value.

## Sign-in and local data

Sign in to OpenCode Go or use OpenCode locally first. OpenQuota reads OpenCode's local authentication
data and databases from its data directory. OpenQuota checks `opencode --version`: major versions
2 and above read only the `credential` table in `opencode.db`; versions below 2 (including 0.x)
read only `auth.json`. Missing or unreadable database credentials never fall back to the old file.
If the installed version cannot be determined, credential loading reports an error.
`OPENCODE_DATA_DIR` and `XDG_DATA_HOME` are respected
when present.

To use a Go workspace API key instead, set `OPENCODE_GO_API_KEY` in the environment used to launch
OpenQuota; it takes priority over OpenCode's own login. The key is used for the account-wide Go
meters.

Local history works independently of sign-in. OpenQuota reads both generations of the OpenCode
message database and counts migrated messages once. When the CLI's `OPENCODE_DB` override is set,
OpenQuota reads that database (relative to the data directory unless absolute) for both history
and v2 credentials instead of scanning the data directory.

## Troubleshooting

- **OpenCode was not detected** — sign in to OpenCode Go or complete a local OpenCode session.
- **Login data could not be read** — sign in to OpenCode Go again.
- **Data directory could not be read** — check the configured data directory and its permissions.
- **Local usage unavailable** — check that the OpenCode data directory and database are readable,
  then refresh.
