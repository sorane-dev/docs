# Synthetic PDF validation evidence

`archive.pdf` has a CMS document signature, an RFC 3161 signature timestamp,
a Document Security Store with a certificate, CRL and OCSP response, and an
incremental RFC 3161 document timestamp. `root.pem` is the synthetic test
trust anchor. `revoked.crl.der` was issued after the document timestamp and
lists the document signer as revoked. `archive-only.pdf` uses only a
document timestamp for proof of existence. `delegated.ocsp.der` was signed
by a directly authorized test responder with the OCSP no-check extension.

To regenerate the fixtures, run `python3 generate.py` with OpenSSL 3.5 or
later on the path, or set `OPENSSL` to its executable. The generator verifies
the detached signature value and the timestamp responses independently through
OpenSSL. It creates test private keys in a temporary directory and stores only
the public certificates and signed evidence here.
