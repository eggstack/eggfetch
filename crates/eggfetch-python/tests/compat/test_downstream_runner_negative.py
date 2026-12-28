"""Meta-tests verifying fail-closed behavior for the downstream runners."""

from __future__ import annotations

import hashlib
import importlib.util
import json
import os
import socket
import subprocess
import sys
import zipfile
from pathlib import Path
from urllib.parse import unquote, urlparse

import pytest

try:
    import tomllib
except ModuleNotFoundError:
    import tomli as tomllib

SCRIPTS_DIR = Path(__file__).resolve().parents[4] / "scripts"
MANIFEST_DIR = Path(__file__).resolve().parents[4] / "compat" / "downstream"
MANIFEST_PATH = MANIFEST_DIR / "manifest.toml"
ISOLATED_RUNNER = SCRIPTS_DIR / "run_isolated_downstream.py"
DOWNSTREAM_RUNNER = SCRIPTS_DIR / "run_downstream_compat.py"

HTTPX_SHIM_INIT = """__eggfetch_shim__ = True


class Client:
    pass


class AsyncClient:
    pass


Client.__module__ = "eggfetch.compat.httpx._client"
AsyncClient.__module__ = "eggfetch.compat.httpx._client"
"""


def _load_script_module(name: str, path: Path):
    if str(SCRIPTS_DIR) not in sys.path:
        sys.path.insert(0, str(SCRIPTS_DIR))
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def _sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def _write_wheel(path: Path, dist_name: str, version: str, files: dict[str, str]) -> None:
    dist_info = f"{dist_name}-{version}.dist-info"
    entries = dict(files)
    entries[f"{dist_info}/METADATA"] = (
        f"Metadata-Version: 2.1\nName: {dist_name}\nVersion: {version}\n"
    )
    entries[f"{dist_info}/WHEEL"] = (
        "Wheel-Version: 1.0\nGenerator: test\nRoot-Is-Purelib: true\nTag: py3-none-any\n"
    )
    entries[f"{dist_info}/RECORD"] = ""
    with zipfile.ZipFile(path, "w") as zf:
        for name, payload in entries.items():
            zf.writestr(name, payload)


def _make_bundle(root: Path, *, absolute_paths: bool = False) -> tuple[Path, Path]:
    wheels_dir = root / "wheels"
    wheels_dir.mkdir()
    egg_wheel = wheels_dir / "eggfetch-0.1.0-py3-none-any.whl"
    httpx_wheel = wheels_dir / "httpx-0.28.1-py3-none-any.whl"
    _write_wheel(egg_wheel, "eggfetch", "0.1.0", {"eggfetch/__init__.py": ""})
    _write_wheel(httpx_wheel, "httpx", "0.28.1", {"httpx/__init__.py": HTTPX_SHIM_INIT})
    egg_path = str(egg_wheel) if absolute_paths else "wheels/eggfetch-0.1.0-py3-none-any.whl"
    httpx_path = (
        str(httpx_wheel) if absolute_paths else "wheels/httpx-0.28.1-py3-none-any.whl"
    )
    manifest = {
        "schema_version": 3,
        "artifacts": [
            {
                "role": "eggfetch",
                "relative_path": egg_path,
                "sha256": _sha256(egg_wheel),
                "version": "0.1.0",
            },
            {
                "role": "httpx-controlled-replacement",
                "relative_path": httpx_path,
                "sha256": _sha256(httpx_wheel),
                "version": "0.28.1",
            },
        ],
    }
    manifest_path = root / "artifact-manifest.json"
    manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
    return manifest_path, root


@pytest.fixture
def bundle(tmp_path: Path) -> tuple[Path, Path]:
    return _make_bundle(tmp_path)


def _run_json(script: Path, args: list[str], *, timeout: int = 240) -> tuple[int, dict]:
    result = subprocess.run(
        [sys.executable, str(script), *args],
        capture_output=True,
        text=True,
        timeout=timeout,
    )
    assert "unrecognized arguments" not in result.stderr, (
        f"runner rejected supported arguments: {result.stderr[:500]}"
    )
    stdout = result.stdout.strip()
    assert stdout, f"runner emitted no JSON (rc={result.returncode}): {result.stderr[:500]}"
    try:
        parsed = json.loads(stdout)
    except json.JSONDecodeError as exc:
        raise AssertionError(
            f"runner output was not JSON: {stdout[:500]!r} stderr={result.stderr[:500]!r}"
        ) from exc
    assert isinstance(parsed, dict)
    return result.returncode, parsed


