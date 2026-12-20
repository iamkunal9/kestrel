#!/usr/bin/env bash
# Create the self-signed "Kestrel Release" code-signing identity used by the release
# workflow (ADR-0069). Unlike "Kestrel Dev" (scripts/dev-cert.sh, key locked in the login
# keychain) this one is a file, so it can be stored as a GitHub Actions secret: every
# published build is signed with it, which keeps the updater's same-signer check and the
# users' macOS permission grants valid from one release to the next.
#
#   scripts/release-cert.sh     writes ~/.config/kestrel/release-signing.p12 (+ .pass)
#
# Never commit these files. Back them up with the update key: losing them means a new
# identity, and installed copies will then refuse updates signed with it.
set -euo pipefail
NAME="Kestrel Release"
DIR=$HOME/.config/kestrel
P12=$DIR/release-signing.p12
PASS=$DIR/release-signing.pass
[[ -e $P12 ]] && { echo "$P12 already exists; not overwriting" >&2; exit 1; }
mkdir -p "$DIR" && chmod 700 "$DIR"
umask 077

TMP=$(mktemp -d); trap 'rm -rf "$TMP"' EXIT
cat > "$TMP/cert.cnf" <<EOF
[req]
distinguished_name = dn
x509_extensions = ext
prompt = no
[dn]
CN = $NAME
[ext]
basicConstraints = critical, CA:false
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
EOF
openssl req -x509 -newkey rsa:3072 -nodes -days 7300 -config "$TMP/cert.cnf" \
  -keyout "$TMP/key.pem" -out "$TMP/cert.pem" 2>/dev/null
openssl rand -hex 24 > "$PASS"
# 3DES/SHA1 PKCS#12: `security import` cannot read OpenSSL 3's default AES encryption.
openssl pkcs12 -export -name "$NAME" -inkey "$TMP/key.pem" -in "$TMP/cert.pem" \
  -keypbe PBE-SHA1-3DES -certpbe PBE-SHA1-3DES -macalg sha1 \
  -passout "file:$PASS" -out "$P12"
echo "wrote $P12 and $PASS"
openssl x509 -in "$TMP/cert.pem" -noout -subject -enddate -fingerprint -sha256
