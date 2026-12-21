# Roadmap, to-do, and specification

This file describes **planned** work. [README.md](../README.md) documents
the behavior that has shipped, [CHANGELOG.md](../CHANGELOG.md) records each
release, and [architectures.md](architectures.md) explains the design.

When an item ships:

1. Move its behavior from the specification below into README.md.
2. Record it under **Unreleased** in CHANGELOG.md.
3. Tick it in the to-do list, and remove its specification here.

The version plan is a proposal; reorder it as priorities change.

## Roadmap

| Version | Theme | Contents |
| --- | --- | --- |
| 0.2.0 | Everyday card work (released 2026-12-20) | Boards and lists by name, `cards next` and `cards previous`, Trello URLs as IDs, the write-permission hint, key/value tables, and the `search`, `checklists`, and `labels` groups. |
| 0.3.0 | Members | The `members` group (45 commands), member profile URLs as IDs, and clearer URL error wording. |
| 0.4.0 | Workspaces and notifications | `workspaces` (26), `notifications` (11), `custom-fields` (8), `tokens` (8), and `webhooks` (5). |
| 0.5.0 | Full coverage | `enterprises` (21), `plugins` (5), `applications` (1), `batch` (1), and `emoji` (1): all 262 inventory commands. |
| 1.0.0 | Stable contract | No new behavior. Freeze the exit codes, output shapes, flag names, and configuration format, and commit to semantic versioning for them. |

Coverage today: 130 of 262 commands. `cargo xtask inventory coverage`
prints the current numbers.

## To-do

### 0.3.0

- [ ] Enable the `members` group; see "The `members` group".
- [ ] Accept member profile URLs as member IDs; see "Member URLs".
- [ ] Reword Trello URL errors to name the argument clearly; see "URL
      error wording".

### Later releases

- [ ] Enable `workspaces`, `notifications`, `custom-fields`, `tokens`, and
      `webhooks` (0.4.0).
- [ ] Enable `enterprises`, `plugins`, `applications`, `batch`, and
      `emoji` (0.5.0).
- [ ] Review the 1.0 contract: exit codes, output shapes, flag names, and
      the config file (1.0.0).

### Project chores

- [ ] Build and run the `Dockerfile` image once. It has never been
      verified, because local Docker was unavailable.
- [ ] Run `shellcheck` on `.github/scripts/release-notes.sh`; so far it
      has only been syntax-checked.
- [ ] Add chapter markers to the demo recording, set its title,
      description, and thumbnail frame (about 13 s) on asciinema.org, and
      update the README link if the recording is uploaded again.

## Specification

### The `members` group

Enable the 45 `members` commands from `inventory/routes.json` by adding
them to `IMPLEMENTED`. No inventory overrides are expected.

- **The member ID** is the first positional argument. Trello accepts an ID,
  a username, or `me`, so `trello members get me` shows the current member.
  `trello boards list` stays the shortcut for `members boards list me`.
- **Requests:** 24 GET, 8 POST, 8 PUT, and 5 DELETE routes, all with JSON
  responses.
- **Uploads:** `members avatar create`, `board-backgrounds create`,
  `custom-board-backgrounds create`, `custom-emoji create`, and
  `custom-stickers create` take a required multipart `--file <PATH>` (or
  `--form file=@PATH`), like the existing card attachment upload.
- **JSON bodies:** `members notification-channel-settings update` and
  `update-channel` take body-field flags, `--body`, or `--body-file`.
- **Tests,** as AGENTS.md requires:
  - Mapping tests in `src/api_tests.rs` for every command, checked against
    [Trello's members reference](https://developer.atlassian.com/cloud/trello/rest/api-group-members/)
    and written independently of the inventory, with a completeness check
    for the group.
  - Upload cases for each file route and JSON body cases for the two
    notification-channel routes.
  - CLI tests in `tests/cli.rs`: help, missing credentials (exit 3), usage
    errors (exit 2), a dry-run that connects to nothing, and a redacted
    network failure.
- **Docs:** add `members` to the README status table, and update the
  CHANGELOG and the agent skill.

### Member URLs

Extend `src/links.rs` so a member profile URL stands for the username in
it, as card and board URLs stand for their short links today.

- `https://trello.com/u/<username>`, with an optional trailing path such
  as `/boards`, names a member. The shorter `https://trello.com/<username>`
  form is not accepted, since it cannot be told apart from other site
  pages.
- A member URL is accepted where the path segment before the ID is
  `members`, such as `trello members get https://trello.com/u/ada`, and in
  `idMember*` query parameters, such as `--id-member`.
- A member URL where a card or board is expected, or the reverse, exits 2,
  following the existing kind checks.
- Usernames are lowercase letters, digits, and underscores; anything else
  after `/u/` is not a member URL and exits 2.
- Tests: parsing cases in `src/links_tests.rs`, a mapping case in
  `src/api_tests.rs`, and a dry-run in `tests/cli.rs`.

### URL error wording

Errors for misplaced Trello URLs name the argument by its label. For path
arguments the label is the bare placeholder name, so today's message reads
`ID takes a board ID or URL, but the URL given is a card URL`.

- Name path arguments by their value name in angle brackets, as clap's
  usage line shows them: `<ID> takes a board ID or URL, but the URL given
  is a card URL`.
- Keep flag labels as they are (`--id-board takes …`), and keep `CARD` for
  `cards next` and `cards previous` as `<CARD>`.
- Keep the rule that errors never repeat the URL.
- Update the expected messages in `src/links_tests.rs` and `tests/cli.rs`.
  The exit code stays 2.
