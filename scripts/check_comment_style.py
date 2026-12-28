#!/usr/bin/env python3
"""Check code-comment house style across Rust, Python, JavaScript, and shell sources."""

from __future__ import annotations

import ast
import io
import re
import sys
import tempfile
import tokenize
from dataclasses import dataclass
from pathlib import Path

from rust_lex import iter_tokens

ROOT = Path(__file__).resolve().parents[1]
SCAN_DIRS = ("crates", "fuzz", "scripts", "qualification", "compat", "examples")
SOURCE_SUFFIXES = {".rs", ".py", ".js", ".ts", ".sh"}

MAX_PLAIN_BLOCK = 3
MAX_DOC_BLOCK = 8
MAX_PYTHON_DOCSTRING = 10
MAX_RUST_COMMENT_WIDTH = 100

PLANNING_PATTERNS = (
    ("planning document reference", re.compile(r"plans/")),
    (
        "planning artifact phrasing",
        re.compile(
            r"\b(?:Plan reference|Covers the plan|historical plan|implementation plan|planning baseline|repository baseline|Per plan|The plan(?:'s| requires)?|plan workstream)\b|plan §|\(plan(?::|\s)",
            re.IGNORECASE,
        ),
    ),
    (
        "planning artifact phrasing",
        re.compile(
            r"(?:\bMilestone\s+[0-9A-Z]+|\bcorrective\s+pass|\bclosure\s+record)",
            re.IGNORECASE,
        ),
    ),
)
BANNER = re.compile(r"(?:[=\-*_~]{4,}|[\u2500\u2550]{2,})")


@dataclass(frozen=True)
class CommentLine:
    line: int
    kind: str
    comment_only: bool
    body: str
    full_line: str


@dataclass(frozen=True)
class Finding:
    line: int
    message: str


def _body(comment: str) -> str:
    return re.sub(r"^\s*(?://+!?|/\*+!?|\*+/?|#+!?)", "", comment)


def _advance(text: str, start: int, end: int, line: int, line_start: int) -> tuple[int, int]:
    count = text.count("\n", start, end)
    if count:
        line += count
        line_start = text.rfind("\n", start, end) + 1
    return line, line_start


def _rust_comments(text: str) -> list[CommentLine]:
    lines = text.splitlines()
    comments: list[CommentLine] = []
    for token in iter_tokens(text):
        if token.kind != "comment":
            continue
        raw_comment = token.text
        start = token.start
        end = token.end
        line = text.count("\n", 0, start) + 1
        line_start = text.rfind("\n", 0, start) + 1
        if raw_comment.startswith("//"):
            prefix = text[line_start:start]
            doc = (
                raw_comment.startswith("///")
                and not raw_comment.startswith("////")
            ) or raw_comment.startswith("//!")
            full_line = lines[line - 1] if line - 1 < len(lines) else raw_comment
            comments.append(
                CommentLine(
                    line,
                    "doc" if doc else "plain",
                    prefix.strip() == "",
                    raw_comment,
                    full_line,
                )
            )
            continue
        doc = (
            raw_comment.startswith("/**") and not raw_comment.startswith("/**/")
        ) or raw_comment.startswith("/*!")
        prefix = text[line_start:start]
        after_end = text.find("\n", end)
        after = text[end : len(text) if after_end == -1 else after_end]
        segment_lines = raw_comment.split("\n")
        for offset, part in enumerate(segment_lines):
            current = line + offset
            if offset == 0:
                only = prefix.strip() == ""
                if len(segment_lines) == 1:
                    only = only and after.strip() == ""
            elif offset == len(segment_lines) - 1:
                only = after.strip() == ""
            else:
                only = True
            comments.append(
                CommentLine(current, "doc" if doc else "plain", only, part, part)
            )
    return comments


_JS_REGEX_KEYWORDS = {
    "await", "case", "delete", "do", "else", "in", "instanceof", "new",
    "of", "return", "throw", "typeof", "void", "yield",
}


