#!/usr/bin/env python3
"""Lightweight Rust tokenization shared by repository comment and lint scanners."""

from __future__ import annotations

import sys
from dataclasses import dataclass
from typing import Iterator


@dataclass(frozen=True)
class RustToken:
    kind: str
    start: int
    end: int
    text: str


@dataclass(frozen=True)
class RustAttribute:
    start: int
    end: int
    inner: bool
    tokens: tuple[RustToken, ...]


def _is_ident_start(ch: str) -> bool:
    return ch == "_" or ch.isalpha()


def _is_ident_continue(ch: str) -> bool:
    return ch == "_" or ch.isalnum()


def _raw_string_end(text: str, quote_pos: int, hashes: int) -> int:
    close = '"' + "#" * hashes
    found = text.find(close, quote_pos + 1)
    return len(text) if found == -1 else found + len(close)


def _string_end(text: str, quote_pos: int) -> int:
    i = quote_pos + 1
    size = len(text)
    while i < size:
        ch = text[i]
        if ch == "\\":
            i += 2
            continue
        if ch == '"':
            return i + 1
        i += 1
    return size


def _char_end(text: str, quote_pos: int) -> int:
    i = quote_pos + 1
    size = len(text)
    while i < size:
        ch = text[i]
        if ch == "\\":
            i += 2
            continue
        if ch == "'":
            return i + 1
        if ch == "\n":
            return i
        i += 1
    return size


def _prefixed_literal(text: str, start: int) -> tuple[int, str] | None:
    size = len(text)

    def raw_after(pos: int) -> tuple[int, str] | None:
        hashes = 0
        while pos + hashes < size and text[pos + hashes] == "#":
            hashes += 1
        quote_pos = pos + hashes
        if quote_pos < size and text[quote_pos] == '"':
            return _raw_string_end(text, quote_pos, hashes), "string"
        return None

    ch = text[start]
    if ch == "r":
        return raw_after(start + 1)
    pos = start + 1
    if ch in ("b", "c") and pos < size:
        if text[pos] == '"':
            return _string_end(text, pos), "string"
        if ch == "b" and text[pos] == "'":
            return _char_end(text, pos), "char"
        if text[pos] == "r":
            return raw_after(pos + 1)
    return None


def iter_tokens(text: str) -> Iterator[RustToken]:
    """Yield Rust tokens while treating strings, chars, and comments atomically."""
    i = 0
    size = len(text)
    while i < size:
        ch = text[i]
        if ch.isspace():
            i += 1
            continue
        if text.startswith("//", i):
            end = text.find("\n", i)
            if end == -1:
                end = size
            yield RustToken("comment", i, end, text[i:end])
            i = end
            continue
        if text.startswith("/*", i):
            j = i + 2
            depth = 1
            while j < size and depth:
                if text.startswith("/*", j):
                    depth += 1
                    j += 2
                elif text.startswith("*/", j):
                    depth -= 1
                    j += 2
                else:
                    j += 1
            yield RustToken("comment", i, j, text[i:j])
            i = j
            continue
        if _is_ident_start(ch):
            literal = _prefixed_literal(text, i)
            if literal is not None:
                end, kind = literal
                yield RustToken(kind, i, end, text[i:end])
                i = end
                continue
            if ch == "r" and i + 2 < size and text[i + 1] == "#" and _is_ident_start(text[i + 2]):
                j = i + 3
                while j < size and _is_ident_continue(text[j]):
                    j += 1
                yield RustToken("ident", i, j, text[i + 2 : j])
                i = j
                continue
            j = i + 1
            while j < size and _is_ident_continue(text[j]):
                j += 1
            yield RustToken("ident", i, j, text[i:j])
            i = j
            continue
        if ch == '"':
            end = _string_end(text, i)
            yield RustToken("string", i, end, text[i:end])
            i = end
            continue
        if ch == "'":
            if i + 1 < size and text[i + 1] == "\\":
                end = _char_end(text, i)
                yield RustToken("char", i, end, text[i:end])
                i = end
                continue
            if (
                i + 2 < size
                and text[i + 2] == "'"
                and text[i + 1] not in ("\n", "'")
            ):
                end = i + 3
                yield RustToken("char", i, end, text[i:end])
                i = end
                continue
            j = i + 1
            while j < size and _is_ident_continue(text[j]):
                j += 1
            yield RustToken("lifetime", i, j, text[i:j])
            i = j
            continue
        yield RustToken("punct", i, i + 1, ch)
        i += 1


def iter_comments(text: str) -> Iterator[RustToken]:
    """Yield only Rust comment tokens."""
    for token in iter_tokens(text):
        if token.kind == "comment":
            yield token


