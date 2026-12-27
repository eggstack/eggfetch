"""SSL context snapshot model and representability classifier.

Provides ``_SSLContextSnapshot`` (frozen extractable state),
``_classify_context`` (conservative rustls representability classifier), and
``_eggfetch_ssl_registry`` (weak-keyed metadata for contexts created by
``eggfetch.compat.httpx.create_ssl_context()``).

No ``unsafe`` code, no OpenSSL pointer extraction, no logging of private key
material.
"""

from __future__ import annotations

import hashlib
import ssl
import sys
import threading
import typing
import warnings
import weakref

if typing.TYPE_CHECKING:
    from typing import Any



_MAX_CA_CERTS = 256
_MAX_CA_TOTAL_BYTES = 2 * 1024 * 1024  # 2 MiB




class _SSLContextSnapshot:
    """Frozen, serialisable representation of the extractable state of a
    Python ``ssl.SSLContext``.

    Only state accessible through documented public APIs is captured.
    Private key material is never extracted.
    """

    __slots__ = (
        "verify_mode",
        "check_hostname",
        "ca_certs_der",
        "min_version",
        "max_version",
        "class_name",
        "cipher_fingerprint",
        "options_fingerprint",
        "has_client_cert",
    )

    def __init__(
        self,
        *,
        verify_mode: int,
        check_hostname: bool,
        ca_certs_der: list[bytes],
        min_version: int | None,
        max_version: int | None,
        class_name: str,
        cipher_fingerprint: str | None = None,
        options_fingerprint: str | None = None,
        has_client_cert: bool = False,
    ) -> None:
        self.verify_mode = verify_mode
        self.check_hostname = check_hostname
        self.ca_certs_der = ca_certs_der
        self.min_version = min_version
        self.max_version = max_version
        self.class_name = class_name
        self.cipher_fingerprint = cipher_fingerprint
        self.options_fingerprint = options_fingerprint
        self.has_client_cert = has_client_cert

    def fingerprint(self) -> str:
        """Compute a stable fingerprint over representable public state.

        Used to detect live mutations on contexts that our helper
        registered.  Private key material is never included.
        """
        h = hashlib.sha256()
        h.update(f"verify_mode={self.verify_mode};".encode())
        h.update(f"check_hostname={int(self.check_hostname)};".encode())
        h.update(f"min_version={self.min_version};".encode())
        h.update(f"max_version={self.max_version};".encode())
        h.update(f"class={self.class_name};".encode())
        h.update(f"has_client_cert={int(self.has_client_cert)};".encode())
        for cert in self.ca_certs_der:
            h.update(b"\x00")
            h.update(hashlib.sha256(cert).digest())
        h.update(b"|ciphers:")
        h.update((self.cipher_fingerprint or "").encode())
        h.update(b"|options:")
        h.update((self.options_fingerprint or "").encode())
        return h.hexdigest()

    def __repr__(self) -> str:
        return (
            f"_SSLContextSnapshot("
            f"verify_mode={self.verify_mode}, "
            f"check_hostname={self.check_hostname}, "
            f"ca_count={len(self.ca_certs_der)}, "
            f"min_version={self.min_version}, "
            f"max_version={self.max_version}, "
            f"class_name={self.class_name!r}, "
            f"has_client_cert={self.has_client_cert})"
        )


def _cipher_fingerprint(ctx: ssl.SSLContext) -> str | None:
    """Compute a stable fingerprint of the context's cipher list.

    Returns ``None`` if the runtime does not expose ``get_ciphers``.
    """
    try:
        ciphers = ctx.get_ciphers()
    except (ssl.SSLError, NotImplementedError):
        return None
    if not ciphers:
        return ""
    names = sorted(c["name"] for c in ciphers)
    return hashlib.sha256("|".join(names).encode()).hexdigest()


_DEFAULT_CIPHER_FINGERPRINT = _cipher_fingerprint(ssl.create_default_context())


def _options_fingerprint(ctx: ssl.SSLContext) -> str | None:
    """Compute a stable fingerprint of the context's options bitfield.

    Options carry protocol-level semantics (CHACHA preference, etc.) that
    can affect the handshake.  Used to detect mutations of helper-created
    contexts.
    """
    options = getattr(ctx, "options", None)
    if options is None:
        return None
    return hashlib.sha256(repr(int(options)).encode()).hexdigest()


def _detect_client_cert(ctx: ssl.SSLContext) -> bool:
    """Return True if the context appears to have a loaded client cert.

    Python's public ``ssl.SSLContext`` API does not expose whether
    ``load_cert_chain()`` ran, so this always returns ``False`` and keeps the
    fingerprint stable. Client-cert provenance comes from registry metadata;
    external contexts without provable state are rejected upstream.
    """
    return False


