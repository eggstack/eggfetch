#!/usr/bin/env python3
"""Validate built wheel/sdist packages for forbidden content.

Checks that distribution archives don't contain source tests, corpora,
secrets, local paths, or unexpected top-level modules. Designed for CI
gates and release validation.

Exit codes:
    0 - all checks passed
    1 - one or more checks failed
"""

from __future__ import annotations

import argparse
import io
import re
import sys
import tarfile
import tempfile
import zipfile
from pathlib import Path

WHEEL_ALLOWED_TOP_DIRS = {"eggfetch"}
WHEEL_ALLOWED_TOP_FILES = {
    "METADATA", "WHEEL", "RECORD", "entry_points.txt",
}
WHEEL_ALLOWED_DIST_INFO = re.compile(r"^eggfetch-[A-Za-z0-9._+!-]+\.dist-info$")
WHEEL_ALLOWED_DATA = re.compile(r"^eggfetch-[A-Za-z0-9._+!-]+\.data$")
WHEEL_ALLOWED_LIBS = {"eggfetch.libs"}
WHEEL_ALLOWED_LICENSE_FILES = {
    "license", "license.txt", "license.md", "readme", "readme.md",
    "readme.rst", "copying", "copying.txt",
}

SDIST_ALLOWED_ROOT_DIR = re.compile(r"^eggfetch(?:-[A-Za-z0-9._+!-]+)?$")
SDIST_ALLOWED_ENTRIES = {
    "PKG-INFO", "Cargo.lock", "Cargo.toml", "README", "README.md",
    "README.rst", "LICENSE", "LICENSE.txt", "LICENSE.md", "COPYING",
    "COPYING.txt", "pyproject.toml", "setup.py", "setup.cfg", "MANIFEST.in",
    "SOURCES.txt", "src", "crates", "python", "eggfetch", "tests", "test",
    "docs", "bench", "examples",
}

WHEEL_FORBIDDEN_DIRS = {"tests", "test", "corpus", "fuzz"}
SDIST_FORBIDDEN_TOP_DIRS = {"corpus", "fuzz"}

LOCAL_PATH_PATTERNS = [
    re.compile(r"/home/"),
    re.compile(r"/Users/"),
]
CREDENTIAL_PATTERNS = [
    re.compile(
        r"\b(?:password|secret|token)\s*(?<![=<>!])=(?!=)\s*[\"'][^\"']+[\"']",
        re.IGNORECASE,
    ),
    re.compile(
        r"^\s*(?:(?:export|set)\s+)?[A-Za-z0-9_.-]*(?:password|secret|token)\s*"
        r"(?<![=<>!])[:=](?!=)\s*[\"'][^\"']+[\"']",
        re.IGNORECASE,
    ),
    re.compile(
        r"^\s*(?:(?:export|set)\s+)?[A-Za-z0-9_.-]*(?:password|secret|token)\s*=\s*"
        r"[A-Za-z0-9_./+\-]{3,}={0,2}(?:\s+#.*)?\s*$",
        re.IGNORECASE,
    ),
    re.compile(
        r"^\s*(?:(?:export|set)\s+)?[A-Za-z0-9_.-]*(?:password|secret|token)\s*:\s*"
        r"[A-Za-z0-9_./+\-]{3,}={0,2}(?:\s+#.*)?\s*$",
        re.IGNORECASE,
    ),
]
SECRET_PATTERNS = LOCAL_PATH_PATTERNS + CREDENTIAL_PATTERNS

TEXT_EXTENSIONS = {
    ".py", ".pyi", ".toml", ".cfg", ".txt", ".md", ".rst", ".json",
    ".yaml", ".yml", ".ini", ".sh", ".bat", ".cmd", ".ps1",
    ".c", ".h", ".rs", ".js", ".ts", ".html", ".css",
    ".conf", ".env", ".properties",
}

BINARY_EXTENSIONS = {
    ".so", ".pyd", ".dll", ".dylib", ".bin", ".exe", ".whl",
    ".tar.gz", ".zip", ".bz2", ".xz", ".png", ".jpg", ".gif",
    ".ico", ".woff", ".woff2", ".ttf", ".otf", ".eot",
}

