# Trello CLI product specification

Status: Draft for v1

## Goal

Ship a Rust CLI for interactive Trello work and unattended automation on Windows, macOS, and Linux. Users can authorize a profile, invoke every operation in the pinned public Trello REST API reference, preview requests offline, and filter structured results using jq-style expressions.

## Command contract

The executable is `trello`. Run `trello <group> [<operation>] [<arguments>] [<options>]`. Resource groups are plural by default. `search` is a task group, and `auth`, `profile`, and `skill` are utilities. Root help lists available groups. Group and operation help list defaults, arguments, flags, and deprecated commands.

| Command or option | Behavior |
| --- | --- |
| `trello auth login` | Browser consent by default. Accepts `--method browser\|token`, `--scope <csv>`, `--expires <duration>`, `--no-browser`, and `--token-stdin` under the rules below. |
| `trello auth token <token>` or `trello auth token --token-stdin` | Validate and save an existing token. |
| `trello auth status [--check]` | Show effective credential sources and optionally validate them. |
| `trello auth logout [--revoke]` | Remove the selected profile's stored token, optionally revoking it first. |
| `trello profile set [--api-key <key>] [--default-output <format> \| --clear-default-output]` | Create or update the selected profile. Require at least one setting. The output flags are mutually exclusive. |
| `trello profile list`, `trello profile delete` | List profiles or delete the selected profile and its stored token without remote revocation. |
| `trello boards [list] [--fields <csv>]`, `trello boards get <id>`, `trello boards cards list <id>` | List the current member's boards, fetch a board, or list its cards. |
| `trello actions get <id>`, `trello cards get <id>`, `trello cards create --list <id> --name <name>` | Fetch an action or card, or create a card in a list. |
| `trello search [all] --api-query <text>`, `trello search members --api-query <text>` | Send Trello's required search parameter. `all` is the default search operation. |
| `trello skill install <agent>` | Optional group for `claude-code`, `codex`, and `copilot`. Advertise it only in builds that include it. |
| `-o, --output <format>` | Select `json`, `jsonc`, `table`, `tsv`, `yaml`, `yamlc`, or `none`. Default to table when stdout is a TTY and JSON otherwise. |
| `--query <expression>`, `--query-file <path\|->` | Select one local jq-style filter. |
| `--dry-run`, `--profile <name>`, `--no-input` | Preview a command, select a profile, or disable prompts. Redirected stdin disables prompts and permits explicit stdin reads. |
| `--fields <csv>`, `--all` | Select server-side fields or fetch all pages where supported. |
| `--body <json>`, `--body-file <path\|->`, `--content-type <media-type>`, `--form <name=value>` | Supply a supported request body. Form entries may repeat. |
| `--download <path\|->` | Write a binary response to a file or stdout. |
| `--connect-timeout <seconds>`, `--timeout <seconds>`, `--retries <count>` | Override network defaults. |
| `--help`, `--version` | Display help or version. |

Resolve settings in this order: explicit flags, environment, profile settings, built-in defaults. CLI environment settings are `TRELLO_PROFILE`, `TRELLO_OUTPUT`, `TRELLO_API_KEY`, `TRELLO_API_TOKEN`, its fallback alias `TRELLO_TOKEN`, and `TRELLO_CA_BUNDLE`. Keep diagnostics on stderr and results on stdout. On failure, suppress structured result stdout. A live download to stdout may already have emitted partial bytes before a transfer or output failure.

## Authentication

### Profiles and credential resolution

- Profile names match `^[a-z0-9][a-z0-9_-]{0,63}$` and default to `default`. Store `api_key`, optional `output`, and `token_stored` (a boolean, default `false`) in a TOML `[profiles.<name>]` table. Use `%APPDATA%/trello/config.toml` on Windows, `~/Library/Application Support/trello/config.toml` on macOS, and `${XDG_CONFIG_HOME:-~/.config}/trello/config.toml` on Linux. Update config atomically and preserve existing settings on failure.
- Store API keys in profile metadata and tokens in the OS credential store under the profile name. Use Windows Credential Manager, macOS Keychain, and Linux Secret Service. Redact both in diagnostics, plans, config command results, and HTTP traces. Resolve the API key from `TRELLO_API_KEY` before the selected profile. Resolve the token from `TRELLO_API_TOKEN`, then `TRELLO_TOKEN`, then the credential store. An explicitly empty environment credential is missing. Environment credentials are ephemeral during API execution.
- When credential storage is unavailable, return exit 1 if the command requires it and explain how to use environment credentials. Headless operation with a complete environment pair bypasses the credential store. Never fall back to plaintext token storage. Missing effective API credentials exit 3.

