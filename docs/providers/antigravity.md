# Antigravity

OpenQuota tracks the shared Gemini and Claude quota pools reported by Antigravity, along with
local token usage and API-equivalent spend estimated from Antigravity's local session transcripts.

| Metric        | Meaning                                                      |
| ------------- | ------------------------------------------------------------ |
| Session       | Shared Gemini pool in the rolling 5-hour window              |
| Weekly        | Shared Gemini pool in the weekly window                      |
| Argon Weekly  | Gemini Argon pool in the weekly window, when reported        |
| Claude        | Shared non-Gemini pool in the rolling 5-hour window          |
| Claude Weekly | Shared non-Gemini pool in the weekly window                  |
| Trend         | 30-day local usage sparkline from Antigravity transcripts    |
| Today         | Local tokens and estimated spend recorded today              |
| Yesterday     | Local tokens and estimated spend recorded yesterday          |
| Last 30 Days  | Local tokens and estimated spend across the trailing 30 days |

Only the pools available to the signed-in account are shown.

The Session and Claude five-hour pools start on first use. Until then the dashboard shows 0% used
and **Not started** instead of a reset countdown, and the menu bar omits the value.
Weekly windows retain their reported reset time even at 100% remaining. Display rules are shared
with the other cards; Antigravity does not introduce separate status labels or percentage formatting.

## Quota source

When Antigravity CLI 1.5.22 or later is installed, OpenQuota reads the quota windows from
`agy usage --json` first. It looks for `agy` in the official install directory
(`%LOCALAPPDATA%\agy\bin` on Windows, `~/.local/bin` elsewhere), the Homebrew directories and
the absolute entries of `PATH`, and runs it with automatic updates disabled. Run the command in a
terminal to see the CLI's own sign-in or version message.

When the CLI is missing, fails, or reports no readable windows, OpenQuota falls back to a running
Antigravity language server and the shared sign-in described below. The plan name comes from a
running language server when one is available.

## Sign-in and local data

Sign in through Antigravity or run `agy`. OpenQuota reuses Antigravity's locally stored credentials
and can also discover a compatible running Antigravity language server. No API key needs to be added
to OpenQuota.

On Linux, `agy` keeps its sign-in in the Secret Service item `gemini`/`antigravity` or in
`~/.gemini/antigravity-cli/antigravity-oauth-token`, and OpenQuota reads them in the same order,
judged from its own environment. The file alone is used when `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=true`,
in an SSH session, without a D-Bus session bus, in a container or WSL, or within an hour of a
keyring timeout `agy` recorded. Otherwise the Secret Service item comes first, and the file is used
only when the item holds no usable sign-in or does not answer within five seconds. A renewed access
token is written back to the place it was read from. Because the order depends on the environment,
an `agy` you only run over SSH may use a different sign-in from the one OpenQuota sees on the
desktop.

Local usage is read from Antigravity's conversation transcripts under `~/.gemini/antigravity/brain/`
and `~/.gemini/antigravity-cli/brain/` (or `ANTIGRAVITY_HOME` / `ANTIGRAVITY_DATA_DIR` when set),
Gemini CLI session logs under `~/.gemini/tmp/*/chats/` (or `GEMINI_CLI_HOME` when set, skipping
manual checkpoints and deduplicating resumed sessions by message ID), and routed Gemini model usage
recorded by other supported local coding clients (`pi`, `oh-my-pi`, Claude Code, Codex CLI, Grok
CLI, Kimi Code, OpenCode, and ZCode). Models without a known API rate still appear in token counts
and model breakdowns with a missing-price indicator.

When the stored access token is rejected, OpenQuota first rereads the shared sign-in in case
Antigravity or `agy` renewed it. Access tokens OpenQuota renews itself are saved back to the shared
sign-in when possible, unless it now holds a different account or a newer token, and are also kept
in OpenQuota's own data folder.

On macOS, OpenQuota reads and writes the shared sign-in (Keychain item `gemini`, account
`antigravity`) through `/usr/bin/security`, as `agy` does. Every write sets the item's partition
list to the writer's, so writing through the same tool keeps it at `apple-tool:` and Antigravity,
`agy` and OpenQuota keep access without new Keychain prompts. If another app last wrote the item
directly, macOS may ask once to allow `security` access until the item is next saved this way. A
request left unanswered for a minute is abandoned and retried on a later refresh.

## Troubleshooting

- **Not signed in** — open Antigravity or run `agy`, complete sign-in, then refresh OpenQuota.
- **Sign-in expired** — authenticate again in Antigravity or with `agy`.
- **Quota permission denied (HTTP 403)** — Google rejected the quota request. `SUBSCRIPTION_REQUIRED` means Google did not recognize a valid license for that request. OpenQuota shows the reason and numeric reference when available.
- **Credentials could not be read** — reopen Antigravity so its local sign-in state can be restored.
- **Usage temporarily unavailable** — wait briefly and refresh again.

Cloud quota requests use the Antigravity `daily-cloudcode-pa.googleapis.com` environment.
The other Cloud Code environment can report untouched quota pools for the same login and is
not a fallback. A transient request failure keeps the last successful quota snapshot; only
explicitly identified quota windows are accepted. Per-model balances from older APIs have no
period and are not substituted for Session or Weekly. Sub2API instances must expose quota groups.

Quota requests use the versioned Antigravity CLI User-Agent and include the project when supplied
by `loadCodeAssist`; plan discovery retains the desktop User-Agent. A local language server missing
Gemini windows is followed by a cloud lookup with the CLI identity. If that lookup fails, the
server's windows stay on the card with the lookup's error as a warning.

Validated against the installed agy 1.5.12 quota mapping and read-only Cloud Code responses on
2026-12-01. Application launch and Windows/Linux runtime validation remain pending.

Validation on macOS: `cargo test --locked --offline --all-targets` passed (998 library tests,
3 ignored, plus 29 and 21 integration tests); Clippy passed with warnings denied. No shared UI
or tray formatting changed. No real login was imported, switched or renewed for these tests.
The application has not been packaged, installed or restarted.
