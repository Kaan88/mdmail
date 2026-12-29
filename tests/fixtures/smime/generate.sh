#!/usr/bin/env bash
# Regenerate the fixed, non-secret S/MIME test fixtures committed alongside
# this script. Run from this directory. Uses openssl (3.x). The outputs are
# committed, so this only needs to run again if a fixture must change.
set -euo pipefail
OUT="$(cd "$(dirname "$0")" && pwd)"
cd "$OUT"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

CRLF=$'\r\n'

# --- key material (test-only, never real credentials) -----------------------
openssl req -x509 -newkey rsa:2048 -keyout "$WORK/key.pem" -out "$WORK/cert.pem" \
  -days 3650 -nodes -subj "/CN=mdmail smime test/O=mdmail-fork" \
  -addext "subjectKeyIdentifier=hash" -addext "keyUsage=keyEncipherment" 2>/dev/null
# PKCS#1 ("BEGIN RSA PRIVATE KEY") variant
openssl rsa -in "$WORK/key.pem" -out "$WORK/key_pkcs1.pem" -traditional 2>/dev/null
# passphrase-encrypted PKCS#8 ("BEGIN ENCRYPTED PRIVATE KEY"), passphrase smime-fixture:
# AES-256-CBC + HMAC-SHA256 (OpenSSL 3 default) and 3DES-CBC + HMAC-SHA1 (macOS LibreSSL pkcs12 -nocerts)
openssl pkcs8 -topk8 -in "$WORK/key.pem" -v2 aes-256-cbc -passout pass:smime-fixture -out "$WORK/key_enc.pem"
openssl pkcs8 -topk8 -in "$WORK/key.pem" -v2 des-ede3-cbc -v2prf hmacWithSHA1 -passout pass:smime-fixture -out "$WORK/key_3des_sha1.pem"
# a second, unrelated key/cert for the "wrong recipient" negative test
openssl req -x509 -newkey rsa:2048 -keyout "$WORK/other_key.pem" -out "$WORK/other_cert.pem" \
  -days 3650 -nodes -subj "/CN=mdmail smime other/O=mdmail-fork" \
  -addext "subjectKeyIdentifier=hash" -addext "keyUsage=keyEncipherment" 2>/dev/null

# --- plaintext fixtures ------------------------------------------------------
# multipart/alternative text/plain + text/html
{
  printf 'From: alice@example.test%s' "$CRLF"
  printf 'To: bob@example.test%s' "$CRLF"
  printf 'Subject: multipart test%s' "$CRLF"
  printf 'MIME-Version: 1.0%s' "$CRLF"
  printf 'Content-Type: multipart/alternative; boundary="BOUND_1234"%s' "$CRLF"
  printf '%s' "$CRLF"
  printf -- '--BOUND_1234%s' "$CRLF"
  printf 'Content-Type: text/plain; charset=utf-8%s' "$CRLF"
  printf '%s' "$CRLF"
  printf 'Hello plain world.%s' "$CRLF"
  printf '%s' "$CRLF"
  printf -- '--BOUND_1234%s' "$CRLF"
  printf 'Content-Type: text/html; charset=utf-8%s' "$CRLF"
  printf '%s' "$CRLF"
  printf '<html><body><p>Hello <b>html</b> world.</p></body></html>%s' "$CRLF"
  printf '%s' "$CRLF"
  printf -- '--BOUND_1234--%s' "$CRLF"
} > "$WORK/multipart.eml"