def _js_comment_spans(text: str) -> list[tuple[int, int, bool]]:
    spans: list[tuple[int, int, bool]] = []
    size = len(text)

    def skip_string(start: int, quote: str) -> int:
        i = start + 1
        while i < size:
            ch = text[i]
            if ch == "\\":
                i += 2
                continue
            if ch == quote:
                return i + 1
            if ch == "\n" and quote != "`":
                return i
            i += 1
        return size

    def skip_regex(start: int) -> int:
        i = start + 1
        in_class = False
        while i < size:
            ch = text[i]
            if ch == "\\":
                i += 2
                continue
            if ch == "\n":
                return i
            if in_class:
                if ch == "]":
                    in_class = False
            elif ch == "[":
                in_class = True
            elif ch == "/":
                i += 1
                while i < size and (text[i].isalnum() or text[i] in "_$"):
                    i += 1
                return i
            i += 1
        return size

    def regex_allowed(prev_kind: str | None, prev_text: str) -> bool:
        if prev_kind is None:
            return True
        if prev_kind == "ident":
            return prev_text in _JS_REGEX_KEYWORDS
        return prev_kind != "value"

    def scan_code(start: int, stop_on_brace: bool = False) -> int:
        i = start
        prev_kind: str | None = None
        prev_text = ""
        brace_depth = 0
        while i < size:
            ch = text[i]
            if ch in " \t\r\n":
                i += 1
                continue
            if text.startswith("//", i):
                end = text.find("\n", i)
                if end == -1:
                    end = size
                spans.append((i, end, False))
                i = end
                continue
            if text.startswith("/*", i):
                end = text.find("*/", i + 2)
                end = size if end == -1 else end + 2
                spans.append((i, end, True))
                i = end
                continue
            if ch in ("'", '"'):
                i = skip_string(i, ch)
                prev_kind, prev_text = "value", ch
                continue
            if ch == "`":
                i = skip_template(i)
                prev_kind, prev_text = "value", "`"
                continue
            if ch == "/":
                if regex_allowed(prev_kind, prev_text):
                    i = skip_regex(i)
                    prev_kind, prev_text = "value", "/"
                else:
                    i += 1
                    prev_kind, prev_text = "punct", "/"
                continue
            if ch.isalpha() or ch in "_$":
                j = i + 1
                while j < size and (text[j].isalnum() or text[j] in "_$"):
                    j += 1
                prev_kind, prev_text = "ident", text[i:j]
                i = j
                continue
            if ch.isdigit():
                j = i + 1
                while j < size and (text[j].isalnum() or text[j] in "._"):
                    j += 1
                prev_kind, prev_text = "value", ch
                i = j
                continue
            if ch == "}" and stop_on_brace and brace_depth == 0:
                return i + 1
            if ch == "}":
                if stop_on_brace and brace_depth > 0:
                    brace_depth -= 1
                prev_kind, prev_text = "value", ch
                i += 1
                continue
            if ch == "{" and stop_on_brace:
                brace_depth += 1
            if ch in ")]":
                prev_kind, prev_text = "value", ch
            else:
                prev_kind, prev_text = "punct", ch
            i += 1
        return size

    def skip_template(start: int) -> int:
        i = start + 1
        while i < size:
            ch = text[i]
            if ch == "\\":
                i += 2
                continue
            if ch == "`":
                return i + 1
            if ch == "$" and i + 1 < size and text[i + 1] == "{":
                i = scan_code(i + 2, stop_on_brace=True)
                continue
            i += 1
        return size

    scan_code(0)
    return spans


