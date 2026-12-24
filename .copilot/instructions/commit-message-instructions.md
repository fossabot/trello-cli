# Commit message instructions

Write every commit message in English, whatever language the code
comments, the diff or the chat are in.

Do not use the Conventional Commits format: no `<type>[optional scope]:
<description>` prefix such as `feat:`, `fix(auth):` or `chore:`. Start
the summary directly with a capitalized imperative verb.

## Format

```
Short (72 chars or less) summary

[optional body]

[optional footer(s)]
```

## Rules

- Summary line: 72 characters or less, imperative mood ("Add", "Fix",
  "Remove", "Update"), capitalized, no trailing period.
- Leave one blank line between the summary and the body.
- Body: optional. Omit it for small, self-explanatory changes. When
  present, wrap it at 72 characters and explain what changed and why,
  not how.
- Separate further paragraphs with blank lines.
- Bullet points use a hyphen or asterisk followed by a single space,
  with a hanging indent for wrapped lines.

## Footer

The footer is optional. Put it last, after one blank line, with one entry
per line. Include only entries that apply, and never invent issue
numbers, task keys or people.

- Issues (GitHub, GitLab): a capitalized closing keyword, such as
  `Closes #1`, `Fixes #42` or `Resolves #43`. To close several issues,
  repeat the keyword for each one, because GitHub ignores the rest
  otherwise: `Closes #1, closes #2`
- References, without closing the issue: `Refs: #123`
- Co-authors, reviewers or people whose comments were addressed: a
  `Co-authored-by:` or `Reviewed-by:` line with name and email, such as
  `Co-authored-by: Claude Opus 5.5 <noreply@anthropic.com>`

## Examples

```
Add .editorconfig file
```

```
Fix prevent racing of requests

Introduce a request id and a reference to latest request. Dismiss
incoming responses other than from latest request.

Remove timeouts which were used to mitigate the racing issue but are
obsolete now.

Closes #1, closes #2
Refs: #123
Co-authored-by: Claude Opus 5.5 <noreply@anthropic.com>
```