def _run_isolated(
    package: str, bundle_paths: tuple[Path, Path], *extra: str, timeout: int = 60
) -> tuple[int, dict]:
    _manifest, root = bundle_paths
    args = [
        "--package",
        package,
        "--bundle-root",
        str(root),
        "--timeout",
        str(timeout),
        *extra,
    ]
    return _run_json(ISOLATED_RUNNER, args, timeout=timeout + 120)


def _run_downstream(
    manifest_path: Path, *extra: str, timeout: int = 60
) -> tuple[int, dict]:
    args = [
        "--artifact-manifest",
        str(manifest_path),
        "--timeout",
        str(timeout),
        *extra,
    ]
    return _run_json(DOWNSTREAM_RUNNER, args, timeout=timeout + 120)


def _custom_manifest(root: Path, fields: dict[str, str]) -> Path:
    lines = [
        "[portfolio]",
        'schema-version = "3"',
        'status = "phase-8"',
        "[[package]]",
        'name = "demo"',
        'version = "1.0.0"',
        'license = "MIT"',
        'category = "sdk-sync-client"',
        'rationale = "fixture"',
        'usage = "required"',
        'test-subset = "unit"',
        "expected-network-isolation = true",
        "optional-dependencies = []",
        "known-incompatibilities = []",
        'test-command = "pytest -q tests/test_demo.py"',
        "min-tests = 1",
        'source-type = "pypi"',
        'source-locator = "demo==1.0.0"',
        'network-policy = "isolated"',
        "min-collected = 0",
        "min-passed = 0",
        "max-skipped = 0",
        "max-xfailed = 0",
        "timeout = 30",
        "category-ids = []",
        "release-blocking = false",
        'update-owner = "test"',
        'review-cadence = "test"',
        "public-httpx-api = []",
        'install-command = "pip install demo==1.0.0"',
        'test-working-dir = "."',
        'test-result-format = "exit-code"',
    ]
    for key, value in fields.items():
        lines.append(f"{key} = {json.dumps(value)}")
    path = root / "manifest.toml"
    path.write_text("\n".join(lines) + "\n", encoding="utf-8")
    return path


class TestManifestSourcePins:
    def _packages(self) -> list[dict]:
        with open(MANIFEST_PATH, "rb") as handle:
            data = tomllib.load(handle)
        return data.get("package", [])

    def test_manifest_schema_version_is_supported(self):
        with open(MANIFEST_PATH, "rb") as handle:
            data = tomllib.load(handle)
        assert data["portfolio"]["schema-version"] in ("2", "3")
        assert data["portfolio"]["status"] in ("phase-6", "phase-7", "phase-8")

    def test_every_package_has_bound_source_pin(self):
        errors = []
        for pkg in self._packages():
            name = pkg.get("name", "<unnamed>")
            url = pkg.get("source-url", "")
            filename = pkg.get("source-filename", "")
            source_hash = pkg.get("source-hash", "")
            if not url or not filename or not source_hash:
                errors.append(f"{name}: missing source-url/source-filename/source-hash")
                continue
            if any(ch.isspace() for ch in url):
                errors.append(f"{name}: source-url contains whitespace: {url!r}")
            parsed = urlparse(url)
            if parsed.scheme != "https" or parsed.netloc != "files.pythonhosted.org":
                errors.append(f"{name}: unexpected source-url host: {url!r}")
            basename = Path(unquote(parsed.path)).name
            if basename != filename:
                errors.append(f"{name}: basename {basename!r} != {filename!r}")
            if len(source_hash) != 64 or any(c not in "0123456789abcdef" for c in source_hash):
                errors.append(f"{name}: invalid source-hash {source_hash!r}")
        assert not errors, "\n".join(errors)

    def test_pydantic_uses_pure_python_wheel(self):
        packages = {pkg["name"]: pkg for pkg in self._packages()}
        pydantic = packages["pydantic"]
        assert pydantic["source-filename"] == "pydantic-2.10.0-py3-none-any.whl"
        assert pydantic["source-url"].endswith("/pydantic-2.10.0-py3-none-any.whl")

    def test_all_required_entries_have_source_metadata(self):
        errors = []
        for pkg in self._packages():
            if pkg.get("usage") != "required":
                continue
            for field in ("source-type", "source-locator", "source-filename", "source-url"):
                if not pkg.get(field):
                    errors.append(f"{pkg['name']}: missing {field}")
            cmd = pkg.get("test-command", "")
            if not cmd:
                errors.append(f"{pkg['name']}: missing test-command")
            elif "print" in cmd and "import" in cmd and "-c" in cmd and "assert" not in cmd:
                errors.append(f"{pkg['name']}: import-only test command")
        assert not errors, "\n".join(errors)

    def test_required_entries_have_category_ids(self):
        errors = []
        for pkg in self._packages():
            if pkg.get("usage") != "required":
                continue
            if not isinstance(pkg.get("category-ids"), list) or not pkg["category-ids"]:
                errors.append(f"{pkg['name']}: missing or empty category-ids")
        assert not errors, "\n".join(errors)