def _js_comments(text: str) -> list[CommentLine]:
    lines = text.splitlines()
    comments: list[CommentLine] = []
    size = len(text)
    for start, end, is_block in _js_comment_spans(text):
        line = text.count("\n", 0, start) + 1
        line_start = text.rfind("\n", 0, start) + 1
        prefix = text[line_start:start]
        full_line = lines[line - 1] if line - 1 < len(lines) else text[start:end]
        if not is_block:
            comments.append(
                CommentLine(line, "plain", prefix.strip() == "", text[start:end], full_line)
            )
            continue
        segment = text[start:end]
        after_end = text.find("\n", end)
        after = text[end : size if after_end == -1 else after_end]
        segment_lines = segment.split("\n")
        kind = "doc" if segment.startswith("/**") and not segment.startswith("/**/") else "plain"
        for offset, part in enumerate(segment_lines):
            current = line + offset
            only = prefix.strip() == "" if offset == 0 else True
            if offset == len(segment_lines) - 1:
                only = only and after.strip() == ""
            comments.append(CommentLine(current, kind, only, part, part))
    return comments


def _shell_trailing_comment(line: str) -> int | None:
    single = False
    double = False
    escaped = False
    for index, ch in enumerate(line):
        if escaped:
            escaped = False
            continue
        if ch == "\\" and not single:
            escaped = True
            continue
        if ch == "'" and not double:
            single = not single
            continue
        if ch == '"' and not single:
            double = not double
            continue
        if ch == "#" and not single and not double and index > 0:
            if line[index - 1] not in " \t;&|()<>{}":
                continue
            if line[index - 1] == "{" and index >= 2 and line[index - 2] == "$":
                continue
            return index
    return None


def _shell_comments(text: str) -> list[CommentLine]:
    comments: list[CommentLine] = []
    heredoc: str | None = None
    for number, line in enumerate(text.splitlines(), 1):
        if heredoc is not None:
            if line.strip() == heredoc:
                heredoc = None
            continue
        stripped = line.lstrip()
        if stripped.startswith("#") and not (number == 1 and stripped.startswith("#!")):
            comments.append(CommentLine(number, "plain", True, stripped, line))
            continue
        trailing = _shell_trailing_comment(line)
        if trailing is not None:
            comments.append(CommentLine(number, "plain", False, line[trailing:], line))
        match = re.search(r"<<-?\s*(['\"]?)([A-Za-z_][A-Za-z0-9_]*)\1", line)
        if match:
            heredoc = match.group(2)
    return comments


def _python_comments(text: str) -> tuple[list[CommentLine], list[Finding]]:
    lines = text.splitlines()
    comments: list[CommentLine] = []
    findings: list[Finding] = []
    try:
        tokens = list(tokenize.generate_tokens(io.StringIO(text).readline))
    except (tokenize.TokenError, IndentationError) as error:
        return [], [Finding(1, f"could not tokenize Python source: {error}")]
    for token in tokens:
        if token.type != tokenize.COMMENT:
            continue
        number = token.start[0]
        full_line = lines[number - 1] if number - 1 < len(lines) else token.string
        prefix = full_line[: token.start[1]]
        if number == 1 and token.string.startswith("#!"):
            continue
        comments.append(
            CommentLine(number, "plain", prefix.strip() == "", token.string, full_line)
        )
    try:
        tree = ast.parse(text)
    except SyntaxError as error:
        findings.append(Finding(error.lineno or 1, f"could not parse Python source: {error.msg}"))
        return comments, findings
    for node in ast.walk(tree):
        if not isinstance(node, (ast.Module, ast.ClassDef, ast.FunctionDef, ast.AsyncFunctionDef)):
            continue
        body = getattr(node, "body", None)
        if not body:
            continue
        first = body[0]
        if not (
            isinstance(first, ast.Expr)
            and isinstance(first.value, ast.Constant)
            and isinstance(first.value.value, str)
        ):
            continue
        doc = first.value.value
        doc_lines = doc.strip("\n").splitlines() if doc.strip() else []
        if len(doc_lines) > MAX_PYTHON_DOCSTRING:
            findings.append(
                Finding(
                    first.lineno,
                    f"docstring is {len(doc_lines)} lines (max {MAX_PYTHON_DOCSTRING})",
                )
            )
        for label, pattern in PLANNING_PATTERNS:
            match = pattern.search(doc)
            if match:
                findings.append(
                    Finding(first.lineno, f"docstring references planning artifacts ({label}: {match.group(0)!r})")
                )
    return comments, findings


