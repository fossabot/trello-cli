# Architecture

This document describes how `trello` is put together. [README.md](../README.md)
documents the behavior users see; this file explains the design behind it.

## Overview

```mermaid
flowchart TD
    main["main.rs"] -->|query worker argument| worker["query worker"]
    main --> run["lib.rs run()"]
    run --> parse["clap: cli.rs + api.rs + names.rs + moves.rs"]
    parse --> query["compile --query"]
    query --> ctx["Context: profile, config, output"]
    ctx --> dry{"--dry-run?"}
    dry -->|yes| plan["plan.rs"]
    dry -->|no| exec["commands/, api.rs request, or moves.rs"]
    exec --> creds["credentials.rs"]
    exec --> lookups["names.rs / moves.rs lookups"]
    lookups --> http
    exec --> http["http/ client"]
    http --> page["pagination.rs"]
    http --> transfer["transfer.rs"]
    plan --> render["output/"]
    page --> apply["query apply"]
    apply --> render
    render --> stdout(("stdout"))
```

The crate is a library (`src/lib.rs`) with a thin binary (`src/main.rs`).
`trello_wrapper::run(args)` parses arguments, runs one command, and returns an
`ExitStatus`. Results are written to stdout, and diagnostics are written to
stderr as `trello: <message>` with an optional `note:` line.

## Principles

- **The inventory drives the REST surface.** Commands, flags, encodings,
  pagination, and download behavior come from `inventory/routes.json`, not
  from code written for each route. Adding a group means listing its
  commands and testing their mappings. The few commands that chain
  requests, such as `cards next`, are written by hand on top of the
  generated tree and reuse its requests and plans.
- **One path per concern.** Results, auth outputs, and dry-run plans all go
  through the same renderer, and every request goes through the same client.
- **Fail early, before side effects.** Argument errors, query syntax,
  stdin conflicts, and destination checks run before any network call,
  prompt, or write.
- **Never leak or lose data.** Secrets are wrapped so they cannot print.
  Every file the CLI writes is staged next to its destination and renamed
  into place, never overwriting another file. On failure, the previous
  state is kept.
- **Injectable effects.** The environment, console, credential store, stdin,
  HTTP base URL, and retry pauses are all parameters, so tests run without
  a terminal, keyring, network, or real home directory.

## Command flow

1. **Parse.** `api::augment` adds the inventory-generated groups to the
   clap command defined in `cli.rs`, then lets `names` add `--board` and
   `--list` to `cards create`, `moves` add `cards next` and
   `cards previous`, and `card_actions` add `cards archive`,
   `cards unarchive`, and `cards complete`. `run()` checks
   `moves::selected` and `card_actions::selected` first, then
   `api::selected` for a route; otherwise the command is one of the
   `auth`, `profile`, or `skill` utilities.
2. **Pre-checks.** Live downloads reject `--output` and queries. Only one
   option may read stdin. `--query` or `--query-file` is compiled
   (`query::Query::from_options`), so syntax errors exit 2 before anything
   else happens.
3. **Context.** `Context::resolve` selects the profile, loads the config,
   and picks the output format. Flags take precedence over the environment,
   which takes precedence over the profile, then the defaults. These rules
   live in `settings.rs`.
4. **Dry-run or execute.** With `--dry-run`, `plan.rs` builds a plan from
   the same request the live run would send, then renders it. Lookups a
   live run would make are added as redacted steps, with `LIST_ID` in place
   of the IDs they would find. Otherwise:
   - API commands resolve credentials, build an `HttpClient`, and either
     send one request, fetch all pages, or stream a download. `cards create`
     with a board or list name first resolves the list through `names`.
   - `cards next` and `cards previous` read the card and its board's lists,
     then update the card. `cards complete` does the same to find the done
     list; `cards archive` and `cards unarchive` send one update.
   - Utility commands call `commands::auth`, `commands::profile`, or
     `skill`.
5. **Emit.** `Context::emit` runs the query on the decoded result and
   renders it with `output::render`.

## Modules

### Inventory and generated commands

- `inventory.rs` embeds `inventory/routes.json` (`include_str!`) and
  deserializes it into `Route`, `Param`, `Body`, `Pagination`, and
  `Response`. `IMPLEMENTED` lists the commands that are runnable.
- `api.rs` turns routes into clap commands:
  - The command words form a tree of groups and operations.
  - A route marked as its group's default operation also runs from the
    group.
  - Path parameters become positional arguments.
  - Parameters become flags with value parsers chosen by type.
  - Routes gain `--body`, `--body-file`, `--form`, file flags, `--all`, and
    `--download` as their metadata allows.