class TestIsolatedRunnerFailClosed:
    def test_unknown_package_via_bundle_root(self, bundle):
        rc, result = _run_isolated("nonexistent-pkg-xyz", bundle)
        assert rc == 3
        assert result["status"] == "error"
        assert result["diagnostic_code"] == "E001"
        assert result["diagnostic_name"] == "unknown-package"
        assert result["package"] == "nonexistent-pkg-xyz"
        assert "not found" in result["error"].lower()

    def test_unknown_package_via_absolute_artifact_manifest(self, tmp_path):
        manifest, root = _make_bundle(tmp_path, absolute_paths=True)
        args = [
            "--package",
            "nonexistent-pkg-xyz",
            "--artifact-manifest",
            str(manifest),
            "--timeout",
            "30",
        ]
        rc, result = _run_json(ISOLATED_RUNNER, args)
        assert rc == 3
        assert result["diagnostic_code"] == "E001"
        assert result["diagnostic_name"] == "unknown-package"

    def test_missing_artifact_manifest_path_fails(self, tmp_path):
        rc, result = _run_json(
            ISOLATED_RUNNER,
            [
                "--package",
                "httpx",
                "--artifact-manifest",
                str(tmp_path / "missing-artifact-manifest.json"),
            ],
        )
        assert rc == 2
        assert result["status"] == "error"
        assert "Artifact manifest not found" in result["message"]

    def test_artifact_manifest_hash_mismatch_fails(self, tmp_path):
        manifest_path, _root = _make_bundle(tmp_path)
        data = json.loads(manifest_path.read_text(encoding="utf-8"))
        data["artifacts"][0]["sha256"] = "0" * 64
        manifest_path.write_text(json.dumps(data), encoding="utf-8")
        args = [
            "--package",
            "httpx",
            "--artifact-manifest",
            str(manifest_path),
            "--bundle-root",
            str(tmp_path),
        ]
        rc, result = _run_json(ISOLATED_RUNNER, args)
        assert rc == 3
        assert result["diagnostic_code"] == "E016"
        assert result["diagnostic_name"] == "artifact-mismatch"
        assert "eggfetch wheel" in result["error"]

    def test_candidate_identity_missing_path_fails_closed(self, bundle, tmp_path):
        missing = tmp_path / "missing-identity.json"
        rc, result = _run_isolated("httpx", bundle, "--candidate-identity", str(missing))
        assert rc == 3
        assert result["status"] == "error"
        assert result["diagnostic_code"] == "E015"
        assert result["diagnostic_name"] == "identity-mismatch"
        assert "not found" in result["error"].lower()

    def test_candidate_identity_invalid_json_fails_closed(self, bundle, tmp_path):
        broken = tmp_path / "broken-identity.json"
        broken.write_text("{not json", encoding="utf-8")
        rc, result = _run_isolated("httpx", bundle, "--candidate-identity", str(broken))
        assert rc == 3
        assert result["diagnostic_code"] == "E015"
        assert result["diagnostic_name"] == "identity-mismatch"
        assert "Invalid candidate identity JSON" in result["error"]

    def test_candidate_identity_non_object_fails_closed(self, bundle, tmp_path):
        wrong = tmp_path / "wrong-identity.json"
        wrong.write_text("[]", encoding="utf-8")
        rc, result = _run_isolated("httpx", bundle, "--candidate-identity", str(wrong))
        assert rc == 3
        assert result["diagnostic_code"] == "E015"
        assert result["diagnostic_name"] == "identity-mismatch"
        assert "JSON object" in result["error"]

    def test_source_pin_missing_field_fails_closed(self, bundle, tmp_path):
        manifest, root = bundle
        _custom_manifest(
            root,
            {
                "source-url": (root / "wheels" / "demo-1.0.0-py3-none-any.whl").as_uri(),
                "source-hash": "a" * 64,
            },
        )
        args = [
            "--package",
            "demo",
            "--bundle-root",
            str(root),
            "--manifest",
            str(root / "manifest.toml"),
            "--timeout",
            "60",
        ]
        rc, result = _run_json(ISOLATED_RUNNER, args, timeout=240)
        assert rc == 3
        assert result["status"] == "source-pin-missing"
        assert result["diagnostic_code"] == "E017"
        assert result["diagnostic_name"] == "source-pin-missing"
        assert "source-filename" in result["source_hash_verification"]["error"]
        assert result["source_hash_verification"]["success"] is False