def _comment_findings(comments: list[CommentLine], rust_width: bool) -> list[Finding]:
    findings: list[Finding] = []
    for comment in comments:
        body = _body(comment.body)
        for label, pattern in PLANNING_PATTERNS:
            match = pattern.search(body)
            if match:
                findings.append(
                    Finding(comment.line, f"comment references planning artifacts ({label}: {match.group(0)!r})")
                )
        if BANNER.search(body):
            findings.append(Finding(comment.line, "comment is a section banner; delete it"))
        if rust_width and comment.comment_only and len(comment.full_line) > MAX_RUST_COMMENT_WIDTH:
            findings.append(
                Finding(
                    comment.line,
                    f"comment line is {len(comment.full_line)} columns (max {MAX_RUST_COMMENT_WIDTH})",
                )
            )
    ordered = sorted((c for c in comments if c.comment_only), key=lambda c: c.line)
    start: int | None = None
    previous: int | None = None
    current_kind = ""
    count = 0
    for comment in ordered:
        if current_kind == comment.kind and previous is not None and comment.line == previous + 1:
            count += 1
            previous = comment.line
            continue
        if count:
            limit = MAX_DOC_BLOCK if current_kind == "doc" else MAX_PLAIN_BLOCK
            if count > limit:
                label = "doc comment block" if current_kind == "doc" else "comment block"
                findings.append(Finding(start or 0, f"{label} is {count} lines (max {limit})"))
        start = comment.line
        previous = comment.line
        current_kind = comment.kind
        count = 1
    if count:
        limit = MAX_DOC_BLOCK if current_kind == "doc" else MAX_PLAIN_BLOCK
        if count > limit:
            label = "doc comment block" if current_kind == "doc" else "comment block"
            findings.append(Finding(start or 0, f"{label} is {count} lines (max {limit})"))
    deduped: dict[tuple[int, str], Finding] = {}
    for finding in findings:
        deduped.setdefault((finding.line, finding.message), finding)
    return [deduped[key] for key in sorted(deduped)]


def _check_file(path: Path, text: str) -> list[Finding]:
    suffix = path.suffix
    if suffix == ".rs":
        return _comment_findings(_rust_comments(text), rust_width=True)
    if suffix == ".py":
        comments, findings = _python_comments(text)
        return _comment_findings(comments, rust_width=False) + findings
    if suffix in (".js", ".ts"):
        return _comment_findings(_js_comments(text), rust_width=False)
    if suffix == ".sh":
        return _comment_findings(_shell_comments(text), rust_width=False)
    return []


def _iter_files(root: Path):
    for directory in SCAN_DIRS:
        base = root / directory
        if not base.is_dir():
            continue
        for path in sorted(base.rglob("*")):
            if path.is_file() and path.suffix in SOURCE_SUFFIXES and "target" not in path.parts:
                yield path


def _scan_file(path: Path, display: Path, scanned: int, violations: list[tuple[Path, Finding]]) -> int:
    try:
        text = path.read_text(encoding="utf-8")
    except (UnicodeDecodeError, OSError) as error:
        violations.append((display, Finding(1, f"could not read source file: {error}")))
        return scanned
    scanned += 1
    for finding in _check_file(path, text):
        violations.append((display, finding))
    return scanned


def _display_path(path: Path, root: Path) -> Path:
    try:
        return path.resolve().relative_to(root.resolve())
    except ValueError:
        return path


def scan_root(root: Path) -> tuple[int, list[tuple[Path, Finding]]]:
    scanned = 0
    violations: list[tuple[Path, Finding]] = []
    for path in _iter_files(root):
        scanned = _scan_file(path, path.relative_to(root), scanned, violations)
    violations.sort(key=lambda item: (str(item[0]), item[1].line, item[1].message))
    return scanned, violations


