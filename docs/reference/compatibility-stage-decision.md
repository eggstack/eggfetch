# Compatibility Stage Decision

## Current decision

The documented asyncio-supported public surfaces for `eggfetch.compat.httpx`
(HTTPX 0.28.1) and `eggfetch.compat.httpx2` (HTTPX2 2.12.0) passed Stage C
qualification on frozen executable SHA
`4807aa17d3a986ccd43b47821133c9fac01242f2` (2026-12-24), where the full compatibility, extended, package, and live
security gates passed. The previous compatibility-gate renewal and earlier
bindings are historical. Facade qualification remains Python 3.10–3.14;
3.15 wheel coverage is not facade qualification.
Current evidence and binding history are in
`plans/httpx-parity-correction-status.md`; the exact facade scopes are in
`compat/httpx/0.28.1/profile.toml` and `compat/httpx2/2.12.0/profile.toml`.

Stage C is not an unrestricted HTTPX replacement. eggfetch does not provide
the top-level `httpx` distribution, Trio or AnyIO support, Python 3.8 or 3.9
support, or private HTTPX modules. SSL context state that cannot be represented
safely by the native TLS backend is rejected. HTTP/3 remains experimental and
is not part of this compatibility decision.

See [the compatibility matrix](compatibility.md) for supported features and
known differences.
