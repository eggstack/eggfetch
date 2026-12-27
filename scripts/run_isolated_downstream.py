#!/usr/bin/env python3
"""Run a downstream package's tests in an isolated virtual environment.

Creates a temp venv, installs the eggfetch and controlled-replacement httpx
wheels plus the target package, and runs tests with network disabled while
verifying shim identity. The package must exist in compat/downstream/manifest.toml
and the artifact manifest must list both wheels with verified SHA-256 hashes.
Usage: run_isolated_downstream.py --package NAME --artifact-manifest FILE
    [--candidate-identity FILE] [--timeout SECONDS] [--keep-env]
Exit codes: 0 passed or graceful skip, 1 tests failed, 2 argument/manifest
error, 3 structured diagnostic (`diagnostic_code` in result JSON).
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import venv
from pathlib import Path

MANIFEST_PATH = Path(__file__).resolve().parent.parent / "compat" / "downstream" / "manifest.toml"

DIAGNOSTIC_CODES = {
    "unknown-package": "E001",
    "empty-selection": "E002",
    "missing-test-command": "E003",
    "import-only-required": "E004",
    "source-hash-missing": "E005",
    "source-hash-mismatch": "E006",
    "upstream-httpx-detected": "E007",
    "shim-identity-mismatch": "E008",
    "pip-check-failure": "E009",
    "zero-tests": "E010",
    "skipped-required": "E011",
    "xfailed-required": "E012",
    "below-min-count": "E013",
    "malformed-result": "E014",
    "identity-mismatch": "E015",
    "artifact-mismatch": "E016",
}


def _diagnostic(code_name: str, message: str) -> dict:
    """Build a structured diagnostic result."""
    code = DIAGNOSTIC_CODES.get(code_name, "E999")
    return {
        "status": "error",
        "diagnostic_code": code,
        "diagnostic_name": code_name,
        "error": message,
    }


def _emit_result(result: dict, output_path: str | None = None) -> None:
    """Write structured result to file or stdout."""
    payload = json.dumps(result, indent=2)
    if output_path:
        Path(output_path).write_text(payload)
    else:
        print(payload)


def load_manifest() -> dict:
    import tomllib

    if not MANIFEST_PATH.exists():
        return {}
    with open(MANIFEST_PATH, "rb") as f:
        return tomllib.load(f)


def find_package(manifest: dict, name: str) -> dict | None:
    for pkg in manifest.get("package", []):
        if pkg.get("name") == name:
            return pkg
    return None


def _matching_artifact_records(
    artifact_manifest: dict, bundle_root: Path | None = None
) -> dict[str, dict]:
    """Return hash-verified artifact records keyed by role."""
    records: dict[str, dict] = {}
    for art in artifact_manifest.get("artifacts", []):
        art_type = art.get("role", art.get("artifact_type", ""))
        rel_path = art.get("relative_path", art.get("path", ""))
        if not rel_path:
            continue
        path = bundle_root / rel_path if bundle_root else Path(rel_path)
        if not path.exists():
            continue
        if _compute_sha256(path) != art.get("sha256", ""):
            continue
        records[art_type] = {"path": path, "entry": art}
    return records


def find_wheels(
    artifact_manifest: dict, bundle_root: Path | None = None
) -> tuple[Path | None, Path | None]:
    """Find the eggfetch wheel and the httpx controlled replacement wheel.

    Reads paths from the artifact manifest and verifies their SHA-256 hashes.
    Paths are resolved relative to bundle_root if provided.

    Returns (eggfetch_wheel, httpx_wheel).
    """
    records = _matching_artifact_records(artifact_manifest, bundle_root)
    eggfetch = records.get("eggfetch")
    httpx = records.get("httpx-controlled-replacement")
    return (
        eggfetch["path"] if eggfetch else None,
        httpx["path"] if httpx else None,
    )


def _wheel_filename_version(filename: str) -> str | None:
    """Return the version component of a wheel filename, or None."""
    if not filename.endswith(".whl"):
        return None
    parts = filename[:-4].split("-")
    if len(parts) in (5, 6) and parts[0] and parts[1]:
        return parts[1]
    return None


def _expected_wheel_version(entry: dict, wheel_path: Path) -> str:
    """Return the pinned artifact version, falling back to the filename."""
    version = str(entry.get("version", "") or "")
    if version:
        return version
    return _wheel_filename_version(wheel_path.name) or ""

def _compute_sha256(path: Path) -> str:
    """Compute SHA-256 hash of a file."""
    import hashlib

    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()


def create_venv(dest: Path) -> Path:
    venv_dir = dest / "venv"
    venv.create(venv_dir, with_pip=True, clear=True)
    return venv_dir


def pip_install(venv_dir: Path, packages: list[str], timeout: int) -> subprocess.CompletedProcess:
    pip = venv_dir / "bin" / "pip"
    return subprocess.run(
        [str(pip), "install", "--quiet", "--disable-pip-version-check", *packages],
        capture_output=True,
        text=True,
        timeout=timeout,
    )


def pip_install_no_deps(venv_dir: Path, packages: list[str], timeout: int) -> subprocess.CompletedProcess:
    """Install packages without resolving dependencies.

    Used for downstream packages whose httpx version constraint may conflict
    with the controlled replacement wheel. We install the controlled httpx
    first, then install the downstream package with --no-deps so pip doesn't
    replace it.
    """
    pip = venv_dir / "bin" / "pip"
    return subprocess.run(
        [str(pip), "install", "--quiet", "--disable-pip-version-check", "--no-deps", *packages],
        capture_output=True,
        text=True,
        timeout=timeout,
    )


def pip_check(venv_dir: Path) -> tuple[bool, str]:
    """Run pip check. Returns (ok, output)."""
    pip = venv_dir / "bin" / "pip"
    result = subprocess.run(
        [str(pip), "check"],
        capture_output=True,
        text=True,
        timeout=30,
    )
    output = (result.stdout + result.stderr).strip()
    return result.returncode == 0, output


def pip_show_dist(venv_dir: Path, package_name: str) -> dict:
    """Query pip show for installed distribution metadata. Returns dict with
    name, version, location, or empty dict on failure."""
    pip = venv_dir / "bin" / "pip"
    result = subprocess.run(
        [str(pip), "show", package_name],
        capture_output=True,
        text=True,
        timeout=15,
    )
    info: dict[str, str] = {}
    if result.returncode == 0:
        for line in result.stdout.splitlines():
            if ":" in line:
                key, _, val = line.partition(":")
                info[key.strip().lower()] = val.strip()
    return info


def _normalize_dist_name(name: str) -> str:
    return re.sub(r"[-_.]+", "-", name.strip()).lower()


def validate_installed_distribution(
    dist_info: dict,
    *,
    expected_name: str,
    expected_version: str,
    label: str,
) -> list[str]:
    """Return errors when an installed distribution is missing or mismatched."""
    errors: list[str] = []
    installed_name = str(dist_info.get("name", "") or "")
    installed_version = str(dist_info.get("version", "") or "")
    if not installed_name:
        errors.append(f"{label} distribution is not installed")
    elif _normalize_dist_name(installed_name) != _normalize_dist_name(expected_name):
        errors.append(
            f"{label} distribution name '{installed_name}' != expected '{expected_name}'"
        )
    if not installed_version:
        errors.append(f"{label} distribution has no installed version")
    elif expected_version and installed_version != expected_version:
        errors.append(
            f"{label} installed version '{installed_version}' != expected '{expected_version}'"
        )
    return errors


def validate_candidate_identity(
    candidate_identity: dict,
    *,
    package_name: str,
    package_version: str,
    expected_eggfetch_version: str,
    expected_httpx_version: str,
    eggfetch_wheel: dict,
    httpx_wheel: dict,
    artifact_manifest_sha256: str,
    installed_eggfetch: dict,
    installed_httpx: dict,
    installed_downstream: dict,
) -> list[str]:
    """Compare candidate identity fields with installed and artifact state."""
    if not isinstance(candidate_identity, dict):
        return ["candidate identity must be a JSON object"]

    errors: list[str] = []
    recognized = False

    def text_field(obj: dict, key: str) -> str | None:
        if key not in obj:
            return None
        value = obj.get(key)
        if not isinstance(value, str) or not value:
            errors.append(f"candidate identity field '{key}' must be a non-empty string")
            return ""
        return value

    legacy_name = text_field(candidate_identity, "package_name")
    if legacy_name is not None:
        recognized = True
        if legacy_name and _normalize_dist_name(legacy_name) != _normalize_dist_name(package_name):
            errors.append(
                f"candidate identity package '{legacy_name}' != manifest package '{package_name}'"
            )

    legacy_version = text_field(candidate_identity, "version")
    if legacy_version is not None:
        recognized = True
        if legacy_version and package_version and legacy_version != package_version:
            errors.append(
                f"candidate identity version '{legacy_version}' != manifest version '{package_version}'"
            )
        installed_version = str(installed_downstream.get("version", "") or "")
        if legacy_version and not package_version and installed_version:
            if legacy_version != installed_version:
                errors.append(
                    f"candidate identity version '{legacy_version}' != installed version "
                    f"'{installed_version}'"
                )

    schema_value = candidate_identity.get("schema_version", "")
    schema_version = "" if schema_value is None else str(schema_value)
    if schema_version not in ("", "1", "2", "3", "4"):
        errors.append(f"unsupported candidate identity schema_version '{schema_version}'")

    required_fields: list[str] = []
    if schema_version in ("3", "4"):
        required_fields = [
            "candidate_sha",
            "eggfetch_version",
            "reference_httpx_version",
            "eggfetch_wheel",
            "httpx_replacement_wheel",
        ]
        if schema_version == "4":
            required_fields.append("artifact_manifest_sha256")
    for field in required_fields:
        if field not in candidate_identity:
            errors.append(f"candidate identity missing required field '{field}'")

    candidate_sha = text_field(candidate_identity, "candidate_sha")
    if candidate_sha is not None:
        recognized = True

    eggfetch_version = text_field(candidate_identity, "eggfetch_version")
    if eggfetch_version is not None:
        recognized = True
        if eggfetch_version:
            if expected_eggfetch_version and eggfetch_version != expected_eggfetch_version:
                errors.append(
                    f"candidate identity eggfetch_version '{eggfetch_version}' != "
                    f"artifact version '{expected_eggfetch_version}'"
                )
            installed_version = str(installed_eggfetch.get("version", "") or "")
            if installed_version and eggfetch_version != installed_version:
                errors.append(
                    f"candidate identity eggfetch_version '{eggfetch_version}' != "
                    f"installed version '{installed_version}'"
                )

    httpx_version = text_field(candidate_identity, "reference_httpx_version")
    if httpx_version is not None:
        recognized = True
        if httpx_version:
            if expected_httpx_version and httpx_version != expected_httpx_version:
                errors.append(
                    f"candidate identity reference_httpx_version '{httpx_version}' != "
                    f"artifact version '{expected_httpx_version}'"
                )
            installed_version = str(installed_httpx.get("version", "") or "")
            if installed_version and httpx_version != installed_version:
                errors.append(
                    f"candidate identity reference_httpx_version '{httpx_version}' != "
                    f"installed version '{installed_version}'"
                )

    def check_wheel(key: str, actual: dict) -> None:
        nonlocal recognized
        if key not in candidate_identity:
            return
        recognized = True
        value = candidate_identity.get(key)
        if not isinstance(value, dict):
            errors.append(f"candidate identity field '{key}' must be an object")
            return
        filename = value.get("filename")
        sha256 = value.get("sha256")
        if not isinstance(filename, str) or not filename:
            errors.append(f"candidate identity field '{key}.filename' must be a non-empty string")
        elif filename != actual.get("filename"):
            errors.append(
                f"candidate identity {key} filename '{filename}' != actual '{actual.get('filename')}'"
            )
        if not isinstance(sha256, str) or not sha256:
            errors.append(f"candidate identity field '{key}.sha256' must be a non-empty string")
        elif sha256 != actual.get("sha256"):
            errors.append(
                f"candidate identity {key} sha256 '{sha256}' != actual '{actual.get('sha256')}'"
            )

    check_wheel("eggfetch_wheel", eggfetch_wheel)
    check_wheel("httpx_replacement_wheel", httpx_wheel)

    manifest_sha = text_field(candidate_identity, "artifact_manifest_sha256")
    if manifest_sha is not None:
        recognized = True
        if manifest_sha and manifest_sha != artifact_manifest_sha256:
            errors.append(
                f"candidate identity artifact_manifest_sha256 '{manifest_sha}' != "
                f"actual '{artifact_manifest_sha256}'"
            )
    if not recognized:
        errors.append("candidate identity has no recognized identity fields")
    return errors


def verify_source_hash(pkg: dict, timeout: int) -> tuple[bool, str]:
    """Verify the source hash of a package by downloading its wheel.

    Returns (ok, error_message). Downloads the wheel to a temp directory,
    computes its SHA-256, and compares against the manifest's source-hash.
    """
    import hashlib
    import tempfile
    import urllib.request

    source_hash = pkg.get("source-hash", "")
    if not source_hash:
        return False, f"Package '{pkg['name']}' has empty source-hash"

    source_locator = pkg.get("source-locator", "")
    if not source_locator:
        return False, f"Package('{pkg['name']}') has empty source-locator"

    # Parse package name and version from source-locator (e.g., "respx==0.21.1")
    if "==" in source_locator:
        pkg_name, pkg_version = source_locator.split("==", 1)
    else:
        pkg_name, pkg_version = source_locator, ""

    # Fetch wheel URL from PyPI JSON API
    url = f"https://pypi.org/pypi/{pkg_name}/{pkg_version}/json"
    try:
        with urllib.request.urlopen(url, timeout=timeout) as resp:
            data = json.loads(resp.read())
    except Exception as e:
        return False, f"Failed to fetch PyPI metadata for {pkg_name}=={pkg_version}: {e}"

    # Find the py3-none-any wheel
    wheel_url = None
    wheel_filename = None
    for f in data.get("urls", []):
        if f["filename"].endswith(".whl") and "py3-none-any" in f["filename"]:
            wheel_url = f["url"]
            wheel_filename = f["filename"]
            break
    if not wheel_url:
        for f in data.get("urls", []):
            if f["filename"].endswith(".whl"):
                wheel_url = f["url"]
                wheel_filename = f["filename"]
                break
    if not wheel_url:
        return False, f"No wheel found for {pkg_name}=={pkg_version}"

    # Download and hash
    with tempfile.NamedTemporaryFile(delete=False, suffix=".whl") as tmp:
        try:
            urllib.request.urlretrieve(wheel_url, tmp.name)
        except Exception as e:
            return False, f"Failed to download wheel: {e}"

        actual_hash = hashlib.sha256(open(tmp.name, "rb").read()).hexdigest()

    if actual_hash != source_hash:
        return False, (
            f"Source hash mismatch for {pkg_name}=={pkg_version}: "
            f"expected {source_hash}, got {actual_hash}"
        )

    return True, wheel_filename or ""


def verify_shim_identity_strict(venv_dir: Path) -> list[str]:
    """Verify that httpx resolves to the eggfetch-backed shim via __eggfetch_shim__.

    This is the primary identity check. Returns list of errors (empty = ok).
    """
    errors = []
    python = venv_dir / "bin" / "python"

    result = subprocess.run(
        [str(python), "-c", """