def scan_paths(paths: list[Path]) -> tuple[int, list[tuple[Path, Finding]]]:
    scanned = 0
    violations: list[tuple[Path, Finding]] = []
    for target in paths:
        if target.is_file():
            if target.suffix in SOURCE_SUFFIXES:
                scanned = _scan_file(target, _display_path(target, ROOT), scanned, violations)
            continue
        if not target.is_dir():
            violations.append((_display_path(target, ROOT), Finding(1, "path does not exist")))
            continue
        for path in sorted(target.rglob("*")):
            if path.is_file() and path.suffix in SOURCE_SUFFIXES and "target" not in path.parts:
                scanned = _scan_file(path, _display_path(path, ROOT), scanned, violations)
    violations.sort(key=lambda item: (str(item[0]), item[1].line, item[1].message))
    return scanned, violations


def _report(scanned: int, violations: list[tuple[Path, Finding]]) -> int:
    if not violations:
        print(f"OK: comment-style guard passed ({scanned} files scanned).")
        return 0
    for relative, finding in violations:
        print(f"{relative}:{finding.line}: {finding.message}")
    print("")
    print(f"FAIL: comment-style guard found {len(violations)} violation(s) in {scanned} files.")
    print("See .skills/code-style.md for the comment house rules.")
    return 1


def check_repository() -> int:
    scanned, violations = scan_root(ROOT)
    return _report(scanned, violations)