MAX_TEXT_BYTES = 1_048_576


class ValidationError:
    """Represents a single validation failure."""

    def __init__(self, check: str, message: str, path: str = "") -> None:
        self.check = check
        self.message = message
        self.path = path

    def __str__(self) -> str:
        loc = f" in {self.path}" if self.path else ""
        return f"[{self.check}] {self.message}{loc}"


def _is_text_file(name: str) -> bool:
    """Heuristic: is this file likely text based on extension?"""
    lower = name.lower()
    for ext in BINARY_EXTENSIONS:
        if lower.endswith(ext):
            return False
    for ext in TEXT_EXTENSIONS:
        if lower.endswith(ext):
            return True
    return "." not in Path(name).name


def _read_text_entry(
    zf: zipfile.ZipFile, entry: str, max_bytes: int = MAX_TEXT_BYTES
) -> str | None:
    """Read a zip entry as text, with a size cap to avoid memory issues."""
    try:
        info = zf.getinfo(entry)
    except KeyError:
        return None
    if info.file_size > max_bytes:
        return None
    try:
        data = zf.read(entry)
        return data.decode("utf-8", errors="replace")
    except Exception:
        return None


def _top_level_parts(namelist: list[str]) -> set[str]:
    """Extract the first path component of each entry."""
    parts: set[str] = set()
    for name in namelist:
        first = name.split("/")[0]
        if first:
            parts.add(first)
    return parts


def _is_test_path(name: str) -> bool:
    parts = [part.lower() for part in name.split("/")]
    return any(part in {"tests", "test", "testing"} for part in parts[:-1])


def _check_wheel_forbidden_dirs(namelist: list[str]) -> list[ValidationError]:
    """Reject wheels containing tests/, corpus/, fuzz/ at top level."""
    errors: list[ValidationError] = []
    top = _top_level_parts(namelist)
    for forbidden in WHEEL_FORBIDDEN_DIRS:
        if forbidden in top:
            errors.append(ValidationError(
                "forbidden-top-level",
                f"Wheel contains forbidden top-level directory '{forbidden}/'",
            ))
    return errors


def _check_wheel_forbidden_files(namelist: list[str]) -> list[ValidationError]:
    """Reject top-level test files in wheels."""
    errors: list[ValidationError] = []
    for name in namelist:
        parts = name.split("/")
        if len(parts) == 1:
            basename = parts[0]
            if re.match(r"^test_.*\.py$", basename) or re.match(r".*_test\.py$", basename):
                errors.append(ValidationError(
                    "forbidden-top-level",
                    f"Wheel contains forbidden top-level test file '{basename}'",
                ))
    return errors


def _check_wheel_unexpected_modules(namelist: list[str]) -> list[ValidationError]:
    """Reject unexpected top-level modules in wheels."""
    errors: list[ValidationError] = []
    top = _top_level_parts(namelist)
    for part in sorted(top):
        if part in WHEEL_ALLOWED_TOP_DIRS:
            continue
        if part in WHEEL_ALLOWED_TOP_FILES:
            continue
        if WHEEL_ALLOWED_DIST_INFO.match(part):
            continue
        if WHEEL_ALLOWED_DATA.match(part):
            continue
        if part in WHEEL_ALLOWED_LIBS:
            continue
        if part.lower() in WHEEL_ALLOWED_LICENSE_FILES:
            continue
        errors.append(ValidationError(
            "unexpected-top-level",
            f"Wheel contains unexpected top-level entry '{part}'",
        ))
    return errors


def _check_wheel_init_py(namelist: list[str]) -> list[ValidationError]:
    """Check that eggfetch/ package has __init__.py."""
    errors: list[ValidationError] = []
    if "eggfetch/__init__.py" not in namelist:
        errors.append(ValidationError(
            "missing-init",
            "eggfetch/__init__.py not found in wheel",
        ))
    return errors


def _check_wheel_typing_surface(namelist: list[str]) -> list[ValidationError]:
    """Require the reviewed PEP 561 marker and native stubs."""
    errors: list[ValidationError] = []
    for required in ("eggfetch/py.typed", "eggfetch/__init__.pyi", "eggfetch/_native.pyi"):
        if required not in namelist:
            errors.append(ValidationError("missing-typing", f"{required} not found in wheel"))
    return errors


