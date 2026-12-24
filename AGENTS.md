# AGENTS.md

Guidance for coding agents working in this repository. Read
[README.md](README.md) for the behavior users rely on,
[docs/architectures.md](docs/architectures.md) for the design, and
[docs/SPEC.md](docs/SPEC.md) for planned work. When a planned item ships,
move its specification into README.md and tick it in docs/SPEC.md.

## Project

`trello` is a Rust CLI for the Trello REST API: a library crate in `src/`
with a thin binary in `src/main.rs`, and an `xtask` crate that maintains the
route inventory. It uses Rust edition 2024 with an MSRV of 1.88; the
toolchain is pinned in `rust-toolchain.toml`.

## Commands

Run all of these before reporting a change as done. They are what CI runs
on Windows, macOS, and Linux:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --all-features --locked
cargo clippy --all-targets --no-default-features --locked -- -D warnings
cargo test --no-default-features --locked
cargo xtask inventory check
cargo build --release --locked
```

`cargo xtask inventory coverage` reports mapped and implemented commands by
group.

CI also measures line coverage with `cargo llvm-cov` and uploads it to
Codecov; see README.md ("Development"). New code should come with tests
that keep changed lines at least 80% covered.

## Workflow

- Work on a branch from `main`: `feat/<name>` for features,
  `feat/<group>-commands` for a REST group, and `docs/<name>` for
  documentation.
- Leave changes uncommitted unless asked, and propose a commit message.
  The maintainer usually commits and merges.
- Never push, merge, or rewrite history without an explicit request.
  Commits are GPG-signed, so signing may need the maintainer's terminal.
- Commit messages follow
  [.copilot/instructions/commit-message-instructions.md](.copilot/instructions/commit-message-instructions.md):
  English, no Conventional Commits prefix, an imperative summary of 72
  characters or less, and a body wrapped at 72 with hyphen bullets.

## Conventions

- **Behavior is documented in README.md.** When a change alters what users
  see, such as flags, outputs, exit codes, or files written, update the
  README in the same change. Module docs (`//!`) cite the README section
  they implement.
- **Record user-visible changes in CHANGELOG.md** under **Unreleased**, in
  the same change. Release notes are generated from it; see README.md
  ("Releasing").
- **Exit codes are a contract:** 0 success, 1 local, 2 usage, 3 auth, 4 API,
  5 network, 6 query, 130 cancelled. Build errors with the `CliError`
  constructors in `src/error.rs`. Put a hint for the user in `with_note`.
- **Streams:** results go to stdout and diagnostics to stderr. A failed
  command writes no result to stdout.
- **Fail before side effects.** Validate arguments, query syntax, stdin
  use, and destinations before any request, prompt, or write.
- **Writes are atomic and never overwrite.** Stage files with `tempfile` in
  the destination directory, then `persist` (config) or `persist_noclobber`
  (downloads, skills). On failure, keep the previous state.
- **Secrets:** wrap keys and tokens in `Secret`, and pass any text built
  from URLs or responses through the `Redactor`. Never log, print, or
  commit credentials.
- **Effects are injectable:** environment lookups take an
  `env: &dyn Fn(&str) -> Option<OsString>`. Prompts go through `Console`,
  stored tokens through `CredentialStore`, and stdin bodies through
  `BodyInput`. Keep new code testable the same way.
- **Tests sit beside their module** in `src/<module>_tests.rs`, included
  with `#[cfg(test)] #[path = "<module>_tests.rs"] mod tests;`.
- **Optional features:** the `skill` group is behind the default `skills`
  Cargo feature. Gate its code and tests with `#[cfg(feature = "skills")]`,
  and keep `--no-default-features` building and passing.

## REST commands

Commands come from `inventory/routes.json`; do not hand-write commands for
individual routes.

- **Enable a group:** add its commands to `IMPLEMENTED` in
  `src/inventory.rs`. Then add mapping tests in `src/api_tests.rs` that
  check each command against the method, path, and parameters in
  [Trello's reference](https://developer.atlassian.com/cloud/trello/rest/),
  written independently of the inventory. Include a completeness check
  that every command in the group has a case.
- **Add CLI tests** in `tests/cli.rs`: help, missing credentials (exit 3),
  usage errors (exit 2), a dry-run that connects to nothing, and redacted
  network failures.
- **Fix naming, aliases, encodings, or pagination** in
  `inventory/overrides.toml`, run `cargo xtask inventory generate`, and
  review the `routes.json` diff. Do not edit `routes.json` or the pinned
  OpenAPI export by hand.
- **Commands that chain several requests**, such as `cards next` in
  `src/moves.rs` or the name lookups in `src/names.rs`, are hand-written on
  top of the generated tree. Check their inputs before the first request,
  send through a `send` closure so tests need no server, and show every
  request in the dry-run plan.
- **Avoid merge conflicts.** Several group branches touch `IMPLEMENTED`,
  `src/api_tests.rs`, and `tests/cli.rs`. Insert new entries and tests
  away from the end of those files.

## Testing rules

- **No live Trello calls in tests.** Use `http/test_server.rs` for client
  behavior. In `tests/cli.rs`:
  - `offline_with_credentials` sends traffic to a dead proxy.
  - `WatchedProxy` asserts that nothing connected.
  - `Sandbox` isolates the run in a temporary home and config directory.
  - `snapshot` asserts that a dry-run wrote nothing.
- **Never touch the real environment.** Do not use the real home
  directory, config, keyring, or browser. Override `HOME`, `USERPROFILE`,
  `APPDATA`, and `XDG_CONFIG_HOME`, and inject stores and consoles.
- **Query fixtures** are pinned to jq 1.8.2. Record intended differences
  in `KNOWN_DIFFERENCES` and in `docs/query.md`.
- **Output golden files** live in `src/output/testdata/`. After an
  intended change, regenerate them with `TRELLO_UPDATE_FIXTURES=1 cargo
  test` and review the diff.
