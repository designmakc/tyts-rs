#!/bin/sh
# The certificate Tyts RS is signed with on this Mac, so that macOS does not take every build for a
# new program: ./packaging/mac/certificate.sh create [trust] | remove
# It is not Apple's: another Mac warns of the program as before.
# trust: only when codesign does not take the certificate without it.
set -eu
umask 077
name="Tyts RS"
keychain="$HOME/Library/Keychains/login.keychain-db"
kept="$HOME/.config/tyts-rs/certificate.sha1"
fail() { echo "certificate: $1" >&2; exit 1; }
is_print() { echo "$1" | grep -Eqx '[0-9A-F]{40}'; }

create() {
  echo "Puts a certificate \"$name\" with its key into the login keychain, for 10 years${1:+, and trusts it for signing code}. macOS may ask for your password."
  found=0
  /usr/bin/security find-certificate -c "$name" "$keychain" >/dev/null 2>&1 || found=$?
  # 44: there is none.
  [ "$found" -ne 0 ] || fail "there is one already"
  [ "$found" -eq 44 ] || fail "the keychain does not answer ($found)"

  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp"' EXIT
  trap 'exit 1' HUP INT TERM
  cat > "$tmp/request" <<END
[req]
distinguished_name=name
x509_extensions=use
prompt=no
[name]
CN=$name
[use]
basicConstraints=critical,CA:false
keyUsage=critical,digitalSignature
extendedKeyUsage=critical,codeSigning
END
  # The key is never in a file as it is. The one below is locked with a password no one keeps.
  key=$(/usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -config "$tmp/request" \
    -keyout /dev/stdout -out "$tmp/certificate.pem" 2>/dev/null) || fail "openssl made no certificate"
  password=$(/usr/bin/openssl rand -hex 16)
  printf '%s\n' "$key" | PASSWORD="$password" /usr/bin/openssl pkcs12 -export -inkey /dev/stdin \
    -in "$tmp/certificate.pem" -name "$name" -out "$tmp/certificate.p12" -passout env:PASSWORD
  key=
  print=$(/usr/bin/openssl x509 -in "$tmp/certificate.pem" -noout -fingerprint -sha1) || fail "openssl gives no fingerprint"
  print=$(echo "$print" | sed 's/.*=//; s/://g')
  is_print "$print" || fail "openssl gives a fingerprint of another kind"

  # Before the import: interrupted, it can still be removed.
  mkdir -p "$(dirname "$kept")"
  echo "$print" > "$kept"
  /usr/bin/security import "$tmp/certificate.p12" -k "$keychain" -P "$password" -T /usr/bin/codesign >/dev/null || {
    rm "$kept"
    fail "the keychain did not take it"
  }
  echo "$print"
  if [ -n "$1" ]; then
    echo trust >> "$kept"
    /usr/bin/security add-trusted-cert -r trustRoot -p codeSign -k "$keychain" "$tmp/certificate.pem" ||
      fail "it is in the keychain, but not trusted"
  fi
  echo "Build with it: TYTS_RS_SIGN=\"$name\" ./packaging/mac/build.sh"
}

remove() {
  [ -f "$kept" ] || fail "none was made here: no $kept"
  print=$(head -n 1 "$kept")
  is_print "$print" || fail "no fingerprint in $kept"
  trusted=
  if grep -qx trust "$kept"; then trusted=-t; fi
  echo "Removes the certificate $print and its key from the login keychain. macOS may ask for your password."
  /usr/bin/security delete-identity $trusted -Z "$print" "$keychain" || fail "the keychain did not remove it"
  rm "$kept"
}

case "$*" in
  create) create "" ;;
  "create trust") create trust ;;
  remove) remove ;;
  *) fail "say create, create trust or remove" ;;
esac