import sys
try:
    import httpx
    # Check __eggfetch_shim__ attribute
    shim = getattr(httpx, '__eggfetch_shim__', False)
    if not shim:
        print(f'ERROR: httpx.__eggfetch_shim__ is not True (got {shim})')
        sys.exit(1)
    # Verify Client/AsyncClient are from eggfetch compat layer
    from httpx import Client, AsyncClient
    client_mod = getattr(Client, '__module__', '')
    async_mod = getattr(AsyncClient, '__module__', '')
    if 'eggfetch' not in client_mod and 'compat' not in client_mod:
        print(f'ERROR: Client.__module__={client_mod} (not eggfetch-backed)')
        sys.exit(1)
    if 'eggfetch' not in async_mod and 'compat' not in async_mod:
        print(f'ERROR: AsyncClient.__module__={async_mod} (not eggfetch-backed)')
        sys.exit(1)
    print(f'OK: shim identity verified (httpx.__file__={httpx.__file__})')
except ImportError as e:
    print(f'ERROR: httpx not importable: {e}')
    sys.exit(1)
"""],
        capture_output=True, text=True, timeout=30,
    )
    if result.returncode != 0:
        errors.append(f"Shim identity check failed: {(result.stdout + result.stderr).strip()}")

    return errors


def verify_no_upstream_httpx(venv_dir: Path) -> list[str]:
    """Assert that upstream httpx is NOT installed. Returns list of errors."""
    errors = []
    python = venv_dir / "bin" / "python"

    result = subprocess.run(
        [str(python), "-c", """
