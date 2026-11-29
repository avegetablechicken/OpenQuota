# CLIProxyAPI

A CLIProxyAPI server keeps OAuth credentials for several upstreams and serves them all through
one port. OpenQuota connects to the server once and shows the whole server on one dashboard card,
**CLIProxyAPI**. The card lists the server's enabled credentials, one account per credential, in
upstream order: Codex, Claude, Antigravity, then Grok. Each account is marked with its upstream's
icon and shows that upstream's quotas.

## Setup

Choose **Customize → Self-hostable providers → Add Account → CLIProxyAPI**. When no Sub2API
item can be added, **Add Account** opens the new server directly. Under **Server**, enter:

- **Address**: the server's address, such as `http://127.0.0.1:8317`. The management API's own
  address (`…/v8/management`) or a gateway address (`…/v1`, `…/v1beta`) also works. OpenQuota
  reduces any of them to the server root.
- **Management key**: the server's `remote-management.secret-key`.

Select **Save**. OpenQuota stores the address and key once, in the operating system's credential
store, and reads all four upstreams together. Nothing is entered per upstream.

Customize lists each server once, as **CLIProxyAPI**, with its address and how many credentials
it has. Its switch shows or hides the server's card, and dragging it, here or on the dashboard,
moves the card among the others. Open it to see the server's own page:

- **Name** names the server's card. Its upstreams follow it everywhere else, such as
  `Home · Codex` in the menu bar. The card's **Rename…** menu item changes the same name.
- **Server** edits the connection. To keep the saved key, leave **Management key** empty. A
  different address needs its key entered again. The key is never returned to the interface.
- **Upstreams** lists Codex, Claude, Antigravity and Grok with their credential counts. Each has
  a switch that shows or hides its accounts on the server's card, and opens the metric layout
  those accounts use.
- **Proxy** applies to every request OpenQuota sends to the server. CLIProxyAPI reaches each
  upstream itself, through the credential's own proxy.
- **Remove Server** removes the key and the server's card.

You can add up to four servers. A server with the same address and the same key as one already
added is refused as a duplicate. The same server with a different management key is accepted.

An upstream with no enabled credentials on the server shows no accounts on the card. On the server's
page, its row says **No enabled credentials**, marked with a yellow dot.

Right-click the card's title to hide, refresh or customize the whole server. Right-click an
account for the same actions on its upstream alone, or to share that account's screenshot. If an
upstream cannot be read, the card names that upstream in its error.

## How quotas are read

OpenQuota lists the credentials from `GET /v8/management/credentials`. It skips any credential
that is disabled or belongs to another upstream. Grok credentials are CLIProxyAPI's `xai`
provider. It then reads each credential's usage by asking CLIProxyAPI to send the upstream's
**official** usage request as that credential (`POST /v8/management/requests/api-call`).
CLIProxyAPI inserts the credential's token and sends the request. OpenQuota reads the answer with
the same parser as the official provider:

| Card        | Request sent through CLIProxyAPI                                                   | Shown as                                                 |
| ----------- | ---------------------------------------------------------------------------------- | -------------------------------------------------------- |
| Codex       | ChatGPT's usage and reset-credit requests                                          | Session, Weekly, Spark, Spark Weekly, Rate Limit Resets  |
| Claude      | Claude Code's usage request, with Claude Code's older agent only when rate limited | Session, Weekly, Sonnet, Fable, Rate Limit Resets        |
| Antigravity | Cloud Code's quota summary, model, project and plan requests                       | Session, Weekly (the Gemini pool), Claude, Claude Weekly |
| Grok        | Grok Build's billing and settings requests                                         | Weekly                                                   |

The requests go to the official endpoints, never to a local override of an official base URL. The
official reading's other steps run too: Codex's second read to confirm an unused Plus window,
Claude's server clock offset, and Antigravity's project and model discovery. Up to four
credentials are read at once.

Rate limit resets are used the way the official Codex and Claude cards use them, with the
official requests sent through `api-call` as the credential: Codex's consume request names the
chosen credit, and Claude's redeem request names the grant matched in its reset status. Both carry
the claim's request id, so a retry uses the same credit or none. The CLIProxyAPI card shows no
token history, because the management API does not report usage per credential.

## Account states

- A credential CLIProxyAPI cannot use now (`unavailable`, or status `error`) shows the reason
  CLIProxyAPI gives in the card's warning. Its usage is still read.
- CLIProxyAPI renews credentials itself. If an upstream refuses a credential's token, the card's
  warning asks you to sign in to that credential again in CLIProxyAPI.
- If one credential's reading fails, its account keeps its last reading and the card's warning
  says why. The other
  credentials still refresh.

## Troubleshooting

- **CLIProxyAPI's management API is off**: the server answered 404 with no error. It serves its
  management routes only with `remote-management.secret-key` set. For an OpenQuota on another
  machine, remote management must also be allowed. Restart CLIProxyAPI after changing its config.
- **CLIProxyAPI refused the management key**: the key does not match the server's secret key.
- **Could not reach CLIProxyAPI**: check the address, TLS certificate, proxy and network
  connection. Certificates are verified as for [Sub2API](sub2api.md#troubleshooting).

## Not yet verified

This integration was built from CLIProxyAPI's source and tested against a simulated management API
(v8). It has not been checked against a running CLIProxyAPI server. The management API's field
names (`files`, `provider`/`type`, `auth_index`, `disabled`, `unavailable`, `status`,
`status_message`, `id_token.chatgpt_account_id`) and the `api-call` request and answer shapes may
differ in a given release. CLIProxyAPI's v0 management API is not supported.