class TestIsolatedHelpers:
    def _module(self):
        return _load_script_module("isolated_runner_under_test", ISOLATED_RUNNER)

    def test_source_pin_validation_and_download(self, tmp_path):
        module = self._module()
        artifact = tmp_path / "demo-1.0.0-py3-none-any.whl"
        artifact.write_bytes(b"demo-wheel")
        good = {
            "name": "demo",
            "source-url": artifact.as_uri(),
            "source-filename": artifact.name,
            "source-hash": _sha256(artifact),
        }
        _pin, name, error = module.validate_source_pin(good)
        assert name == "" and error == ""
        cases = (
            ("missing-url", {"source-url": ""}, "source-pin-missing"),
            ("missing-filename", {"source-filename": ""}, "source-pin-missing"),
            ("missing-hash", {"source-hash": ""}, "source-pin-missing"),
            ("basename-mismatch", {"source-filename": "other.whl"}, "source-pin-mismatch"),
        )
        for label, patch, expected in cases:
            _, diag, detail = module.validate_source_pin({**good, **patch})
            assert diag == expected and detail, f"{label}: {diag} {detail}"
        work = tmp_path / "work"
        downloaded, diag, detail = module.download_and_verify_source(good, work, 10)
        assert downloaded is not None and not diag and not detail
        assert downloaded.read_bytes() == artifact.read_bytes()
        _, diag, _ = module.download_and_verify_source(
            {**good, "source-hash": "0" * 64}, work, 10
        )
        assert diag == "source-hash-mismatch"
        missing = tmp_path / "missing.whl"
        _, diag, _ = module.download_and_verify_source(
            {**good, "source-url": missing.as_uri(), "source-filename": missing.name},
            work,
            10,
        )
        assert diag == "source-download-failed"

    def test_network_guard_pythonpath_selection(self, tmp_path):
        module = self._module()
        venv_dir = tmp_path / "venv"
        (venv_dir / "lib" / "python3.12" / "site-packages").mkdir(parents=True)
        isolated = module.build_test_pythonpath(
            venv_dir, {"network-policy": "isolated"}
        )
        assert isolated and isolated[0].endswith("network-guard")
        assert (Path(isolated[0]) / "sitecustomize.py").exists()
        assert isolated[1].endswith("site-packages")
        network = module.build_test_pythonpath(
            venv_dir, {"network-policy": "network-required"}
        )
        assert len(network) == 1 and network[0].endswith("site-packages")

    def test_network_guard_blocks_external_and_allows_loopback(self, tmp_path):
        module = self._module()
        guard_dir = module.write_network_guard(tmp_path)
        server = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        try:
            server.bind(("127.0.0.1", 0))
            server.listen(1)
            port = server.getsockname()[1]
            child_script = f"""
import socket

def check_blocked(label, action):
    try:
        action()
    except Exception as exc:
        if "network isolation:" not in str(exc):
            raise SystemExit(f"{{label}} wrong error: {{exc!r}}")
    else:
        raise SystemExit(f"{{label}} was not blocked")

check_blocked("external-connect", lambda: socket.create_connection(("192.0.2.1", 80), timeout=1))
check_blocked("external-dns", lambda: socket.getaddrinfo("example.com", 80))
udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
try:
    check_blocked("external-sendto", lambda: udp.sendto(b"x", ("192.0.2.1", 53)))
finally:
    udp.close()
socket.getaddrinfo("localhost", {port})
conn = socket.create_connection(("127.0.0.1", {port}), timeout=2)
conn.close()
print("guard ok")
"""
            env = os.environ.copy()
            env["PYTHONPATH"] = str(guard_dir)
            result = subprocess.run(
                [sys.executable, "-c", child_script],
                capture_output=True,
                text=True,
                timeout=30,
                env=env,
            )
            assert result.returncode == 0, result.stderr
            assert "guard ok" in result.stdout
        finally:
            server.close()


