import test from "node:test";
import assert from "node:assert/strict";
import {
  buildCrossDeviceQrUri,
  buildHolderPasskeyBindingPayload,
  computeP256JwkThumbprintFull,
  createCrossDeviceVcSession,
  decryptCrossDeviceHybridPayload,
  decryptCrossDevicePayload,
  encryptCrossDeviceHybridPayload,
  encryptCrossDevicePayload,
  generateRandomNonceBase64Url,
  isDigitalCredentialsSupported,
  registerCrossDevicePqcKemProvider,
  registerPqcJwsVerifier,
  verifyEs256,
  verifyJwsWithPublicJwk,
} from "../../www/sorane-webcrypto-vc.js";

async function generateTestP256KeyPair() {
  const kp = await globalThis.crypto.subtle.generateKey(
    { name: "ECDSA", namedCurve: "P-256" },
    false,
    ["sign", "verify"]
  );
  const exported = await globalThis.crypto.subtle.exportKey("jwk", kp.publicKey);
  return {
    privateKey: kp.privateKey,
    publicJwk: { kty: "EC", crv: "P-256", x: exported.x, y: exported.y },
  };
}

test("verifyEs256 verifies a 64-byte IEEE P1363 signature and rejects tampered input", async () => {
  const { privateKey, publicJwk } = await generateTestP256KeyPair();
  const signingInput = "eyJhbGciOiJFUzI1NiIsInR5cCI6ImtiK2p3dCJ9.eyJhdWQiOiJodHRwczovL3ZlcmlmaWVyLmV4YW1wbGUiLCJub25jZSI6Im4tMTIzIiwiaWF0IjoxNzM1MDAwMDAwLCJzZF9oYXNoIjoiYWJjIn0";
  const sig = new Uint8Array(
    await globalThis.crypto.subtle.sign(
      { name: "ECDSA", hash: { name: "SHA-256" } },
      privateKey,
      new TextEncoder().encode(signingInput)
    )
  );
  assert.equal(sig.length, 64);

  assert.equal(await verifyEs256(publicJwk, signingInput, sig), true);
  assert.equal(await verifyEs256(publicJwk, signingInput + "x", sig), false);
});

test("generateRandomNonceBase64Url generates distinct prefixed nonces", () => {
  const a = generateRandomNonceBase64Url();
  const b = generateRandomNonceBase64Url();
  assert.ok(a.startsWith("n-"));
  assert.ok(b.startsWith("n-"));
  assert.notEqual(a, b);
});

test("cross-device ECDH P-256 + AES-256-GCM envelope encrypts and decrypts VC payload", async () => {
  const session = await createCrossDeviceVcSession();
  assert.ok(session.sessionId.startsWith("n-"));
  assert.equal(session.publicJwk.kty, "EC");
  assert.equal(session.publicJwk.crv, "P-256");

  const sdJwtSample = "eyJhbGciOiJFUzI1NiJ9.eyJfc2QiOlsiYWJjIl19.sig~WyJzYWx0IiwibmFtZSIsIlx1NTMzYSJd~";
  const envelope = await encryptCrossDevicePayload(session.publicJwk, sdJwtSample);
  assert.equal(envelope.v, 3);
  assert.equal(envelope.alg, "ECDH-ES+A256GCM");
  assert.ok(typeof envelope.salt === "string" && envelope.salt.length >= 43);

  const decrypted = await decryptCrossDevicePayload(session.privateKey, envelope);
  assert.equal(decrypted, sdJwtSample);

  // Downgrading v: 3 envelope to v: 2 or v: 1 must fail decryption due to HKDF-SHA-384 + random salt + AAD
  await assert.rejects(() => decryptCrossDevicePayload(session.privateKey, { ...envelope, v: 2 }));
  await assert.rejects(() => decryptCrossDevicePayload(session.privateKey, { ...envelope, v: 1 }));

  // Tampering with ciphertext or salt must fail AES-GCM authentication tag
  const tampered = { ...envelope, ct: envelope.ct.slice(0, -2) + "AA" };
  await assert.rejects(() => decryptCrossDevicePayload(session.privateKey, tampered));
  const badSalt = { ...envelope, salt: envelope.salt.slice(0, -2) + "AA" };
  await assert.rejects(() => decryptCrossDevicePayload(session.privateKey, badSalt));
});

