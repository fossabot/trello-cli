# Changelog

All notable changes to `trello` are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

Each release's notes on GitHub are taken from its section below, so add
user-visible changes under **Unreleased** as they land. When releasing,
rename **Unreleased** to the version and date, then start a new empty
**Unreleased** section.

## [Unreleased]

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

[Unreleased]: https://github.com/kaimingguo/trello-cli/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/kaimingguo/trello-cli/releases/tag/v0.1.0
