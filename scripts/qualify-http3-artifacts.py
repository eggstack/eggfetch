#!/usr/bin/env python3
"""Qualify real EggFetch artifacts against independent aioquic HTTP/3 on loopback."""
import argparse
import asyncio
from datetime import datetime, timedelta, timezone
import os
from pathlib import Path
import re
import sys
import subprocess
import tempfile

from aioquic.asyncio import QuicConnectionProtocol, serve
from aioquic.h3.connection import H3_ALPN, H3Connection
from aioquic.h3.events import HeadersReceived
from aioquic.quic.configuration import QuicConfiguration
from aioquic.quic.events import ConnectionTerminated, HandshakeCompleted, ProtocolNegotiated
from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.x509.oid import ExtendedKeyUsageOID, NameOID
import eggfetch

MARKER = "eggfetch-aioquic-h3"
REQUESTS = []

def certs(root):
    now = datetime.now(timezone.utc)
    ca_key = ec.generate_private_key(ec.SECP256R1())
    leaf_key = ec.generate_private_key(ec.SECP256R1())
    ca_name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "Disposable H3 QA CA")])
    leaf_name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "localhost")])

    def builder(subject, issuer, key):
        return (x509.CertificateBuilder().subject_name(subject).issuer_name(issuer)
                .public_key(key.public_key()).serial_number(x509.random_serial_number())
                .not_valid_before(now - timedelta(minutes=5))
                .not_valid_after(now + timedelta(days=1)))

    ca = (builder(ca_name, ca_name, ca_key)
          .add_extension(x509.BasicConstraints(ca=True, path_length=0), critical=True)
          .sign(ca_key, hashes.SHA256()))
    leaf = (builder(leaf_name, ca_name, leaf_key)
            .add_extension(x509.SubjectAlternativeName([x509.DNSName("localhost")]), critical=False)
            .add_extension(x509.ExtendedKeyUsage([ExtendedKeyUsageOID.SERVER_AUTH]), critical=False)
            .sign(ca_key, hashes.SHA256()))
    (root / "ca.pem").write_bytes(ca.public_bytes(serialization.Encoding.PEM))
    (root / "leaf.pem").write_bytes(leaf.public_bytes(serialization.Encoding.PEM))
    (root / "leaf.key").write_bytes(leaf_key.private_bytes(
        serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8,
        serialization.NoEncryption()))

class H3Peer(QuicConnectionProtocol):
    def __init__(self, *args, **kwargs):
        super().__init__(*args, **kwargs)
        self.h3 = None

    def quic_event_received(self, event):
        if isinstance(event, (ProtocolNegotiated, HandshakeCompleted, ConnectionTerminated)):
            print(f'aioquic protocol={id(self)} event={type(event).__name__}', flush=True)
        if isinstance(event, ProtocolNegotiated):
            assert event.alpn_protocol == "h3", event.alpn_protocol
            self.h3 = H3Connection(self._quic)
        if self.h3 is None:
            return
        for request in self.h3.handle_event(event):
            if not isinstance(request, HeadersReceived):
                continue
            headers = dict(request.headers)
            assert headers[b":method"] == b"GET", headers
            REQUESTS.append(headers[b":path"].decode("ascii"))
            print(f"aioquic protocol={id(self)} request={REQUESTS[-1]}", flush=True)
            body = MARKER.encode("ascii")
            self.h3.send_headers(request.stream_id, [
                (b":status", b"200"), (b"content-type", b"text/plain"),
                (b"content-length", str(len(body)).encode("ascii")),
            ])
            self.h3.send_data(request.stream_id, body, end_stream=True)
            self.transmit()

def cli_request(cli, url, ca):
    env = {k: v for k, v in os.environ.items()
           if k.lower() not in {"ssl_cert_file", "ssl_cert_dir", "http_proxy", "https_proxy", "all_proxy"}}
    env["NO_PROXY"] = "*"
    command = [str(cli), "--http3", "--include"]
    if ca:
        command += ["--cacert", str(ca)]
    return subprocess.run(command + [url], env=env, capture_output=True,
                          text=True, timeout=18, check=False)

def sync_request(url, ca):
    with eggfetch.Client(http3=True, verify=str(ca) if ca else True,
                         trust_env=False, timeout=8) as client:
        return client.get(url)