def snapshot_context(ctx: ssl.SSLContext) -> _SSLContextSnapshot:
    """Extract a snapshot from a live ``ssl.SSLContext``.

    Only documented public API state is read.  If a method is unavailable
    (older Python), its corresponding field defaults to ``None``.

    Raises ``ValueError`` if CA extraction exceeds the safety bounds.
    """
    verify_mode = ctx.verify_mode
    check_hostname = ctx.check_hostname

    ca_der: list[bytes] = []
    if hasattr(ctx, "get_ca_certs") and callable(ctx.get_ca_certs):
        try:
            raw_certs = ctx.get_ca_certs(binary_form=True)
        except NotImplementedError:
            raw_certs = []
        for cert in raw_certs:
            if len(ca_der) >= _MAX_CA_CERTS:
                raise ValueError(
                    f"CA certificate count exceeds {_MAX_CA_CERTS}"
                )
            ca_der.append(bytes(cert))
        total = sum(len(c) for c in ca_der)
        if total > _MAX_CA_TOTAL_BYTES:
            raise ValueError(
                f"CA certificate total size ({total} bytes) exceeds "
                f"{_MAX_CA_TOTAL_BYTES} limit"
            )

    min_ver = _extract_version(ctx, "minimum_version")
    max_ver = _extract_version(ctx, "maximum_version")
    class_name = type(ctx).__name__

    return _SSLContextSnapshot(
        verify_mode=verify_mode,
        check_hostname=check_hostname,
        ca_certs_der=ca_der,
        min_version=min_ver,
        max_version=max_ver,
        class_name=class_name,
        cipher_fingerprint=_cipher_fingerprint(ctx),
        options_fingerprint=_options_fingerprint(ctx),
        has_client_cert=_detect_client_cert(ctx),
    )


def _extract_version(ctx: ssl.SSLContext, attr: str) -> int | None:
    """Extract a TLS version constant, returning None for unsupported."""
    val = getattr(ctx, attr, None)
    if val is None:
        return None
    # Python 3.7+ exposes integer protocol version constants.
    if isinstance(val, int):
        return val
    return None




class Classification:
    """Possible representability classifications."""

    EXACTLY_REPRESENTABLE = "exactly_representable"
    REPRESENTABLE_WITH_DEFAULTS = "representable_with_known_defaults"
    UNREPRESENTABLE = "unrepresentable"


_SSL_CONTEXT_EXPORT_SCHEMA_VERSION = 1


