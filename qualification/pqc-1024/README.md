# ML-KEM-1024 TLS rehearsal

This branch-only, read-only-permission CI fixture tests confidentiality-oriented
TLS configuration with temporary, conventional rcgen identities. It is not a
shipping policy change, a PQ authentication/PKIX qualification, a formal FIPS
validation, or a complete CNSA 2.0 compliance claim. No external network traffic,
public peer, production key, or deployment is involved; TLS traffic is either
in-memory or on a literal loopback address.

The baseline is EggFetch main `df99d8c042459a150895527c8656490e790c9b67`, a
documentation descendant of released 0.5.0. Both have Cargo.lock blob
`0a8d7fcdc671566d3249d238fc1dd715279a5b9c` with rustls 0.23.46 and aws-lc-rs
1.20.0. The tagged upstream [0.23.46 provider source](https://github.com/rustls/rustls/blob/v/0.23.46/rustls/src/crypto/aws_lc_rs/mod.rs)
exports pure MLKEM1024; [the TLS NamedGroup specification](https://datatracker.ietf.org/doc/html/draft-ietf-tls-mlkem-11)
remains an Internet-Draft as of this rehearsal. Its API availability is not a
wire-standard-finalization claim. The tagged [0.23.49 provider source](https://github.com/rustls/rustls/blob/v/0.23.49/rustls/src/crypto/aws_lc_rs/mod.rs)
also exports the standardized SecP384r1MLKEM1024 group described in
[RFC 10024](https://www.rfc-editor.org/rfc/rfc10024.html).

The runner copies the fixture into the existing dev-test graph and first runs
with the released lock. It then updates rustls to exactly 0.23.49 in the
disposable runner checkout, checks that version, and additionally exercises
the RFC 10024 P-384 hybrid. No shipped file, lockfile, feature, or dependency
is changed in this branch.

Each group row checks both negotiated TLS version and suite
TLS13_AES_256_GCM_SHA384 and the actual negotiated group, round-trips protected
application bytes, and proves no resumption using repeated handshakes against
ordinary ticket/session policy (including an ordinary resumption control).
It rejects mismatched classical-only, hybrid-768-only, and AES-128-only peers
on either side, and invalid certificate trust and hostname. It also proves a
real, bounded EggFetch GET using the public custom-provider builder, with
server-observed negotiated settings, and demonstrates the current
RequireHybrid policy's 768-only boundary.

The strict in-memory fixture explicitly disables client resumption and server
tickets/storage. EggFetch's shipping custom-provider builder does **not**
disable client resumption; the actual HTTPS test uses a strict server that
does not issue tickets. A future production 1024 policy must enforce the
complete contract on both endpoints, not just a group restriction. Separate
ML-DSA identities and certificate-chain validation, formal module evidence,
version policy, protocol-specific constraints (including QUIC's required
Initial protection), and wider interoperability remain open. No public
compliance statement follows from a successful rehearsal.