async def async_request(url, ca):
    async with eggfetch.AsyncClient(http3=True, verify=str(ca) if ca else True,
                                   trust_env=False, timeout=8) as client:
        return await client.get(url)

def assert_cert_error(message, reason):
    pattern = {
        "untrusted-root": r"unknown[ _-]?(issuer|ca)|untrusted",
        "wrong-hostname": r"not[ _-]?valid[ _-]?for[ _-]?name|does not match|certificate.*(hostname|name mismatch)",
    }[reason]
    assert re.search(pattern, message, re.IGNORECASE), (reason, message)

async def serve_fixture(root):
    # The peer has its own process/event loop; on Windows use Selector for
    # its UDP transport. Python clients keep the host's standard Proactor.
    certs(root)
    conf = QuicConfiguration(is_client=False, alpn_protocols=H3_ALPN)
    conf.load_cert_chain(str(root / "leaf.pem"), str(root / "leaf.key"))
    server = await serve("127.0.0.1", 0, configuration=conf, create_protocol=H3Peer)
    try:
        port = server._transport.get_extra_info("sockname")[1]
        announce = root / "ready.tmp"
        announce.write_text(str(port), encoding="ascii")
        announce.rename(root / "ready")
        await asyncio.Event().wait()
    finally:
        server.close()

async def main(cli):
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        ca = root / "ca.pem"
        log_path = root / "peer.log"
        with log_path.open("w", encoding="utf-8") as log:
            server = subprocess.Popen(
                [sys.executable, "-I", str(Path(__file__).resolve()), "--serve", str(root)],
                stdout=log, stderr=log,
            )
        try:
            async with asyncio.timeout(8):
                while not (root / "ready").exists():
                    assert server.poll() is None, "aioquic fixture exited before binding"
                    await asyncio.sleep(0.05)
            port = int((root / "ready").read_text(encoding="ascii"))
            prefix = f"https://localhost:{port}"
            result = await asyncio.to_thread(cli_request, cli, prefix + "/cli", ca)
            assert result.returncode == 0, result.stderr
            assert re.search(r"^< HTTP/3(?:\.0)? 200\b", result.stderr, re.MULTILINE), result.stderr
            assert result.stdout.strip() == MARKER, result.stdout

            for label, invoke in (
                ("sync", lambda url, trust: asyncio.to_thread(sync_request, url, trust)),
                ("async", async_request),
            ):
                response = await invoke(prefix + "/" + label, ca)
                assert (response.http_version, response.status_code, response.text) == ("HTTP/3", 200, MARKER)

            for prefix, trust, reason in (
                (prefix, None, "untrusted-root"),
                (f"https://127.0.0.1:{port}", ca, "wrong-hostname"),
            ):
                target = prefix + "/" + reason
                result = await asyncio.to_thread(cli_request, cli, target, trust)
                assert result.returncode != 0, f"CLI accepted {reason}"
                assert_cert_error(result.stderr, reason)
                for invoke in (lambda url, ca: asyncio.to_thread(sync_request, url, ca), async_request):
                    try:
                        await invoke(target, trust)
                    except eggfetch.EggfetchError as exc:
                        assert_cert_error(str(exc), reason)
                    else:
                        raise AssertionError(f"Python accepted {reason}")

            logs = log_path.read_text(encoding="utf-8")
            observed = re.findall(r"^aioquic protocol=\d+ request=(.*)$", logs, re.MULTILINE)
            assert observed == ["/cli", "/sync", "/async"], observed
            print("aioquic witness: CLI, installed sync and async HTTP/3 200 exact body; untrusted root and wrong hostname refused", flush=True)
        finally:
            if server.poll() is None:
                server.terminate()
                server.wait(timeout=5)
            print(log_path.read_text(encoding="utf-8"), end="", flush=True)

if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("cli", type=Path, nargs="?")
    parser.add_argument("--serve", type=Path)
    args = parser.parse_args()
    if args.serve:
        if sys.platform == "win32":
            asyncio.set_event_loop_policy(asyncio.WindowsSelectorEventLoopPolicy())
        print(f"peer event loop: {type(asyncio.get_event_loop_policy()).__name__}", flush=True)
        asyncio.run(serve_fixture(args.serve))
    else:
        if args.cli is None:
            parser.error("an EggFetch CLI path is required")
        print(f"client event loop: {type(asyncio.get_event_loop_policy()).__name__}", flush=True)
        asyncio.run(main(args.cli.resolve()))