### Profile operations

- Reject an empty `--api-key` with exit 2. `--clear-default-output` removes a profile override so environment or built-in defaults apply. A set that makes no change returns `unchanged`.
- Deleting a nonexistent profile returns `unchanged` without accessing the credential store. Use `token_stored` to track whether the CLI stored a token for the profile. If no token is recorded, delete the profile without consulting the store. If a token is recorded, remove it from the store before deleting metadata. A store failure returns exit 1 and preserves the profile. A recorded token that is already absent does not prevent deletion. Successful removal of profile metadata returns `deleted`.

### Auth operations

- Browser login uses Trello consent with one or more comma-separated scopes from `read`, `write`, and `account` (default `read`). Expiry accepts `1hour`, `1day`, `30days` (default), or `never`. `--no-browser` sends the consent URL to stderr for manual opening. The user enters the issued token through a hidden prompt. These consent options apply only to browser mode.
- Token login accepts a hidden prompt or `--token-stdin`. The stdin option selects token mode unless an explicit conflicting method was provided. With `trello auth token`, require exactly one of the positional token and `--token-stdin`. Read one token line, stripping its line ending. Empty explicit input or a disabled required prompt exits 2. Explicit cancellation exits 130. Prefer stdin or environment injection for automation because positional tokens can appear in process listings and shell history.
- If the effective API key is missing, live login and token commands exit 3 before prompting, reading a token, or opening a browser. The error points to `trello profile set --api-key` and `TRELLO_API_KEY`. Dry-run reports the missing prerequisite in its steps and exits 0 for otherwise valid input.
- Both login paths validate the supplied token using `GET /1/members/me` before replacing stored credentials. Persist the effective API key alongside the profile on successful explicit login, including when it came from the environment, and set `token_stored` to `true`. The explicit token wins over environment token variables during validation. If saving either part fails, preserve the previous profile credentials.
- `auth status` reports effective sources even if credentials are missing and exits 0 after a successful local inspection. Use `missing` if either part is absent, `present` if both are available without a successful explicit remote check, and `verified` after a successful `--check`. `--check` validates the effective pair, including environment overrides, and exits 3 for missing or rejected credentials.
- `auth logout` removes only the stored token and clears `token_stored` after successful removal or confirmation that the token is already absent. If `token_stored` is already false, skip credential-store access. With `--revoke`, use the stored pair to call `DELETE /1/tokens/{token}` before removing it locally. Preserve the stored token if revocation fails. If there is no stored token, logout succeeds without a remote call. Environment credentials remain active and are never selected for revocation by logout.
- API-key requests use `Authorization: OAuth oauth_consumer_key="<key>", oauth_token="<token>"` where supported. The inventory records the documented credential placement and permitted auth modes per route. API key plus token is the required user login flow. The pinned inventory confirms whether another documented flow is needed, and any such flow becomes required before the full coverage gate passes. [Trello authorization](https://developer.atlassian.com/cloud/trello/guides/rest-api/authorization/) · [Trello tokens](https://developer.atlassian.com/cloud/trello/rest/api-group-tokens/) · [Trello OAuth 2.0](https://developer.atlassian.com/cloud/trello/guides/rest-api/oauth-2-getting-started/)

## REST API coverage

Full coverage means every public operation in a versioned inventory derived from Atlassian's OpenAPI export and REST reference, including reviewed reference-only entries. Record the command, method, path, parameters and encoding, media types, pagination, auth modes, and deprecation status. Each command resolves to one fixed route. Keep deprecated operations callable while in the pinned inventory, label them in help, and emit a stderr warning when invoked. [Trello REST API reference](https://developer.atlassian.com/cloud/trello/rest/)

### Flag mapping and encoding

- Use positional arguments for required path IDs and percent-encode each path segment. Use kebab-case flags for documented request parameters by default. Reserve global and transport flag names. When a parameter conflicts, prefix its flag with `--api-` and record it explicitly. For example, both search endpoints bind `--api-query` to Trello's `query` parameter, while `--query` runs locally. `--fields` is a shared request flag bound directly to Trello's `fields` parameter on supported endpoints. Record semantic aliases explicitly. `cards create --list` is an alias for `--id-list`, and both map to `idList`. Reject supplying both. Inventory checks must detect unresolved flag and command collisions. [Trello Search](https://developer.atlassian.com/cloud/trello/rest/api-group-search/) · [Trello Cards](https://developer.atlassian.com/cloud/trello/rest/api-group-cards/)
- Booleans take explicit `true` or `false` values. Use CSV for parameters documented as comma-separated, repeated options for parameters documented as repeated keys, and reject duplicate scalar values. Help identifies the expected encoding.
- Query and path flags may accompany raw body or multipart options. Body-field flags cannot accompany `--body`, `--body-file`, or `--form`. Body modes are mutually exclusive and available only when supported by the operation. Validate required body fields against the selected mode where the inventory defines them. `--body-file` defaults to JSON, with `--content-type` available for other documented media types. Reject `--content-type` without `--body-file` with exit 2. A form value uses `@path` for a file and `@@` for a literal leading `@`.
- Allow one stdin consumer among `--query-file -`, `--body-file -`, and `--token-stdin`. Reject multiple consumers and `--form name=@-` with exit 2 before reading stdin.

### Transfers and redirects

Start REST requests at `https://api.trello.com`. Follow at most five HTTPS redirects per request. Follow same-origin redirects for reads, retaining authorization only when the target origin matches the original Trello API origin. For mutations, follow same-origin 307 and 308 redirects with the original method and body. Treat other mutation redirects as terminal. A cross-origin redirect is allowed only on a documented download route. For each cross-origin hop, use only the validated redirect URL, strip Trello authorization, cookies, and any client-added credential parameters, and preserve server-supplied signed URL parameters without logging them. Reject HTTPS downgrades and cross-origin redirects on other REST operations. Redact redirect URLs in diagnostic output.

Live downloads reject a command-line `--output` flag and either query flag. Profile and environment output defaults are ignored for live downloads. `--download -` sends raw bytes to stdout. A file download leaves stdout empty, requires an existing parent directory, and fails if the destination exists. Stage bytes in the destination directory and publish atomically without overwriting. Clean up partial files on failure. For `--dry-run`, allow `--download` with `--output` or query syntax validation. Render the plan and create no files or directories. Binary routes require a destination. Reject `--download` on routes whose inventory entry does not declare a binary response, including in dry-run. A file download dry-run checks that the parent directory exists and the destination is absent, using exit 1 for either failure. Live execution rechecks both, including race-safe publication. Other successful text or empty responses decode to a string or null.

### Pagination and network defaults

- Fetch one page by default. `--all` is available only on routes with an inventory pagination rule. Reject explicit page controls such as `--limit`, `--before`, and `--since` when they control pagination with `--all`. Preserve server order and duplicates. For a top-level array, concatenate pages and count each element. For an object envelope, inventory metadata names the paginated array paths and any cursor fields. Append each declared array in page order and sum their lengths for the item cap. Keep other fields from the first page and remove declared cursor fields from the assembled result. A response shape that violates the declared merge rule exits 4. Stop on the documented end condition. Fail with exit 4 on stalled cursors, more than 1,000 pages, or more than 100,000 items. Emit no partial structured stdout on a pagination failure.
- Default to a 10-second connect timeout, a 30-second timeout per HTTP attempt, including body transfer, or 300 seconds for commands that transfer files, and two retries after the initial attempt. Flags override these values with positive integer seconds and a nonnegative retry count. Use `--timeout` for transfers expected to exceed the default. Retry GET and HEAD on timeouts, transient connection failures, and HTTP 429, 500, 502, 503, or 504. For `--download -`, retry only before the first byte is written to stdout. After any bytes are written, a failure terminates the command and stderr reports that the stream may be incomplete. For a file download, discard the staged bytes from the failed attempt before retrying. Treat certificate failures and invalid redirects as terminal. Use jittered exponential backoff starting at 250 ms and capped at 5 seconds. Honor a valid `Retry-After` up to 60 seconds. Surface longer waits as a rate-limit failure. For ambiguous mutations, ask the caller to verify the operation before retrying. [Trello rate limits](https://developer.atlassian.com/cloud/trello/guides/rest-api/rate-limits/)
- Honor `HTTPS_PROXY` and `NO_PROXY`. Allow `TRELLO_CA_BUNDLE` to add PEM trust roots to the normal trust store. Invalid bundles fail with exit 1. TLS verification remains enabled.

## Offline dry-run

Validate arguments, request construction, available local inputs, and query syntax. Produce a redacted plan without network calls, credential-store access, writes, interactive prompts, or browser launch. Omit validation that requires stored secrets or Trello state. Explicit stdin inputs may be read. An auth plan shows prompted inputs as required interactive steps. `--output none` suppresses the plan.

### Structured schemas

All fields below are required unless marked optional. CLI-owned auth, profile, and skill outputs use the same schemas across structured formats. HTTP results retain Trello's response shape.

| Result | Fields and types |
| --- | --- |
| Any dry-run plan | `dry_run: bool` (always true), `kind: "http" \| "auth" \| "profile" \| "skill"`, `command: string`, `steps: string[]`. |
| HTTP dry-run fields | `method: string`, `path: string` (sanitized), `params: {name: string, value: string}[]`, `body: {mode: string, media_type: string \| null, files: string[]} \| null`, `auth_required: bool`, `pagination: "single" \| "all"`, `download: string \| null`. |
| Auth or profile dry-run fields | `profile: string \| null`, `action: string`. Use null for `profile list` and the selected profile name for every other action. |
| Skill dry-run fields | `agent: string`, `destination: string`, `status: "create" \| "reuse" \| "conflict"`. A reported conflict exits 0 in preview. |
| Auth status | `profile: string`, `key_source: "env" \| "profile" \| "missing"`, `token_source: "env" \| "profile" \| "missing"`, `state: "missing" \| "present" \| "verified"`. |
| Auth login or token | `profile: string`, `method: "browser" \| "token"`, `status: "saved"`, `member_id: string`. |
| Auth logout | `profile: string`, `removed: bool`, `revoked: bool`. |
| Skill install | `agent: string`, `destination: string`, `status: "installed" \| "unchanged"`. |
| Profile set or delete | `profile: string`, `status: "saved" \| "deleted" \| "unchanged"`. |
| Profile list | Array of `{profile: string, api_key_configured: bool, output: string \| null}` sorted by profile name. |

## Result queries

Compile the filter before network requests or local mutations. Evaluate it on the decoded structured result, including auth, profile, and skill results, after pagination and before rendering. With dry-run, validate syntax and render the full plan. Query evaluation still runs with `--output none`.

Use embedded Rust `jaq` (`jaq-core`, `jaq-std`, and `jaq-json`) and verify compatibility against a pinned jq fixture suite. Support field and array access, pipes, `select`, `map`, object and array construction, comparisons, and functions such as `length`, `sort_by`, and `unique_by`. Publish supported syntax. Filters have access only to the supplied result. Disable file, network, environment, and external input access. Apply a 5-second compile-and-evaluate budget and 128 MiB query-worker memory budget per invocation. Use an isolated worker where needed to enforce these limits. V1 uses fixed query limits. [jaq](https://github.com/01mf02/jaq) · [jq manual](https://jqlang.org/manual/v1.7/)

- Without a filter, preserve the decoded value. With a filter, render one emitted value as-is, multiple values as an ordered array, and zero values as `[]`. Wrap a filter in `[...]` for stable array cardinality.
- Syntax errors exit 2. Evaluation, timeout, and query memory-limit failures exit 6 with no result stdout. If a mutation already completed, say so on stderr.
- Example: `trello search --api-query "release notes" --query '.cards | map(.name)' --output json`.

## Output formats

Choose table when stdout is a TTY and JSON otherwise. V1 uses plain output without ANSI, including when `NO_COLOR` is set.

| Format | Contract |
| --- | --- |
| `json` | One strict UTF-8 JSON document with a trailing LF. |
| `jsonc` | Prefix the JSON document with `// trello result` or `// trello dry-run` and LF. |
| `yaml` | One UTF-8 YAML document with JSON-compatible values, no custom tags, and a trailing LF. |
| `yamlc` | Prefix the YAML document with `# trello result` or `# trello dry-run` and LF. |
| `table` | Human-readable rows with headers. |
| `tsv` | Same rows and headers, with tab delimiters and LF line endings. Cells use the JSON encoding below. |
| `none` | Suppress result stdout and preserve diagnostics and status. |

Render an object as one row and a nonempty object array as rows over the union of keys, with lexical column order in both cases. An empty object in an object array produces a row with missing cells if other rows have keys. If every object is empty, render each as `{}` in a `value` column. Render a top-level scalar, including null, as one `value` row. Render mixed arrays and arrays of arrays with one `value` row per item. Empty arrays produce no rows or headers. Render a standalone empty object as one `value` cell containing `{}`. In tables, render strings as plain text with visible escapes for control characters. Quote the empty string and strings whose plain display would equal `null` or `""`. Render other values as compact JSON and missing cells as blank. In TSV, encode every present cell as compact JSON and leave missing cells blank. JSON escaping is the only escaping applied to cells, so a newline in a string is encoded once as `\n`. Escape backslash, tab, CR, and LF in TSV headers separately.

## Examples

`trello boards --fields "name,url"` resolves to `GET /1/members/me/boards` with `fields=name,url`. The CLI gets the API key and token from the selected profile or the environment. The equivalent curl request below shows Trello's query-string authentication form with placeholders. [Trello API introduction](https://developer.atlassian.com/cloud/trello/guides/rest-api/api-introduction/) · [Trello REST API reference](https://developer.atlassian.com/cloud/trello/rest/)

```sh
curl 'https://api.trello.com/1/members/me/boards?fields=name,url&key={apiKey}&token={apiToken}'
```

```sh
trello profile set --api-key "your-api-key"
trello auth login
trello auth token "your-token"
TRELLO_API_TOKEN="your-token" trello boards --fields "name,url"
trello auth status --check
trello boards --fields "name,url"
trello boards get BOARD_ID --fields "name,url"
trello actions get ACTION_ID
trello boards --query '[.[] | select(.closed == false) | {id, name}]' --output tsv
trello cards get CARD_ID --query '.name' --output json
trello cards create --list LIST_ID --name 'Draft release notes' --dry-run --output jsonc
```

## Optional agent skills

Install the bundled Trello skill for one agent at a time. The destination is relative to the current user's home directory. Resolve `~` from `USERPROFILE` on Windows and `HOME` on macOS and Linux. If the variable is unset, use the OS user-profile lookup. If neither resolves a home, exit 1. Tests override `USERPROFILE` or `HOME` with a temporary directory.

| Command | Personal skill destination |
| --- | --- |
| `trello skill install claude-code` | `~/.claude/skills/trello/SKILL.md`. [Claude Code skills](https://code.claude.com/docs/en/skills) |
| `trello skill install codex` | `~/.agents/skills/trello/SKILL.md`. [OpenAI skill installation reference](https://developers.openai.com/api/reference/cli) |
| `trello skill install copilot` | `~/.copilot/skills/trello/SKILL.md`. [GitHub Copilot skills](https://docs.github.com/en/copilot/how-tos/copilot-cli/customize-copilot/add-skills) |

- Bundle the skill with the CLI and install only on explicit invocation. Installation works offline without Trello credentials. The skill references command help, structured output, result queries, and dry-run workflows.
- Confirm success with `agent`, `destination`, and `status` in the selected output format. Reinstalling identical content succeeds without rewriting it. If the destination contains different content, exit 1 and preserve the existing file.
- `trello skill install <agent> --dry-run` reports the planned destination and whether installation would create, reuse, or conflict with the existing file. It creates no directories or files.
- Deliver in `feat/agent-skills` after shared output and dry-run support are available. Verify installation, repeated invocation, conflict handling, and dry-run for all three targets against temporary home directories. Reject unknown targets with exit code 2 before writing any files. The feature is optional for v1 release.

## Implementation phases

| Phase | Scope | Completion criteria |
| --- | --- | --- |
| 1. Command foundation and API inventory | Set up the Rust binary, grouped command conventions, profile configuration, and CI. Pin Atlassian's REST inventory and assign every public operation a command, including nested resources. | `trello --help` and group help follow the command contract. The coverage report identifies unmapped operations and command collisions. CI builds on Windows, macOS, and Linux. |
| 2. Authentication and first live read | Implement browser consent, token login, environment credentials, credential storage, status, and logout. Add the shared HTTP client and the default boards command. | Browser and token sign-in pass. CI credentials work without a prompt. `trello boards --fields "name,url"` sends `GET /1/members/me/boards` with `fields=name,url`. Tests cover redaction, invalid credentials, and logout with revocation. |
| 3. Request previews and output | Add offline dry-run and complete the seven-format renderer. Exercise representative reads, writes, and auth actions. Transfer previews are verified in phase 5. | Output fixtures cover all formats. Dry-run works without credentials and tests confirm zero network access, zero writes, and no browser launch. Results and errors reach their specified streams. |
| 4. Queries and pagination | Embed the jq-style engine and add `--query`, `--query-file`, and `--all` for operations with documented pagination. | Compatibility fixtures cover selection, projection, and zero or multiple results. Invalid syntax fails before any HTTP request. A paginated query runs once on the combined result. Evaluation failures after successful mutations report that the mutation completed. |
| 5. Full REST coverage | Implement the remaining grouped commands, including attachment transfers, webhooks, and enterprise operations. Resolve endpoint-specific authentication requirements, request encoding, and pagination behavior. | Every operation in the pinned inventory has a runnable grouped command. Request tests verify the method, path, parameters, body encoding, and authentication for each mapping. The coverage report has zero gaps and collisions. |
| Optional. Agent skills | Add the bundled skill installer after output and dry-run are available. | All three targets pass install, repeat-install, conflict, and preview checks. |
| 6. Release verification | Run cross-platform CI, build release binaries, and smoke-test representative live reads and writes with authorized test accounts. Publish command help and the supported jq feature list. | Release binaries run on all three target platforms. All acceptance checks pass, including grouped commands, authentication, dry-run, seven output formats, queries, and full inventory coverage. |

Phase 2 delivers the first usable vertical slice. Pagination can proceed alongside phase 3. Result queries can start after HTTP support and the full renderer merge. Phase 5 can land in batches by resource group. Phase 6 starts after phases 1–5 meet their completion criteria. The optional skill branch may ship separately.

## Feature branches

Branch from the main branch after the dependencies in the table merge. Each branch should include its command help and verification for the behavior it owns. The phase number identifies the milestone each branch contributes to.

| Phase | Suggested branch | Depends on | Deliverable and acceptance check |
| --- | --- | --- | --- |
| 1 | `feat/cli-foundation` | — | Create the Rust `trello` binary, command registration, shared options, profile configuration, `profile set` and `profile list`, shared exit codes, basic JSON rendering, and cross-platform CI. Verify root and group help. |
| 1 | `feat/rest-inventory` | — | Pin the REST reference inventory and define command mappings and metadata. CI can report missing or duplicate mappings and distinguish mapped routes from implemented routes. |
| 2 | `feat/http-client` | `cli-foundation` | Provide request construction, TLS transport, response decoding, and retry rules. Verify credential redaction and retry behavior with a mock server. |
| 2 | `feat/auth-credentials` | `http-client` | Implement token login, `trello auth token <token>`, `TRELLO_API_TOKEN` precedence, profile credential storage, `profile delete`, status, and logout with optional revocation. Verify headless use and invalid credentials. Dry-run behavior for auth commands is delivered by the dry-run branch. |
| 2 | `feat/auth-browser` | `auth-credentials` | Implement browser consent, scope and expiry options, and manual browser opening. Verify cancellation leaves the profile usable. |
| 2 | `feat/boards-commands` | `rest-inventory`, `auth-credentials` | Own all board command mappings. Start with `trello boards --fields "name,url"` and verify the request to `GET /1/members/me/boards` with `fields=name,url`. |
| 3 | `feat/output-formats` | `cli-foundation` | Extend the foundation renderer to all seven formats and verify defaults, stdout, stderr, and format fixtures. |
| 3 | `feat/dry-run` | `boards-commands`, `auth-browser`, `output-formats` | Preview requests, auth actions, and profile actions through the shared renderer. Verify zero network calls, zero writes, no browser launch, and redacted plans. |
| 4 | `feat/result-query` | `output-formats`, `http-client` | Add `--query` and `--query-file`, compile before execution, and verify filtering, result cardinality, and evaluation errors. |
| 4 | `feat/pagination` | `rest-inventory`, `http-client` | Add `--all` through inventory-defined pagination. Verify item ordering, cursor handling, and failure on an incomplete fetch. |
| 5 | `feat/file-transfers` | `http-client`, `output-formats`, `dry-run` | Implement reusable multipart uploads and binary downloads with preview and failure handling. Verify file and stdout destinations. |
| 5 | `feat/actions-commands` | `rest-inventory`, `auth-credentials` | Implement action and reaction commands. Verify request mappings against the inventory. |
| 5 | `feat/cards-commands` | `rest-inventory`, `auth-credentials`, `file-transfers` | Implement card operations and card attachments. Verify request mappings, including upload and download routes. |
| 5 | `feat/<group>-commands` | `rest-inventory`, `auth-credentials`, plus shared capabilities the group uses | Open one branch per remaining group, such as lists, members, workspaces, search, or webhooks. Each branch closes its assigned inventory entries and verifies request mappings. Record endpoint-specific auth requirements. Assign shared auth flows to a dedicated branch when multiple groups need them. |
| Optional | `feat/agent-skills` | `output-formats`, `dry-run` | Install the bundled skill for Claude Code, Codex, and Copilot. Verify dry-run, repeat installs, and conflicts. |
| 6 | `release/v1` | All required feature branches | Verify zero coverage gaps, combined pagination and query behavior, representative live reads and writes, and release binaries on all target platforms. |

The REST inventory owns the canonical route assignment. For example, `trello boards` belongs to the boards feature branch even though it calls a member endpoint. A command's owning branch verifies its request mapping. Shared feature branches verify behavior across representative commands. The release branch verifies combinations that span branches, including `--all --query` and `--dry-run --query`.

## Exit status and release criteria

| Code | Meaning |
| --- | --- |
| 0 | Successful execution or valid dry-run. |
| 1 | Local I/O or rendering failure, corrupt config, invalid or unreadable local CA bundle, unavailable required credential store, conflicting skill file, or existing download destination. |
| 2 | Invalid usage, argument, body or query syntax, empty explicit key or token, or missing input when prompts are disabled. |
| 3 | Missing credentials or Trello authentication or permission failure. |
| 4 | Other Trello API failure, including rate-limit exhaustion, stalled pagination, and pagination cap violations. |
| 5 | Network failure, HTTP timeout, remote TLS or handshake failure, or rejected redirect. |
| 6 | Query evaluation, time limit, or memory limit failure. |
| 130 | User cancellation or SIGINT. |

Implement on stable Rust with Cargo. Use `clap` for argument parsing, `reqwest` with TLS for HTTP, and `serde` and `serde_json` for typed metadata and JSON data. Share a request builder across resource groups, and a renderer between auth results, request plans, and API output. Generate the route inventory from a pinned source and review coverage changes in CI.

V1 ships when every reference operation maps to an invocable grouped command with request-construction coverage, including the default `trello boards --fields "name,url"` mapping, auth flows pass mocked and live smoke checks, all seven output modes have golden tests, query fixtures cover zero/multiple results and evaluation errors, and dry-run tests enforce zero network and zero writes across command families. CI must run on Windows, macOS, and Linux.