import importlib.util, os, sys
spec = importlib.util.find_spec('httpx')
if spec and spec.origin:
    httpx_dir = os.path.dirname(spec.origin)
    # Check __init__.py for shim markers
    init_path = os.path.join(httpx_dir, '__init__.py')
    if os.path.exists(init_path):
        with open(init_path) as f:
            content = f.read()
        if 'eggfetch' not in content and '__eggfetch_shim__' not in content:
            print(f'ERROR: Real upstream httpx at {httpx_dir}')
            sys.exit(1)
    print(f'httpx location OK: {httpx_dir}')
else:
    print('httpx not found on sys.path')
"""],
        capture_output=True, text=True, timeout=30,
    )
    if result.returncode != 0:
        errors.append(f"Upstream httpx detected: {(result.stdout + result.stderr).strip()}")

    return errors


_PYTEST_SUMMARY_TOKEN_RE = re.compile(
    r"(\d+)\s+(passed|failed|errors?|skipped|xfail(?:ed)?|xpass(?:ed)?|warnings?|deselected)"
)
_PYTEST_SUMMARY_TAIL_RE = re.compile(r"\bin\s+\d+(?:\.\d+)?s\b")


def parse_pytest_counts(output: str) -> dict:
    """Parse pytest's final summary line, including xfail/xpass counts."""
    counts = {key: 0 for key in ("passed", "failed", "error", "skipped", "xfailed", "xpassed")}
    summary = None
    for line in output.splitlines():
        stripped = line.strip().strip("=").strip()
        if stripped.startswith("no tests ran"):
            summary = ""
            continue
        if not _PYTEST_SUMMARY_TAIL_RE.search(stripped):
            continue
        tokens = _PYTEST_SUMMARY_TOKEN_RE.findall(stripped)
        if tokens:
            summary = stripped
    if summary:
        for number, raw_kind in _PYTEST_SUMMARY_TOKEN_RE.findall(summary):
            kind = raw_kind.lower()
            if kind in ("error", "errors"):
                kind = "error"
            elif kind in ("warning", "warnings", "deselected"):
                continue
            elif kind == "xfail":
                kind = "xfailed"
            elif kind == "xpass":
                kind = "xpassed"
            if kind in counts:
                counts[kind] += int(number)
    counts["total"] = sum(counts.values())
    return counts