# multipart/mixed with a deterministic binary attachment (base64 body)
printf 'attachment-bytes-0123456789abcdef' > "$WORK/blob.bin"
B64="$(base64 -w0 "$WORK/blob.bin")"
{
  printf 'From: alice@example.test%s' "$CRLF"
  printf 'To: bob@example.test%s' "$CRLF"
  printf 'Subject: binary attachment test%s' "$CRLF"
  printf 'MIME-Version: 1.0%s' "$CRLF"
  printf 'Content-Type: multipart/mixed; boundary="MBOUND_9"%s' "$CRLF"
  printf '%s' "$CRLF"
  printf -- '--MBOUND_9%s' "$CRLF"
  printf 'Content-Type: text/plain; charset=utf-8%s' "$CRLF"
  printf '%s' "$CRLF"
  printf 'See attached.%s' "$CRLF"
  printf '%s' "$CRLF"
  printf -- '--MBOUND_9%s' "$CRLF"
  printf 'Content-Type: application/octet-stream; name="blob.bin"%s' "$CRLF"
  printf 'Content-Transfer-Encoding: base64%s' "$CRLF"
  printf 'Content-Disposition: attachment; filename="blob.bin"%s' "$CRLF"
  printf '%s' "$CRLF"
  printf '%s' "$B64" | fold -w 76 | while IFS= read -r l; do printf '%s%s' "$l" "$CRLF"; done
  printf -- '--MBOUND_9--%s' "$CRLF"
} > "$WORK/attach.eml"

# --- encrypt in the combinations the tests need ------------------------------
CERT="$WORK/cert.pem"
cd "$WORK"

# AES-128-CBC, issuerAndSerialNumber (default), DER
openssl cms -encrypt -binary -in multipart.eml -out m_128_iss.p7m \
  -outform DER -aes-128-cbc -recip "$CERT" 2>/dev/null
# AES-256-CBC, issuerAndSerialNumber, DER
openssl cms -encrypt -binary -in multipart.eml -out m_256_iss.p7m \
  -outform DER -aes-256-cbc -recip "$CERT" 2>/dev/null
# AES-128-CBC, subjectKeyIdentifier (-keyid), DER
openssl cms -encrypt -binary -keyid -in multipart.eml -out m_128_kid.p7m \
  -outform DER -aes-128-cbc "$CERT" 2>/dev/null
# binary attachment, AES-256-CBC, DER
openssl cms -encrypt -binary -in attach.eml -out a_256_iss.p7m \
  -outform DER -aes-256-cbc -recip "$CERT" 2>/dev/null
# PEM-armoured base64 input
openssl cms -encrypt -binary -in multipart.eml -out m_128_iss.pem \
  -outform PEM -aes-128-cbc -recip "$CERT" 2>/dev/null
# Full MIME (SMIME outform: headers + base64 body)
openssl cms -encrypt -binary -in multipart.eml -out m_128_iss.smime \
  -outform SMIME -aes-128-cbc -recip "$CERT" 2>/dev/null

# --- copy the fixed fixtures in ---------------------------------------------
cp "$WORK/cert.pem"       "$OUT/cert.pem"
cp "$WORK/key.pem"        "$OUT/key.pem"
cp "$WORK/key_pkcs1.pem"  "$OUT/key_pkcs1.pem"
cp "$WORK/key_enc.pem"    "$OUT/key_enc.pem"
cp "$WORK/key_3des_sha1.pem" "$OUT/key_3des_sha1.pem"
cp "$WORK/other_cert.pem" "$OUT/other_cert.pem"
cp "$WORK/other_key.pem"  "$OUT/other_key.pem"
cp "$WORK/multipart.eml"  "$OUT/multipart.eml"
cp "$WORK/attach.eml"     "$OUT/attach.eml"
cp "$WORK/m_128_iss.p7m"  "$OUT/m_128_iss.p7m"
cp "$WORK/m_256_iss.p7m"  "$OUT/m_256_iss.p7m"
cp "$WORK/m_128_kid.p7m"  "$OUT/m_128_kid.p7m"
cp "$WORK/a_256_iss.p7m"  "$OUT/a_256_iss.p7m"
cp "$WORK/m_128_iss.pem"  "$OUT/m_128_iss.pem"
cp "$WORK/m_128_iss.smime" "$OUT/m_128_iss.smime"

echo "fixtures written to $OUT"