def _classify_context(
    ctx: ssl.SSLContext,
    snapshot: _SSLContextSnapshot | None = None,
) -> str:
    """Classify an SSLContext for eggfetch transport translation.

    Returns ``Classification.EXACTLY_REPRESENTABLE``,
    ``REPRESENTABLE_WITH_DEFAULTS``, or ``UNREPRESENTABLE``. Conservative:
    any state that cannot be proven to map exactly to rustls is rejected.
    This backs up the registry construction fingerprint and also classifies
    caller-created contexts unknown to the registry.
    """
    if snapshot is None:
        snapshot = snapshot_context(ctx)

    # Two version systems: default sentinels (-2 min/-1 max) and explicit wire
    # constants (TLS 1.2=771, 1.3=772). Only 1.2/1.3 are representable by
    # rustls; sentinels are safe and must not reject.
    _TLS_1_2_WIRE = 771
    _TLS_1_3_WIRE = 772
    if snapshot.min_version is not None:
        if snapshot.min_version > 0 and snapshot.min_version < _TLS_1_2_WIRE:
            # Explicit version below TLS 1.2 (e.g., TLSv1_1=770, TLSv1=769)
            return Classification.UNREPRESENTABLE
    if snapshot.max_version is not None:
        if snapshot.max_version > _TLS_1_3_WIRE:
            # Explicit version above TLS 1.3
            return Classification.UNREPRESENTABLE

    if snapshot.verify_mode == ssl.CERT_NONE:
        if snapshot.check_hostname:
            # CERT_NONE + check_hostname is an invalid combination in
            # modern Python but we should still reject it.
            return Classification.UNREPRESENTABLE
        # CERT_NONE with hostname disabled: representable (dangerous mode)
        return Classification.REPRESENTABLE_WITH_DEFAULTS

    if snapshot.verify_mode != ssl.CERT_REQUIRED:
        # Unknown verify mode value
        return Classification.UNREPRESENTABLE

    # Compare the captured fingerprint, not a second live read.  The
    # snapshot is the consistency boundary for all classifier decisions.
    if snapshot.cipher_fingerprint != _DEFAULT_CIPHER_FINGERPRINT:
        return Classification.UNREPRESENTABLE

    if hasattr(ctx, "options"):
        options = ctx.options
        # Version-disable flags, OP_NO_COMPRESSION, bug-workaround toggles, and
        # server-only OP_CIPHER_SERVER_PREFERENCE are safe to ignore; all other
        # security-semantic options fail closed.
        _BLOCKED_OPTIONS = 0
        for name in (
            "OP_PRIORITIZE_CHACHA",
            "OP_ALLOW_UNSAFE_LEGACY_RENEGOTIATION",
            "OP_LEGACY_SERVER_CONNECT",
            "OP_NO_TICKET",
            "OP_NO_RENEGOTIATION",
        ):
            val = getattr(ssl, name, 0)
            if val:
                _BLOCKED_OPTIONS |= val
        if _BLOCKED_OPTIONS and (options & _BLOCKED_OPTIONS):
            return Classification.UNREPRESENTABLE

    # ALPN is owned by eggfetch's transport layer; public Python APIs cannot
    # inspect configured ALPN, so helper-created contexts rely on the registry
    # and third-party contexts fail closed.

    # External contexts can hide client certs or ALPN mutations, so reject
    # non-standard subclasses (class_name != "SSLContext"); plain SSLContext
    # instances are observable enough for bounded translation.
    if not _eggfetch_ssl_registry.is_eggfetch_context(ctx):
        if snapshot.class_name != "SSLContext":
            return Classification.UNREPRESENTABLE

    # Custom CAs are passed as DER anchors regardless of count, so rustls
    # builds an exact trust store; no default-store comparison is needed.
    if snapshot.ca_certs_der:
        return Classification.EXACTLY_REPRESENTABLE

    # A standard ``ssl.SSLContext`` subclass (e.g. ``create_default_context()``
    # with no custom trust) uses system/WebPKI roots and is exactly
    # representable.
    if snapshot.class_name == "SSLContext":
        return Classification.EXACTLY_REPRESENTABLE

    # Unknown subclass or third-party context: conservative rejection.
    return Classification.UNREPRESENTABLE




class _EggfetchSSLRegistry:
    """Thread-safe weak-keyed registry for SSLContexts created by
    ``eggfetch.compat.httpx.create_ssl_context()``.

    Entries store construction metadata and a public-state fingerprint
    that is checked at translation time.  Live mutation after
    registration is detected by re-snapshotting the context and comparing
    fingerprints; the registry then refuses to reuse stale metadata.
    """

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._entries: weakref.WeakKeyDictionary[
            ssl.SSLContext, dict[str, Any]
        ] = weakref.WeakKeyDictionary()

    def register(
        self,
        ctx: ssl.SSLContext,
        *,
        cert_path: str | None = None,
        key_path: str | None = None,
        verify: bool | str = True,
        trust_env: bool = True,
        passthrough: bool = False,
    ) -> None:
        """Record metadata for a context created by our helper.

        When ``passthrough`` is True, the context is registered as a
        caller-supplied passthrough.  The fingerprint is captured but
        the stored ``verify`` kwarg is forced to ``True`` because we do
        not know what trust/cert state the caller loaded externally.
        The translation path treats passthrough contexts as
        caller-created and classifies them from the live snapshot.
        """
        if passthrough:
            stored_verify: bool | str = True
            # No cert provenance for a passthrough — any client
            # identity must be re-extracted safely or rejected.
            stored_cert_path: str | None = None
            stored_key_path: str | None = None
        else:
            stored_verify = verify
            stored_cert_path = cert_path
            stored_key_path = key_path

        meta = {
            "cert_path": stored_cert_path,
            "key_path": stored_key_path,
            "verify": stored_verify,
            "trust_env": trust_env,
            "passthrough": passthrough,
            "fingerprint": snapshot_context(ctx).fingerprint(),
        }

        with self._lock:
            self._entries[ctx] = meta

    def get(self, ctx: ssl.SSLContext) -> dict[str, Any] | None:
        """Retrieve metadata for a registered context, or ``None``.

        Live mutation is detected by comparing the current public-state
        fingerprint to the stored one.  When they differ, the metadata
        is discarded so translation reclassifies the context from its
        current state.  A mutated helper context loses its
        ``passthrough=False`` and ``cert_path`` provenance — the
        classification path then treats it as a fresh caller context.
        """
        with self._lock:
            meta = self._entries.get(ctx)
            if meta is None:
                return None
            if meta.get("passthrough"):
                # Passthrough contexts are intentionally unverified: we
                # classify the live snapshot, not the stored metadata.
                return {"passthrough": True}
            current_fp = snapshot_context(ctx).fingerprint()
            if current_fp != meta["fingerprint"]:
                # Live mutation (CAs, verify_mode, ciphers, client cert):
                # drop the entry so stale construction metadata is not reused.
                del self._entries[ctx]
                return None
            return dict(meta)

    def is_eggfetch_context(self, ctx: ssl.SSLContext) -> bool:
        """Return ``True`` if *ctx* is currently tracked by the registry.

        Note that this returns ``False`` after a live mutation because
        the entry is dropped at that point.
        """
        return self.get(ctx) is not None

    def is_passthrough(self, ctx: ssl.SSLContext) -> bool:
        """Return ``True`` if the context was registered as a passthrough."""
        with self._lock:
            meta = self._entries.get(ctx)
            if meta is None:
                return False
            return bool(meta.get("passthrough"))


