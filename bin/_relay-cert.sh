#!/usr/bin/env bash
# bin/_relay-cert.sh <dir> — a self-signed certificate for a test relay on
# loopback: <dir>/cert.pem and <dir>/key.pem, for localhost.
#
# Whichever openssl is first on PATH makes it: LibreSSL on a Mac, OpenSSL
# 1.1, 3 or 4 elsewhere.  The extensions come from a config of our own:
# the default config of OpenSSL 1.1 adds basicConstraints CA:true to every
# self-signed certificate, 1.1 appends -addext beside it instead of
# replacing it, and the relay's TLS refuses a certificate that carries an
# extension twice.
#
# LibreSSL writes the curve's parameters out in full unless told to name
# it, and a P-256 private key one byte short about one time in a hundred;
# the relay's TLS refuses both.  The curve is named, and a short key is
# made again.
set -uo pipefail
dir="$1"
cat > "$dir/req.cnf" <<'CNF'
[ req ]
distinguished_name = dn
x509_extensions = leaf
prompt = no
[ dn ]
CN = localhost
[ leaf ]
subjectAltName = DNS:localhost
basicConstraints = critical,CA:FALSE
CNF
for (( i = 0; i < 20; i++ )); do
  openssl req -config "$dir/req.cnf" -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -pkeyopt ec_param_enc:named_curve -nodes -days 1 \
    -keyout "$dir/key.pem" -out "$dir/cert.pem" >/dev/null 2>&1 || exit 1
  openssl pkey -in "$dir/key.pem" -outform DER 2>/dev/null \
    | python3 -c 'import sys; d = sys.stdin.buffer.read(); i = d.find(bytes([2, 1, 1, 4])); sys.exit(0 if i >= 0 and d[i + 4] == 32 else 1)' \
    && exit 0
done
exit 1
