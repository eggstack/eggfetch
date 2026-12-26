# Code Style and Comment House Rules

Use this skill for every code change in eggfetch. The automated guard is
`python scripts/check_comment_style.py` and covers Rust, Python, JavaScript/
TypeScript, and shell sources; Tier 1 runs it and its self-test.

## Comments

Keep comments minimal and current.

- Prefer no comment. Add one only for a non-obvious reason, invariant,
  safety contract, or protocol constraint that the code cannot express.
- Never narrate code line by line or add a comment above each statement.
  Describe a block once, at the point that needs explanation, if at all.
- Keep comments short: one sentence, usually one line. Doc comments on
  public items (`///`, `//!`) must exist (`missing_docs`) but stay to a
  short purpose or contract statement.
- Link documentation sparingly: one short link plus a one-line explainer
  (for example an RFC or `docs/architecture/...` path). Do not paste long
  explanations of the linked document.
- Never reference planning documents (`plans/...`) or planning artifacts
  (milestones, phases, tracks, plan section numbers, corrective passes,
  closure records, baseline SHAs, test counts, maintainer actions).
- Never append a second comment to an old one. Update or delete stale
  comments in place; delete commented-out code and historical notes
  ("previously", "former", "removed", "no longer") outright.
- No section banners (`// ----`, `// ====`, `# ──`) and no block comment
  trees.
- Lint suppressions use specific lint names plus a concise `reason = "..."`.
- FFI `// SAFETY:` comments state the safety invariant in one or two lines.

Guard limits: plain comment blocks at most 3 consecutive lines, doc comment
blocks at most 8, Python docstrings at most 10 lines, Rust comment lines at
most 100 columns. These are ceilings, not targets.

Scope is source comments and docstrings. TOML profile and ledger data (for
example `compat/*/allowed-differences.toml`) keep required schema fields such
as `review-milestone` and historical rationale text.

## Rust style

Follow the Rust style guide and standard API conventions:

- rustfmt clean; `snake_case` items, `UpperCamelCase` types,
  `SCREAMING_SNAKE_CASE` constants.
- Prefer small cohesive functions, `let ... else`, `?`, iterator
  combinators, and `match` over deep nesting.
- Avoid needless clones, allocations, and string building in hot paths;
  keep performance and resource behavior unchanged by readability edits.
- Public APIs follow standard trait and method conventions (`Default`,
  `Display`, `FromStr`, `TryFrom`, borrowed parameters, `&[T]`/`&str`).
- Do not hide behavior in comments; make code self-describing.