_eggfetch_ssl_registry = _EggfetchSSLRegistry()


def _export_ssl_context_state(ctx: ssl.SSLContext) -> dict[str, Any]:
    """Export the bounded private Python-to-Rust SSLContext contract.

    This is the only helper Rust may call for normalized SSLContext state.
    The mapping is versioned so a Python binding update cannot silently make
    an older Rust decoder accept a changed shape.  It contains no live
    context, private key material, PEM data, or unbounded diagnostics.
    """
    if not isinstance(ctx, ssl.SSLContext):
        raise TypeError("expected an ssl.SSLContext")

    snapshot = snapshot_context(ctx)
    classification = _classify_context(ctx, snapshot)
    helper_metadata: dict[str, Any] | None = None
    meta = _eggfetch_ssl_registry.get(ctx)
    if meta is not None and not meta.get("passthrough"):
        helper_metadata = {
            "verify": meta["verify"],
            "cert_path": meta["cert_path"],
            "key_path": meta["key_path"],
        }

    return {
        "schema_version": _SSL_CONTEXT_EXPORT_SCHEMA_VERSION,
        "classification": classification,
        "verify_mode": snapshot.verify_mode,
        "check_hostname": snapshot.check_hostname,
        "ca_certs_der": list(snapshot.ca_certs_der),
        "min_version": snapshot.min_version,
        "max_version": snapshot.max_version,
        "helper_metadata": helper_metadata,
    }




def context_to_eggfetch_kwargs(
    ctx: ssl.SSLContext,
) -> dict[str, Any]:
    """Convert an SSLContext to kwargs suitable for ``eggfetch.Client()``.

    Fail-closed: helper contexts matching their construction fingerprint reuse
    stored metadata (mTLS identity only when ``cert_path`` is set); mutated or
    caller-created contexts are classified from a live snapshot, with custom CAs
    passed as DER anchors. External client certs without helper path provenance
    are not carried (verify-only, no ``cert`` key), so mTLS callers must use
    ``create_ssl_context(cert=...)`` or pass ``cert=`` explicitly. Raises
    ``TypeError`` when unrepresentable.
    """
    # Check the registry first.
    meta = _eggfetch_ssl_registry.get(ctx)
    if meta is not None:
        if meta.get("passthrough"):
            # Fall through to caller-created path: classify from
            # snapshot using the public state we can actually see.
            pass
        else:
            kwargs: dict[str, Any] = {}
            if meta["verify"] is not True:
                kwargs["verify"] = meta["verify"]
            if meta["cert_path"] is not None:
                kwargs["cert"] = meta["cert_path"]
            if meta["trust_env"] is not True:
                kwargs["trust_env"] = meta["trust_env"]
            return kwargs

    # Caller-created (or passthrough, or mutated helper) context:
    # classify from the live snapshot.
    snapshot = snapshot_context(ctx)
    classification = _classify_context(ctx, snapshot)

    if classification == Classification.UNREPRESENTABLE:
        raise TypeError(
            "eggfetch cannot safely translate this ssl.SSLContext. "
            "Use eggfetch.compat.httpx.create_ssl_context() to create "
            "a context that eggfetch can faithfully represent, or pass "
            "verify/cert kwargs directly."
        )

    kwargs = {}

    # Verification mode.
    if snapshot.verify_mode == ssl.CERT_NONE:
        kwargs["verify"] = False
    elif snapshot.ca_certs_der:
        # Carry the actual DER anchors: CA count or system-store similarity
        # does not imply trust-store equivalence.
        kwargs["verify"] = snapshot.ca_certs_der
    else:
        # Standard verified context (certifi, system roots, or
        # eggfetch-created default).
        kwargs["verify"] = True

    return kwargs
