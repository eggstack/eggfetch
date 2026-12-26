# Code Quality and Style Roadmap

Status: conditionally closed — M001 implemented; exact-SHA Stage C
requalification pending after commit

Cross-cutting maintainability program. It preserves every canonical invariant in
`plans/000-long-term-specification.md` and never changes public APIs, wire
behavior, or performance characteristics for readability alone.

## Invariants

- Comments are minimal, current, and explain non-obvious why, invariants, or
  protocol constraints; no planning-document references or append-only history.
- Public items keep short doc comments (`missing_docs`).
- Code follows standard Rust conventions; performance and resource behavior
  take precedence over cosmetic restructuring.
- Mechanical house-style rules are enforced in Tier 1 by
  `scripts/check_comment_style.py`, with the human rules in
  `.skills/code-style.md`.

## Milestones

| Milestone | Status | Scope |
|---|---|---|
| M001 | conditionally closed | Comment minimalism guard/skill, codebase-wide comment reduction, and the bounded Rust/CLI readability refactors in `plans/implementation/code-quality/001-comment-minimalism-and-readability.md`. Closure record: `plans/closure/code-quality/001-comment-minimalism-and-readability.md`. Condition: fresh exact-SHA Stage C requalification after commit. |
