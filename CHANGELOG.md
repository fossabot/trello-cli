# Changelog

All notable changes to `trello` are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

Each release's notes on GitHub are taken from its section below, so add
user-visible changes under **Unreleased** as they land. When releasing,
rename **Unreleased** to the version and date, then start a new empty
**Unreleased** section.

## [Unreleased]

## [0.4.0] - 2026-12-25

Card actions and the `workspaces`, `notifications`, `custom-fields`,
`tokens`, and `webhooks` groups.

### Added

- `cards archive` and `cards unarchive` archive a card and restore it.
- `cards complete` moves a card to its board's done list and marks its due
  date complete. The list is `--list`, then `TRELLO_DONE_LIST`, then an
  open list named `Done` in any case; `--keep-due` only moves the card.
- `cards delete` help points to `cards archive` as the reversible
  alternative.
- The `workspaces` group (26 commands), Trello's `/1/organizations`:
  workspaces, their boards, members, memberships, exports, tags, logo, and
  preferences.
- The `notifications` group (11 commands): a notification and what it
  refers to, its unread flag, and `notifications read-all`.
- The `custom-fields` group (8 commands): board custom fields and their
  dropdown options. A `list` field's options go in `--body` when it is
  created; `custom-fields options create` adds one with `--value`,
  `--color`, and `--pos`.
- The `tokens` group (8 commands): a token, its member, and the webhooks
  it created. Errors redact the token argument even when it is not the
  profile's token.
- The `webhooks` group (5 commands): create, read, update, and delete a
  webhook, and read one of its fields.

### Changed

- The crate is published on crates.io as `trello-wrapper`, installed with
  `cargo install trello-wrapper`; the command is still `trello`. Its
  library, now `trello_wrapper`, is not a stable API.

## [0.3.0] - 2026-12-23

The `members` group and member profile URLs as IDs.

### Added

- The `members` group: profiles, boards, cards, notifications (with `--all`),
  board stars, saved searches, board backgrounds, custom emoji and stickers
  (uploaded with `--file`), and notification channel settings. The member
  ID may be `me` or a username, such as `trello members get me`.
- Member profile URLs, such as `https://trello.com/u/ada`, work as member
  IDs in path arguments and in `--id-member` and `--id-members`.

### Changed

- Errors for a misplaced Trello URL name path arguments as the usage line
  does, such as `<ID> takes a board ID or URL`, instead of a bare `ID`.

## [0.2.0] - 2026-12-20

Faster everyday card work: boards and lists by name, card moves between
lists, Trello URLs as IDs, and the `search`, `checklists`, and `labels`
groups.

### Added

- `cards create --board <NAME|ID>` and `--list <NAME|ID>` find the list by
  exact name, with `TRELLO_DEFAULT_BOARD` and `TRELLO_DEFAULT_LIST` as
  defaults and the board's leftmost list as the fallback. Unknown names exit
  4; ambiguous names exit 2 and list the matching IDs. A dry-run shows the
  lookups.
- `cards next CARD` and `cards previous CARD` move a card to the open list
  on its right or left. At the edge they exit 4 and leave the card
  unchanged.
- Card and board URLs, such as `https://trello.com/c/AbCd1234/...`, work
  wherever a card or board ID does: path IDs, `--board`, `cards next`, and
  flags such as `--id-card`, `--id-board`, and `--id-boards`.
- When Trello rejects a change because the token lacks permission, the
  error suggests `trello auth login --scope read,write`.
- The `search` group: `search all` (the default operation, with `--all`
  to page through cards) and `search members`. The search text is
  `--api-query`.
- The `checklists` group: create, read, update, and delete checklists and
  their check items, and read a checklist's board and cards.
- The `labels` group: create, read, update, and delete board labels.

### Changed

- `cards create --list` is no longer an alias of `--id-list`: it takes a
  name or a 24-digit list ID. `--id-list` is unchanged.
- `table` output shows a single object, such as one card or a dry-run plan,
  as `key` and `value` rows instead of one wide row. `tsv` is unchanged.

## [0.1.0] - 2026-12-18

The first release: a command-line client for the Trello REST API on macOS,
Linux, and Windows.

### Added

- **REST commands generated from Trello's API reference.** 111 of the 262
  inventoried commands run, covering four groups:
  - `boards` (42), with `trello boards` listing your boards.
  - `cards` (42), including attachments, checklists, comments, labels, and
    stickers.
  - `actions` (16), including reactions.
  - `lists` (11), including moving and archiving all cards.
- **Authentication and profiles.**
  - `trello auth login` authorizes in a browser, or with an existing token.
    `auth status`, `auth token`, and `auth logout` (optionally revoking the
    token) manage it.
  - Tokens are kept in the OS credential store, never in plain text.
  - `TRELLO_API_KEY` and `TRELLO_API_TOKEN` support headless use.
  - Named profiles hold an API key and an output default.
- **Seven output formats:** `json`, `jsonc`, `yaml`, `yamlc`, `table`,
  `tsv`, and `none`. The default is `table` on a terminal and `json`
  otherwise.
- **Result queries.** `--query` and `--query-file` filter results with jq
  syntax, using the embedded jaq engine with time and memory limits.
- **Offline previews.** `--dry-run` shows the request or action a command
  would make, without network access, credentials, or writes.
- **Pagination.** `--all` fetches and combines every page of paginated
  commands.
- **File transfers.**
  - Uploads use file flags such as `--file` and `--form name=@path`.
  - Downloads use `--download <path|->`. They never overwrite a file and
    leave no partial file on failure.
- **Network behavior.** Configurable timeouts and retries, `Retry-After`
  support, `HTTPS_PROXY` and `NO_PROXY`, extra CA certificates through
  `TRELLO_CA_BUNDLE`, and strict redirect rules.
- **Agent skills.** `trello skill install claude-code|codex|copilot`
  installs a bundled skill that teaches coding agents to use the CLI.
- **Packaging.** Prebuilt archives for macOS arm64, Linux x86-64, and
  Windows x86-64, each with a SHA-256 checksum, plus a `Dockerfile` for a
  container image.

[Unreleased]: https://github.com/kaimingguo/trello-cli/compare/v0.4.0...HEAD
[0.4.0]: https://github.com/kaimingguo/trello-cli/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/kaimingguo/trello-cli/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/kaimingguo/trello-cli/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/kaimingguo/trello-cli/releases/tag/v0.1.0
