#!/usr/bin/env bash
# Create the self-signed "Kestrel Dev" code-signing identity used by scripts/bundle.sh
# (ADR-0036). A stable identity keeps TCC grants (Accessibility, Screen Recording,
# Microphone) valid across rebuilds; ad-hoc signatures change on every build.
#
#   KESTREL_KEYCHAIN           keychain to import into (default: login keychain)
#   KESTREL_KEYCHAIN_PASSWORD  its password, to allow codesign to use the key without a
#                              dialog (asked interactively when on a terminal)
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
security import "$TMP/dev.p12" -k "$KEYCHAIN" -P "$P12_PASS" -f pkcs12 \
  -T /usr/bin/codesign -T /usr/bin/security
echo "imported \"$NAME\" into $KEYCHAIN"

# macOS also checks the key's partition list; without this codesign shows an
# "allow access" dialog on first use (click "Always Allow" once if you skip it).
PASS=${KESTREL_KEYCHAIN_PASSWORD:-}
if [[ -z $PASS && -t 0 ]]; then
  read -r -s -p "Keychain password (to let codesign use the key without a dialog; Enter to skip): " PASS
  echo
fi
if [[ -n $PASS ]]; then
  security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$PASS" "$KEYCHAIN" >/dev/null
  echo "codesign may use the key without prompting"
else
  cat <<EOF
Next step needs your keychain password, run it yourself:
  security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k '<login password>' "$KEYCHAIN"
or click "Always Allow" the first time scripts/bundle.sh signs.
EOF
fi

# The certificate is not trusted as a root, so `security find-identity -v` omits it;
# codesign still signs with it and the designated requirement (identifier + leaf
# certificate hash) stays stable across rebuilds. Gatekeeper does not accept it for
# distribution — use a Developer ID for that.
security find-identity -p codesigning "$KEYCHAIN" | grep "\"$NAME\"" || true
echo "Now run: scripts/bundle.sh"