- `api::build_request` maps parsed arguments to an `ApiRequest`. Query
  parameters go to the URL. Body fields become a JSON object. File flags and
  `--form` entries become a multipart body. Path segments are
  percent-encoded one at a time.
### Card workflows

These modules sit on top of the generated commands and check their inputs
before the first request. `names` and `moves` send their lookups through a
`send` closure, so their tests use scripted responses instead of a server,
and the steps they add to a dry-run plan go through the plan's `Redactor`.

- `links.rs` turns Trello card and board URLs into short links, and
  member profile URLs into usernames.
  `api::build_request` applies it to path arguments, using the segment
  before the placeholder (`cards`, `boards`, or `members`) to check the
  URL's kind, and to `idCard*`, `idBoard*`, and `idMember*` query
  parameters. Its errors never
  repeat the URL.
- `names.rs` adds `--board` and `--list` to `cards create`. `prepare`
  checks them, and the `TRELLO_DEFAULT_BOARD` and `TRELLO_DEFAULT_LIST`
  defaults, before any request. `resolve` looks up the board and its open
  lists through a `send` closure, so tests need no server; the dry-run adds
  the lookups to the plan as steps.
- `moves.rs` adds `cards next` and `cards previous`, which take several
  requests and so are not inventory routes. `run()` dispatches them before
  `api::selected`. `moves::run` reads the card and its board's open lists
  through a `send` closure, then updates the card; the dry-run plan is the
  `cards update` plan with the reads added as steps.
- `card_actions.rs` adds `cards archive`, `cards unarchive`, and
  `cards complete` the same way. `check` picks the done list from
  `--list`, `TRELLO_DONE_LIST`, or the built-in `Done` before any request;
  `run` reads the card's board and its open lists only when the list is
  given by name.

### HTTP

- `http/request.rs`: `ApiRequest` holds the method, path, query pairs,
  optional `RequestBody`, and the transfer and cross-origin redirect flags.
- `http/client.rs`: `HttpClient` wraps async reqwest on a current-thread
  tokio runtime, so one deadline (`tokio::time::timeout`) covers a whole
  attempt, body included.
  - **Attempt loop.** `exchange` runs the attempts. It classifies each
    failure as `Status`, `Transient`, or `Fatal`, and decides whether to
    retry.
  - **Redirects** are followed by hand, so each hop can be validated. Each
    hop rechecks HTTPS, origin, method rules, and credential stripping.
  - **Downloads.** `download` streams the body into a `DownloadSink`.
    Before a retry the sink must `restart`; a sink that cannot, such as
    stdout after its first byte, ends the download with a note.
- `http/retry.rs`: which statuses are retryable, jittered exponential
  backoff, and `Retry-After` parsing.
- `http/credentials.rs`: `Credentials`, `Secret`, and the `Redactor` that
  scrubs keys and tokens from every message built from URLs or response
  text.
- `http/response.rs`: `ApiResponse::decode` turns JSON, text, and empty
  bodies into values and maps error statuses to exit codes 3 and 4.

### Credentials and configuration

- `config.rs`: the config file location for each platform, and
  `ConfigStore`. `ConfigStore::save` writes a temporary file and renames it
  into place, so a failed save keeps the old file. `home_dir` is shared with
  the skill installer.
- `credentials.rs`: resolves the API key from the environment, then the
  profile. Resolves the token from `TRELLO_API_TOKEN`, then `TRELLO_TOKEN`,
  then the `CredentialStore`. In production the store is `KeyringStore`,
  backed by the OS keyring.
- `profile_name.rs`: profile name validation.
- `console.rs`: the `Console` trait for prompts, hidden input, and browser
  opening. `SystemConsole` uses the terminal; tests use a scripted console.

### Utilities

- `commands/auth.rs`: browser and token login, status, and logout with
  optional revocation. Tokens are validated with `GET /1/members/me` before
  anything is saved.
- `commands/profile.rs`: `profile set`, `list`, and `delete`.
- `skill.rs`: installs the bundled `skills/trello/SKILL.md`, compiled in with
  `include_str!`, behind the default `skills` Cargo feature.

### Pagination and transfers

- `pagination.rs`: `first_page` sets the inventory's paging parameters, and
  `fetch_all` loops until the documented end condition. Responses are
  either top-level arrays or envelopes with declared array paths, and
  cursors must advance. The page and item caps fail the command rather than
  return a partial result.
