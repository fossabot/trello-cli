---
name: trello
description: Read and change Trello boards, lists, cards, and other Trello data with the `trello` command-line client. Use when the user asks to look up, create, update, move, archive, or report on anything in Trello.
---

# Trello CLI

The `trello` command calls the Trello REST API. Commands read
`trello <group> [<operation>] [<arguments>] [<options>]`, such as
`trello boards get <id>` or `trello cards create --list <id> --name <name>`.
`cards create` also takes `--board <name|id> --list <name>`, which look up
the list by exact name. `trello cards next <id>` and `trello cards previous <id>`
move a card one open list right or left. `trello cards archive <id>` archives
a card (`cards unarchive` restores it); prefer it to `cards delete`, which
cannot be undone. `trello cards complete <id>` moves a card to its board's
list named Done and marks its due date complete; `--list <name|id>` names
another list.

## Discover commands with help

Do not guess command names or flags. Ask the CLI:

- `trello --help` lists the groups, such as `boards`, `lists`, `cards`,
  `actions`, `members`, `workspaces`, and `search`, plus the `auth` and `profile` utilities and the global options.
  Trello's API calls workspaces organizations: `idOrganization` is a
  workspace ID.
- `trello <group> --help` lists a group's operations and its default
  operation, if it has one.
- `trello <group> <operation> --help` lists the arguments and flags and
  ends with the request it sends, such as `Request: GET /1/boards/{id}`.

Flags are kebab-case forms of Trello's parameter names (`idList` is
`--id-list`). Booleans take `true` or `false`. Comma-separated parameters
take one value, such as `--fields name,url`. To find something by text, use
`trello search --api-query <text>` (`--query` is the local result filter).
`trello members get me` shows the current user; `me` works wherever a
member ID is expected.

## Check credentials first

`trello auth status` reports whether an API key and token are available
without contacting Trello; `trello auth status --check` verifies them. If
either is missing, ask the user to run `trello auth login` themselves. Never
ask for, print, or store a token in the conversation.

## Read structured output

Pass `-o json` (or `--output json`) whenever you parse results. JSON is
also the default when stdout is not a terminal. Other formats are `jsonc`,
`yaml`, `yamlc`, `table`, `tsv`, and `none`. Results go to stdout and
diagnostics to stderr, so stdout stays parseable.

Exit codes tell you what went wrong:

| Code | Meaning |
| --- | --- |
| 0 | Success |
| 1 | Local failure, such as an unreadable file or an existing download destination |
| 2 | Invalid usage; fix the command line |
| 3 | Missing or rejected credentials |
| 4 | Trello rejected the request; stderr carries Trello's message |
| 5 | Network failure |
| 6 | The result query failed |

## Filter results with a query

`--query '<jq filter>'` filters the result before it is printed, with jq
syntax. Use it to keep only what you need:

```sh
trello boards -o json --query '[.[] | select(.closed == false) | {id, name}]'
trello lists cards list <list-id> -o tsv --query '.[] | [.id, .name] | @tsv'
```

`--query-file <path>` reads a longer filter from a file. A query that fails
to compile exits 2 before any request is sent.

## Preview changes with dry-run

Add `--dry-run` to see exactly what a command would do without doing it.
A dry-run sends no requests, writes no files, and needs no credentials:

```sh
trello cards update <card-id> --closed true --dry-run -o json
```

The plan lists the method, path, parameters, body, and steps. Before any
change the user did not explicitly ask for, such as deleting, archiving,
or moving many cards, show the dry-run plan and get confirmation first.

If a change fails with a network error, check the current state before
retrying: the change may already have been made.

## Larger results and files

- `--all` fetches every page of paginated operations, such as
  `trello boards actions list <board-id> --all`.
- Uploads take a file flag, such as
  `trello cards attachments create <card-id> --file ./report.pdf`, or
  `--form name=@path` entries.
- Downloads need a destination: `--download <new-file>` or `--download -`
  for stdout. Downloads never overwrite an existing file.
