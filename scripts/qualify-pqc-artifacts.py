#!/usr/bin/env python3
"""Verify actual candidate CLI and installed Python clients on loopback only."""
import asyncio
import contextlib
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

import eggfetch


@contextlib.contextmanager
def peer(binary, mode):
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        logs = root / "peer.log"
        with logs.open("w") as log:
            proc = subprocess.Popen([binary, tmp, mode], stdout=log, stderr=log)
            try:
                deadline = time.monotonic() + 5
                while True:
                    try:
                        port = int((root / "port").read_text())
                        break
                    except (FileNotFoundError, ValueError):
                        if proc.poll() is not None or time.monotonic() >= deadline:
                            raise AssertionError(logs.read_text())
                        time.sleep(0.05)
                yield f"https://localhost:{port}/", str(root / "ca.pem"), logs
            finally:
                proc.terminate()
                proc.wait(timeout=5)


async def async_request(url, ca, policy):
    async with eggfetch.AsyncClient(verify=ca, **({"pqc": policy} if policy else {}), trust_env=False, timeout=4) as client:
        return (await client.get(url)).text


def sync_request(url, ca, policy):
    with eggfetch.Client(verify=ca, **({"pqc": policy} if policy else {}), trust_env=False, timeout=4) as client:
        return client.get(url).text


def qualify(cli, server, mode, policy, succeed):
    with peer(server, mode) as (url, ca, logs):
        env = {**os.environ, "NO_PROXY": "*", "no_proxy": "*"}
        args = [cli, "--cacert", ca] + (["--pqc", policy] if policy else []) + [url]
        cmd = subprocess.run(args,
                             env=env, capture_output=True, text=True, timeout=8)
        assert (cmd.returncode == 0) == succeed, cmd.stderr
        if succeed:
            assert cmd.stdout.strip() == "ok", cmd.stdout
        for call in (sync_request, lambda *args: asyncio.run(async_request(*args))):
            try:
                body = call(url, ca, policy)
            except eggfetch.EggfetchError:
                if succeed:
                    raise
            else:
                assert succeed and body == "ok", body
        group = "X25519MLKEM768" if mode != "classical" else "X25519"
        expected = [f"group={group}"] * (3 if succeed else 0)
        observed = [line for line in logs.read_text().splitlines() if line.startswith("group=")]
        assert observed == expected, observed
        print(f"{mode}/{policy or 'default'}: {observed or 'no session established'}", flush=True)


if __name__ == "__main__":
    cli, server = map(str, map(lambda p: Path(p).resolve(), sys.argv[1:]))
    qualify(cli, server, "mixed", None, True)
    qualify(cli, server, "classical", None, True)
    qualify(cli, server, "hybrid", "prefer-hybrid", True)
    qualify(cli, server, "hybrid", "require-hybrid", True)
    qualify(cli, server, "classical", "prefer-hybrid", True)
    qualify(cli, server, "classical", "require-hybrid", False)
    with peer(server, "hybrid") as (url, _, logs):
        env = {**os.environ, "NO_PROXY": "*", "no_proxy": "*"}
        cmd = subprocess.run([cli, url],
                             env=env, capture_output=True, text=True, timeout=8)
        assert cmd.returncode != 0, "CLI accepted untrusted peer"
        for call in (sync_request, lambda *args: asyncio.run(async_request(*args))):
            try:
                call(url, True, None)
            except eggfetch.EggfetchError:
                pass
            else:
                raise AssertionError("Python client accepted untrusted peer")
        assert "group=" not in logs.read_text(), "untrusted peer established a session"
        print("untrusted peer refused by CLI, Client, and AsyncClient", flush=True)

    with peer(server, "hybrid") as (url, ca, logs):
        wrong_name = url.replace("localhost", "127.0.0.1")
        env = {**os.environ, "NO_PROXY": "*", "no_proxy": "*"}
        cmd = subprocess.run([cli, "--cacert", ca, wrong_name], env=env,
                             capture_output=True, text=True, timeout=8)
        assert cmd.returncode != 0, "CLI accepted the wrong certificate name"
        for call in (sync_request, lambda *args: asyncio.run(async_request(*args))):
            try:
                call(wrong_name, ca, None)
            except eggfetch.EggfetchError:
                pass
            else:
                raise AssertionError("Python client accepted the wrong certificate name")
        assert "group=" not in logs.read_text(), "wrong-name peer established a session"
        print("wrong-name peer refused by CLI, Client, and AsyncClient", flush=True)