def _should_skip_secret_scan(name: str) -> bool:
    if ".dist-info/sboms/" in name:
        return True
    return False


def _is_allowed_credential_line(line: str) -> bool:
    stripped = line.strip()
    if stripped.startswith("self._password") or stripped.startswith("self._token"):
        return True
    checks = (
        "password == ",
        "token == ",
        "password = entry",
        "password = pwd",
        "login, password =",
        "password=password",
        "password=urllib.parse.unquote(",
        "token = tokens[",
    )
    if any(check in stripped for check in checks):
        return True
    if stripped.startswith("username, password ="):
        return True
    return "BasicAuth(" in stripped and "password=" in stripped


def _check_secrets(namelist: list[str], read_text) -> list[ValidationError]:
    """Scan text files for secrets, passwords, and local paths."""
    errors: list[ValidationError] = []
    for name in namelist:
        if _should_skip_secret_scan(name):
            continue
        if not _is_text_file(name):
            continue
        content = read_text(name)
        if content is None:
            continue
        in_tests = _is_test_path(name)
        for i, line in enumerate(content.splitlines(), 1):
            match = None
            for pat in LOCAL_PATH_PATTERNS:
                if pat.search(line):
                    match = pat
                    break
            if match is None and not in_tests:
                for pat in CREDENTIAL_PATTERNS:
                    if pat.search(line) and not _is_allowed_credential_line(line):
                        match = pat
                        break
            if match is None:
                continue
            snippet = line.strip()[:120]
            errors.append(ValidationError(
                "secret-or-path",
                f"Line {i}: {match.pattern!r} matched: {snippet!r}",
                path=name,
            ))
    return errors


def _check_init_version(
    wheel_version: str | None, namelist: list[str], zf: zipfile.ZipFile
) -> list[ValidationError]:
    """If __init__.py defines __version__, compare against WHEEL version."""
    errors: list[ValidationError] = []
    if wheel_version is None:
        return errors
    init_path = "eggfetch/__init__.py"
    if init_path not in namelist:
        return errors
    content = _read_text_entry(zf, init_path)
    if content is None:
        return errors
    match = re.search(r'__version__\s*=\s*["\']([^"\']+)["\']', content)
    if match:
        init_version = match.group(1)
        if init_version != wheel_version:
            errors.append(ValidationError(
                "version-mismatch",
                f"WHEEL version '{wheel_version}' != __init__.py __version__ '{init_version}'",
                path=init_path,
            ))
    return errors


def _extract_wheel_version(
    namelist: list[str], zf: zipfile.ZipFile
) -> str | None:
    """Extract version from WHEEL metadata."""
    for name in namelist:
        if name.endswith(".dist-info/METADATA") or name.endswith(".dist-info/WHEEL"):
            content = _read_text_entry(zf, name)
            if content:
                match = re.search(r"^Version:\s*(.+)$", content, re.MULTILINE)
                if match:
                    return match.group(1).strip()
    return None


def validate_wheel(path: Path) -> list[ValidationError]:
    """Validate a wheel file."""
    errors: list[ValidationError] = []
    try:
        with zipfile.ZipFile(path, "r") as zf:
            namelist = zf.namelist()
            errors.extend(_check_wheel_forbidden_dirs(namelist))
            errors.extend(_check_wheel_forbidden_files(namelist))
            errors.extend(_check_wheel_unexpected_modules(namelist))
            errors.extend(_check_wheel_init_py(namelist))
            errors.extend(_check_wheel_typing_surface(namelist))
            errors.extend(
                _check_secrets(namelist, lambda name: _read_text_entry(zf, name))
            )

            version = _extract_wheel_version(namelist, zf)
            errors.extend(_check_init_version(version, namelist, zf))
    except zipfile.BadZipFile:
        errors.append(ValidationError("invalid-zip", f"File is not a valid zip: {path}"))
    except OSError as exc:
        errors.append(ValidationError("io-error", f"Cannot read file: {exc}"))
    return errors