- `transfer.rs`: multipart encoding uses a boundary checked not to occur in
  the content, with RFC 7578 escaping. `Destination` handles download
  pre-checks. `StdoutSink` and `FileSink` implement `DownloadSink`;
  `FileSink` stages bytes in a `NamedTempFile` and publishes it with
  `persist_noclobber`.

### Queries

- `query/engine.rs` compiles and runs filters with jaq (`jaq-core`,
  `jaq-std`, `jaq-json`) plus a small jq prelude (`prelude.jq`) for
  `@csv` and `@tsv`. Filters get no file, network, or environment access.
- `query/mod.rs` runs evaluation in an isolated worker. The binary
  re-executes itself with the `__trello-query-worker` argument and
  `TRELLO_CLI_QUERY_WORKER=1` in an otherwise empty environment. It passes
  the filter and input over stdin and kills the worker after 5 seconds.
- `query/budget.rs`: `BudgetAllocator` is the global allocator in `main.rs`.
  It counts heap use so the worker can stop at 128 MiB. Outside the worker,
  it only counts.

### Output and plans

- `output/mod.rs`: format selection (flag, environment, profile, then
  table for a terminal or JSON) and `render` for the seven formats. The
  `jsonc` and `yamlc` header names the document kind: result or dry-run.
- `output/rows.rs`: the row model shared by `table` and `tsv`. A table
  shows a single object as `key`/`value` rows instead.
- `output/yaml.rs`: a small YAML emitter for JSON values.
- `plan.rs`: dry-run plans (`HttpPlan`, `ActionPlan`; `SkillPlan` lives in
  `skill.rs`). `Facts` describes what a plan may know: environment, profile,
  config, and whether input is allowed. Plans never read the credential
  store.

### Errors

`error.rs` defines `CliError`, with a message, an optional source, an
optional note, and an `ExitStatus`. The exit codes are fixed: 0 success,
1 local, 2 usage, 3 auth, 4 API, 5 network, 6 query, and 130 cancelled.
Constructors such as `CliError::usage` and `CliError::local` keep the
mapping in one place.

## Route inventory pipeline

```text
inventory/openapi/trello-swagger.v3.json   pinned export, checked by sha256
                 + inventory/overrides.toml reviewed adjustments
                 │
       cargo xtask inventory generate      xtask/src/generate.rs, naming.rs
                 ▼
         inventory/routes.json             embedded in the binary
```

- `xtask/src/naming.rs` derives command words from paths: groups,
  `get`/`list`/`create`/`update`/`delete` verbs, and action segments such as
  `mark-as-viewed`.
- `overrides.toml` records reviewed decisions: renamed commands, flag
  renames (`--api-query`), aliases, encodings, default operations,
  pagination rules, extra commands such as `boards list`, and request
  bodies the export omits, such as `custom-fields options create`. A body
  override fails the check once the export declares a body of its own.
- `cargo xtask inventory check` fails on drift between the export,
  overrides, and `routes.json`, and on unmapped operations or command and
  flag collisions. `coverage` reports mapped and implemented commands by
  group.

## Testing

| Layer | Where | Technique |
| --- | --- | --- |
| Unit | `src/*_tests.rs`, inline `mod tests` | Pure functions, injected env and stores |
| HTTP | `src/http/client_tests.rs` | `http/test_server.rs`, a scripted local HTTP/1.1 server; `with_pause` records backoff instead of sleeping |
| Mappings | `src/api_tests.rs` | Each group's commands checked against Trello's documented method, path, and parameters, written independently of the inventory |
| Queries | `src/query/tests.rs` | Fixtures pinned to jq 1.8.2 outputs, with documented differences |
| Output | `src/output/fixtures.rs` | Golden outputs for all seven formats |
| End to end | `tests/cli.rs` | The real binary in a `Sandbox` home directory. `WatchedProxy` asserts that no connection happened, and `snapshot` asserts that no files changed. |

Live Trello calls are not part of the automated suite.

## Extending

- **A resource group:** add its commands to `IMPLEMENTED` and add mapping
  tests that check each command against Trello's reference. A completeness
  check, such as the one for `lists`, keeps the cases in sync with the
  inventory.
- **A command that chains requests:** add it beside `names.rs` and
  `moves.rs`. Check inputs before the first request, take a `send`
  closure, and add every request to the dry-run plan through
  `names::insert_before_send`, which redacts the steps.
- **A naming or encoding fix:** change `inventory/overrides.toml`, run
  `cargo xtask inventory generate`, and review the `routes.json` diff.
- **A new output format or plan kind:** extend `output/` or `plan.rs`. Both
  serve every command family, so add a fixture for each.
