#!/usr/bin/env bash
set -e
fixture_dir="$(cd "$(dirname "$0")" && pwd)"
set -eu
command -v strace
D="$RUNNER_TEMP/neutrality"
mkdir -p "$D"
echo "FIXTURE=$D" >> "$GITHUB_ENV"
cd "$D"
cp "$fixture_dir/network-denyudp.c" denyudp.c
cc -Wall -Wextra -Werror -o denyudp denyudp.c
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj '/CN=Loopback neutrality CA' -addext 'basicConstraints=critical,CA:TRUE' -keyout ca.key -out ca.pem
openssl req -newkey rsa:2048 -nodes -subj '/CN=localhost' -keyout leaf.key -out leaf.csr
printf '%s\n' 'subjectAltName=DNS:localhost,IP:127.0.0.1,IP:::1' 'extendedKeyUsage=serverAuth' > leaf.ext
openssl x509 -req -in leaf.csr -CA ca.pem -CAkey ca.key -CAcreateserial -days 1 -extfile leaf.ext -out leaf.pem
openssl req -newkey rsa:2048 -nodes -subj '/CN=localhost' -keyout wrong.key -out wrong.csr
printf '%s\n' 'subjectAltName=DNS:localhost' 'extendedKeyUsage=serverAuth' > wrong.ext
openssl x509 -req -in wrong.csr -CA ca.pem -CAkey ca.key -CAcreateserial -days 1 -extfile wrong.ext -out wrong.pem
cp "$fixture_dir/network-witness.py" witness.py
cp "$fixture_dir/network-v6.py" v6.py