def _validate_sdist_entries(names: list[str], read_text) -> list[ValidationError]:
    """Validate top-level layout, forbidden dirs, and secrets in an sdist."""
    errors: list[ValidationError] = []
    cleaned = [name for name in names if name]
    top = _top_level_parts(cleaned)
    if len(top) == 1:
        only = next(iter(top))
        if SDIST_ALLOWED_ROOT_DIR.fullmatch(only):
            prefix = only + "/"
            child_parts: set[str] = set()
            for name in cleaned:
                if not name.startswith(prefix):
                    continue
                rest = name[len(prefix):]
                if rest:
                    child_parts.add(rest.split("/")[0])
            for part in sorted(child_parts):
                if part in SDIST_FORBIDDEN_TOP_DIRS:
                    errors.append(ValidationError(
                        "forbidden-top-level",
                        f"Sdist contains forbidden top-level directory '{part}/'",
                    ))
                elif part not in SDIST_ALLOWED_ENTRIES:
                    errors.append(ValidationError(
                        "unexpected-sdist-top-level",
                        f"Sdist contains unexpected top-level entry '{part}'",
                    ))
            errors.extend(_check_secrets(cleaned, read_text))
            return errors

    for part in sorted(top):
        if part in SDIST_FORBIDDEN_TOP_DIRS:
            errors.append(ValidationError(
                "forbidden-top-level",
                f"Sdist contains forbidden top-level directory '{part}/'",
            ))
        elif part not in SDIST_ALLOWED_ENTRIES:
            errors.append(ValidationError(
                "unexpected-sdist-top-level",
                f"Sdist contains unexpected top-level entry '{part}'",
            ))
    errors.extend(_check_secrets(cleaned, read_text))
    return errors


def validate_sdist(path: Path) -> list[ValidationError]:
    """Validate an sdist file (tar.gz or zip)."""
    errors: list[ValidationError] = []
    name_lower = path.name.lower()
    if name_lower.endswith(".zip"):
        return _validate_sdist_zip(path)
    if name_lower.endswith((".tar.gz", ".tgz")):
        return _validate_sdist_tarball(path)
    errors.append(ValidationError("unsupported-format", f"Unsupported sdist format: {path.name}"))
    return errors


def _validate_sdist_zip(path: Path) -> list[ValidationError]:
    """Validate an sdist .zip file."""
    errors: list[ValidationError] = []
    try:
        with zipfile.ZipFile(path, "r") as zf:
            namelist = zf.namelist()
            errors.extend(
                _validate_sdist_entries(
                    namelist, lambda name: _read_text_entry(zf, name)
                )
            )
    except zipfile.BadZipFile:
        errors.append(ValidationError("invalid-zip", f"File is not a valid zip: {path}"))
    except OSError as exc:
        errors.append(ValidationError("io-error", f"Cannot read file: {exc}"))
    return errors


def _validate_sdist_tarball(path: Path) -> list[ValidationError]:
    """Validate an sdist .tar.gz or .tgz file."""
    errors: list[ValidationError] = []
    try:
        with tarfile.open(path, "r:gz") as tf:
            members = tf.getmembers()
            names = [member.name for member in members]
            files = {member.name: member for member in members if member.isfile()}

            def read_text(name: str) -> str | None:
                member = files.get(name)
                if member is None or member.size > MAX_TEXT_BYTES:
                    return None
                handle = tf.extractfile(member)
                if handle is None:
                    return None
                try:
                    return handle.read().decode("utf-8", errors="replace")
                except (OSError, tarfile.TarError):
                    return None

            errors.extend(_validate_sdist_entries(names, read_text))
    except tarfile.TarError as exc:
        errors.append(ValidationError("invalid-tar", f"File is not a valid tar archive: {exc}"))
    except OSError as exc:
        errors.append(ValidationError("io-error", f"Cannot read file: {exc}"))
    return errors


def _write_zip(path: Path, entries: dict[str, str]) -> None:
    with zipfile.ZipFile(path, "w") as zf:
        for name, data in entries.items():
            zf.writestr(name, data)


