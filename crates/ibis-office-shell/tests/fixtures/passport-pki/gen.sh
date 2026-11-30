#!/bin/sh
# Writes the test PKI of `passport_card` (a made-up country "UT"): a CSCA, a DSC it issues, a self-signed DSC with
# the same subject, a CSCA with the same name but another key, a master list of the CSCA, and SODs over two DGs.
# The keys are thrown away; run again only to change the fixtures.
set -eu
cd "$(dirname "$0")"
t=$(mktemp -d)
cat > "$t/ca.cnf" <<'CNF'
[ca]
basicConstraints = critical, CA:true, pathlen:0
keyUsage = critical, keyCertSign, cRLSign
subjectKeyIdentifier = hash
[ds]
keyUsage = critical, digitalSignature
authorityKeyIdentifier = keyid
CNF
csca() { # $1 name
  openssl req -x509 -newkey rsa:2048 -nodes -keyout "$t/$1.key" -subj "/C=UT/O=Utopia/CN=Utopia CSCA" \
    -days 7300 -sha256 -config "$t/ca.cnf" -extensions ca -set_serial 1 -outform DER -out "$1.der" 2>/dev/null
}
csca csca
csca csca-other
openssl req -new -newkey rsa:2048 -nodes -keyout "$t/dsc.key" -subj "/C=UT/O=Utopia/CN=Utopia DS" -out "$t/dsc.csr" 2>/dev/null
openssl x509 -req -in "$t/dsc.csr" -CA csca.der -CAform DER -CAkey "$t/csca.key" -set_serial 2 -days 3650 -sha256 \
  -extfile "$t/ca.cnf" -extensions ds -outform DER -out dsc.der 2>/dev/null
openssl req -x509 -newkey rsa:2048 -nodes -keyout "$t/dsc-self.key" -subj "/C=UT/O=Utopia/CN=Utopia DS" \
  -days 3650 -sha256 -set_serial 3 -outform DER -out dsc-self.der 2>/dev/null
printf 'P<UTOERIKSSON<<ANNA<MARIA<<<<<<<<<<<<<<<<<<<L898902C36UTO7408122F1204159ZE184226B<<<<<10' > dg1.bin
printf 'face' > dg2.bin
python3 - "$t" <<'PY'
import hashlib, sys
t = sys.argv[1]
def tlv(tag, body):
    n = len(body)
    if n < 0x80: head = bytes([n])
    elif n < 0x100: head = bytes([0x81, n])
    else: head = bytes([0x82, n >> 8, n & 0xFF])
    return bytes([tag]) + head + body
sha256 = tlv(0x30, tlv(0x06, bytes.fromhex("608648016503040201")))
groups = b"".join(tlv(0x30, tlv(0x02, bytes([n])) + tlv(0x04, hashlib.sha256(open(f, "rb").read()).digest()))
                  for n, f in [(1, "dg1.bin"), (2, "dg2.bin")])
open(f"{t}/lds.der", "wb").write(tlv(0x30, tlv(0x02, b"\x00") + sha256 + tlv(0x30, groups)))
# CscaMasterList ::= SEQUENCE { version INTEGER, certList SET OF Certificate }
open(f"{t}/ml.der", "wb").write(tlv(0x30, tlv(0x02, b"\x00") + tlv(0x31, open("csca.der", "rb").read())))
PY
sign() { # $1 content $2 signer $3 key $4 eContentType $5 out
  openssl cms -sign -nodetach -binary -nosmimecap -md sha256 -econtent_type "$4" -in "$1" \
    -signer "$2" -inkey "$3" -keyform PEM -outform DER -out "$5"
}
openssl x509 -inform DER -in dsc.der -out "$t/dsc.pem"
openssl x509 -inform DER -in dsc-self.der -out "$t/dsc-self.pem"
openssl x509 -inform DER -in csca.der -out "$t/csca.pem"
sign "$t/lds.der" "$t/dsc.pem" "$t/dsc.key" 2.23.136.1.1.1 sod.der
sign "$t/lds.der" "$t/dsc-self.pem" "$t/dsc-self.key" 2.23.136.1.1.1 sod-self.der
sign "$t/ml.der" "$t/csca.pem" "$t/csca.key" 2.23.136.1.1.2 master-list.ml
rm -r "$t"
