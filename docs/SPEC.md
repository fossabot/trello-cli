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
| 0.4.0 | Workspaces, notifications, and card actions (released 2026-12-25) | `cards archive`, `cards unarchive`, and `cards complete`; `workspaces` (26), `notifications` (11), `custom-fields` (8), `tokens` (8), and `webhooks` (5). |
| 0.5.0 | Full coverage | `enterprises` (21), `plugins` (5), `applications` (1), `batch` (1), and `emoji` (1): all 262 inventory commands. |
| 1.0.0 | Stable contract | No new behavior. Freeze the exit codes, output shapes, flag names, and configuration format, and commit to semantic versioning for them. |

Coverage today: 233 of 262 commands. `cargo xtask inventory coverage`
prints the current numbers.

## To-do

### 0.3.0

- [x] Enable the `members` group.
- [x] Accept member profile URLs as member IDs.
- [x] Reword Trello URL errors to name the argument clearly.

### 0.4.0

- [x] `cards archive` and `cards unarchive`.
- [x] `cards complete`, with `--list`, `TRELLO_DONE_LIST`, and
      `--keep-due`.
- [x] Enable the `workspaces` group.
- [x] Enable the `notifications` group.
- [x] Enable the `custom-fields` group.
- [x] Enable the `tokens` group.
- [x] Enable the `webhooks` group.

### Later releases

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
feature ships and README.md describes it. No planned feature is
specified in detail yet.
