#!/usr/bin/env python3
"""Generate synthetic PAdES evidence with OpenSSL 3.5 or later."""

import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import time


def openssl(directory, *args):
    return subprocess.run(
        [os.environ.get("OPENSSL", "openssl"), *args], cwd=directory, check=True,
        stdout=subprocess.PIPE, stderr=subprocess.PIPE,
    ).stdout


def tlv(tag, data):
    size = len(data)
    length = bytes([size]) if size < 128 else size.to_bytes((size.bit_length() + 7) // 8, "big")
    if size >= 128:
        length = bytes([0x80 | len(length)]) + length
    return bytes([tag]) + length + data


def values(data):
    """Yield the original TLVs and their contents from the fixture generator's DER."""
    while data:
        tag, size = data[:2]
        header = 2
        if size & 0x80:
            count = size & 0x7F
            size = int.from_bytes(data[2:2 + count], "big")
            header += count
        end = header + size
        assert end <= len(data)
        yield tag, data[header:end], data[:end]
        data = data[end:]


def signing_token(directory, content):
    (directory / "stamp.input").write_bytes(content)
    openssl(directory, "ts", "-query", "-data", "stamp.input", "-sha384", "-cert",
            "-out", "stamp.tsq")
    openssl(directory, "ts", "-reply", "-config", "ca.cnf", "-section", "tsa",
            "-queryfile", "stamp.tsq", "-out", "stamp.tsr")
    openssl(directory, "ts", "-verify", "-queryfile", "stamp.tsq", "-in", "stamp.tsr",
            "-CAfile", "root.pem")
    return openssl(directory, "ts", "-reply", "-in", "stamp.tsr", "-token_out")


def add_signature_timestamp(directory, cms):
    content_info = list(values(next(values(cms))[1]))
    signed_data = list(values(next(values(content_info[1][1]))[1]))
    signer = list(values(next(values(signed_data[-1][1]))[1]))
    assert signer[-1][0] == 4
    tokens = sorted(signing_token(directory, signer[-1][1]) for _ in range(2))
    timestamp_oid = bytes.fromhex("060B2A864886F70D010910020E")
    unsigned_attrs = tlv(0xA1, tlv(0x30, timestamp_oid + tlv(0x31, b"".join(tokens))))
    new_signer = tlv(0x30, b"".join(item[2] for item in signer) + unsigned_attrs)
    signed_sequence = tlv(0x30, b"".join(item[2] for item in signed_data[:-1]) + tlv(0x31, new_signer))
    return tlv(0x30, content_info[0][2] + tlv(0xA0, signed_sequence))


def pdf_revision(original, objects, previous=None):
    pdf = bytearray(original)
    offsets = {}
    for object_id, value in objects.items():
        offsets[object_id] = len(pdf)
        pdf.extend(f"{object_id} 0 obj\n".encode() + value + b"\nendobj\n")
    xref = len(pdf)
    pdf.extend(b"xref\n")
    if previous is None:
        pdf.extend(b"0 1\n0000000000 65535 f \n")
    for object_id, offset in sorted(offsets.items()):
        pdf.extend(f"{object_id} 1\n{offset:010} 00000 n \n".encode())
    prev = b"" if previous is None else f" /Prev {previous}".encode()
    pdf.extend(b"trailer\n<< /Size " + str(max(offsets) + 1).encode() + b" /Root 1 0 R" + prev + b" >>\n")
    pdf.extend(f"startxref\n{xref}\n%%EOF\n".encode())
    return pdf, xref


BYTE_RANGE = b"[0000000000 0000000000 0000000000 0000000000]"


def signature_dict(kind, subfilter, capacity):
    return (
        b"<< /Type /" + kind + b" /Filter /Adobe.PPKLite /SubFilter /" + subfilter
        + b" /ByteRange " + BYTE_RANGE + b" /Contents <" + b"00" * capacity + b"> >>"
    )


def byte_ranges(pdf):
    position = pdf.rindex(BYTE_RANGE)
    start = pdf.index(b"/Contents <", position) + len(b"/Contents ")
    end = pdf.index(b">", start) + 1
    pdf[position:position + len(BYTE_RANGE)] = f"[0000000000 {start:010} {end:010} {len(pdf)-end:010}]".encode()
    return start, end, bytes(pdf[:start] + pdf[end:])


def fill(pdf, start, end, der):
    hex_data = der.hex().upper().encode()
    assert len(hex_data) <= end - start - 2
    pdf[start + 1:end - 1] = hex_data.ljust(end - start - 2, b"0")


def stream(data):
    return f"<< /Length {len(data)} >>\nstream\n".encode() + data + b"\nendstream"


def generate(directory, output):
    (directory / "ca.cnf").write_text("""
[ca]
default_ca = fixture_ca
[fixture_ca]
database = index.txt
serial = serial
new_certs_dir = .
certificate = root.pem
private_key = root.key
default_days = 3650
default_crl_days = 90
default_md = sha384
policy = fixture_policy
[fixture_policy]
commonName = supplied
[document]
basicConstraints = critical,CA:FALSE
keyUsage = critical,digitalSignature,nonRepudiation
extendedKeyUsage = 1.3.6.1.5.5.7.3.36
subjectKeyIdentifier = hash
authorityKeyIdentifier = keyid
[timestamp]
basicConstraints = critical,CA:FALSE
keyUsage = critical,digitalSignature
extendedKeyUsage = critical,timeStamping
subjectKeyIdentifier = hash
authorityKeyIdentifier = keyid
[responder]
basicConstraints = critical,CA:FALSE
keyUsage = critical,digitalSignature
extendedKeyUsage = OCSPSigning
1.3.6.1.5.5.7.48.1.5 = ASN1:NULL
[tsa]
serial = tsa-serial
signer_cert = tsa.pem
signer_key = tsa.key
signer_digest = sha384
default_policy = 1.3.6.1.4.1.55555.1
digests = sha256,sha384,sha512
ordering = no
tsa_name = yes
ess_cert_id_chain = no
ess_cert_id_alg = sha384
""".strip() + "\n")
    (directory / "index.txt").touch()
    (directory / "serial").write_text("01\n")
    (directory / "tsa-serial").write_text("01\n")
    openssl(directory, "req", "-x509", "-newkey", "rsa:2048", "-noenc", "-days", "3650",
            "-subj", "/CN=Synthetic PAdES Root", "-keyout", "root.key", "-out", "root.pem",
            "-addext", "basicConstraints=critical,CA:TRUE",
            "-addext", "keyUsage=critical,keyCertSign,cRLSign")
    for name, profile in [("signer", "document"), ("tsa", "timestamp"), ("ocsp", "responder")]:
        openssl(directory, "req", "-new", "-newkey", "rsa:2048", "-noenc",
                "-subj", f"/CN=Synthetic PAdES {name}", "-keyout", f"{name}.key",
                "-out", f"{name}.csr")
        openssl(directory, "ca", "-batch", "-notext", "-config", "ca.cnf", "-extensions",
                profile, "-in", f"{name}.csr", "-out", f"{name}.pem")
    root = openssl(directory, "x509", "-in", "root.pem", "-outform", "DER")
    (output / "root.pem").write_bytes((directory / "root.pem").read_bytes())
    openssl(directory, "ca", "-config", "ca.cnf", "-gencrl", "-out", "signer.crl")
    crl = openssl(directory, "crl", "-in", "signer.crl", "-outform", "DER")
    ocsp = openssl(directory, "ocsp", "-index", "index.txt", "-rsigner", "root.pem",
                   "-rkey", "root.key", "-CA", "root.pem", "-issuer", "root.pem",
                   "-cert", "signer.pem", "-cert", "tsa.pem", "-no_nonce", "-ndays", "90",
                   "-respout", "status.der")
    assert not ocsp
    ocsp = (directory / "status.der").read_bytes()

    openssl(directory, "ocsp", "-index", "index.txt", "-rsigner", "ocsp.pem",
            "-rkey", "ocsp.key", "-CA", "root.pem", "-issuer", "root.pem",
            "-cert", "signer.pem", "-cert", "tsa.pem", "-resp_key_id", "-no_nonce",
            "-ndays", "90", "-respout", "delegated.ocsp.der")
    (output / "delegated.ocsp.der").write_bytes((directory / "delegated.ocsp.der").read_bytes())

    pdf, previous = pdf_revision(b"%PDF-1.7\n", {
        1: b"<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] >> >>",
        2: b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 300 300] >>",
        3: b"<< /Type /Page /Parent 2 0 R >>",
        4: b"<< /FT /Sig /T (DocumentSigner) /V 5 0 R >>",
        5: signature_dict(b"Sig", b"ETSI.CAdES.detached", 8192),
    })
    start, end, content = byte_ranges(pdf)
    (directory / "content").write_bytes(content)
    openssl(directory, "cms", "-sign", "-binary", "-in", "content", "-signer", "signer.pem",
            "-inkey", "signer.key", "-md", "sha384", "-cades", "-nosmimecap", "-outform",
            "DER", "-out", "signature.der")
    openssl(directory, "cms", "-verify", "-binary", "-inform", "DER", "-in", "signature.der",
            "-content", "content", "-noverify", "-out", "verified-content")
    base_cms = (directory / "signature.der").read_bytes()
    cms = add_signature_timestamp(directory, base_cms)
    for filename, signature in [("archive.pdf", cms), ("archive-only.pdf", base_cms)]:
        signed_pdf = pdf.copy()
        fill(signed_pdf, start, end, signature)
        archive, _ = pdf_revision(signed_pdf, {
            1: b"<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R 6 0 R] >> /DSS 8 0 R >>",
            6: b"<< /FT /Sig /T (ArchiveTimestamp) /V 7 0 R >>",
            7: signature_dict(b"DocTimeStamp", b"ETSI.RFC3161", 4096),
            8: b"<< /Certs [9 0 R] /CRLs [10 0 R] /OCSPs [11 0 R] >>",
            9: stream(root),
            10: stream(crl),
            11: stream(ocsp),
        }, previous)
        start_archive, end_archive, archive_content = byte_ranges(archive)
        fill(archive, start_archive, end_archive, signing_token(directory, archive_content))
        (output / filename).write_bytes(archive)
    time.sleep(1.1)
    openssl(directory, "ca", "-config", "ca.cnf", "-revoke", "signer.pem")
    openssl(directory, "ca", "-config", "ca.cnf", "-gencrl", "-out", "revoked.crl")
    (output / "revoked.crl.der").write_bytes(
        openssl(directory, "crl", "-in", "revoked.crl", "-outform", "DER")
    )


if __name__ == "__main__":
    with TemporaryDirectory(prefix="pdf-evidence-") as directory:
        try:
            generate(Path(directory), Path(__file__).resolve().parent)
        except subprocess.CalledProcessError as error:
            raise SystemExit(error.stderr.decode(errors="replace")) from error