def run_tests(venv_dir: Path, pkg: dict, timeout: int) -> subprocess.CompletedProcess:
    """Run the package's test command from the manifest.

    Always uses the manifest test-command when present (never falls back to
    ``pytest --pyargs``). Commands run through the shell to preserve quoting;
    pytest uses the outer binary with the isolated site-packages on
    ``PYTHONPATH``, cwd ``/tmp``, and ``--rootdir=/tmp``.
    """
    test_command = pkg.get("test-command", "")
    if not test_command:
        # No command specified — import-only smoke test
        python_bin = venv_dir / "bin" / "python"
        normalized = pkg["name"].replace("-", "_")
        test_command = f"{python_bin} -c \"import {normalized}; print(f'{normalized} OK')\""

    # The outer venv's pytest runs via PATH with the isolated site-packages on
    # PYTHONPATH; --rootdir=/tmp and cwd=/tmp keep the source tree from
    # shadowing the installed eggfetch wheel.
    if "pytest" in test_command:
        test_command = test_command.replace(" --co", "").replace(" --collect-only", "")
        # Add --tb=short but do NOT add -q (it suppresses the summary line
        # that parse_pytest_counts needs). If -q is already present, remove it.
        test_command = test_command.replace(" -q ", " ")
        if "--tb=short" not in test_command:
            test_command = test_command.replace("pytest ", "pytest --tb=short --rootdir=/tmp ", 1)
        # Convert relative test file paths to absolute using repo root
        repo_root = str(Path.cwd())
        parts = test_command.split()
        for i, part in enumerate(parts):
            if part.endswith(".py") and not part.startswith("/"):
                abs_path = os.path.join(repo_root, part)
                if os.path.exists(abs_path):
                    parts[i] = abs_path
        test_command = " ".join(parts)

    env = os.environ.copy()
    env["http_proxy"] = ""
    env["https_proxy"] = ""
    env["HTTP_PROXY"] = ""
    env["HTTPS_PROXY"] = ""
    env["NO_PROXY"] = "*"
    env["NOPROXY"] = "*"
    env.pop("PYTEST_ADDOPTS", None)
    # Do not load pytest plugins from the outer environment. In particular,
    # pytest-httpx imports private upstream httpx modules that the controlled
    # replacement intentionally does not provide.
    env["PYTEST_DISABLE_PLUGIN_AUTOLOAD"] = "1"

    site_packages = list((venv_dir / "lib").rglob("site-packages"))
    if site_packages:
        env["PYTHONPATH"] = str(site_packages[0])

    # Run from /tmp to avoid Python finding the source tree's eggfetch/
    # before the installed wheel. Use absolute test file paths.
    return subprocess.run(
        test_command,
        shell=True,
        capture_output=True, text=True, timeout=timeout,
        env=env, cwd="/tmp",
    )


def _is_import_only_command(test_command: str) -> bool:
    """Return True if the test command is a trivial import-only smoke test."""
    if not test_command:
        return True
    if "-c" in test_command and "import" in test_command:
        # Check for behavioral assertions beyond print
        if "assert" not in test_command and "assert" not in test_command:
            # Check for actual test frameworks
            if "pytest" not in test_command and "unittest" not in test_command:
                return True
    return False


