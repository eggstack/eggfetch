#!/usr/bin/env python3
"""Guard: ensure no CI workflow attempts to publish this artifact.

Scans .github/workflows for twine upload or pypa/gh-action-pypi-publish that
references the httpx controlled replacement. Exits nonzero if found.
"""

from __future__ import annotations

import glob
import os
import re
import sys
import tempfile

REPO_ROOT = os.path.abspath(
    os.path.join(os.path.dirname(__file__), "..", "..")
)
WORKFLOW_DIR = os.path.join(REPO_ROOT, ".github", "workflows")

PUBLISH_PATTERNS = [
    re.compile(r"twine\s+upload"),
    re.compile(r"pypa/gh-action-pypi-publish"),
]

CONTROLLED_REPLACEMENT_PATTERNS = [
    re.compile(r"httpx-controlled-replacement"),
    re.compile(r"httpx-0\.28\.1"),
]


def scan_workflows(directory: str) -> list[str]:
    """Return repository-relative paths of workflows that publish the artifact."""
    if not os.path.isdir(directory):
        return []
    paths: set[str] = set()
    for pattern in ("*.yml", "*.yaml"):
        paths.update(glob.glob(os.path.join(directory, pattern)))
    findings: list[str] = []
    for path in sorted(paths):
        with open(path, encoding="utf-8") as handle:
            content = handle.read()
        has_publish = any(p.search(content) for p in PUBLISH_PATTERNS)
        has_controlled = any(p.search(content) for p in CONTROLLED_REPLACEMENT_PATTERNS)
        if has_publish and has_controlled:
            findings.append(os.path.relpath(path, REPO_ROOT))
    return findings


def self_test() -> int:
    failures: list[str] = []
    with tempfile.TemporaryDirectory(prefix="eggfetch-publish-guard-") as tmp:
        paths = {
            "publish.yml": "twine upload dist/httpx-0.28.1-py3-none-any.whl\n",
            "publish.yaml": "run: pypa/gh-action-pypi-publish\n# httpx-controlled-replacement\n",
            "build.yaml": "run: python build.py httpx-controlled-replacement\n",
            "release.yml": "run: twine upload other.whl\n",
        }
        for name, content in paths.items():
            with open(os.path.join(tmp, name), "w", encoding="utf-8") as handle:
                handle.write(content)
        findings = {os.path.basename(item) for item in scan_workflows(tmp)}
        expected = {"publish.yml", "publish.yaml"}
        if findings != expected:
            failures.append(f"workflow findings {sorted(findings)} != {sorted(expected)}")
        if scan_workflows(os.path.join(tmp, "missing")):
            failures.append("missing workflow directory should produce no findings")
    if failures:
        for failure in failures:
            print(f"FAIL: {failure}", file=sys.stderr)
        return 1
    print("Controlled replacement publish-guard self-test passed")
    return 0


def main() -> int:
    if len(sys.argv) == 2 and sys.argv[1] == "--self-test":
        return self_test()
    if len(sys.argv) > 1:
        print("usage: check_no_publish.py [--self-test]", file=sys.stderr)
        return 2
    if not os.path.isdir(WORKFLOW_DIR):
        print(f"INFO: no workflow directory at {WORKFLOW_DIR}, skipping")
        return 0

    findings = scan_workflows(WORKFLOW_DIR)
    if findings:
        for finding in findings:
            print(f"FAIL: publish action found in {finding}", file=sys.stderr)
        return 1

    print("PASS: no publish attempts targeting the httpx controlled replacement")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
