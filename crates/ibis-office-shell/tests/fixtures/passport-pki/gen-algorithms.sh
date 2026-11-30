#!/bin/sh
# Writes the ECDSA and RSASSA-PSS fixtures of `passport_signature` for the made-up country "UT", next to gen.sh's:
# - csca-ec.der: a CSCA with a P-384 key in explicit domain parameters, self-signed with ECDSA SHA-384 (as Japan's);
# - dsc-ec.der: a DSC it issues, with a P-256 key in explicit parameters; sod-ec.der: a SOD it signs (SHA-384);
# - csca-pss.der / dsc-pss.der / sod-pss.der: the same with RSASSA-PSS SHA-256, salt 32 (as Japan's older CSCAs);
# - dsc-expired.der / sod-expired.der: a DSC of csca-ec valid only in 2020-2024, and a SOD it signs;
# - master-list-algorithms.ml: a master list of csca-ec and csca-pss.
# Certificates are valid 2026-01-01 to 2046-01-01 (the tests check at 2027-06-01). The keys are thrown away.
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
from=20260101000000Z
to=20460101000000Z
ec() { openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:"$1" -pkeyopt ec_param_enc:explicit -out "$2"; }
ec P-384 "$t/csca-ec.key"
ec P-256 "$t/dsc-ec.key"
openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:3072 -out "$t/csca-pss.key"
openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -out "$t/dsc-pss.key"
openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -out "$t/dsc-expired.key"
pss="-sigopt rsa_padding_mode:pss -sigopt rsa_pss_saltlen:32 -sigopt rsa_mgf1_md:sha256"
openssl req -x509 -new -key "$t/csca-ec.key" -subj "/C=UT/O=Utopia/CN=Utopia CSCA EC" -sha384 -not_before $from \
  -not_after $to -config "$t/ca.cnf" -extensions ca -set_serial 11 -outform DER -out csca-ec.der
# shellcheck disable=SC2086
openssl req -x509 -new -key "$t/csca-pss.key" -subj "/C=UT/O=Utopia/CN=Utopia CSCA PSS" -sha256 $pss \
  -not_before $from -not_after $to -config "$t/ca.cnf" -extensions ca -set_serial 12 -outform DER -out csca-pss.der
issue() { # $1 name $2 subject $3 issuer $4 digest $5 from $6 to [sigopts]
  name=$1 subject=$2 issuer=$3 md=$4 nb=$5 na=$6
  shift 6
  openssl req -new -key "$t/$name.key" -subj "$subject" -out "$t/$name.csr"
  openssl x509 -req -in "$t/$name.csr" -CA "$issuer.der" -CAform DER -CAkey "$t/$issuer.key" -"$md" "$@" \
    -not_before "$nb" -not_after "$na" -set_serial 13 -extfile "$t/ca.cnf" -extensions ds -outform DER -out "$name.der"
}
issue dsc-ec "/C=UT/O=Utopia/CN=Utopia DS EC" csca-ec sha384 $from $to
# shellcheck disable=SC2086
issue dsc-pss "/C=UT/O=Utopia/CN=Utopia DS PSS" csca-pss sha256 $from $to $pss
issue dsc-expired "/C=UT/O=Utopia/CN=Utopia DS old" csca-ec sha384 20200101000000Z 20250101000000Z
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
certs = open("csca-ec.der", "rb").read() + open("csca-pss.der", "rb").read()
open(f"{t}/ml.der", "wb").write(tlv(0x30, tlv(0x02, b"\x00") + tlv(0x31, certs)))
PY
sign() { # $1 content $2 signer $3 digest $4 eContentType $5 out [keyopts]
  content=$1 signer=$2 md=$3 type=$4 out=$5
  shift 5
  openssl x509 -inform DER -in "$signer.der" -out "$t/$signer.pem"
  openssl cms -sign -nodetach -binary -nosmimecap -md "$md" -econtent_type "$type" -in "$content" \
    -signer "$t/$signer.pem" -inkey "$t/$signer.key" "$@" -outform DER -out "$out"
}
sign "$t/lds.der" dsc-ec sha384 2.23.136.1.1.1 sod-ec.der
sign "$t/lds.der" dsc-pss sha256 2.23.136.1.1.1 sod-pss.der \
  -keyopt rsa_padding_mode:pss -keyopt rsa_pss_saltlen:32 -keyopt rsa_mgf1_md:sha256
sign "$t/lds.der" dsc-expired sha256 2.23.136.1.1.1 sod-expired.der
sign "$t/ml.der" csca-ec sha384 2.23.136.1.1.2 master-list-algorithms.ml
rm -r "$t"
