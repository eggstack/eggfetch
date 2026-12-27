#!/usr/bin/env python3
"""Validate that publishable internal dependencies form the expected topology.

Uses `cargo metadata --format-version 1 --no-deps` and stdlib json.
Expected publishable internal crate edges:
  eggfetch-http-connect -> (none)
  eggfetch-core   -> eggfetch-http-connect
  eggfetch-cli    -> eggfetch-core
  eggfetch-ffi    -> eggfetch-core
  eggfetch-python -> eggfetch-core
  eggfetch-node   -> eggfetch-ffi
"""

import argparse
import copy
import json
import subprocess
import sys

EXPECTED_DEPENDENCIES: dict[str, set[str]] = {
    "eggfetch-http-connect": set(),
    "eggfetch-core": {"eggfetch-http-connect"},
    "eggfetch-cli": {"eggfetch-core"},
    "eggfetch-ffi": {"eggfetch-core"},
    "eggfetch-python": {"eggfetch-core"},
    "eggfetch-node": {"eggfetch-ffi"},
}


def cargo_metadata() -> dict:
    result = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps"],
        capture_output=True,
        text=True,
        check=True,
    )
    return json.loads(result.stdout)


def validate_version_req(dep_name: str, version_req: str | None) -> str | None:
    """Return an error message if the version requirement is not publishable."""
    if version_req is None:
        return f"{dep_name}: missing version requirement (path-only dependency)"
    v = version_req.strip()
    if not v:
        return f"{dep_name}: empty version requirement"
    if "*" in v:
        return f"{dep_name}: wildcard version requirement not publishable: {v!r}"
    return None


def validate_metadata(metadata: dict) -> tuple[list[str], list[str]]:
    """Validate one cargo-metadata document, returning (errors, edges)."""
    packages = {p["name"]: p for p in metadata.get("packages", [])}
    workspace_names = set(packages)
    errors: list[str] = []
    edges: list[str] = []

    missing = set(EXPECTED_DEPENDENCIES) - workspace_names
    if missing:
        errors.append(
            f"expected dependent crates not found in workspace: {', '.join(sorted(missing))}"
        )
        return errors, edges

    for crate_name in sorted(EXPECTED_DEPENDENCIES):
        expected = EXPECTED_DEPENDENCIES[crate_name]
        pkg = packages[crate_name]
        deps = pkg.get("dependencies", [])

        internal: dict[str, dict] = {}
        for dep in deps:
            real_name = dep.get("package", dep["name"])
            if real_name not in workspace_names:
                continue
            if real_name in internal:
                errors.append(
                    f"{crate_name}: duplicate internal dependency {real_name!r}"
                )
                continue
            internal[real_name] = dep

        for exp_dep in sorted(expected):
            if exp_dep not in internal:
                errors.append(
                    f"{crate_name}: expected internal dependency {exp_dep!r} not found"
                )
                continue

            dep = internal[exp_dep]
            version_req = dep.get("req")
            err = validate_version_req(exp_dep, version_req)
            if err:
                errors.append(f"{crate_name}: {err}")
                continue

            path = dep.get("path")
            if not path:
                errors.append(
                    f"{crate_name}: {exp_dep} missing local path "
                    f"(version-only dependency not allowed)"
                )
                continue

            alias = dep.get("name", exp_dep)
            alias_note = f" (aliased as {alias!r})" if alias != exp_dep else ""
            edges.append(
                f"  {crate_name} -> {exp_dep} req={version_req} "
                f"path={path}{alias_note}"
            )

        for real_name in sorted(internal):
            if real_name in expected:
                continue
            dep = internal[real_name]
            alias = dep.get("name", real_name)
            alias_note = f" (aliased as {alias!r})" if alias != real_name else ""
            errors.append(
                f"{crate_name}: unexpected internal dependency {real_name!r}{alias_note}"
            )

    return errors, edges


def _self_test_metadata() -> dict:
    packages = []
    for name in EXPECTED_DEPENDENCIES:
        packages.append({"name": name, "dependencies": []})
    by_name = {p["name"]: p for p in packages}
    for crate_name, expected in EXPECTED_DEPENDENCIES.items():
        for dep_name in sorted(expected):
            by_name[crate_name]["dependencies"].append(
                {
                    "name": dep_name,
                    "package": dep_name,
                    "req": "0.4.1",
                    "path": f"/workspace/crates/{dep_name}",
                }
            )
    return {"packages": packages}


def self_test() -> int:
    failures: list[str] = []
    base = _self_test_metadata()
    errors, edges = validate_metadata(base)
    if errors:
        failures.append(f"valid metadata rejected: {errors}")
    if not edges:
        failures.append("valid metadata produced no edges")

    renamed = copy.deepcopy(base)
    core = next(p for p in renamed["packages"] if p["name"] == "eggfetch-cli")
    core["dependencies"][0]["name"] = "core_alias"
    errors, edges = validate_metadata(renamed)
    if errors:
        failures.append(f"renamed dependency rejected: {errors}")
    if not any("aliased as 'core_alias'" in edge for edge in edges):
        failures.append(f"renamed dependency alias not reported: {edges}")

    unexpected = copy.deepcopy(base)
    cli = next(p for p in unexpected["packages"] if p["name"] == "eggfetch-cli")
    cli["dependencies"].append(
        {
            "name": "ffi_alias",
            "package": "eggfetch-ffi",
            "req": "0.4.1",
            "path": "/workspace/crates/eggfetch-ffi",
        }
    )
    errors, _ = validate_metadata(unexpected)
    if not any("unexpected internal dependency 'eggfetch-ffi'" in error for error in errors):
        failures.append(f"unexpected workspace dependency hidden: {errors}")

    wildcard = copy.deepcopy(base)
    dep = next(p for p in wildcard["packages"] if p["name"] == "eggfetch-core")["dependencies"][0]
    dep["req"] = "*"
    errors, _ = validate_metadata(wildcard)
    if not any("wildcard" in error for error in errors):
        failures.append(f"wildcard requirement accepted: {errors}")

    pathless = copy.deepcopy(base)
    dep = next(p for p in pathless["packages"] if p["name"] == "eggfetch-core")["dependencies"][0]
    dep.pop("path")
    errors, _ = validate_metadata(pathless)
    if not any("missing local path" in error for error in errors):
        failures.append(f"version-only dependency accepted: {errors}")

    if failures:
        for failure in failures:
            print(f"FAIL: {failure}", file=sys.stderr)
        return 1
    print("Publishable internal dependency validator self-test passed")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Validate publishable internal dependency topology"
    )
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    if args.self_test:
        return self_test()

    try:
        metadata = cargo_metadata()
    except (subprocess.CalledProcessError, FileNotFoundError) as exc:
        print(f"FAIL: cargo metadata failed: {exc}", file=sys.stderr)
        return 1

    errors, edges = validate_metadata(metadata)
    if errors:
        for error in errors:
            print(f"FAIL: {error}", file=sys.stderr)
        return 1

    for edge in edges:
        print(edge)
    return 0


if __name__ == "__main__":
    sys.exit(main())
