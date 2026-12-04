# Synthetic signed PDFs

These one-page PDFs were generated for automated testing. Each has the
`ETSI.CAdES.detached` subfilter, a padded hex `Contents` value, and a self-signed
certificate with the subject `CN=Synthetic PDF Signature Test`. The signed
attributes and values were generated independently with OpenSSL 3.5.10
(`openssl cms -sign -binary -cades -nosmimecap`), and checked with
`openssl cms -verify -binary -noverify` over the concatenated byte ranges.
There are no production documents, trust anchors or private keys here.

- `rsa-sha256.pdf` uses RSA-2048 PKCS #1 v1.5 and SHA-256.
- `ecdsa-p384-sha384.pdf` uses P-384 and SHA-384, with a SubjectKeyIdentifier signer ID.
- `ml-dsa-87-sha512.pdf` uses ML-DSA-87 and a SHA-512 CMS content digest.

`synthetic-signing-key.der` is a deliberately public, test-only PKCS#8 RSA
private key. `synthetic-signing-cert.der` is its self-signed certificate
(CN Synthetic Test Signer). They test the signing path without a card.
