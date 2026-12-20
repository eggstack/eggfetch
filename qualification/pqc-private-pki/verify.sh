#!/usr/bin/env bash
set -euo pipefail
pki=$(mktemp -d)
trap 'rm -rf "$pki"' EXIT
cd "$pki"
openssl version
openssl genpkey -algorithm ML-DSA-87 -out ca.key
openssl req -new -x509 -key ca.key -subj /CN=EggFetch-Qualification-CA -days 1 \
  -addext 'basicConstraints=critical,CA:TRUE' -addext 'keyUsage=critical,keyCertSign,cRLSign' -out ca.pem
openssl x509 -in ca.pem -outform DER -out ca.der
for role in server client; do
  openssl genpkey -algorithm ML-DSA-87 -out "$role.key"
  if [[ "$role" == server ]]; then
    name=fixture.invalid
  else
    name=client.fixture.invalid
  fi
  openssl req -new -key "$role.key" -subj "/CN=$name" -out "$role.csr"
  printf '%s\n' 'basicConstraints=critical,CA:FALSE' 'keyUsage=critical,digitalSignature' \
    "extendedKeyUsage=${role}Auth" "subjectAltName=DNS:$name" > "$role.ext"
  openssl x509 -req -in "$role.csr" -CA ca.pem -CAkey ca.key -CAcreateserial \
    -days 1 -extfile "$role.ext" -out "$role.pem"
  openssl x509 -in "$role.pem" -outform DER -out "$role.der"
  openssl pkcs8 -topk8 -nocrypt -in "$role.key" -outform DER -out "$role.key.der"
done
for cert in ca server client; do
  openssl x509 -in "$cert.pem" -noout -text > "$cert.txt"
  grep -i 'Signature Algorithm: ML-DSA-87' "$cert.txt"
  grep -i 'Public Key Algorithm: ML-DSA-87' "$cert.txt"
done
timeout 30 /fixture/eggfetch-pqc-private-pki-fixture "$pki"
