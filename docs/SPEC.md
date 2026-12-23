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
| 0.3.0 | Members (released 2026-12-23) | The `members` group (45 commands), member profile URLs as IDs, and clearer URL error wording. |
| 0.4.0 | Workspaces, notifications, and card actions | `cards archive`, `cards unarchive`, and `cards complete`; `workspaces` (26), `notifications` (11), `custom-fields` (8), `tokens` (8), and `webhooks` (5). |
| 0.5.0 | Full coverage | `enterprises` (21), `plugins` (5), `applications` (1), `batch` (1), and `emoji` (1): all 262 inventory commands. |
| 1.0.0 | Stable contract | No new behavior. Freeze the exit codes, output shapes, flag names, and configuration format, and commit to semantic versioning for them. |

Coverage today: 175 of 262 commands. `cargo xtask inventory coverage`
prints the current numbers.

## To-do

### 0.3.0

- [x] Enable the `members` group.
- [x] Accept member profile URLs as member IDs.
- [x] Reword Trello URL errors to name the argument clearly.

### 0.4.0

- [ ] `cards archive` and `cards unarchive`.
- [ ] `cards complete`, with `--list`, `TRELLO_DONE_LIST`, and
      `--keep-due`.

### Later releases

- [ ] Enable `workspaces`, `notifications`, `custom-fields`, `tokens`, and
      `webhooks` (0.4.0).
- [ ] Enable `enterprises`, `plugins`, `applications`, `batch`, and
      `emoji` (0.5.0).
- [ ] Split out a supported Rust library: a `trello-api` crate with the
      HTTP client, credentials, redaction, and route table, which the CLI
      depends on. Specify its public API below first (before 1.0.0).
- [ ] Review the 1.0 contract: exit codes, output shapes, flag names, and
      the config file (1.0.0).

### Project chores

- [ ] Publish the first `trello-wrapper` version to crates.io by hand,
      then add `release.yml` as its trusted publisher on crates.io.
- [ ] Build and run the `Dockerfile` image once. It has never been
      verified, because local Docker was unavailable.
- [ ] Run `shellcheck` on `.github/scripts/release-notes.sh`; so far it
      has only been syntax-checked.
- [ ] Add chapter markers to the demo recording, set its title,
      description, and thumbnail frame (about 13 s) on asciinema.org, and
      update the README link if the recording is uploaded again.

## Specification

Add a section here before starting a feature, and remove it once the
feature ships and README.md describes it.

### Card actions (0.4.0)

Shortcuts for the most common card changes, next to `cards next` and
`cards previous`. Each is a hand-written subcommand on top of the
generated `cards` tree, like `src/moves.rs`. Every action is a
subcommand. There is no `cards <CARD> --next` form, so each action has
one spelling, and a card ID can never be mistaken for an operation name.

```sh
trello cards archive CARD      # archive (closed=true); reversible
trello cards unarchive CARD    # restore from the archive
trello cards complete CARD     # move to the done list, tick the due date
trello cards complete CARD --list "Shipped"
trello cards complete CARD --keep-due
```

`cards delete CARD` already exists, generated from the inventory, and
deletes a card for good. Its help should point to `cards archive` as the
reversible alternative.

**Arguments.** `CARD` is a card ID, short link, or card URL, as for
`cards next`. URL errors name the argument `<CARD>`.

**`cards archive` and `cards unarchive`**

- Send `PUT /1/cards/{id}?closed=true` (or `closed=false`): one request,
  no reads.
- Archiving an archived card, or restoring an open one, is not an error.
  Trello accepts it, and the result is the card as it is.
- The result is Trello's response to the update.

**`cards complete`**

- Moves the card to its board's done list and sets `dueComplete=true` in
  one update: `PUT /1/cards/{id}?idList=...&dueComplete=true`.
- `--keep-due` leaves `dueComplete` unchanged and only moves the card.
- A card already in the done list is still updated, so its due date is
  ticked. This is not an error.
- **Finding the done list.** The first match wins:
  1. `--list <NAME|ID>`.
  2. `TRELLO_DONE_LIST`, a list name or ID.
  3. An open list named `Done`, ignoring case.
- A 24-digit hexadecimal value is a list ID. It is used as it is, without
  reading the board's lists.
- Names from `--list` and `TRELLO_DONE_LIST` match exactly, including
  case, as in README.md ("Cards by board and list name"). Only the
  built-in default `Done` ignores case.
- The lookup covers only the open lists on the card's own board.
- **No match:** exit 4 before any write. The note lists the board's open
  lists and suggests `--list` or `TRELLO_DONE_LIST`.
- **Several matches,** such as `Done` and `DONE`: exit 2 before any write,
  listing their IDs. The CLI never guesses.
- **Requests:**
  1. `GET /1/cards/{id}?fields=idBoard,idList`.
  2. `GET /1/boards/{id}/lists?filter=open&fields=name,pos`, skipped when
     the done list is given as an ID.
  3. The `PUT` above.

**Validation.** A malformed `CARD`, a malformed list ID, or an empty
`--list` exits 2 before any request. Missing credentials exit 3.

**Dry-run.** Shows every request a live run would send, with credentials
redacted and `LIST_ID` in place of the list a live run would pick, as
`cards next` does.

**Tests.**

- Request mapping for each command through a `send` closure, written
  from Trello's reference.
- For `complete`: the lookup order, the case-insensitive `Done`, exact
  `--list` names, a list ID that skips the board read, no match (exit 4),
  several matches (exit 2), and `--keep-due`.
- CLI tests in `tests/cli.rs`: help, missing credentials (exit 3), usage
  errors (exit 2), dry-runs that connect to nothing, and redacted network
  failures.

**Docs.** When this ships, move this section into README.md under
"Moving cards between lists", renamed "Card actions". Record the commands
in CHANGELOG.md, and document `TRELLO_DONE_LIST` with the other
environment variables.