def _run_self_test() -> int:
    cases: dict[str, tuple[str, str, str]] = {
        "crates/fixture/src/allowed.rs": (
            '//! Short crate docs.\n/// Short doc.\n// One short note.\nconst S: &str = r#"\n// plans/not-a-comment\n"#;\n',
            "permit",
            "",
        ),
        "crates/fixture/src/plan.rs": ("//! See plans/foo.md.\n", "reject", "planning"),
        "crates/fixture/src/milestone.rs": ("/// Milestone 007 outcome.\n", "reject", "planning"),
        "crates/fixture/src/plan_phrase.rs": ("// Sized per plan §10.4.\n", "reject", "planning"),
        "crates/fixture/plan_phrase.py": ('"""The plan requires exact classes."""\n', "reject", "planning"),
        "crates/fixture/src/banner.rs": ("// ───── section ─────\n", "reject", "banner"),
        "crates/fixture/src/plain_block.rs": ("// one\n// two\n// three\n// four\n", "reject", "max 3"),
        "crates/fixture/src/doc_block.rs": ("/// one\n" * 9, "reject", "max 8"),
        "crates/fixture/src/wide.rs": ("// " + "x" * 110 + "\n", "reject", "max 100"),
        "crates/fixture/src/ok_doc.rs": ("/// one\n" * 8, "permit", ""),
        "crates/fixture/src/lifetime_comment.rs": (
            "fn f(x: &'a // don't plans/foo\n    u8) {}\n",
            "reject",
            "planning",
        ),
        "crates/fixture/src/lifetime_ok.rs": (
            "// Short note.\nfn f<'a>(x: &'a str) -> &'a str { x }\n",
            "permit",
            "",
        ),
        "crates/fixture/src/char_quote.rs": (
            "const Q: char = '\"'; // plans/hidden\n// short\n",
            "reject",
            "planning",
        ),
        "crates/fixture/src/chars_allowed.rs": (
            "// Short note.\nconst Q: char = '\"';\nconst S: char = '/';\n"
            "const T: char = '\\'';\n",
            "permit",
            "",
        ),
        "crates/fixture/src/raw_strings.rs": (
            'const A: &str = r#"// plans/hidden\n/* not comment */"#;\n'
            'const B: &[u8] = br##"\\"// plans/hidden"##;\n'
            "// Note.\n",
            "permit",
            "",
        ),
        "crates/fixture/src/nested_block.rs": (
            "/* outer /* inner */ still outer */\n// Short note.\n",
            "permit",
            "",
        ),
        "crates/fixture/allowed.py": (
            '"""Short module doc."""\n\n# One note.\nVALUE = "# plans/hidden"  # short trailing note\n',
            "permit",
            "",
        ),
        "crates/fixture/plan.py": ('"""See plans/foo.md."""\n', "reject", "planning"),
        "crates/fixture/doc_long.py": ('"""\n' + "line\n" * 11 + '"""\n', "reject", "docstring"),
        "crates/fixture/hash_block.py": ("# one\n# two\n# three\n# four\n", "reject", "max 3"),
        "crates/fixture/banner.py": ("# ──── section ────\n", "reject", "banner"),
        "crates/fixture/allowed.js": ('// Short note.\nconst url = "https://example.com//x";\n', "permit", ""),
        "crates/fixture/regex_plan.js": (
            "const re = /[/*]+/;\n// plans/foo.md\n",
            "reject",
            "planning",
        ),
        "crates/fixture/regex_allowed.js": (
            "const re = /https?:\\/\\/[/*]+/;\nconst t = `// plans/hidden`;\n"
            "// Short note.\n",
            "permit",
            "",
        ),
        "crates/fixture/plan.js": ("// plans/foo.md\n", "reject", "planning"),
        "crates/fixture/js_block.js": ("// one\n// two\n// three\n// four\n", "reject", "max 3"),
        "crates/fixture/block.ts": ("// one\n// two\n// three\n// four\n", "reject", "max 3"),
        "scripts/allowed.sh": (
            "#!/usr/bin/env bash\n# One note.\ncat <<'EOF'\n# plans/inside-heredoc\nEOF\n",
            "permit",
            "",
        ),
        "scripts/plan.sh": ("#!/usr/bin/env bash\n# plans/foo.md\n", "reject", "planning"),
        "scripts/trailing_plan.sh": (
            "#!/usr/bin/env bash\necho hi;# plans/000\n",
            "reject",
            "planning",
        ),
        "scripts/trailing_pipe_plan.sh": (
            "#!/usr/bin/env bash\ntrue && echo hi | cat;# plans/000\n",
            "reject",
            "planning",
        ),
        "scripts/quoted_hash.sh": (
            "#!/usr/bin/env bash\necho \"hi;# plans/hidden\"\necho foo#bar\n"
            "echo ${#items[@]}\n",
            "permit",
            "",
        ),
        "scripts/block.sh": ("# one\n# two\n# three\n# four\n", "reject", "max 3"),
    }
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        for relative, (content, _, _) in cases.items():
            target = root / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(content, encoding="utf-8")
        _, violations = scan_root(root)
        by_path: dict[str, list[str]] = {}
        for relative, finding in violations:
            by_path.setdefault(str(relative), []).append(finding.message)
        failures = 0
        for relative, (_, verdict, expected) in cases.items():
            messages = by_path.get(relative, [])
            if verdict == "reject":
                passed = any(expected in message for message in messages)
            else:
                passed = not messages
            if passed:
                print(f"  ok  {verdict:<7} {relative}")
            else:
                print(f"FAIL: {verdict} {relative}: findings={messages!r} expected={expected!r}")
                failures += 1
        if failures:
            print(f"\nComment-style guard self-test FAILED: {failures} of {len(cases)} case(s) wrong.")
            return 1
    print(f"\nOK: comment-style guard self-test passed ({len(cases)} cases).")
    return 0


def main() -> int:
    if len(sys.argv) == 2 and sys.argv[1] == "--self-test":
        return _run_self_test()
    if len(sys.argv) > 1:
        if sys.argv[1].startswith("-"):
            print("usage: check_comment_style.py [--self-test] [PATH ...]", file=sys.stderr)
            return 2
        targets = [Path(arg) if Path(arg).is_absolute() else ROOT / arg for arg in sys.argv[1:]]
        scanned, violations = scan_paths(targets)
        return _report(scanned, violations)
    return check_repository()


if __name__ == "__main__":
    raise SystemExit(main())
