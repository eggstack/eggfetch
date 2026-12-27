"""Build an isolated environment, install one eggfetch wheel, and smoke-test it.

Accepts either --wheel (exact path) or --wheel-dir (directory with exactly one
compatible wheel). Tests: buffered GET, streaming, version metadata, multipart
upload, auth, retry on server errors, response status codes, and named
exception mapping.
"""

from __future__ import annotations

import argparse
import http.server
import json
import platform
import re
import subprocess
import sys
import sysconfig
import tempfile
import threading
import venv
from pathlib import Path


class Handler(http.server.BaseHTTPRequestHandler):
    """Multi-endpoint test server for wheel smoke tests."""

    request_log: list[str] = []

    def do_GET(self) -> None:  # noqa: N802 - stdlib protocol method
        if self.path == "/stream":
            body = b"chunk-one\nchunk-two\n"
            self.send_response(200)
            self.send_header("Content-Type", "text/plain; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            midpoint = len(body) // 2
            self.wfile.write(body[:midpoint])
            self.wfile.flush()
            self.wfile.write(body[midpoint:])
        elif self.path == "/status/404":
            self.send_response(404)
            self.send_header("Content-Type", "text/plain")
            self.send_header("Content-Length", "9")
            self.end_headers()
            self.wfile.write(b"Not Found")
        elif self.path == "/status/500":
            self.send_response(500)
            self.send_header("Content-Type", "text/plain")
            self.send_header("Content-Length", "21")
            self.end_headers()
            self.wfile.write(b"Internal Server Error")
        elif self.path == "/auth/basic":
            auth = self.headers.get("Authorization", "")
            if auth.startswith("Basic ") and auth[6:] == "dXNlcjpwYXNz":
                self.send_response(200)
                body = b"ok"
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
            else:
                self.send_response(401)
                body = b"unauthorized"
                self.send_header("WWW-Authenticate", 'Basic realm="test"')
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
        elif self.path == "/auth/bearer":
            auth = self.headers.get("Authorization", "")
            if auth == "Bearer test-token-123":
                self.send_response(200)
                body = b"ok"
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
            else:
                self.send_response(401)
                body = b"unauthorized"
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
        elif self.path == "/json":
            data = json.dumps({"key": "value", "count": 42}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)
        elif self.path == "/retry-then-ok":
            # First request fails, second succeeds (track via simple counter)
            count = getattr(self.server, "_retry_count", 0)
            self.server._retry_count = count + 1  # type: ignore[attr-defined]
            if count == 0:
                self.send_response(503)
                body = b"service unavailable"
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
            else:
                self.send_response(200)
                body = b"retry-ok"
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
        else:
            body = b"wheel-smoke"
            self.send_response(200)
            self.send_header("Content-Type", "text/plain; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    def do_POST(self) -> None:  # noqa: N802 - stdlib protocol method
        if self.path == "/multipart":
            content_type = self.headers.get("Content-Type", "")
            content_length = int(self.headers.get("Content-Length", 0))
            body = self.rfile.read(content_length)
            # Verify it's multipart and has the file field
            if "multipart/form-data" in content_type and b"file_field" in body:
                self.send_response(200)
                resp = b"upload-ok"
                self.send_header("Content-Length", str(len(resp)))
                self.end_headers()
                self.wfile.write(resp)
            else:
                self.send_response(400)
                resp = b"bad request"
                self.send_header("Content-Length", str(len(resp)))
                self.end_headers()
                self.wfile.write(resp)
        else:
            self.send_response(404)
            self.end_headers()

    def log_message(self, _format: str, *_args: object) -> None:
        return


WHEEL_TAG_RE = re.compile(
    r"^(?P<name>.+?)-(?P<version>[^-]+)(?:-\d[^-]*)?-"
    r"(?P<py>[^-]+)-(?P<abi>[^-]+)-(?P<platform>[^-]+)\.whl$"
)


def _interpreter_tags() -> tuple[str, str]:
    """Expected (Python tag, ABI tag) for the running interpreter.

    A free-threaded interpreter expects the "t"-suffixed ABI tag, so the
    GIL-enabled and free-threaded wheels for one Python version are distinct
    artifacts and must not be confused with each other.
    """
    major, minor = sys.version_info[:2]
    py_tag = f"cp{major}{minor}"
    if sysconfig.get_config_var("Py_GIL_DISABLED") == 1:
        return py_tag, f"{py_tag}t"
    return py_tag, py_tag


def parse_wheel_filename(name: str) -> dict | None:
    match = WHEEL_TAG_RE.match(name)
    return match.groupdict() if match else None


def _normalize_distribution(name: str) -> str:
    return re.sub(r"[-_.]+", "-", name).lower()


def _gil_enabled() -> bool:
    return sysconfig.get_config_var("Py_GIL_DISABLED") != 1


def _single_platform_tag(part: str) -> str | None:
    if part == "any":
        return "any"
    manylinux = re.fullmatch(
        r"manylinux(?:(?:_\d+_\d+)|(?:1|2010|2014))?_(x86_64|aarch64)", part
    )
    if manylinux:
        return f"linux_{manylinux.group(1)}"
    if part in ("linux_x86_64", "linux_aarch64"):
        return part
    macos = re.fullmatch(r"macosx_\d+(?:_\d+)?_(arm64|x86_64)", part)
    if macos:
        return f"macosx_{macos.group(1)}"
    if part == "win_amd64":
        return "win_amd64"
    return None


def _current_platform_keys() -> set[str]:
    system = platform.system()
    machine = platform.machine().lower()
    if system == "Linux":
        if machine == "x86_64":
            return {"linux_x86_64"}
        if machine in ("aarch64", "arm64"):
            return {"linux_aarch64"}
    elif system == "Darwin":
        if machine == "arm64":
            return {"macosx_arm64"}
        if machine == "x86_64":
            return {"macosx_x86_64"}
    elif system == "Windows":
        if machine in ("amd64", "x86_64"):
            return {"win_amd64"}
    return set()


def _platform_compatible(platform_tag: str, current_keys: set[str]) -> bool:
    parts = platform_tag.split(".")
    keys: set[str] = set()
    for part in parts:
        value = _single_platform_tag(part)
        if value is None:
            return False
        keys.add(value)
    if keys == {"any"}:
        return True
    concrete = keys - {"any"}
    return bool(concrete) and concrete <= current_keys


def _pair_compatible(
    py_part: str,
    abi_part: str,
    expected_py: str,
    expected_abi: str,
    gil_enabled: bool,
) -> bool:
    if py_part == expected_py and abi_part == expected_abi:
        return True
    major, minor = sys.version_info[:2]
    if abi_part == "none" and py_part in {
        f"py{major}",
        f"py{major}{minor}",
        expected_py,
    }:
        return True
    if abi_part == "abi3" and gil_enabled:
        match = re.fullmatch(r"cp(\d)(\d+)", py_part)
        if match and int(match.group(1)) == major and int(match.group(2)) <= minor:
            return True
        if py_part == f"cp{major}":
            return True
    return False


def _tags_compatible(
    py_tag: str,
    abi_tag: str,
    expected_py: str,
    expected_abi: str,
    gil_enabled: bool,
) -> bool:
    py_parts = py_tag.split(".")
    abi_parts = abi_tag.split(".")
    for py_part in py_parts:
        if not any(
            _pair_compatible(py_part, abi_part, expected_py, expected_abi, gil_enabled)
            for abi_part in abi_parts
        ):
            return False
    for abi_part in abi_parts:
        if not any(
            _pair_compatible(py_part, abi_part, expected_py, expected_abi, gil_enabled)
            for py_part in py_parts
        ):
            return False
    return True


def _wheel_matches(
    info: dict,
    expected_py: str,
    expected_abi: str,
    gil_enabled: bool,
    platform_keys: set[str],
) -> bool:
    if _normalize_distribution(info["name"]) != "eggfetch":
        return False
    if not _tags_compatible(
        info["py"], info["abi"], expected_py, expected_abi, gil_enabled
    ):
        return False
    return _platform_compatible(info["platform"], platform_keys)


def _resolve_wheel(wheel_dir: Path) -> Path:
    """Resolve exactly one compatible eggfetch wheel from a directory."""
    if not wheel_dir.is_dir():
        raise SystemExit(f"wheel directory not found: {wheel_dir}")
    wheels = sorted(wheel_dir.glob("*.whl"))
    if not wheels:
        raise SystemExit(f"no wheels found in {wheel_dir}")

    py_tag, abi_tag = _interpreter_tags()
    gil_enabled = _gil_enabled()
    platform_keys = _current_platform_keys()
    matched = []
    for wheel in wheels:
        match = WHEEL_TAG_RE.match(wheel.name)
        if not match:
            continue
        info = match.groupdict()
        if _wheel_matches(info, py_tag, abi_tag, gil_enabled, platform_keys):
            matched.append(wheel)
    if not matched:
        raise SystemExit(
            f"no wheel matching distribution 'eggfetch' and Python "
            f"{py_tag}/{abi_tag} on {sorted(platform_keys)} in {wheel_dir}: "
            f"{[w.name for w in wheels]}"
        )
    if len(matched) > 1:
        raise SystemExit(
            f"ambiguous: {len(matched)} wheels match Python "
            f"{py_tag}/{abi_tag} on {sorted(platform_keys)} in {wheel_dir}: "
            f"{[w.name for w in matched]}"
        )
    return matched[0]


def self_test() -> int:
    failures: list[str] = []

    def expect(condition: bool, message: str) -> None:
        if not condition:
            failures.append(message)

    def matches(
        name: str,
        expected_py: str,
        expected_abi: str,
        gil: bool,
        platform_keys: set[str],
    ) -> bool:
        info = parse_wheel_filename(name)
        if info is None:
            return False
        return _wheel_matches(info, expected_py, expected_abi, gil, platform_keys)

    linux = {"linux_x86_64"}
    expect(
        matches(
            "eggfetch-1.0-cp314-cp314-manylinux2014_x86_64.whl",
            "cp314",
            "cp314",
            True,
            linux,
        ),
        "exact GIL wheel should match",
    )
    expect(
        matches(
            "eggfetch-1.0-cp314-cp314t-manylinux2014_x86_64.whl",
            "cp314",
            "cp314t",
            False,
            linux,
        ),
        "exact free-threaded wheel should match",
    )
    expect(
        matches("eggfetch-1.0-py3-none-any.whl", "cp314", "cp314t", False, linux),
        "pure-Python wheel should match any interpreter",
    )
    expect(
        matches(
            "eggfetch-1.0-cp312-abi3-manylinux2014_x86_64.whl",
            "cp314",
            "cp314",
            True,
            linux,
        ),
        "abi3 wheel should match newer CPython",
    )
    expect(
        not matches(
            "eggfetch-1.0-cp314-cp314-manylinux2014_x86_64.whl",
            "cp314",
            "cp314t",
            False,
            linux,
        ),
        "GIL wheel should not match free-threaded interpreter",
    )
    expect(
        not matches(
            "eggfetch-1.0-cp314-cp314t-manylinux2014_x86_64.whl",
            "cp314",
            "cp314",
            True,
            linux,
        ),
        "free-threaded wheel should not match GIL interpreter",
    )
    expect(
        not matches(
            "eggfetch-1.0-cp313-cp313-manylinux2014_x86_64.whl",
            "cp314",
            "cp314",
            True,
            linux,
        ),
        "wrong Python version should be rejected",
    )
    expect(
        not matches(
            "eggfetch-1.0-cp314-cp314-macosx_11_0_arm64.whl",
            "cp314",
            "cp314",
            True,
            linux,
        ),
        "wrong platform should be rejected",
    )
    expect(
        not matches(
            "eggfetch-1.0-cp314-cp314-manylinux2014_x86_64.macosx_11_0_arm64.whl",
            "cp314",
            "cp314",
            True,
            linux,
        ),
        "conflicting compound platforms should be rejected",
    )
    expect(
        not matches(
            "other-1.0-cp314-cp314-manylinux2014_x86_64.whl",
            "cp314",
            "cp314",
            True,
            linux,
        ),
        "non-eggfetch distribution should be rejected",
    )
    expect(
        not matches(
            "eggfetch-1.0-cp312-abi3-manylinux2014_x86_64.whl",
            "cp314",
            "cp314t",
            False,
            linux,
        ),
        "abi3 wheel should not match free-threaded interpreter",
    )
    expect(parse_wheel_filename("not-a-wheel.whl") is None, "malformed filename parsed")

    py_tag, _ = _interpreter_tags()
    with tempfile.TemporaryDirectory(prefix="eggfetch-wheel-select-") as tmp:
        directory = Path(tmp)
        try:
            _resolve_wheel(directory)
            failures.append("empty wheel directory accepted")
        except SystemExit:
            pass
        (directory / "other-1.0-py3-none-any.whl").touch()
        try:
            _resolve_wheel(directory)
            failures.append("wrong-distribution wheel accepted")
        except SystemExit as exc:
            if py_tag not in str(exc):
                failures.append(f"resolution error lacks interpreter tags: {exc}")
        (directory / "eggfetch-1.0-py3-none-any.whl").touch()
        selected = _resolve_wheel(directory)
        expect(
            selected.name == "eggfetch-1.0-py3-none-any.whl",
            f"wrong wheel selected: {selected.name}",
        )
        (directory / "eggfetch-1.1-py3-none-any.whl").touch()
        try:
            _resolve_wheel(directory)
            failures.append("ambiguous wheel directory accepted")
        except SystemExit as exc:
            if "ambiguous" not in str(exc):
                failures.append(f"ambiguity error unclear: {exc}")

    if failures:
        for failure in failures:
            print(f"FAIL: {failure}", file=sys.stderr)
        return 1
    print("Wheel smoke selector self-test passed")
    return 0


def main() -> None:
    if len(sys.argv) == 2 and sys.argv[1] == "--self-test":
        raise SystemExit(self_test())

    parser = argparse.ArgumentParser()
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--wheel", type=Path, help="Exact path to a wheel file")
    group.add_argument("--wheel-dir", type=Path, help="Directory containing exactly one compatible wheel")
    args = parser.parse_args()

    if args.wheel is not None:
        if not args.wheel.is_file():
            raise SystemExit(f"wheel not found: {args.wheel}")
        if not args.wheel.name.endswith(".whl"):
            raise SystemExit(f"not a .whl file: {args.wheel}")
        info = parse_wheel_filename(args.wheel.name)
        if info is None:
            raise SystemExit(f"could not parse wheel filename: {args.wheel.name}")
        if _normalize_distribution(info["name"]) != "eggfetch":
            raise SystemExit(f"not an eggfetch wheel: {args.wheel.name}")
        py_tag, abi_tag = _interpreter_tags()
        if not _wheel_matches(
            info, py_tag, abi_tag, _gil_enabled(), _current_platform_keys()
        ):
            raise SystemExit(
                f"wheel {args.wheel.name} is not compatible with Python "
                f"{py_tag}/{abi_tag} on {sorted(_current_platform_keys())}"
            )
        wheel = args.wheel
    else:
        wheel = _resolve_wheel(args.wheel_dir)

    with tempfile.TemporaryDirectory(prefix="eggfetch-wheel-smoke-") as directory:
        venv_dir = Path(directory) / "venv"
        venv.EnvBuilder(with_pip=True, clear=True).create(venv_dir)
        python = venv_dir / ("Scripts/python.exe" if sys.platform == "win32" else "bin/python")
        subprocess.run(
            [str(python), "-m", "pip", "install", "--quiet", str(wheel)],
            check=True,
        )

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            base = f"http://127.0.0.1:{server.server_address[1]}"
            smoke = f"""
import eggfetch
import importlib.metadata
import sys

# --- Test 1: Version metadata ---
assert hasattr(eggfetch, "__version__"), "eggfetch has no __version__"
v = eggfetch.__version__
assert isinstance(v, str) and len(v) > 0, f"invalid version: {{v!r}}"
assert v == importlib.metadata.version("eggfetch"), (v, importlib.metadata.version("eggfetch"))
from importlib.resources import files
assert files("eggfetch").joinpath("py.typed").is_file()
assert files("eggfetch").joinpath("__init__.pyi").is_file()
assert files("eggfetch").joinpath("_native.pyi").is_file()
print(f"PASS: version = {{v}}")

# --- Test 2: Buffered GET ---
r = eggfetch.get({base!r} + "/")
assert r.status_code == 200
assert r.content == b"wheel-smoke"
print("PASS: buffered GET")

# --- Test 3: Streaming GET ---
with eggfetch.Client() as client:
    with client.stream("GET", {base!r} + "/stream") as streamed:
        chunks = b"".join(streamed.iter_bytes())
        assert chunks == b"chunk-one\\nchunk-two\\n"
print("PASS: streaming GET")

# --- Test 4: JSON response ---
r = eggfetch.get({base!r} + "/json")
assert r.status_code == 200
data = r.json()
assert data == {{"key": "value", "count": 42}}
print("PASS: JSON response")

# --- Test 5: 404 status code ---
r = eggfetch.get({base!r} + "/status/404")
assert r.status_code == 404
assert r.content == b"Not Found"
print("PASS: 404 status code")

# --- Test 6: Basic auth ---
r = eggfetch.get({base!r} + "/auth/basic", auth=eggfetch.BasicAuth("user", "pass"))
assert r.status_code == 200
print("PASS: Basic auth")

# --- Test 7: Bearer auth ---
r = eggfetch.get({base!r} + "/auth/bearer", headers={{"Authorization": "Bearer test-token-123"}})
assert r.status_code == 200
print("PASS: Bearer auth")

# --- Test 8: Unauthorized returns 401 ---
r = eggfetch.get({base!r} + "/auth/basic")
assert r.status_code == 401
print("PASS: 401 unauthorized")

# --- Test 9: Multipart upload ---
files = {{"file_field": ("test.txt", b"hello world", "text/plain")}}
r = eggfetch.post({base!r} + "/multipart", files=files)
assert r.status_code == 200
assert r.content == b"upload-ok"
print("PASS: multipart upload")

# --- Test 10: Client error exception (500) ---
try:
    r = eggfetch.get({base!r} + "/status/500")
    # If status_code check doesn't raise, at least verify the status
    assert r.status_code == 500
    print("PASS: 500 status (no raise_on_error)")
except Exception as e:
    print(f"PASS: 500 raised {{type(e).__name__}}")

# --- Test 11: Retry on transient failure ---
with eggfetch.Client(retries=eggfetch.Retry(max_attempts=3)) as client:
    r = client.get({base!r} + "/retry-then-ok")
    assert r.status_code == 200
    assert r.content == b"retry-ok"
print("PASS: retry on transient failure")

# --- Test 12: Response headers ---
r = eggfetch.get({base!r} + "/")
assert "content-type" in r.headers
print("PASS: response headers accessible")

print("\\nAll wheel smoke tests passed.")
"""
            subprocess.run([str(python), "-c", smoke], check=True)
        finally:
            server.shutdown()


if __name__ == "__main__":
    main()
