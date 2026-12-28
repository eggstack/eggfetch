#!/usr/bin/env bash
# Reject blanket lint suppressions (`warnings`, `clippy::all|pedantic|nursery|restriction`)
# in `crates/` and `fuzz/`; FFI/Node may allow or expect `clippy::pedantic` only.
# Usage: `bash scripts/check_lint_suppressions.sh [--self-test]`.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

# Directories scanned relative to the scanned root.
SCAN_DIRS=("crates" "fuzz")

# Directories (relative to the scanned root) exempt from the pedantic rule.
PEDANTIC_EXEMPT_DIRS=("crates/eggfetch-ffi" "crates/eggfetch-node")

# Findings are printed as: <relative path>:<line>:<column>: <kind> <lint>

# Collect the Rust files to scan, relative to the given root.
RUST_FILES=()

collect_rust_files() {
    local root="$1"
    local rel dir file
    RUST_FILES=()
    for rel in "${SCAN_DIRS[@]}"; do
        dir="$root/$rel"
        [[ -d "$dir" ]] || continue
        while IFS= read -r file; do
            [[ -n "$file" ]] && RUST_FILES+=("$file")
        done < <(find "$dir" -type f -name '*.rs' | LC_ALL=C sort)
    done
}

# Scan a root and print one line per forbidden suppression.
scan_root() {
    local root="$1"
    collect_rust_files "$root"
    if [[ ${#RUST_FILES[@]} -eq 0 ]]; then
        return 0
    fi
    PYTHONPATH="$SCRIPT_DIR${PYTHONPATH:+:$PYTHONPATH}" \
        "${PYTHON:-python3}" - "$root" "$(IFS=,; echo "${PEDANTIC_EXEMPT_DIRS[*]}")" \
        "${RUST_FILES[@]}" <<'PY_SCANNER'
import os
import sys

from rust_lex import iter_attributes

BLANKET = {
    "warnings",
    "clippy::all",
    "clippy::pedantic",
    "clippy::nursery",
    "clippy::restriction",
}

root = sys.argv[1]
exempt = [item for item in sys.argv[2].split(",") if item]


def relative_path(path):
    return os.path.relpath(path, root).replace(os.sep, "/")


def is_exempt(rel, kind, lint):
    if lint != "clippy::pedantic" or kind not in ("allow", "expect"):
        return False
    return any(rel.startswith(directory + "/") for directory in exempt)


def split_top(tokens):
    groups = []
    current = []
    depth = 0
    for token in tokens:
        punct = token.text if token.kind == "punct" else ""
        if punct in ("(", "[", "{"):
            depth += 1
        elif punct in (")", "]", "}"):
            depth -= 1
        if punct == "," and depth == 0:
            groups.append(current)
            current = []
            continue
        current.append(token)
    if current:
        groups.append(current)
    return groups


def group_after_paren(tokens, index):
    if index >= len(tokens):
        return None
    if tokens[index].kind != "punct" or tokens[index].text != "(":
        return None
    depth = 0
    body = []
    for position in range(index, len(tokens)):
        token = tokens[position]
        if token.kind == "punct":
            if token.text == "(":
                depth += 1
                if depth == 1:
                    continue
            elif token.text == ")":
                depth -= 1
                if depth == 0:
                    return body
        body.append(token)
    return None


def lint_names(tokens):
    names = []
    for group in split_top(tokens):
        if not group:
            continue
        if any(token.kind == "punct" and token.text == "=" for token in group):
            continue
        valid = all(
            token.kind == "ident" or (token.kind == "punct" and token.text == ":")
            for token in group
        )
        if valid:
            name = "".join(token.text for token in group)
            if name:
                names.append(name)
    return names


def scan_attribute(tokens):
    if not tokens or tokens[0].kind != "ident":
        return None
    name = tokens[0].text
    if name == "cfg_attr":
        inner = group_after_paren(tokens, 1)
        if inner is None:
            return None
        groups = split_top(inner)
        if len(groups) < 2:
            return None
        for spec in groups[1:]:
            result = scan_attribute(spec)
            if result is not None:
                return result
        return None
    if name not in ("allow", "deny", "expect"):
        return None
    inner = group_after_paren(tokens, 1)
    if inner is None:
        return None
    for lint in lint_names(inner):
        if lint in BLANKET:
            return name, lint
    return None


for path in sys.argv[3:]:
    try:
        with open(path, encoding="utf-8") as handle:
            text = handle.read()
    except OSError as error:
        print(f"ERROR: cannot read {path}: {error}", file=sys.stderr)
        sys.exit(1)
    rel = relative_path(path)
    for attribute in iter_attributes(text):
        result = scan_attribute(list(attribute.tokens))
        if result is None:
            continue
        kind, lint = result
        if is_exempt(rel, kind, lint):
            continue
        line = text.count("\n", 0, attribute.start) + 1
        last_newline = text.rfind("\n", 0, attribute.start)
        column = attribute.start - last_newline
        print(f"{rel}:{line}:{column}: {kind} {lint}")
PY_SCANNER
}

explain_finding() {
    local line="$1"
    local kind lint
    kind="$(printf '%s' "$line" | awk '{print $2}')"
    lint="$(printf '%s' "$line" | awk '{print $3}')"
    if [[ "$lint" == "clippy::pedantic" ]]; then
        echo "  ${line} — blanket pedantic suppression; name the specific lints instead."
    elif [[ "$lint" == "clippy::all" || "$lint" == "clippy::nursery" || "$lint" == "clippy::restriction" ]]; then
        echo "  ${line} — blanket ${lint} group; name the specific lints instead."
    elif [[ "$lint" == "warnings" ]]; then
        echo "  ${line} — blanket warnings suppression; name the specific lints instead."
    elif [[ "$kind" == "deny" ]]; then
        echo "  ${line} — blanket deny form; use workspace lints plus specific per-item attributes."
    else
        echo "  ${line} — blanket ${lint} suppression; name the specific lints instead."
    fi
}

scan_repository() {
    echo "Checking for forbidden broad lint suppressions in crates/ and fuzz/..."
    local findings
    if ! findings="$(scan_root "$REPO_ROOT")"; then
        echo "ERROR: the lint-suppression scan could not complete." >&2
        return 1
    fi
    if [[ -z "$findings" ]]; then
        echo "OK: No forbidden broad lint suppressions found."
        return 0
    fi
    echo "ERROR: Found forbidden broad lint suppressions:"
    local line
    while IFS= read -r line; do
        [[ -n "$line" ]] || continue
        explain_finding "$line"
    done <<< "$findings"
    echo ""
    echo "To fix: replace broad suppressions with the smallest applicable lint exemption."
    echo "See CONTRIBUTING.md for the lint policy."
    return 1
}

# Assert the guard's verdict for every supported attribute form. The fixtures
# live in a temporary directory; the working tree is never modified.
run_self_test() (
    set -uo pipefail

    tmp="$(mktemp -d)"
    trap 'rm -rf "$tmp"' EXIT

    # path|fixture|verdict  (verdict: reject | permit)
    cases=(
        'crates/eggfetch-core/src/allow_pedantic.rs|#[allow(clippy::pedantic)]|reject'
        'crates/eggfetch-core/src/allow_pedantic_reason.rs|#[allow(clippy::pedantic, reason = "x")]|reject'
        'crates/eggfetch-core/src/allow_warnings_reason.rs|#[allow(warnings, reason = "x")]|reject'
        'crates/eggfetch-core/src/allow_all_and_pedantic.rs|#[allow(clippy::all, clippy::pedantic)]|reject'
        'crates/eggfetch-core/src/expect_pedantic.rs|#[expect(clippy::pedantic)]|reject'
        'crates/eggfetch-core/src/allow_pedantic_reason_nursery.rs|#[allow(clippy::pedantic, reason = "x", clippy::nursery)]|reject'
        'crates/eggfetch-core/src/allow_nursery.rs|#[allow(clippy::nursery)]|reject'
        'crates/eggfetch-core/src/allow_restriction.rs|#[allow(clippy::restriction)]|reject'
        'crates/eggfetch-core/src/expect_warnings.rs|#[expect(warnings)]|reject'
        'crates/eggfetch-core/src/expect_all.rs|#[expect(clippy::all)]|reject'
        'crates/eggfetch-core/src/expect_nursery.rs|#[expect(clippy::nursery)]|reject'
        'crates/eggfetch-core/src/expect_restriction.rs|#[expect(clippy::restriction)]|reject'
        'crates/eggfetch-core/src/deny_pedantic.rs|#[deny(clippy::pedantic)]|reject'
        'crates/eggfetch-core/src/deny_warnings.rs|#[deny(warnings)]|reject'
        'crates/eggfetch-core/src/deny_all.rs|#[deny(clippy::all)]|reject'
        'crates/eggfetch-core/src/deny_nursery.rs|#[deny(clippy::nursery)]|reject'
        'crates/eggfetch-core/src/deny_restriction.rs|#[deny(clippy::restriction)]|reject'
        'crates/eggfetch-core/src/inner_allow_pedantic.rs|#![allow(clippy::pedantic)]|reject'
        'crates/eggfetch-core/src/inner_expect_nursery.rs|#![expect(clippy::nursery)]|reject'
        'crates/eggfetch-core/src/allow_pedantic_multi.rs|#[allow(clippy::pedantic, reason = "x", clippy::nursery)]|reject'
        'crates/eggfetch-core/src/cfg_attr_pedantic.rs|#[cfg_attr(feature = "x", allow(clippy::pedantic))]|reject'
        'crates/eggfetch-core/src/multiline_pedantic.rs|#[allow(
    clippy::pedantic
)]|reject'
        'fuzz/fuzz_targets/allow_pedantic.rs|#[allow(clippy::pedantic)]|reject'
        'crates/eggfetch-core/src/allow_raw_warnings.rs|#[allow(r#warnings)]|reject'
        'crates/eggfetch-core/src/raw_allow_warnings.rs|#[r#allow(warnings)]|reject'
        'crates/eggfetch-core/src/allow_raw_combined.rs|#[allow(clippy::cast_precision_loss, r#warnings)]|reject'
        'crates/eggfetch-core/src/raw_allow_combined.rs|#[r#allow(clippy::cast_precision_loss, r#warnings)]|reject'
        'crates/eggfetch-core/src/allow_raw_specific.rs|#[allow(r#unused_mut)]|permit'
        'crates/eggfetch-core/src/raw_allow_specific.rs|#[r#allow(clippy::cast_precision_loss)]|permit'
        'crates/eggfetch-core/src/allow_specific.rs|#[allow(clippy::cast_precision_loss)]|permit'
        'crates/eggfetch-core/src/allow_unused_mut.rs|#[allow(unused_mut)]|permit'
        'crates/eggfetch-core/src/allow_dead_code_reason.rs|#[allow(dead_code, reason = "test helper")]|permit'
        'crates/eggfetch-core/src/allow_allow_attributes.rs|#[allow(clippy::allow_attributes)]|permit'
        'crates/eggfetch-core/src/expect_specific.rs|#[expect(clippy::cast_precision_loss)]|permit'
        'crates/eggfetch-core/src/expect_unused_mut.rs|#[expect(unused_mut)]|permit'
        'crates/eggfetch-core/src/deny_specific.rs|#[deny(clippy::cast_precision_loss)]|permit'
        'crates/eggfetch-ffi/src/allow_pedantic.rs|#[allow(clippy::pedantic)]|permit'
        'crates/eggfetch-node/src/allow_pedantic.rs|#[allow(clippy::pedantic)]|permit'
        'crates/eggfetch-ffi/src/expect_pedantic.rs|#[expect(clippy::pedantic)]|permit'
        'crates/eggfetch-core/src/comment_line.rs|// #[allow(clippy::pedantic)]|permit'
        'crates/eggfetch-core/src/comment_block.rs|/* #[allow(warnings)] */|permit'
        'crates/eggfetch-core/src/comment_nested.rs|/* outer /* #[allow(clippy::pedantic)] */ still */|permit'
        'crates/eggfetch-core/src/string_attr.rs|const S: &str = "#[allow(warnings)]";|permit'
        'crates/eggfetch-core/src/raw_string_attr.rs|const R: &str = r#"quote " #[allow(clippy::pedantic)] "#;|permit'
        'crates/eggfetch-core/src/byte_raw_attr.rs|const B: &[u8] = br##"#[allow(warnings)]"##;|permit'
        'crates/eggfetch-core/src/raw_string_real_attr.rs|const R: &str = r#"quote " "#; #[allow(warnings)]|reject'
        "crates/eggfetch-core/src/char_quote_real_attr.rs|let q = '\"'; // no attr\n#[allow(clippy::pedantic)]|reject"
        "crates/eggfetch-core/src/lifetime_comment_attr.rs|fn f<'a>(x: &'a str) {} // #[expect(warnings)]|permit"
        "crates/eggfetch-core/src/lifetime_real_attr.rs|fn f<'a>(x: &'a str) {} // #[allow(warnings)]\n#[allow(clippy::pedantic)]|reject"
    )

    for entry in "${cases[@]}"; do
        path="${entry%%|*}"
        rest="${entry#*|}"
        attribute="${rest%%|*}"
        verdict="${rest##*|}"
        mkdir -p "$tmp/$(dirname "$path")"
        printf '%b\nfn fixture() {}\n' "$attribute" >"$tmp/$path"
    done

    findings="$(scan_root "$tmp")"

    failures=0
    checked=0
    for entry in "${cases[@]}"; do
        path="${entry%%|*}"
        rest="${entry#*|}"
        attribute="${rest%%|*}"
        verdict="${rest##*|}"
        checked=$((checked + 1))
        if printf '%s\n' "$findings" | grep -q "^${path}:"; then
            found="rejected"
        else
            found="permitted"
        fi
        if [[ "$verdict" == "reject" && "$found" != "rejected" ]]; then
            echo "FAIL: expected a rejection for ${path} (${attribute}) but it was permitted"
            failures=$((failures + 1))
        elif [[ "$verdict" == "permit" && "$found" != "permitted" ]]; then
            echo "FAIL: expected ${path} (${attribute}) to be permitted but it was rejected"
            failures=$((failures + 1))
        else
            printf '  ok  %-9s %s\n' "$verdict" "${path}"
        fi
    done

    if [[ "$failures" -ne 0 ]]; then
        echo ""
        echo "Lint-suppression guard self-test FAILED: ${failures} of ${checked} case(s) wrong."
        exit 1
    fi

    echo ""
    echo "OK: lint-suppression guard self-test passed (${checked} cases)."
)

main() {
    case "${1:-}" in
        --self-test)
            run_self_test
            ;;
        "")
            scan_repository
            ;;
        *)
            echo "usage: $0 [--self-test]" >&2
            exit 2
            ;;
    esac
}

main "$@"