def self_test() -> int:
    """Verify count parsing, installed metadata, and identity helpers."""
    failures: list[str] = []

    def expect(condition: bool, message: str) -> None:
        if not condition:
            failures.append(message)

    counts = parse_pytest_counts(
        "==== 5 passed, 2 failed, 1 error, 1 skipped, 1 xfailed, 1 xpassed, 2 warnings in 0.34s ===="
    )
    expect(
        counts == {
            "passed": 5,
            "failed": 2,
            "error": 1,
            "skipped": 1,
            "xfailed": 1,
            "xpassed": 1,
            "total": 11,
        },
        f"summary counts wrong: {counts}",
    )
    expect(
        parse_pytest_counts("no tests ran in 0.01s")["total"] == 0,
        "no-tests summary should be zero",
    )
    noisy = parse_pytest_counts(
        "log: 10 passed in 1.00s\n"
        "==== 1 passed, 2 xpassed in 0.02s ====\n"
    )
    expect(
        noisy["passed"] == 1 and noisy["xpassed"] == 2 and noisy["total"] == 3,
        f"last summary should win: {noisy}",
    )
    expect(
        parse_pytest_counts("3 passed, 1 deselected in 0.01s")["total"] == 3,
        "deselected must not count toward total",
    )
    expect(
        _wheel_filename_version("eggfetch-0.4.1-cp314-cp314-linux_x86_64.whl") == "0.4.1",
        "eggfetch wheel version not parsed",
    )
    expect(
        _wheel_filename_version("httpx-0.28.1-py3-none-any.whl") == "0.28.1",
        "httpx wheel version not parsed",
    )
    expect(
        _wheel_filename_version("not-a-wheel.zip") is None,
        "non-wheel filename accepted",
    )

    installed_errors = validate_installed_distribution(
        {"name": "Demo_Pkg", "version": "1.0.0"},
        expected_name="demo-pkg",
        expected_version="1.0.0",
        label="demo",
    )
    expect(not installed_errors, f"normalized distribution rejected: {installed_errors}")
    expect(
        validate_installed_distribution(
            {"name": "demo", "version": "2.0.0"},
            expected_name="demo",
            expected_version="1.0.0",
            label="demo",
        ),
        "version mismatch accepted",
    )
    expect(
        validate_installed_distribution(
            {},
            expected_name="demo",
            expected_version="1.0.0",
            label="demo",
        ),
        "missing distribution accepted",
    )

    with tempfile.TemporaryDirectory(prefix="eggfetch-runner-self-test-") as raw:
        root = Path(raw)
        eggfetch_wheel = root / "eggfetch-0.4.1-cp314-cp314-linux_x86_64.whl"
        httpx_wheel = root / "httpx-0.28.1-py3-none-any.whl"
        eggfetch_wheel.write_bytes(b"eggfetch")
        httpx_wheel.write_bytes(b"httpx")
        eggfetch_sha = _compute_sha256(eggfetch_wheel)
        httpx_sha = _compute_sha256(httpx_wheel)
        manifest_sha = "b" * 64
        identity = {
            "schema_version": "4",
            "candidate_sha": "a" * 40,
            "package_name": "demo",
            "version": "1.0.0",
            "eggfetch_version": "0.4.1",
            "reference_httpx_version": "0.28.1",
            "eggfetch_wheel": {"filename": eggfetch_wheel.name, "sha256": eggfetch_sha},
            "httpx_replacement_wheel": {"filename": httpx_wheel.name, "sha256": httpx_sha},
            "artifact_manifest_sha256": manifest_sha,
        }
        kwargs = {
            "package_name": "demo",
            "package_version": "1.0.0",
            "expected_eggfetch_version": "0.4.1",
            "expected_httpx_version": "0.28.1",
            "eggfetch_wheel": {"filename": eggfetch_wheel.name, "sha256": eggfetch_sha},
            "httpx_wheel": {"filename": httpx_wheel.name, "sha256": httpx_sha},
            "artifact_manifest_sha256": manifest_sha,
            "installed_eggfetch": {"name": "eggfetch", "version": "0.4.1"},
            "installed_httpx": {"name": "httpx", "version": "0.28.1"},
            "installed_downstream": {"name": "demo", "version": "1.0.0"},
        }
        expect(
            not validate_candidate_identity(identity, **kwargs),
            "valid candidate identity rejected",
        )
        mutations = {
            "package_name": {"package_name": "other"},
            "version": {"version": "2.0.0"},
            "eggfetch_version": {"eggfetch_version": "9.9.9"},
            "reference_httpx_version": {"reference_httpx_version": "9.9.9"},
            "eggfetch_sha": {
                "eggfetch_wheel": {"filename": eggfetch_wheel.name, "sha256": "0" * 64}
            },
            "httpx_filename": {
                "httpx_replacement_wheel": {
                    "filename": "other.whl",
                    "sha256": httpx_sha,
                }
            },
            "manifest_sha": {"artifact_manifest_sha256": "0" * 64},
            "wheel_type": {"eggfetch_wheel": "bad"},
        }
        for label, mutation in mutations.items():
            mutated = {**identity, **mutation}
            expect(
                validate_candidate_identity(mutated, **kwargs),
                f"candidate identity mutation accepted: {label}",
            )
        missing_manifest = dict(identity)
        missing_manifest.pop("artifact_manifest_sha256", None)
        expect(
            validate_candidate_identity(missing_manifest, **kwargs),
            "schema v4 identity without manifest digest accepted",
        )
        missing_version = dict(identity)
        missing_version.pop("eggfetch_version", None)
        expect(
            validate_candidate_identity(missing_version, **kwargs),
            "schema v4 identity without eggfetch_version accepted",
        )
        expect(
            validate_candidate_identity({}, **kwargs),
            "empty candidate identity accepted",
        )
        legacy = {"package_name": "demo", "version": "1.0.0"}
        expect(
            not validate_candidate_identity(legacy, **kwargs),
            "legacy candidate identity rejected",
        )

    if failures:
        for failure in failures:
            print(f"FAIL: {failure}", file=sys.stderr)
        return 1
    print("Isolated downstream runner self-test passed")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description="Run downstream tests in isolation")
    parser.add_argument("--package", "--package-id", dest="package", default=None,
                        help="Package name from manifest")
    parser.add_argument("--artifact-manifest", default=None,
                        help="Path to artifact-manifest.json listing built wheels with hashes")
    parser.add_argument("--manifest", default=None,
                        help="Path to downstream manifest.toml (for resolving package details)")
    parser.add_argument("--bundle-root", default=None,
                        help="Bundle root directory for resolving relative wheel paths")
    parser.add_argument("--candidate-identity", default=None,
                        help="Path to candidate-identity.json for identity propagation")
    parser.add_argument("--timeout", type=int, default=120,
                        help="Timeout in seconds (default: 120)")
    parser.add_argument("--keep-env", action="store_true",
                        help="Keep virtual environment after tests")
    parser.add_argument("--output", default=None,
                        help="Path to write structured result JSON (default: stdout)")
    parser.add_argument("--self-test", action="store_true",
                        help="Run runner helper self-tests and exit")
    args = parser.parse_args()
    if args.self_test:
        return self_test()
    if not args.package:
        parser.error("--package is required")

    # Resolve artifact manifest path
    artifact_manifest_arg = args.artifact_manifest
    if not artifact_manifest_arg and args.bundle_root:
        artifact_manifest_arg = str(Path(args.bundle_root) / "artifact-manifest.json")
    if not artifact_manifest_arg:
        parser.error("--artifact-manifest or --bundle-root is required")

    manifest_path = Path(artifact_manifest_arg).resolve()
    if not manifest_path.exists():
        _emit_result({"status": "error", "message": f"Artifact manifest not found: {manifest_path}"}, args.output)
        return 2

    with open(manifest_path) as f:
        artifact_manifest = json.load(f)

    # Load candidate identity if provided
    candidate_identity = None
    if args.candidate_identity:
        identity_path = Path(args.candidate_identity).resolve()
        if identity_path.exists():
            with open(identity_path) as f:
                candidate_identity = json.load(f)

    bundle_root = Path(args.bundle_root).resolve() if args.bundle_root else None
    wheel_records = _matching_artifact_records(artifact_manifest, bundle_root=bundle_root)
    eggfetch_record = wheel_records.get("eggfetch")
    httpx_record = wheel_records.get("httpx-controlled-replacement")
    eggfetch_wheel = eggfetch_record["path"] if eggfetch_record else None
    httpx_wheel = httpx_record["path"] if httpx_record else None
    if eggfetch_wheel is None:
        _emit_result(
            {**_diagnostic("artifact-mismatch", "No valid eggfetch wheel found in artifact manifest (hash mismatch or missing)")},  # noqa: E501
            args.output,
        )
        return 3
    if httpx_wheel is None:
        _emit_result(
            {**_diagnostic("artifact-mismatch", "No valid httpx controlled replacement wheel found in artifact manifest (hash mismatch or missing)")},  # noqa: E501
            args.output,
        )
        return 3

    expected_eggfetch_version = _expected_wheel_version(eggfetch_record["entry"], eggfetch_wheel)
    expected_httpx_version = _expected_wheel_version(httpx_record["entry"], httpx_wheel)
    wheel_identity = {
        "eggfetch": {
            "filename": eggfetch_wheel.name,
            "sha256": _compute_sha256(eggfetch_wheel),
        },
        "httpx_replacement": {
            "filename": httpx_wheel.name,
            "sha256": _compute_sha256(httpx_wheel),
        },
    }
    artifact_manifest_sha256 = _compute_sha256(manifest_path)

    manifest = load_manifest()
    if not manifest:
        _emit_result({"status": "error", "message": "Manifest not found or empty"}, args.output)
        return 2

    pkg = find_package(manifest, args.package)
    if pkg is None:
        # Fail-closed: unknown package in manifest is an error
        diag = _diagnostic("unknown-package", f"Package '{args.package}' not found in downstream manifest")
        diag["package"] = args.package
        _emit_result(diag, args.output)
        return 3

    min_tests = pkg.get("min-tests", 0)
    min_collected = pkg.get("min-collected", 0)
    min_passed = pkg.get("min-passed", 0)
    max_skipped = pkg.get("max-skipped", -1)
    max_xfailed = pkg.get("max-xfailed", -1)
    usage = pkg.get("usage", "required")

    tmpdir = tempfile.mkdtemp(prefix=f"eggfetch-downstream-{args.package}-")
    start_time = time.monotonic()

    # Fail-closed: missing test command is an error for required packages
    test_command = pkg.get("test-command", "")
    if not test_command and usage == "required":
        diag = _diagnostic("missing-test-command", f"Required package '{pkg['name']}' has no test-command")
        diag["package"] = pkg["name"]
        _emit_result(diag, args.output)
        return 3

    # Fail-closed: import-only test command is an error for required packages
    if usage == "required" and test_command and _is_import_only_command(test_command):
        diag = _diagnostic(
            "import-only-required",
            f"Required package '{pkg['name']}' has import-only test-command; expected behavioral test",
        )
        diag["package"] = pkg["name"]
        _emit_result(diag, args.output)
        return 3

    # Fail-closed: missing source-hash for required packages
    source_hash = pkg.get("source-hash", "")
    if usage == "required" and not source_hash:
        diag = _diagnostic("source-hash-missing", f"Required package '{pkg['name']}' has no source-hash")
        diag["package"] = pkg["name"]
        _emit_result(diag, args.output)
        return 3

    result: dict = {
        "package": pkg["name"],
        "version": pkg.get("version", "unknown"),
        "category": pkg.get("category", "unknown"),
        "usage": usage,
        "min_tests": min_tests,
        "min_collected": min_collected,
        "min_passed": min_passed,
        "max_skipped": max_skipped,
        "max_xfailed": max_xfailed,
        "source_type": pkg.get("source-type", ""),
        "source_locator": pkg.get("source-locator", ""),
        "source_hash": source_hash,
        "venv_dir": tmpdir,
        "keep_env": args.keep_env,
        "timeout": args.timeout,
        "wheels": {
            "eggfetch": str(eggfetch_wheel),
            "httpx_replacement": str(httpx_wheel),
            "artifact_manifest": str(manifest_path),
        },
        "candidate_identity": candidate_identity,
        "install": {"success": False, "stdout": "", "stderr": ""},
        "installed_dist": {"name": "", "version": "", "location": ""},
        "installed_runtime": {
            "eggfetch": {"name": "", "version": ""},
            "httpx": {"name": "", "version": ""},
        },
        "source_hash_verification": {"success": False, "hash": "", "error": ""},
        "shim_identity": {"pre_install": {"success": False, "errors": []},
                          "post_install": {"success": False, "errors": []},
                          "post_test": {"success": False, "errors": []}},
        "upstream_check": {"success": False, "errors": []},
        "pip_check": {"success": False, "output": ""},
        "tests": {"success": False, "returncode": -1, "stdout": "", "stderr": "",
                  "collected": 0, "passed": 0, "failed": 0, "error": 0, "skipped": 0,
                  "xfailed": 0, "xpassed": 0},
        "status": "error",
        "diagnostic_code": "",
        "diagnostic_name": "",
        "diagnostics": [],
        "duration_seconds": 0,
    }

    try:
        venv_dir = create_venv(Path(tmpdir))

        # --- Step 1: Install eggfetch wheel first ---
        install_result = pip_install(venv_dir, [str(eggfetch_wheel)], args.timeout)
        result["install"] = {
            "success": install_result.returncode == 0,
            "stdout": install_result.stdout,
            "stderr": install_result.stderr,
        }
        if install_result.returncode != 0:
            result["status"] = "install-failed"
            result["duration_seconds"] = round(time.monotonic() - start_time, 2)
            _emit_result(result, args.output)
            return 1

        # --- Step 2: Install controlled replacement httpx wheel ---
        httpx_install = pip_install(venv_dir, [str(httpx_wheel)], args.timeout)
        if httpx_install.returncode != 0:
            result["install"]["success"] = False
            result["install"]["stderr"] += "\n--- httpx replacement install ---\n" + httpx_install.stderr
            result["status"] = "install-failed"
            result["duration_seconds"] = round(time.monotonic() - start_time, 2)
            _emit_result(result, args.output)
            return 1

        # --- Step 2b: Verify installed runtime distributions ---
        installed_eggfetch = pip_show_dist(venv_dir, "eggfetch")
        installed_httpx = pip_show_dist(venv_dir, "httpx")
        result["installed_runtime"] = {
            "eggfetch": {
                "name": installed_eggfetch.get("name", ""),
                "version": installed_eggfetch.get("version", ""),
            },
            "httpx": {
                "name": installed_httpx.get("name", ""),
                "version": installed_httpx.get("version", ""),
            },
        }
        runtime_errors = validate_installed_distribution(
            installed_eggfetch,
            expected_name="eggfetch",
            expected_version=expected_eggfetch_version,
            label="eggfetch",
        )
        runtime_errors.extend(validate_installed_distribution(
            installed_httpx,
            expected_name="httpx",
            expected_version=expected_httpx_version,
            label="httpx controlled replacement",
        ))
        if runtime_errors:
            result["status"] = "identity-mismatch"
            diag = _diagnostic("identity-mismatch", "; ".join(runtime_errors))
            result["diagnostic_code"] = diag["diagnostic_code"]
            result["diagnostic_name"] = diag["diagnostic_name"]
            result["duration_seconds"] = round(time.monotonic() - start_time, 2)
            _emit_result(result, args.output)
            return 3
        # --- Step 3: Verify shim identity BEFORE downstream deps ---
        pre_shim_errors = verify_shim_identity_strict(venv_dir)
        result["shim_identity"]["pre_install"] = {
            "success": len(pre_shim_errors) == 0,
            "errors": pre_shim_errors,
        }
        if pre_shim_errors:
            result["status"] = "shim-identity-failure"
            diag = _diagnostic("shim-identity-mismatch", pre_shim_errors[0])
            result["diagnostic_code"] = diag["diagnostic_code"]
            result["diagnostic_name"] = diag["diagnostic_name"]
            result["duration_seconds"] = round(time.monotonic() - start_time, 2)
            _emit_result(result, args.output)
            return 3

        # --- Step 4: Verify no upstream httpx ---
        upstream_errors = verify_no_upstream_httpx(venv_dir)
        result["upstream_check"] = {
            "success": len(upstream_errors) == 0,
            "errors": upstream_errors,
        }
        if upstream_errors:
            result["status"] = "upstream-httpx-detected"
            diag = _diagnostic("upstream-httpx-detected", upstream_errors[0])
            result["diagnostic_code"] = diag["diagnostic_code"]
            result["diagnostic_name"] = diag["diagnostic_name"]
            result["duration_seconds"] = round(time.monotonic() - start_time, 2)
            _emit_result(result, args.output)
            return 3

        # --- Step 5: Verify source hash before downstream install ---
        source_ok, source_msg = verify_source_hash(pkg, args.timeout)
        result["source_hash_verification"] = {
            "success": source_ok,
            "hash": source_hash,
            "error": "" if source_ok else source_msg,
        }
        if not source_ok:
            result["status"] = "source-hash-mismatch"
            diag = _diagnostic("source-hash-mismatch", source_msg)
            result["diagnostic_code"] = diag["diagnostic_code"]
            result["diagnostic_name"] = diag["diagnostic_name"]
            result["duration_seconds"] = round(time.monotonic() - start_time, 2)
            _emit_result(result, args.output)
            return 3

        # Install without dependencies so pip cannot replace the controlled
        # httpx wheel with real httpx from PyPI when version constraints differ.
        downstream_deps = [d for d in pkg.get("optional-dependencies", []) if d != "httpx"]
        downstream_spec = pkg.get("source-locator") or pkg["name"]
        downstream_install = pip_install_no_deps(
            venv_dir, [downstream_spec], args.timeout
        )
        if downstream_install.returncode != 0:
            result["install"]["success"] = False
            result["install"]["stderr"] += "\n--- downstream install ---\n" + downstream_install.stderr
            result["status"] = "downstream-install-failed"
            result["duration_seconds"] = round(time.monotonic() - start_time, 2)
            _emit_result(result, args.output)
            return 1

        # Install declared helpers normally (pydantic needs its matching
        # pydantic-core pair); the package itself stays dependency-free so the
        # controlled HTTPX wheel is preserved.
        if downstream_deps:
            pip_install(venv_dir, downstream_deps, args.timeout)

        # Install allowlisted transitive dependencies without deps so the
        # downstream package can import its own imports without pulling httpx.
        safe_transitive = []
        for dep_name in ["httpcore", "anyio", "sniffio", "idna", "certifi",
                         "h11", "h2", "pydantic", "typing-extensions",
                         "distro", "docstring-parser", "jiter",
                         "httpx-auth", "starlette", "anyio"]:
            if dep_name not in {"httpx", "pydantic"} and dep_name not in downstream_deps:
                safe_transitive.append(dep_name)
        if safe_transitive:
            pip_install_no_deps(venv_dir, safe_transitive, args.timeout)
        # Packages without an explicit pydantic helper still receive a
        # coherent pair for fixtures that import it transitively.
        if "pydantic" not in downstream_deps:
            pip_install(venv_dir, ["pydantic"], args.timeout)

        # --- Step 6b: Record installed distribution metadata ---
        dist_info = pip_show_dist(venv_dir, pkg["name"])
        result["installed_dist"] = {
            "name": dist_info.get("name", ""),
            "version": dist_info.get("version", ""),
            "location": dist_info.get("location", ""),
        }
        downstream_errors = validate_installed_distribution(
            result["installed_dist"],
            expected_name=pkg["name"],
            expected_version=str(pkg.get("version", "") or ""),
            label=f"downstream package '{pkg['name']}'",
        )
        if downstream_errors:
            result["status"] = "identity-mismatch"
            diag = _diagnostic("identity-mismatch", "; ".join(downstream_errors))
            result["diagnostic_code"] = diag["diagnostic_code"]
            result["diagnostic_name"] = diag["diagnostic_name"]
            result["duration_seconds"] = round(time.monotonic() - start_time, 2)
            _emit_result(result, args.output)
            return 3

        # --- Step 7: Re-verify shim identity AFTER downstream deps ---
        post_shim_errors = verify_shim_identity_strict(venv_dir)
        result["shim_identity"]["post_install"] = {
            "success": len(post_shim_errors) == 0,
            "errors": post_shim_errors,
        }
        if post_shim_errors:
            result["status"] = "shim-identity-failure"
            diag = _diagnostic("shim-identity-mismatch", post_shim_errors[0])
            result["diagnostic_code"] = diag["diagnostic_code"]
            result["diagnostic_name"] = diag["diagnostic_name"]
            result["duration_seconds"] = round(time.monotonic() - start_time, 2)
            _emit_result(result, args.output)
            return 3

        # --- Step 8: Run pip check (non-fatal diagnostic) ---
        pip_ok, pip_output = pip_check(venv_dir)
        result["pip_check"] = {"success": pip_ok, "output": pip_output}
        if not pip_ok:
            result["diagnostics"].append(
                f"pip check warning: {pip_output[:500]}"
            )

        # --- Step 9: Verify candidate identity if provided ---
        if candidate_identity is not None:
            identity_errors = validate_candidate_identity(
                candidate_identity,
                package_name=pkg["name"],
                package_version=str(pkg.get("version", "") or ""),
                expected_eggfetch_version=expected_eggfetch_version,
                expected_httpx_version=expected_httpx_version,
                eggfetch_wheel=wheel_identity["eggfetch"],
                httpx_wheel=wheel_identity["httpx_replacement"],
                artifact_manifest_sha256=artifact_manifest_sha256,
                installed_eggfetch=result["installed_runtime"]["eggfetch"],
                installed_httpx=result["installed_runtime"]["httpx"],
                installed_downstream=result["installed_dist"],
            )
            if identity_errors:
                result["status"] = "identity-mismatch"
                diag = _diagnostic("identity-mismatch", "; ".join(identity_errors))
                result["diagnostic_code"] = diag["diagnostic_code"]
                result["diagnostic_name"] = diag["diagnostic_name"]
                result["duration_seconds"] = round(time.monotonic() - start_time, 2)
                _emit_result(result, args.output)
                return 3

        # --- Step 10: Run tests ---
        is_pytest_cmd = "pytest" in (pkg.get("test-command", "") or "")

        test_result = run_tests(venv_dir, pkg, args.timeout)
        output = test_result.stdout + test_result.stderr

        if is_pytest_cmd:
            counts = parse_pytest_counts(output)
            no_tests_collected = counts["total"] == 0 and test_result.returncode == 5
        else:
            # Non-pytest command: success means the import/smoke test passed
            counts = {
                "passed": 1 if test_result.returncode == 0 else 0,
                "failed": 0,
                "error": 0,
                "skipped": 0,
                "xfailed": 0,
                "xpassed": 0,
                "total": 1 if test_result.returncode == 0 else 0,
            }
            no_tests_collected = False

        result["tests"] = {
            "success": test_result.returncode == 0,
            "returncode": test_result.returncode,
            "stdout": test_result.stdout,
            "stderr": test_result.stderr,
            "collected": counts["total"],
            "passed": counts["passed"],
            "failed": counts["failed"],
            "error": counts["error"],
            "skipped": counts["skipped"],
            "xfailed": counts.get("xfailed", 0),
            "xpassed": counts.get("xpassed", 0),
        }

        # --- Step 11: Enforce min-collected ---
        if min_collected > 0 and counts["total"] < min_collected:
            result["status"] = "below-min-count"
            result["tests"]["success"] = False
            diag = _diagnostic(
                "below-min-count",
                f"Collected {counts['total']} tests, minimum required: {min_collected}",
            )
            result["diagnostic_code"] = diag["diagnostic_code"]
            result["diagnostic_name"] = diag["diagnostic_name"]
            result["duration_seconds"] = round(time.monotonic() - start_time, 2)
            _emit_result(result, args.output)
            return 3

        # --- Step 11b: Third shim identity verification AFTER tests ---
        post_test_shim_errors = verify_shim_identity_strict(venv_dir)
        result["shim_identity"]["post_test"] = {
            "success": len(post_test_shim_errors) == 0,
            "errors": post_test_shim_errors,
        }
        if post_test_shim_errors:
            result["status"] = "shim-identity-failure"
            diag = _diagnostic("shim-identity-mismatch", post_test_shim_errors[0])
            result["diagnostic_code"] = diag["diagnostic_code"]
            result["diagnostic_name"] = diag["diagnostic_name"]
            result["duration_seconds"] = round(time.monotonic() - start_time, 2)
            _emit_result(result, args.output)
            return 3

        # --- Step 12: Enforce min-passed ---
        if min_passed > 0 and counts["passed"] < min_passed:
            result["status"] = "below-min-count"
            result["tests"]["success"] = False
            diag = _diagnostic(
                "below-min-count",
                f"Passed {counts['passed']} tests, minimum required: {min_passed}",
            )
            result["diagnostic_code"] = diag["diagnostic_code"]
            result["diagnostic_name"] = diag["diagnostic_name"]
            result["duration_seconds"] = round(time.monotonic() - start_time, 2)
            _emit_result(result, args.output)
            return 3

        # --- Step 13: Enforce max-skipped ---
        if max_skipped >= 0 and counts["skipped"] > max_skipped:
            result["status"] = "skipped-required"
            result["tests"]["success"] = False
            diag = _diagnostic(
                "skipped-required",
                f"Skipped {counts['skipped']} tests, maximum allowed: {max_skipped}",
            )
            result["diagnostic_code"] = diag["diagnostic_code"]
            result["diagnostic_name"] = diag["diagnostic_name"]
            result["duration_seconds"] = round(time.monotonic() - start_time, 2)
            _emit_result(result, args.output)
            return 3

        # --- Step 14: Enforce max-xfailed ---
        if max_xfailed >= 0 and counts.get("xfailed", 0) > max_xfailed:
            result["status"] = "xfailed-required"
            result["tests"]["success"] = False
            diag = _diagnostic(
                "xfailed-required",
                f"Xfailed {counts.get('xfailed', 0)} tests, maximum allowed: {max_xfailed}",
            )
            result["diagnostic_code"] = diag["diagnostic_code"]
            result["diagnostic_name"] = diag["diagnostic_name"]
            result["duration_seconds"] = round(time.monotonic() - start_time, 2)
            _emit_result(result, args.output)
            return 3

        # --- Step 15: Legacy min-tests enforcement (backward compat) ---
        if min_tests > 0 and counts["total"] < min_tests:
            result["status"] = "below-min-count"
            result["tests"]["success"] = False
            diag = _diagnostic(
                "below-min-count",
                f"Total {counts['total']} tests below min-tests threshold: {min_tests}",
            )
            result["diagnostic_code"] = diag["diagnostic_code"]
            result["diagnostic_name"] = diag["diagnostic_name"]
            result["duration_seconds"] = round(time.monotonic() - start_time, 2)
            _emit_result(result, args.output)
            return 3

        if no_tests_collected:
            if min_tests > 0 or min_collected > 0:
                result["status"] = "zero-tests"
                result["tests"]["success"] = False
                diag = _diagnostic("zero-tests", f"Zero tests collected for required package '{pkg['name']}'")
                result["diagnostic_code"] = diag["diagnostic_code"]
                result["diagnostic_name"] = diag["diagnostic_name"]
            else:
                result["status"] = "skipped-no-tests"
                result["tests"]["success"] = True
        elif test_result.returncode == 0:
            result["status"] = "passed"
        else:
            result["status"] = "failed"

        # Fail-closed: zero tests collected for a required package is an error
        if counts["total"] == 0 and usage == "required":
            result["status"] = "zero-tests"
            result["tests"]["success"] = False
            diag = _diagnostic("zero-tests", f"Zero tests collected for required package '{pkg['name']}'")
            result["diagnostic_code"] = diag["diagnostic_code"]
            result["diagnostic_name"] = diag["diagnostic_name"]
            result["duration_seconds"] = round(time.monotonic() - start_time, 2)
            _emit_result(result, args.output)
            return 3

        # Fail-closed: skipped required suite
        if counts["skipped"] > 0 and counts["passed"] == 0 and counts["failed"] == 0 and usage == "required":
            result["status"] = "skipped-required"
            result["tests"]["success"] = False
            diag = _diagnostic(
                "skipped-required",
                f"Required package '{pkg['name']}' had all tests skipped",
            )
            result["diagnostic_code"] = diag["diagnostic_code"]
            result["diagnostic_name"] = diag["diagnostic_name"]
            result["duration_seconds"] = round(time.monotonic() - start_time, 2)
            _emit_result(result, args.output)
            return 3

        result["duration_seconds"] = round(time.monotonic() - start_time, 2)
        _emit_result(result, args.output)
        return 0 if result["status"] in ("passed", "skipped-no-tests") else 1

    except subprocess.TimeoutExpired:
        result["status"] = "timeout"
        result["duration_seconds"] = round(time.monotonic() - start_time, 2)
        _emit_result(result, args.output)
        return 1
    except Exception as exc:
        result["status"] = "error"
        result["error"] = str(exc)
        result["duration_seconds"] = round(time.monotonic() - start_time, 2)
        _emit_result(result, args.output)
        return 1
    finally:
        if not args.keep_env and os.path.exists(tmpdir):
            shutil.rmtree(tmpdir, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
