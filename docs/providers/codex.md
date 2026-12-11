# Codex

OpenQuota tracks Codex subscription limits and usage recorded by the Codex CLI.

## What it tracks

| Metric                           | Meaning                                                      |
| -------------------------------- | ------------------------------------------------------------ |
| Session                          | Usage remaining in the current session window                |
| Weekly                           | Usage remaining in the weekly window                         |
| Spark / Spark Weekly             | Model-specific limits when they are reported for the account |
| Extra Usage                      | Additional usage credits reported by Codex                   |
| Credit Limit                     | Usage against the credit allocation set by the workspace     |
| Rate Limit Resets                | Available reset credits                                      |
| Today / Yesterday / Last 30 Days | Tokens, model usage, and estimated spend from local logs     |
| Usage Trend                      | Recent local usage over time                                 |

The Session and Spark windows start on first use. Until then the dashboard shows 0% used and
**Not started** instead of a reset countdown, and the menu bar omits the value.

See [historical API rates and cost calculations](../pricing-history.md) for dated prices, cache charges, and coverage.

## Sign-in and local data

Sign in with the Codex CLI by running `codex` and choosing your ChatGPT account. OpenQuota reads the
same authentication data and respects `CODEX_HOME` when it is set. API-key-only sessions can produce
local usage history, but they cannot provide ChatGPT subscription limits.

Spend history is calculated locally from the Codex `sessions` and `archived_sessions` logs. Compatible
Codex usage recorded by pi (`~/.pi/agent/sessions`) or oh-my-pi (`~/.omp/agent/sessions`) can also be
included. OpenAI and OpenAI Codex usage recorded by local OpenCode sessions is included in the Codex
history. OpenQuota does not upload these local records.

## Environment file

OpenQuota reads `$CODEX_HOME/.env`, or `~/.codex/.env` when `CODEX_HOME` is unset or
empty, only when resolving proxy environment variables for Codex requests. A configured
`CODEX_HOME` must point to an existing directory. File values take precedence over process
values, including empty values. For proxy aliases, file values take precedence regardless of
whether the name is uppercase or lowercase.

The file uses parsing logic adapted from `dotenvy` 0.15.7, supporting `export`, comments, quoting,
multiline values and variable substitution. A private in-memory environment simulates Codex's
sequential assignments: earlier file values override inherited values for later substitutions,
and repeated assignments use the last value. `CODEX_` assignments are not applied to this
environment. After expansion, only `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY`, and
their lowercase aliases are retained. Helper variables are discarded and cannot be retrieved
through the proxy configuration reader. Missing files and invalid entries are ignored.

The file is never loaded into the process environment. It does not change `PATH`, `HOME`, or
the environment inherited by child processes. Other providers and general application requests do not read this file. Explicit per-provider proxy
preferences retain their precedence. File changes are read on subsequent lookups; cached HTTP
clients and proxy configuration may require restarting OpenQuota.

## Troubleshooting

- **Not logged in** — run `codex`, sign in with ChatGPT, then refresh OpenQuota.
- **Subscription usage unavailable** — replace an API-key-only login with a ChatGPT login.
- **Session expired or revoked** — sign in again with `codex`.
- **No local history** — check the active Codex data directory and the value of `CODEX_HOME`.