def _write_tar(path: Path, entries: dict[str, str]) -> None:
    with tarfile.open(path, "w:gz") as tf:
        for name, data in entries.items():
            payload = data.encode("utf-8")
            info = tarfile.TarInfo(name)
            info.size = len(payload)
            tf.addfile(info, io.BytesIO(payload))


def self_test() -> int:
    failures: list[str] = []

    def expect(condition: bool, message: str) -> None:
        if not condition:
            failures.append(message)

    wheel_entries = {
        "eggfetch/__init__.py": "__version__ = '1.0'\n",
        "eggfetch/__init__.pyi": "",
        "eggfetch/_native.pyi": "",
        "eggfetch/py.typed": "",
        "eggfetch-1.0.dist-info/METADATA": (
            "Metadata-Version: 2.1\nName: eggfetch\nVersion: 1.0\n"
        ),
        "eggfetch-1.0.dist-info/WHEEL": "Wheel-Version: 1.0\n",
        "eggfetch-1.0.dist-info/RECORD": "",
    }
    sdist_entries = {
        "eggfetch-1.0/PKG-INFO": (
            "Metadata-Version: 2.1\nName: eggfetch\nVersion: 1.0\n"
        ),
        "eggfetch-1.0/pyproject.toml": "[project]\nname = 'eggfetch'\n",
        "eggfetch-1.0/crates/eggfetch-core/src/lib.rs": "pub fn ok() {}\n",
        "eggfetch-1.0/python/eggfetch/__init__.py": "",
        "eggfetch-1.0/crates/eggfetch-core/tests/fixture.rs": (
            'let password = "fake-test-value";\n'
        ),
    }

    with tempfile.TemporaryDirectory(prefix="eggfetch-package-content-") as tmp:
        root = Path(tmp)
        good_wheel = root / "eggfetch-1.0-py3-none-any.whl"
        _write_zip(good_wheel, wheel_entries)
        expect(not validate_wheel(good_wheel), "valid wheel rejected")

        bad_wheel_entries = dict(wheel_entries)
        bad_wheel_entries.update({
            "eggfetch_evil/__init__.py": "",
            "eggfetch_evil.pyi": "",
            "eggfetch-1.0.dist-info.bak/METADATA": "",
            "tests/test_x.py": "",
        })
        bad_wheel = root / "bad.whl"
        _write_zip(bad_wheel, bad_wheel_entries)
        messages = [str(err) for err in validate_wheel(bad_wheel)]
        for part in ("eggfetch_evil", "eggfetch_evil.pyi", "eggfetch-1.0.dist-info.bak"):
            expect(
                any(part in message for message in messages),
                f"wheel accepted unexpected top-level entry {part!r}: {messages}",
            )
        expect(
            any("forbidden-top-level" in message for message in messages),
            f"wheel accepted tests/ directory: {messages}",
        )

        leak_entries = dict(wheel_entries)
        leak_entries["eggfetch/leak.py"] = 'password = "hunter2"\n'
        leak_wheel = root / "leak.whl"
        _write_zip(leak_wheel, leak_entries)
        messages = [str(err) for err in validate_wheel(leak_wheel)]
        expect(
            any("secret-or-path" in message for message in messages),
            f"wheel credential not detected: {messages}",
        )

        unquoted_cases = {
            "password": "password = hunter2\n",
            "token": "TOKEN=supersecret\n",
            "secret_colon": "secret: topsecret\n",
            "prefixed": "DB_PASSWORD=hunter2\n",
            "exported": "export API_TOKEN=supersecret\n",
            "quoted_colon": 'secret: "hunter2"\n',
        }
        for label, line in unquoted_cases.items():
            case_entries = dict(wheel_entries)
            case_entries["eggfetch/leak.py"] = line
            case_wheel = root / f"leak-{label}.whl"
            _write_zip(case_wheel, case_entries)
            case_messages = [str(err) for err in validate_wheel(case_wheel)]
            expect(
                any("secret-or-path" in message for message in case_messages),
                f"wheel unquoted credential not detected ({label}): {case_messages}",
            )

        clean_entries = dict(wheel_entries)
        clean_entries["eggfetch/clean.py"] = (
            'password = entry.get("password", "")\n'
            "password = pwd\n"
            "let password = parts[2];\n"
            "password: str,\n"
            "password: The password credential.\n"
            'password = _quote(kwargs.pop("password", "") or "", _PASSWORD_SAFE)\n'
        )
        clean_wheel = root / "clean.whl"
        _write_zip(clean_wheel, clean_entries)
        clean_messages = [str(err) for err in validate_wheel(clean_wheel)]
        expect(
            not clean_messages,
            f"allowlisted credential false positives: {clean_messages}",
        )

        env_entries = dict(wheel_entries)
        env_entries["eggfetch/leak.env"] = "PASSWORD=hunter2\n"
        env_wheel = root / "env-leak.whl"
        _write_zip(env_wheel, env_entries)
        env_messages = [str(err) for err in validate_wheel(env_wheel)]
        expect(
            any("secret-or-path" in message for message in env_messages),
            f"wheel .env credential not detected: {env_messages}",
        )

        good_tar = root / "eggfetch-1.0.tar.gz"
        _write_tar(good_tar, sdist_entries)
        expect(not validate_sdist(good_tar), "valid tar sdist rejected")

        good_zip = root / "eggfetch-1.0.zip"
        _write_zip(good_zip, sdist_entries)
        expect(not validate_sdist(good_zip), "valid zip sdist rejected")

        bad_entries = dict(sdist_entries)
        bad_entries["eggfetch-1.0/evil/secret.py"] = "x = 1\n"
        bad_entries["eggfetch-1.0/crates/eggfetch-core/src/lib.rs"] = (
            'pub const P: &str = "/home/runner/secret";\n'
        )
        bad_tar = root / "bad.tar.gz"
        _write_tar(bad_tar, bad_entries)
        messages = [str(err) for err in validate_sdist(bad_tar)]
        expect(
            any("unexpected-sdist-top-level" in message for message in messages),
            f"tar sdist accepted unexpected entry: {messages}",
        )
        expect(
            any("secret-or-path" in message for message in messages),
            f"tar sdist local path not detected: {messages}",
        )

        zip_secret = dict(sdist_entries)
        zip_secret["eggfetch-1.0/python/eggfetch/leak.py"] = 'password = "hunter2"\n'
        bad_zip = root / "bad.zip"
        _write_zip(bad_zip, zip_secret)
        messages = [str(err) for err in validate_sdist(bad_zip)]
        expect(
            any("secret-or-path" in message for message in messages),
            f"zip sdist credential not detected: {messages}",
        )

    if failures:
        for failure in failures:
            print(f"FAIL: {failure}", file=sys.stderr)
        return 1
    print("Package content validator self-test passed")
    return 0


