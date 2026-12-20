#!/usr/bin/env bash
# One-time: create the update signing key (ECDSA P-256) and write its public half into
# the app (ADR-0064). The private key never enters the repo.
#
#   scripts/update-key.sh            create the key if missing, refresh the public key file
#
#   KESTREL_UPDATE_KEY   private key path (default ~/.config/kestrel/update-signing-key.pem)
#
# Back the private key up (password manager). Losing it means existing installs can no
# longer auto-update; leaking it lets someone sign updates (they would still need your
# code-signing certificate to pass the second check).
set -euo pipefail
cd "$(dirname "$0")/.."
KEY=${KESTREL_UPDATE_KEY:-$HOME/.config/kestrel/update-signing-key.pem}
PUB=crates/kestrel-app/assets/update-public-key.bin

if [[ ! -f $KEY ]]; then
  mkdir -p "$(dirname "$KEY")"
  (umask 077; openssl ecparam -name prime256v1 -genkey -noout -out "$KEY")
  echo "created $KEY — back it up now"
fi
chmod 600 "$KEY"
# SubjectPublicKeyInfo DER for P-256 is 91 bytes; the last 65 are the X9.63 point.
openssl ec -in "$KEY" -pubout -outform DER 2>/dev/null | tail -c 65 > "$PUB"
[[ $(wc -c < "$PUB") -eq 65 && $(head -c 1 "$PUB" | xxd -p) == 04 ]] || { echo "bad public key" >&2; exit 1; }
echo "wrote $PUB ($(xxd -p -c 65 "$PUB" | cut -c1-16)…)"
