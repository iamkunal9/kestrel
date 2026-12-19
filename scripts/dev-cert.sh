#!/usr/bin/env bash
# Create the self-signed "Kestrel Dev" code-signing identity used by scripts/bundle.sh
# (ADR-0036). A stable identity keeps TCC grants (Accessibility, Screen Recording,
# Microphone) valid across rebuilds; ad-hoc signatures change on every build.
#
#   KESTREL_KEYCHAIN   keychain to import into (default: login keychain)
#
# Keychain access is kept to the minimum codesign needs (ADR-0063):
# - The key is imported non-extractable (-x) with only /usr/bin/codesign in its access
#   list (-T). Nothing else, including the `security` tool, may use it without asking.
# - The script no longer runs `security set-key-partition-list`, asks for or accepts the
#   keychain password. That command matched every signing-capable private key in the
#   keychain (`-s` with no label filter), so it also rewrote the partition lists of
#   unrelated keys, and it put the password in process arguments or shell history.
# - If macOS still asks "codesign wants to sign using key … in your keychain" the first
#   time scripts/bundle.sh runs, enter the password and click "Always Allow". That
#   changes this one key's access, nothing else.
set -euo pipefail
NAME="Kestrel Dev"
KEYCHAIN=${KESTREL_KEYCHAIN:-$HOME/Library/Keychains/login.keychain-db}

if security find-identity -p codesigning "$KEYCHAIN" 2>/dev/null | grep -q "\"$NAME\""; then
  echo "\"$NAME\" already exists in $KEYCHAIN"; exit 0
fi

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
openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -config "$TMP/cert.cnf" \
  -keyout "$TMP/key.pem" -out "$TMP/cert.pem" 2>/dev/null
# 3DES/SHA1 PKCS#12: `security import` cannot read OpenSSL 3's default AES encryption.
P12_PASS=kestrel-dev
openssl pkcs12 -export -name "$NAME" -inkey "$TMP/key.pem" -in "$TMP/cert.pem" \
  -keypbe PBE-SHA1-3DES -certpbe PBE-SHA1-3DES -macalg sha1 \
  -passout "pass:$P12_PASS" -out "$TMP/dev.p12"
# The p12 passphrase is a throwaway for this temp file, not a secret.
security import "$TMP/dev.p12" -k "$KEYCHAIN" -P "$P12_PASS" -f pkcs12 -x \
  -T /usr/bin/codesign
echo "imported \"$NAME\" into $KEYCHAIN"

echo "the first signing may show a keychain prompt: click \"Always Allow\" (this key only)"

# The certificate is not trusted as a root, so `security find-identity -v` omits it;
# codesign still signs with it and the designated requirement (identifier + leaf
# certificate hash) stays stable across rebuilds. Gatekeeper does not accept it for
# distribution — use a Developer ID for that.
security find-identity -p codesigning "$KEYCHAIN" | grep "\"$NAME\"" || true
echo "Now run: scripts/bundle.sh"