class TestManifestValidation:
    def _valid_manifest(self) -> str:
        return """[portfolio]
schema-version = "3"
status = "phase-8"

[[package]]
name = "demo"
version = "1.0.0"
license = "MIT"
category = "sdk-sync-client"
rationale = "fixture"
usage = "required"
test-subset = "unit"
expected-network-isolation = true
optional-dependencies = []
known-incompatibilities = []
update-owner = "test"
review-cadence = "never"
min-tests = 1
test-command = "pytest tests"
source-type = "pypi"
source-locator = "demo==1.0.0"
source-filename = "demo-1.0.0-py3-none-any.whl"
source-url = "https://example.invalid/demo-1.0.0-py3-none-any.whl"
source-hash = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
python-versions = ">=3.8"
public-httpx-api = []
install-command = "pip install demo==1.0.0"
test-working-dir = "."
test-result-format = "exit-code"
min-collected = 0
min-passed = 0
max-skipped = 0
max-xfailed = 0
timeout = 30
network-policy = "isolated"
category-ids = ["sdk-sync-client"]
release-blocking = false
"""

    def _validate(self, tmp_path: Path, content: str):
        module = _load_script_module("downstream_compat_under_test", DOWNSTREAM_RUNNER)
        (tmp_path / "behavioral_fixtures").mkdir()
        manifest = tmp_path / "manifest.toml"
        manifest.write_text(content, encoding="utf-8")
        return module.validate_manifest(manifest)

    def test_valid_fixture_manifest(self, tmp_path):
        assert self._validate(tmp_path, self._valid_manifest())["status"] == "valid"

    @pytest.mark.parametrize(
        "old,new,expected",
        [
            (
                'source-filename = "demo-1.0.0-py3-none-any.whl"\n',
                "",
                "missing fields",
            ),
            (
                'source-url = "https://example.invalid/demo-1.0.0-py3-none-any.whl"',
                'source-url = "https://example.invalid/other-1.0.0-py3-none-any.whl"',
                "source-url basename",
            ),
        ],
    )
    def test_invalid_source_pin_rejected(self, tmp_path, old, new, expected):
        content = self._valid_manifest().replace(old, new)
        result = self._validate(tmp_path, content)
        assert result["status"] == "invalid"
        assert any(expected in error for error in result["errors"]), result["errors"]


class TestDownstreamRunnerFailClosed:
    def test_unknown_package_selection_fails(self, bundle):
        manifest, _root = bundle
        rc, result = _run_downstream(manifest, "--packages", "nonexistent-pkg-xyz")
        assert rc == 3
        assert result["status"] == "error"
        assert result["diagnostic_code"] == "E002"
        assert result["diagnostic_name"] == "empty-selection"
        assert any("No packages matched" in error for error in result["errors"])

    def test_required_only_empty_selection_fails(self, bundle):
        manifest, _root = bundle
        rc, result = _run_downstream(
            manifest, "--packages", "httpx", "--required-only"
        )
        assert rc == 3
        assert result["diagnostic_code"] == "E002"
        assert any("after filtering" in error for error in result["errors"])

    def test_missing_artifact_manifest_fails(self, tmp_path):
        rc, result = _run_downstream(tmp_path / "missing-artifact.json")
        assert rc == 2
        assert result["status"] == "error"
        assert any(
            "Artifact manifest not found" in error for error in result["errors"]
        )

    def test_artifact_manifest_missing_wheels_fails(self, tmp_path):
        manifest = tmp_path / "artifact-manifest.json"
        manifest.write_text(json.dumps({"artifacts": []}), encoding="utf-8")
        rc, result = _run_downstream(manifest)
        assert rc == 2
        assert result["status"] == "error"
        assert any("missing required wheels" in error for error in result["errors"])

    def test_missing_candidate_identity_path_fails(self, bundle, tmp_path):
        manifest, _root = bundle
        rc, result = _run_downstream(
            manifest,
            "--packages",
            "httpx",
            "--candidate-identity",
            str(tmp_path / "missing-identity.json"),
        )
        assert rc == 2
        assert result["status"] == "error"
        assert any("Candidate identity not found" in error for error in result["errors"])

    def test_invalid_candidate_identity_json_fails(self, bundle, tmp_path):
        manifest, _root = bundle
        identity = tmp_path / "identity.json"
        identity.write_text("{not json", encoding="utf-8")
        rc, result = _run_downstream(
            manifest,
            "--packages",
            "httpx",
            "--candidate-identity",
            str(identity),
        )
        assert rc == 2
        assert result["status"] == "error"
        assert any(
            "Invalid candidate identity JSON" in error for error in result["errors"]
        )

    def test_non_object_candidate_identity_fails(self, bundle, tmp_path):
        manifest, _root = bundle
        identity = tmp_path / "identity.json"
        identity.write_text("[]", encoding="utf-8")
        rc, result = _run_downstream(
            manifest,
            "--packages",
            "httpx",
            "--candidate-identity",
            str(identity),
        )
        assert rc == 2
        assert result["status"] == "error"
        assert any("must be a JSON object" in error for error in result["errors"])