def main() -> None:
    if len(sys.argv) == 2 and sys.argv[1] == "--self-test":
        sys.exit(self_test())

    parser = argparse.ArgumentParser(
        description="Validate built wheel/sdist packages for forbidden content",
    )
    parser.add_argument(
        "package",
        help="Path to a wheel (.whl) or sdist (.tar.gz, .zip) file",
    )
    args = parser.parse_args()
    path = Path(args.package).resolve()

    if not path.exists():
        print(f"ERROR: File not found: {path}", file=sys.stderr)
        sys.exit(1)

    name_lower = path.name.lower()
    is_wheel = name_lower.endswith(".whl")
    is_sdist = name_lower.endswith((".tar.gz", ".tgz", ".zip"))

    if not is_wheel and not is_sdist:
        print(f"ERROR: Unrecognized package format: {path.name}", file=sys.stderr)
        print("Expected .whl, .tar.gz, .tgz, or .zip", file=sys.stderr)
        sys.exit(1)

    kind = "wheel" if is_wheel else "sdist"
    print(f"Validating {kind}: {path.name}")

    if is_wheel:
        errors = validate_wheel(path)
    else:
        errors = validate_sdist(path)

    if errors:
        print(f"\nFAILED: {len(errors)} issue(s) found:\n", file=sys.stderr)
        for err in errors:
            print(f"  {err}", file=sys.stderr)
        sys.exit(1)
    else:
        print("PASSED: All checks passed")
        sys.exit(0)


if __name__ == "__main__":
    main()
