# Trello CLI

[![CI](https://github.com/kaimingguo/trello-cli/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/kaimingguo/trello-cli/actions/workflows/ci.yml)
[![Coverage](https://codecov.io/gh/kaimingguo/trello-cli/graph/badge.svg)](https://codecov.io/gh/kaimingguo/trello-cli)
[![Release](https://img.shields.io/github/v/release/kaimingguo/trello-cli)](https://github.com/kaimingguo/trello-cli/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Rust 1.88+](https://img.shields.io/badge/rust-1.88%2B-orange.svg)](https://www.rust-lang.org)
[![Platforms](https://img.shields.io/badge/platforms-macOS%20%7C%20Linux%20%7C%20Windows-lightgrey.svg)](#download-a-release)

`trello` is a command-line client for the [Trello REST API][trello-rest],
built for both interactive work and unattended automation on Windows, macOS,
and Linux.

- Grouped commands generated from a pinned copy of Trello's API reference.
- Seven output formats, with JSON by default when stdout is not a terminal.
- Built-in jq-style result filtering with `--query`.
- Offline `--dry-run` previews of every command.
- Tokens kept in the OS credential store, never in plain text.

[![asciicast](https://asciinema.org/a/1276791.svg)](https://asciinema.org/a/1276791)

The demo shows dry-runs only: default board and list, `cards next` with a
Trello URL, `search --all`, and inputs checked before any request.

## Status

The client is in development toward v1. 233 of the 262 commands in the
inventory run today:

| Group | Commands |
| --- | --- |
| `members` | 45 |
| `boards` | 42 |
| `cards` | 42 |
| `workspaces` | 26 |
| `actions` | 16 |
| `checklists` | 12 |
| `lists` | 11 |
| `notifications` | 11 |
| `custom-fields` | 8 |
| `tokens` | 8 |
| `labels` | 5 |
| `webhooks` | 5 |
| `search` | 2 |

`cards next`, `cards previous`, `cards archive`, `cards unarchive`, and
`cards complete` come on top of the inventory. The `auth`,
`profile`, and `skill` utilities are complete. The remaining groups, which
are `enterprises`, `plugins`, `applications`, `batch`, and `emoji`, are
mapped but not yet runnable.
`cargo xtask inventory coverage` prints the current numbers.

## Roadmap

v0.4 added card actions and the `workspaces`, `notifications`,
`custom-fields`, `tokens`, and `webhooks` groups;
[CHANGELOG.md](CHANGELOG.md) lists every release. Next is v0.5: the
`enterprises`, `plugins`, `applications`, `batch`, and `emoji` groups, for
all 262 inventory commands.
[docs/SPEC.md](docs/SPEC.md) holds the version plan, the to-do list, and the
specification of planned features.

## Install

### Download a release

[GitHub Releases][releases] has prebuilt binaries:

| Platform | Archive |
| --- | --- |
| macOS, Apple silicon | `trello-<version>-macos-arm64.tar.gz` |
| Linux, x86-64 (glibc) | `trello-<version>-linux-x86_64.tar.gz` |
| Windows, x86-64 | `trello-<version>-windows-x86_64.zip` |

Each archive has a `.sha256` checksum next to it. Extract the `trello`
binary (`trello.exe` on Windows) and put it on your `PATH`:

```sh
shasum -a 256 -c trello-v0.4.0-macos-arm64.tar.gz.sha256
tar -xzf trello-v0.4.0-macos-arm64.tar.gz
sudo install trello-v0.4.0-macos-arm64/trello /usr/local/bin/
```

The macOS binary is not notarized. If a browser download is blocked, clear
the quarantine flag with `xattr -d com.apple.quarantine /usr/local/bin/trello`.

### Install with Cargo

The crate is [`trello-wrapper`][crate] on crates.io, because the names
`trello`, `trello-rs`, and `trello-cli` were already taken. It installs
the `trello` command. Build it with a stable Rust toolchain (1.88 or
later):

```sh
cargo install trello-wrapper
```

The crate's library is the CLI's implementation, not a stable API: it may
change in any release. A supported Rust library is planned; see
[docs/SPEC.md](docs/SPEC.md).

[crate]: https://crates.io/crates/trello-wrapper

### Build from source

From a clone of this repository:

```sh
cargo install --path .
```

The `skill` group is a default feature. To build without it, add
`--no-default-features`.

## Docker

The `Dockerfile` builds a small image with the CLI as its entry point:

```sh
docker build -t trello-cli .
docker run --rm trello-cli --help
```

Containers have no OS credential store, so pass credentials through the
environment. With both variables set, the CLI never needs the store:

```sh
export TRELLO_API_KEY=your-api-key TRELLO_API_TOKEN=your-token
docker run --rm -e TRELLO_API_KEY -e TRELLO_API_TOKEN trello-cli boards --fields name,url
```

- **Output** is JSON by default, because a container's stdout is not a
  terminal unless you run with `-t`.
- **Config:** profiles live at `/home/nonroot/.config/trello/config.toml`.
  Mount a volume there to keep them between runs, for example
  `-v trello-config:/home/nonroot/.config/trello`. Commands that store a
  token, such as `auth login`, fail with exit 1 in a container; use the
  environment variables instead.
- **Files:** the working directory is `/work`. Mount a host directory there
  for uploads and downloads. The image runs as user 65532, so use
  `--user "$(id -u):$(id -g)"` to write files you own:

  ```sh
  docker run --rm --user "$(id -u):$(id -g)" -v "$PWD:/work" \
    -e TRELLO_API_KEY -e TRELLO_API_TOKEN \
    trello-cli boards exports download BOARD_ID EXPORT_ID --download export.json
  ```

- **Dry-runs** need neither credentials nor network:
  `docker run --rm trello-cli cards get CARD_ID --dry-run -o yaml`.

## Quick start

1. Get an API key from the [Trello Power-Up admin page][power-ups] and save
   it in a profile:

   ```sh
   trello profile set --api-key "your-api-key"
   ```

2. Authorize the CLI. This opens Trello's consent page in a browser, and you
   paste the issued token at a hidden prompt:

   ```sh
   trello auth login
   ```

3. Run commands:

   ```sh
   trello boards --fields name,url
   trello boards get BOARD_ID
   trello lists cards list LIST_ID --query '[.[] | {id, name}]'
   trello cards create --board 'My board' --name 'Draft release notes' --dry-run
   trello cards next https://trello.com/c/AbCd1234
   ```

   Creating or moving cards needs a token with write access:
   `trello auth login --scope read,write`.

## Commands

Commands follow the pattern `trello <group> [<operation>] [<arguments>] [<options>]`.
Help is the reference for every command:

```sh
trello --help                  # groups and global options
trello boards --help           # a group's operations and its default operation
trello boards get --help       # arguments, flags, and the request it sends
```

Operation help ends with the HTTP request, such as
`Request: GET /1/boards/{id}`. Deprecated operations are labeled in help and
print a warning on stderr when run.

### Arguments and flags

- **Path IDs** are positional arguments: `trello cards get CARD_ID`.
- **Trello URLs as IDs:** a card, board, or member profile URL works
  wherever that kind of ID does: path IDs such as
  `trello cards get https://trello.com/c/AbCd1234/...` or
  `trello members get https://trello.com/u/ada`, `--board`, and the card,
  board, and member ID flags, such as `--id-card`, `--id-board`,
  `--id-members`, and `search --id-boards` (each comma-separated item). The
  CLI sends the card's or board's short link, or the member's username,
  which Trello accepts as IDs. Member URLs must have the
  `https://trello.com/u/<username>` form. A URL of the wrong kind, or a
  Trello URL for anything else, exits 2; the error names the argument
  (`<ID>`, `<CARD>`, or a flag such as `--id-board`) without repeating the
  URL. Other URLs are left alone.
- **Request parameters** are kebab-case flags named after Trello's
  parameters: `idList` becomes `--id-list`.
- **Booleans** take explicit `true` or `false`. **Comma-separated**
  parameters take one value (`--fields name,url`). **Repeated** parameters
  repeat the flag. Giving a single-value flag twice is an error.
- **`--api-` flags** are Trello parameters whose names clash with CLI
  options. For example, the search commands take `--api-query`, because
  `--query` is the local result filter.
- **Default operations**: `trello boards` is `trello boards list`.

### Cards by board and list name

`cards create` finds the list by name, so a card needs no list ID. Defaults
can stand in for the flags:

```sh
export TRELLO_DEFAULT_BOARD="GTD"
export TRELLO_DEFAULT_LIST="Inbox"

trello cards create --name "Write report"                     # default board and list
trello cards create --board "GTD" --name "Write report"       # a board by name
trello cards create --board "GTD" --list "Waiting" --name "Call back"
```

- **Board:** `--board <NAME|ID>`, or `TRELLO_DEFAULT_BOARD` when the flag is
  absent.
- **List:** `--list <NAME|ID>`, or `TRELLO_DEFAULT_LIST` when the flag is
  absent. Without either, the card goes to the board's first list, the
  leftmost one.
- **IDs:** a 24-digit hexadecimal value is an ID. A list ID is used as it
  is and needs no board. `--id-list <ID>` still works and cannot be combined
  with `--board` or `--list`.
- **Matching:**
  - Names match open boards and lists exactly, including case.
  - A name that matches nothing fails with a "not found" error (exit 4).
  - A name that matches several fails and lists their IDs (exit 2); the CLI
    never guesses.
- **No board:** without `--board`, `TRELLO_DEFAULT_BOARD`, a list ID, or
  `--id-list`, the command exits 2 before any request.
- **Requests:** a board name is looked up with
  `GET /1/members/me/boards?filter=open&fields=name`, and the board's lists
  with `GET /1/boards/{id}/lists?filter=open&fields=name,pos`.
- **Dry-run:** names cannot be looked up offline, so the plan shows the
  lookups a live run would make, and `LIST_ID` stands in for the list's ID.

### Card actions

```sh
trello cards next CARD_ID       # move to the list on the right
trello cards previous CARD_ID   # move to the list on the left
trello cards archive CARD_ID    # archive; reversible
trello cards unarchive CARD_ID  # restore from the archive
trello cards complete CARD_ID   # move to the done list, mark the due date complete
```

`CARD_ID` is a card ID, short link, or card URL. `cards delete` removes a
card for good; `cards archive` is the reversible alternative.

#### `cards next` and `cards previous`

- Lists are taken in board order, left to right, skipping closed lists.
- If the card is already in the rightmost list (or leftmost, for
  `previous`), the command exits 4 and says there is no next (or previous)
  list. The card is not changed. A card in a closed list also exits 4.
- A move reads the card (`GET /1/cards/{id}?fields=idList,idBoard`), then
  its board's open lists, then sends `PUT /1/cards/{id}?idList=...`. The
  result is Trello's response to the update.
- A dry-run shows the reads and the update, with `LIST_ID` in place of the
  list a live run would pick.

#### `cards archive` and `cards unarchive`

- Each sends one request: `PUT /1/cards/{id}?closed=true`, or
  `closed=false` to restore. The result is Trello's response.
- Archiving an archived card, or restoring an open one, is not an error.

#### `cards complete`

```sh
trello cards complete CARD_ID                     # the list named Done
trello cards complete CARD_ID --list "Shipped"    # another list, by name or ID
trello cards complete CARD_ID --keep-due          # move only
```

- Moves the card to its board's done list and sets `dueComplete=true` in
  one update: `PUT /1/cards/{id}?idList=...&dueComplete=true`.
  `--keep-due` leaves the due date as it is and only moves the card.
- A card already in the done list is still updated. This is not an error.
- **The done list,** first match wins:
  1. `--list <NAME|ID>`.
  2. `TRELLO_DONE_LIST`, a list name or ID.
  3. An open list named `Done`, in any case.
- A 24-digit hexadecimal value is a list ID and is used as it is, without
  reading the board.
- Names from `--list` and `TRELLO_DONE_LIST` match exactly, including case.
  Only the built-in `Done` ignores case.
- Only open lists on the card's own board are considered.
- **No match:** exit 4 before any change. The note lists the board's open
  lists and suggests `--list` or `TRELLO_DONE_LIST`.
- **Several matches,** such as `Done` and `DONE`: exit 2 before any change,
  listing their IDs.
- **Requests:** `GET /1/cards/{id}?fields=idBoard`, then
  `GET /1/boards/{id}/lists?filter=open&fields=name,pos`, then the update.
  A list ID skips the two reads.
- A dry-run shows the reads and the update, with `LIST_ID` in place of the
  list a live run would pick. An empty `--list` exits 2 before any request.

### Request bodies

Routes with a JSON body accept body-field flags, or the whole body as one of:

- `--body '<json>'`
- `--body-file <path>`, or `--body-file -` for stdin. The body is JSON
  unless `--content-type <media-type>` names another type the route
  documents.

Body-field flags cannot be combined with `--body` or `--body-file`.

A body-field flag sends its value as a JSON string, number, or boolean.
For a field that takes an array or object, send the whole body instead.
For example, a `list` custom field's options:

```sh
trello custom-fields create --body '{"idModel": "BOARD_ID",
  "modelType": "board", "name": "Size", "type": "list", "pos": "bottom",
  "options": [{"value": {"text": "S"}}, {"value": {"text": "L"}}]}'
```

A flag whose type is JSON, such as the `--value` of
`custom-fields options create`, takes an array or object directly:

```sh
trello custom-fields options create FIELD_ID --value '{"text": "M"}' --pos bottom
```

### Uploads

Routes that accept files take a file flag, such as `--file` or
`--file-source`, and repeatable `--form name=value` fields. In a form value,
`@path` sends a file and `@@` sends a literal leading `@`. Uploads cannot
read stdin.

```sh
trello cards attachments create CARD_ID --file ./report.pdf --name Report
trello cards attachments create CARD_ID --form file=@./photo.png --form mimeType=image/png
```

### Downloads

Routes that return files require `--download <path>` or `--download -` for
stdout:

```sh
trello boards exports download BOARD_ID EXPORT_ID --download ./export.json
```

- A file download needs an existing directory and never overwrites. It fails
  with exit 1 if the destination exists, and leaves no partial file behind.
- `--download -` streams raw bytes. If a failure happens after bytes were
  written, stderr warns that the output may be incomplete.
- Live downloads do not accept `--output` or a query.

### Pagination

Paginated operations accept `--all`, which fetches every page and combines
the results:

```sh
trello boards actions list BOARD_ID --all
```

`--all` cannot be combined with the page controls it manages, such as
`--limit`, `--before`, or `--page`. It fails with exit 4 rather than return
an incomplete result: after 1,000 pages, after 100,000 items, or when a page
cursor stops advancing.

## Authentication and profiles

A profile holds an API key and an optional default output format. The token
lives in the OS credential store: Windows Credential Manager, macOS
Keychain, or Linux Secret Service. Select a profile with `--profile <name>`
or `TRELLO_PROFILE`; the default is `default`.

| Command | Purpose |
| --- | --- |
| `trello profile set --api-key <key>` | Save the API key. |
| `trello profile set --default-output <format>` | Set the profile's output format; `--clear-default-output` removes it. |
| `trello profile list` | List profiles. |
| `trello profile delete` | Delete the profile and its stored token, without revoking the token. |
| `trello auth login` | Authorize in a browser. `--scope read,write,account` and `--expires 1hour\|1day\|30days\|never` adjust the grant; `--no-browser` prints the consent URL instead. |
| `trello auth login --method token` | Paste an existing token at a hidden prompt, or pipe it with `--token-stdin`. |
| `trello auth token --token-stdin` | Validate and save an existing token. |
| `trello auth status [--check]` | Show where the key and token come from; `--check` verifies them with Trello. |
| `trello auth logout [--revoke]` | Remove the stored token, optionally revoking it first. |

`auth login` asks for read access unless `--scope` says otherwise. When
Trello rejects a change because the token lacks permission ("unauthorized
card permission requested"), the error exits 3 and suggests
`trello auth login --scope read,write`.

Tokens are validated before they are saved. Prefer `--token-stdin` or
environment variables to a positional token, which can appear in shell
history and process listings.

The `tokens` commands take the token to inspect as their first argument,
for example `trello tokens get "$TRELLO_TOKEN" --webhooks true`. Error
messages and dry-run plans redact that argument even when it is not the
profile's token, but the same caution about shell history applies.

The config file is at:

| Platform | Path |
| --- | --- |
| Windows | `%APPDATA%\trello\config.toml` |
| macOS | `~/Library/Application Support/trello/config.toml` |
| Linux | `${XDG_CONFIG_HOME:-~/.config}/trello/config.toml` |

### Environment and automation

Settings resolve in this order: command-line flags, then the environment,
then the profile, then built-in defaults.

| Variable | Purpose |
| --- | --- |
| `TRELLO_PROFILE` | The profile to use. |
| `TRELLO_OUTPUT` | The output format. |
| `TRELLO_API_KEY` | The API key, before the profile's. |
| `TRELLO_API_TOKEN` | The token, before `TRELLO_TOKEN` and the credential store. |
| `TRELLO_CA_BUNDLE` | A PEM file of extra trusted root certificates. |
| `TRELLO_DEFAULT_BOARD` | The board for `cards create` without `--board`. |
| `TRELLO_DEFAULT_LIST` | The list for `cards create` without `--list`. |
| `TRELLO_DONE_LIST` | The list for `cards complete` without `--list`. |
| `HTTPS_PROXY`, `NO_PROXY` | Proxy settings. |

With both `TRELLO_API_KEY` and `TRELLO_API_TOKEN` set, the CLI never touches
the credential store, which suits CI. `--no-input` disables prompts; they
are also disabled when stdin is redirected.

## Output

Results go to stdout and diagnostics to stderr. A failed command prints no
result. Choose a format with `-o, --output <format>`, `TRELLO_OUTPUT`, or a
profile default. Without one, the CLI prints `table` on a terminal and
`json` otherwise.

| Format | Output |
| --- | --- |
| `json` | One JSON document. |
| `jsonc` | JSON preceded by a `// trello result` or `// trello dry-run` comment. |
| `yaml` | One YAML document with JSON-compatible values. |
| `yamlc` | YAML preceded by a `# trello result` or `# trello dry-run` comment. |
| `table` | Rows with headers, for people. A single object, such as one card or a dry-run plan, reads down the page as `key` and `value` rows. |
| `tsv` | Rows, tab-separated, with each cell encoded as JSON. A single object is one row. |
| `none` | Nothing; only the exit status and diagnostics. |

Output never contains ANSI escapes. API results keep Trello's response
shape. The CLI's own results, such as `auth status` or `profile list`, have
the same fields in every format.

## Result queries

`--query '<expr>'` filters the result with jq syntax before it is rendered,
and `--query-file <path|->` reads the expression from a file or stdin:

```sh
trello boards --query '[.[] | select(.closed == false) | {id, name}]' -o tsv
trello cards get CARD_ID --query '.name' -o json
```

Queries are checked before any request is sent: invalid syntax exits 2. One
result is printed as is, several as an array, and none as `[]`. Queries
cannot read files, the network, or the environment. They run under a
5-second and 128 MiB limit and exit 6 if they fail. See
[docs/query.md](docs/query.md) for the supported syntax and the differences
from jq.

## Dry-run

`--dry-run` shows what a command would do without doing it:

```sh
trello cards update CARD_ID --closed true --dry-run -o yaml
```

A dry-run validates the arguments and local inputs, then prints a plan:

- For API commands: the method, path, parameters, body, and steps.
- For other commands: the action they would take.

It sends no requests, writes nothing, opens no browser, and needs no
credentials. Missing credentials appear as steps in the plan. Secrets are
redacted.

## Network behavior

- **Timeouts:** 10 seconds to connect and 30 seconds per attempt, or 300
  seconds for file transfers. Override them with `--connect-timeout` and
  `--timeout`.
- **Retries:** reads are retried twice by default on timeouts, connection
  failures, and HTTP 429, 500, 502, 503, and 504, with jittered backoff.
  `Retry-After` is honored up to 60 seconds. Change the count with
  `--retries`.
- **Changes are not retried.** If a change fails in a way that leaves its
  outcome unknown, the error asks you to check before running it again.
- **Redirects:** at most five, HTTPS only. Credentials are sent only to
  Trello's API, and only downloads may follow redirects to another site.

## Agent skills

`trello skill install <agent>` installs a bundled skill that teaches a
coding agent to use this CLI: command help, structured output, queries, and
dry-run:

| Agent | Destination |
| --- | --- |
| `claude-code` | `~/.claude/skills/trello/SKILL.md` |
| `codex` | `~/.agents/skills/trello/SKILL.md` |
| `copilot` | `~/.copilot/skills/trello/SKILL.md` |

Installing works offline. Running it again is safe: identical content is
left unchanged, while a file with different content is kept and the command
exits 1. `--dry-run` reports `create`, `reuse`, or `conflict` without
writing.

## Exit status

| Code | Meaning |
| --- | --- |
| 0 | Success, including a valid dry-run. |
| 1 | Local failure: file I/O, a corrupt config, an invalid CA bundle, an unavailable credential store, a conflicting skill file, or an existing download destination. |
| 2 | Invalid usage, arguments, body, or query syntax, or required input with prompts disabled. |
| 3 | Missing credentials, or Trello rejected them. |
| 4 | Another Trello API failure, including rate limits and failed pagination. |
| 5 | Network failure, timeout, TLS failure, or a rejected redirect. |
| 6 | The query failed to evaluate or exceeded its limits. |
| 130 | Cancelled. |

## Development

CI (`.github/workflows/ci.yml`) runs three jobs:

- **lint**, on Linux: formatting, Clippy with and without optional
  features, and the REST inventory check.
- **test**, on Windows, macOS, and Linux: the test suite (also without
  optional features on Linux) and a release build.
- **coverage**, on Linux: line coverage with
  [`cargo-llvm-cov`](https://github.com/taiki-e/cargo-llvm-cov), uploaded
  to [Codecov](https://codecov.io/gh/kaimingguo/trello-cli). The job
  summary shows the per-file report. `codecov.yml` sets the status checks:
  project coverage may drop by at most one point, and changed lines must
  be at least 80% covered.

Dependabot (`.github/dependabot.yml`) checks Cargo dependencies and
workflow actions every Monday. It opens one pull request per ecosystem for
minor and patch updates, and one for each major update.

The same checks locally:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo clippy --all-targets --no-default-features --locked -- -D warnings
cargo test --workspace --all-features --locked
cargo test --no-default-features --locked
cargo xtask inventory check
cargo build --release --locked
```

Coverage needs `rustup component add llvm-tools-preview` and
`cargo install cargo-llvm-cov` once:

```sh
cargo llvm-cov --workspace --all-features --locked \
  --ignore-filename-regex '(_tests|test_server|fixtures)\.rs$' --open
```

### Releasing

[CHANGELOG.md](CHANGELOG.md) records user-visible changes, and each GitHub
release takes its notes from it.

1. As changes land, add them under **Unreleased** in `CHANGELOG.md`.
2. To release, rename **Unreleased** to the version and date, such as
   `## [0.2.0] - 2027-01-10`, add an empty **Unreleased** section above
   it, and update the links at the end of the file.
3. Set the same `version` in `Cargo.toml`.
4. Merge to `main`, then push a matching tag: `git tag -s v0.2.0 -m v0.2.0`.

The release workflow fails before building if the tag, the `Cargo.toml`
version, and the CHANGELOG section do not match. Check the notes locally
with `.github/scripts/release-notes.sh 0.2.0`, and the crate with
`cargo publish --dry-run --locked`.

After the GitHub release, the workflow publishes the crate to crates.io
with [trusted publishing](https://crates.io/docs/trusted-publishing), so
no token is stored in the repository. crates.io versions cannot be
replaced or deleted, only yanked. Trusted publishing needs an existing
crate, so the first version was published by hand with `cargo publish`,
and the crate's settings on crates.io trust this repository's
`release.yml` workflow.

### Route inventory

Commands are generated from `inventory/routes.json`, which is derived from a
pinned copy of Atlassian's OpenAPI export in `inventory/openapi/`.
Reviewed adjustments, such as renamed commands, flag aliases, pagination
rules, and request bodies the export omits, live in
`inventory/overrides.toml`.

| Command | Purpose |
| --- | --- |
| `cargo xtask inventory generate` | Regenerate `routes.json` from the export and the overrides. |
| `cargo xtask inventory check` | Fail on drift, unmapped operations, or collisions. |
| `cargo xtask inventory coverage` | Report mapped and implemented commands by group. |

A command becomes runnable when it is listed in `IMPLEMENTED` in
`src/inventory.rs`. Each group's branch adds its commands there. It also
adds request-mapping tests in `src/api_tests.rs` that check every command
against Trello's documented requests, written independently of the
inventory.

### Layout

| Path | Contents |
| --- | --- |
| `src/api.rs` | Commands and requests built from the inventory. |
| `src/names.rs` | Boards and lists by name for `cards create`. |
| `src/moves.rs` | `cards next` and `cards previous`. |
| `src/card_actions.rs` | `cards archive`, `cards unarchive`, and `cards complete`. |
| `src/links.rs` | Trello card and board URLs as IDs. |
| `src/http/` | HTTP client: transport, retries, redirects, redaction. |
| `src/commands/` | `auth` and `profile` commands. |
| `src/output/` | The seven output formats. |
| `src/query/` | The jq-style query engine and its isolated worker. |
| `src/plan.rs` | Dry-run plans. |
| `src/pagination.rs` | `--all`. |
| `src/transfer.rs` | Uploads and downloads. |
| `src/skill.rs`, `skills/` | The agent skill installer and the bundled skill. |
| `tests/cli.rs` | End-to-end tests of the binary in an isolated home directory. |
| `xtask/` | Inventory generation and checks. |

## License

[MIT](LICENSE)

[trello-rest]: https://developer.atlassian.com/cloud/trello/rest/
[power-ups]: https://trello.com/power-ups/admin
[releases]: https://github.com/kaimingguo/trello-cli/releases
