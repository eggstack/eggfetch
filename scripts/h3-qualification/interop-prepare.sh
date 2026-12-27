#!/usr/bin/env bash
set -e
fixture_dir="$(cd "$(dirname "$0")" && pwd)"
set -eu
D="$RUNNER_TEMP/interop"
mkdir -p "$D"
cd "$D"
go version
cp "$fixture_dir/interop-go.mod" go.mod
cp "$fixture_dir/interop-main.go" main.go
go mod tidy
go mod verify
go list -m github.com/quic-go/quic-go
go build -o peer .
go version -m peer
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj '/CN=Local quic-go CA' -addext 'basicConstraints=critical,CA:TRUE' -keyout ca.key -out ca.pem
openssl req -newkey rsa:2048 -nodes -subj '/CN=localhost' -keyout leaf.key -out leaf.csr
printf '%s\n' 'subjectAltName=DNS:localhost,IP:127.0.0.1' 'extendedKeyUsage=serverAuth' > leaf.ext
openssl x509 -req -in leaf.csr -CA ca.pem -CAkey ca.key -CAcreateserial -days 1 -extfile leaf.ext -out leaf.pem
