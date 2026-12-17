# Result queries

`--query <EXPR>` filters a command's result with a jq-style expression
before it is rendered. `--query-file <PATH>` reads the expression from a
file, and `--query-file -` reads it from stdin. The two options are
mutually exclusive.

```sh
trello boards --query '[.[] | select(.closed == false) | {id, name}]' --output tsv
trello profile list --query 'map(.profile)' --output json
```

Queries run on the embedded [jaq](https://github.com/01mf02/jaq)
interpreter (jaq-core 3.1, jaq-std 3.0, and jaq-json 2.0).

## Results

- One output is rendered as is.
- Several outputs are rendered as an array, in order.
- No output is rendered as `[]`.

Wrap the expression in `[...]` when you always want an array.

The query also runs with `--output none`, so a failing query still fails
the command. With `--dry-run`, the query is only checked for syntax and the
full plan is rendered.

## Errors and limits

| Failure | Exit code |
| --- | --- |
| Syntax error or unknown filter, variable, or module | 2, before any request or change |
| Unreadable `--query-file` | 1 |
| Evaluation error, such as `error("...")` or indexing a string | 6 |
| More than 5 seconds to compile and evaluate | 6 |
| More than 128 MiB of memory | 6 |

A failing query writes nothing to stdout. If the command had already made
a change, such as `profile set` or a `POST` to Trello, the error says that
the change was made.

Evaluation runs in a separate worker process with an empty environment. A
filter sees only the result it is given.

## Supported syntax

- Identity and recursion: `.`, `..`
- Field and element access: `.name`, `."quoted key"`, `.[0]`, `.[-1]`,
  `.[2:4]`, `.[]`, and the optional forms `.name?` and `.[]?`
- Pipes and multiple outputs: `|`, `,`
- Construction: `[...]`, `{id, name}`, `{(.id): .name}`, and string
  interpolation `"\(.id): \(.name)"`
- Comparison and logic: `==`, `!=`, `<`, `<=`, `>`, `>=`, `and`, `or`,
  `not`
- Arithmetic: `+`, `-`, `*`, `/`, `%`, and update assignments such as
  `|=` and `+=`
- Conditionals and alternatives: `if ... then ... elif ... else ... end`,
  `//`, `try ... catch ...`, `?`
- Variables and destructuring: `. as $x`, `.[] as {id: $id}`
- Definitions: `def name: ...;` and `def name(f; $x): ...;`
- Reduction: `reduce`, `foreach`, `limit`, `first`, `last`, `until`,
  `while`, `repeat`, `range`
- Collections: `length`, `keys`, `has`, `in`, `map`, `map_values`,
  `select`, `empty`, `add`, `any`, `all`, `flatten`, `sort`, `sort_by`,
  `group_by`, `unique`, `unique_by`, `min_by`, `max_by`, `reverse`,
  `contains`, `index`, `to_entries`, `from_entries`, `with_entries`,
  `paths`, `getpath`, `setpath`, `del`, `delpaths`, `walk`
- Types: `type`, `arrays`, `objects`, `strings`, `numbers`, `booleans`,
  `nulls`, `values`, `tostring`, `tonumber`, `tojson`, `fromjson`
- Strings: `split`, `join`, `ascii_downcase`, `ascii_upcase`, `startswith`,
  `endswith`, `ltrimstr`, `rtrimstr`, `trim`, and regular expressions with
  `test`, `match`, `capture`, `scan`, `splits`, `sub`, and `gsub`
- Formats: `@json`, `@text`, `@csv`, `@tsv`, `@html`, `@uri`, `@sh`,
  `@base64`, `@base64d`
- Math and time: `floor`, `ceil`, `round`, `sqrt`, `pow`, `log`, `now`,
  `todate`, `fromdate`, `strftime`, `strptime`
- Errors: `error`, `error(message)`

## Not available

These jq features reach outside the result, so they are rejected as unknown
names with exit 2:

- `input`, `inputs`, `input_filename`, and `$__prog_args`
- `env` and `$ENV`
- `import` and `include`
- `halt` and `halt_error`

## Differences from jq

The suite in `src/query/testdata/jq-cases.json` pins jaq's behavior to jq
1.8.2 outputs. These differences are known:

- Objects in a command's result reach the filter with their keys in sorted
  order, so `keys_unsorted`, `to_entries`, and `paths` list those keys
  alphabetically rather than in Trello's order. Objects the filter builds
  keep their order.
- Indexing an object with a number, such as `{} | .[0]`, gives `null`
  where jq fails.
- Error messages follow jaq's wording rather than jq's.