def iter_attributes(text: str) -> Iterator[RustAttribute]:
    """Yield balanced outer and inner Rust attributes with comments removed."""
    tokens = list(iter_tokens(text))
    total = len(tokens)
    i = 0
    while i < total:
        token = tokens[i]
        if token.kind != "punct" or token.text != "#":
            i += 1
            continue
        start = token.start
        j = i + 1
        inner = False
        if j < total and tokens[j].kind == "punct" and tokens[j].text == "!":
            inner = True
            j += 1
        if j >= total or tokens[j].kind != "punct" or tokens[j].text != "[":
            i += 1
            continue
        depth = 0
        body: list[RustToken] = []
        k = j
        while k < total:
            current = tokens[k]
            if current.kind == "punct":
                if current.text == "[":
                    depth += 1
                    if depth > 1:
                        body.append(current)
                elif current.text == "]":
                    depth -= 1
                    if depth == 0:
                        break
                    body.append(current)
                else:
                    body.append(current)
            elif current.kind != "comment":
                body.append(current)
            k += 1
        if depth != 0:
            i += 1
            continue
        yield RustAttribute(start, tokens[k].end, inner, tuple(body))
        i = k + 1


def self_test() -> int:
    """Check lexer edge cases used by the comment and lint scanners."""
    failures: list[str] = []

    def expect(condition: bool, message: str) -> None:
        if not condition:
            failures.append(message)

    def comments(source: str) -> list[str]:
        return [token.text for token in iter_comments(source)]

    def attributes(source: str) -> list[str]:
        return [
            "".join(token.text for token in attribute.tokens)
            for attribute in iter_attributes(source)
        ]

    source = "fn f<'a>(x: &'a u8) {} // don't plans/foo\n"
    expect(comments(source) == ["// don't plans/foo"], "lifetime before comment failed")

    source = (
        "fn f<'a>(x: &'a str) {} // #[allow(warnings)]\n"
        "#[allow(clippy::pedantic)]"
    )
    expect(comments(source) == ["// #[allow(warnings)]"], "lifetime comment failed")
    expect(attributes(source) == ["allow(clippy::pedantic)"], "attribute after comment failed")

    source = "// #[allow(clippy::pedantic)]\n#[allow(warnings)]"
    expect(comments(source) == ["// #[allow(clippy::pedantic)]"], "line comment failed")
    expect(attributes(source) == ["allow(warnings)"], "line comment hid attribute")

    source = "/* outer /* #[allow(warnings)] */ still */ #[deny(clippy::all)]"
    expect(
        comments(source) == ["/* outer /* #[allow(warnings)] */ still */"],
        "nested block comment failed",
    )
    expect(attributes(source) == ["deny(clippy::all)"], "nested block comment hid attribute")

    source = "const A: char = '\"'; const C: char = '\\'';\n#[allow(warnings)]"
    expect(comments(source) == [], "char literal produced a comment")
    expect(attributes(source) == ["allow(warnings)"], "char quote hid following attribute")

    source = "const B: char = '/'; // tail\n"
    expect(comments(source) == ["// tail"], "slash char literal failed")

    source = (
        'const A: &str = "a\\"//b"; '
        'const B: &str = r#"// x /* y */ #[allow(warnings)]"#; '
        'const C: &[u8] = br##"#[allow(warnings)]"##; '
        'const D: &str = cr#"// hidden"#;'
    )
    expect(comments(source) == [], "string literal produced a comment")
    expect(attributes(source) == [], "string literal produced an attribute")

    source = 'fn f(r#type: u8) {} #[doc = "]"] #[allow(warnings)]'
    expect(
        attributes(source) == ['doc="]"', "allow(warnings)"],
        "string bracket broke attribute balancing",
    )

    source = '#[cfg_attr(feature = "x", allow(clippy::pedantic))]'
    expect(len(attributes(source)) == 1, "cfg_attr attribute not balanced")

    source = "fn f(r#type: u8) {}"
    raw_start = source.index("r#type")
    raw_tokens = [
        token
        for token in iter_tokens(source)
        if token.start == raw_start
    ]
    expect(
        len(raw_tokens) == 1
        and raw_tokens[0].kind == "ident"
        and raw_tokens[0].text == "type"
        and raw_tokens[0].end == raw_start + len("r#type"),
        "raw identifier not tokenized as a single normalized ident",
    )
    expect(
        attributes("#[r#allow(r#warnings)]") == ["allow(warnings)"],
        "raw attribute name or lint not normalized",
    )
    expect(
        attributes("#[allow(r#warnings, clippy::pedantic)]") == ["allow(warnings,clippy::pedantic)"],
        "raw lint in combined list not normalized",
    )
    expect(
        attributes("#[r#expect(r#warnings, clippy::all)]") == ["expect(warnings,clippy::all)"],
        "raw expect form not normalized",
    )

    expect(comments("/* unterminated") == ["/* unterminated"], "unterminated block comment failed")

    if failures:
        for failure in failures:
            print(f"FAIL: {failure}", file=sys.stderr)
        return 1
    print("Rust lexer self-test passed")
    return 0


if __name__ == "__main__":
    if len(sys.argv) == 2 and sys.argv[1] == "--self-test":
        raise SystemExit(self_test())
    print("usage: rust_lex.py --self-test", file=sys.stderr)
    raise SystemExit(2)