test("cross-device X-Wing+A256GCM hybrid PQC envelope roundtrips via registered KEM provider", async () => {
  const shared = new Uint8Array(32).fill(0x42);
  const ctBytes = new Uint8Array(64).fill(0x7a);
  registerCrossDevicePqcKemProvider({
    alg: "X-Wing+A256GCM",
    encapsulate: () => ({ cipherText: ctBytes, sharedSecret: shared }),
    decapsulate: (kemCt) => {
      assert.deepEqual(kemCt, ctBytes);
      return shared;
    },
  });
  try {
    const env = await encryptCrossDeviceHybridPayload(new Uint8Array(32), "vc-pqc-payload");
    assert.equal(env.v, 3);
    assert.equal(env.alg, "X-Wing+A256GCM");
    assert.ok(env.salt && env.kemCt);
    const pt = await decryptCrossDeviceHybridPayload(new Uint8Array(32), env);
    assert.equal(pt, "vc-pqc-payload");
    await assert.rejects(() =>
      decryptCrossDeviceHybridPayload(new Uint8Array(32), { ...env, ct: env.ct.slice(0, -2) + "AA" })
    );
  } finally {
    registerCrossDevicePqcKemProvider(null);
  }
});

test("isDigitalCredentialsSupported returns false in Node without DigitalCredential", () => {
  assert.equal(isDigitalCredentialsSupported(), false);
});

test("buildCrossDeviceQrUri encodes vc_session, nonce, and epk public JWK", async () => {
  const session = await createCrossDeviceVcSession();
  const uri = buildCrossDeviceQrUri(session, "https://docs.sorane.dev/");
  const parsed = new URL(uri);
  assert.equal(parsed.pathname, "/");
  assert.equal(parsed.searchParams.get("vc_session"), session.sessionId);
  assert.equal(parsed.searchParams.get("nonce"), session.nonce);
  const epk = JSON.parse(parsed.searchParams.get("epk"));
  assert.deepEqual(epk, session.publicJwk);
});

test("buildHolderPasskeyBindingPayload produces canonical JSON and 51-byte SHA-256 DigestInfo", async () => {
  const holder = await generateTestP256KeyPair();
  const passkey = await generateTestP256KeyPair();
  const res = await buildHolderPasskeyBindingPayload({
    holderPublicJwk: holder.publicJwk,
    passkeyRpId: "docs.sorane.dev",
    passkeyCredentialId: "cred-abc-123",
    passkeyPublicJwk: passkey.publicJwk,
    issuedAt: 1700000000,
    nonce: "nonce-test-1",
  });
  const expectedTp = await computeP256JwkThumbprintFull(holder.publicJwk);
  assert.equal(res.payload.purpose, "jpki-holder-passkey-binding");
  assert.equal(res.payload.holder_jwk_thumbprint, expectedTp);
  assert.equal(res.payload.passkey.rp_id, "docs.sorane.dev");
  assert.equal(res.payload.passkey.credential_id, "cred-abc-123");
  const diBytes = Buffer.from(res.digestInfoBase64Url, "base64url");
  assert.equal(diBytes.length, 51);
  assert.equal(diBytes[0], 0x30);
  assert.equal(diBytes[1], 0x31);
  assert.equal(diBytes[18], 0x20);
});

test("verifyJwsWithPublicJwk dispatches EC P-256 to WebCrypto and AKP PQC to registered WASM verifier", async () => {
  const { privateKey, publicJwk } = await generateTestP256KeyPair();
  const input = "eyJhbGciOiJFUzI1NiJ9.eyJzdWIiOiIxIn0";
  const sig = new Uint8Array(
    await globalThis.crypto.subtle.sign(
      { name: "ECDSA", hash: { name: "SHA-256" } },
      privateKey,
      new TextEncoder().encode(input)
    )
  );
  assert.equal(await verifyJwsWithPublicJwk(publicJwk, input, sig), true);

  registerPqcJwsVerifier((alg, pkB64u, _input, sigB64u) => {
    return alg === "FN-DSA-512" && pkB64u === "AAAA" && sigB64u.length > 0;
  });
  try {
    assert.equal(
      await verifyJwsWithPublicJwk(
        { kty: "AKP", alg: "FN-DSA-512", pub: "AAAA" },
        "eyJhbGciOiJGTi1EU0EtNTEyIn0.e30",
        new Uint8Array([1, 2, 3])
      ),
      true
    );
  } finally {
    registerPqcJwsVerifier(null);
  }
});
