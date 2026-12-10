import test from "node:test";
import assert from "node:assert/strict";
import {
  buildCrossDeviceQrUri,
  buildHolderPasskeyBindingPayload,
  clearKey,
  computeJwkThumbprintShort,
  computeP256JwkThumbprintFull,
  createCrossDeviceVcSession,
  decryptCrossDevicePayload,
  encryptCrossDevicePayload,
  generateNonExtractableEs256Key,
  generateRandomNonceBase64Url,
  getKeyInfo,
  getOrCreateKeyInfo,
  isDigitalCredentialsSupported,
  pollCrossDeviceRelayOnce,
  signEs256,
  submitOid4vpDirectPost,
  verifyEs256,
} from "../../www/sorane-webcrypto-vc.js";

test("WebCrypto ES256 keypair is non-extractable and yields deterministic RFC 7638 thumbprint", async () => {
  await clearKey("holder-test");
  const created = await generateNonExtractableEs256Key("holder-test");
  assert.equal(created.role, "holder-test");
  assert.equal(created.extractable, false);
  assert.equal(created.backend, "webcrypto_indexeddb");
  assert.equal(created.publicJwk.kty, "EC");
  assert.equal(created.publicJwk.crv, "P-256");
  assert.equal(created.publicJwk.alg, "ES256");
  assert.equal(typeof created.publicJwk.x, "string");
  assert.equal(typeof created.publicJwk.y, "string");
  assert.equal(created.thumbprint.length, 12);

  // Recomputing RFC 7638 thumbprint from public JWK must match identically.
  const recomputed = await computeJwkThumbprintShort(created.publicJwk);
  assert.equal(recomputed, created.thumbprint);

  // Subsequent getOrCreateKeyInfo returns the persisted key instead of regenerating.
  const loaded = await getOrCreateKeyInfo("holder-test");
  assert.equal(loaded.thumbprint, created.thumbprint);
  assert.deepEqual(loaded.publicJwk, created.publicJwk);

  await clearKey("holder-test");
  const afterClear = await getKeyInfo("holder-test");
  assert.equal(afterClear, null);
});

test("signEs256 produces a valid 64-byte IEEE P1363 signature verifiable by public JWK", async () => {
  await clearKey("holder-sign-test");
  const info = await getOrCreateKeyInfo("holder-sign-test");
  const signingInput = "eyJhbGciOiJFUzI1NiIsInR5cCI6ImtiK2p3dCJ9.eyJhdWQiOiJodHRwczovL3ZlcmlmaWVyLmV4YW1wbGUiLCJub25jZSI6Im4tMTIzIiwiaWF0IjoxNzM1MDAwMDAwLCJzZF9oYXNoIjoiYWJjIn0";

  const sig = await signEs256("holder-sign-test", signingInput);
  assert.ok(sig instanceof Uint8Array);
  assert.equal(sig.length, 64);

  const ok = await verifyEs256(info.publicJwk, signingInput, sig);
  assert.equal(ok, true);

  const tamperedOk = await verifyEs256(info.publicJwk, signingInput + "x", sig);
  assert.equal(tamperedOk, false);

  await clearKey("holder-sign-test");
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
  assert.equal(envelope.v, 2);
  assert.equal(envelope.alg, "ECDH-ES+A256GCM");

  const decrypted = await decryptCrossDevicePayload(session.privateKey, envelope);
  assert.equal(decrypted, sdJwtSample);

  // Downgrading v: 2 envelope to v: 1 (raw ECDH key) must fail decryption due to HKDF domain separation
  await assert.rejects(() => decryptCrossDevicePayload(session.privateKey, { ...envelope, v: 1 }));

  // Tampering with ciphertext must fail AES-GCM authentication tag
  const tampered = { ...envelope, ct: envelope.ct.slice(0, -2) + "AA" };
  await assert.rejects(() => decryptCrossDevicePayload(session.privateKey, tampered));
});

test("submitOid4vpDirectPost falls back to /api/vc/direct-post relay when direct fetch fails and allowRelay=true", async () => {
  const originalFetch = globalThis.fetch;
  const calls = [];
  globalThis.fetch = async (url, init) => {
    calls.push({ url, init });
    if (url === "https://verifier.example.jp/oid4vp/post") {
      throw new TypeError("Failed to fetch (CORS)");
    }
    if (url === "/api/vc/direct-post") {
      return new Response(
        JSON.stringify({
          status: 200,
          response_uri: "https://verifier.example.jp/oid4vp/post",
          body: '{"ok":true}',
          redirect_uri: "https://verifier.example.jp/done",
          relayed: true,
        }),
        { status: 200, headers: { "content-type": "application/json" } }
      );
    }
    throw new Error(`Unexpected URL: ${url}`);
  };

  try {
    await assert.rejects(() =>
      submitOid4vpDirectPost("https://verifier.example.jp/oid4vp/post", "vp_token=abc", {
        allowRelay: false,
      })
    );

    const relayed = await submitOid4vpDirectPost(
      "https://verifier.example.jp/oid4vp/post",
      "vp_token=abc",
      { allowRelay: true }
    );
    assert.equal(relayed.relayed, true);
    assert.equal(relayed.status, 200);
    assert.equal(relayed.redirect_uri, "https://verifier.example.jp/done");
    assert.equal(calls.length, 3);
  } finally {
    globalThis.fetch = originalFetch;
  }
});

test("isDigitalCredentialsSupported returns false in Node without DigitalCredential", () => {
  assert.equal(isDigitalCredentialsSupported(), false);
});

test("buildCrossDeviceQrUri encodes vc_session, nonce, and epk public JWK", async () => {
  const session = await createCrossDeviceVcSession();
  const uri = buildCrossDeviceQrUri(session, "https://docs.sorane.dev/");
  const parsed = new URL(uri);
  assert.equal(parsed.pathname, "/spot/");
  assert.equal(parsed.searchParams.get("vc_session"), session.sessionId);
  assert.equal(parsed.searchParams.get("nonce"), session.nonce);
  const epk = JSON.parse(parsed.searchParams.get("epk"));
  assert.deepEqual(epk, session.publicJwk);
});

test("buildHolderPasskeyBindingPayload produces canonical JSON and 51-byte SHA-256 DigestInfo", async () => {
  await clearKey("holder-binding-test");
  await clearKey("passkey-sim-test");
  const holder = await generateNonExtractableEs256Key("holder-binding-test");
  const passkey = await generateNonExtractableEs256Key("passkey-sim-test");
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

test("pollCrossDeviceRelayOnce fetches signed spot-relay inbox and decrypts matching VC envelope", async () => {
  const { generateSpotSigningKey, spotTenantIdForKey } = await import("../../www/spot/relay-auth.js");
  const session = await createCrossDeviceVcSession();
  const signingKey = await generateSpotSigningKey("ES256");
  const tenantId = await spotTenantIdForKey(signingKey);
  const uri = buildCrossDeviceQrUri(session, "https://docs.sorane.dev", {
    tenantId,
    relayBase: "https://docs.sorane.dev",
  });
  const parsedUri = new URL(uri);
  assert.equal(parsedUri.searchParams.get("tenant_id"), tenantId);
  assert.equal(parsedUri.searchParams.get("relay"), "https://docs.sorane.dev");

  const sdJwt = "eyJhbGciOiJFUzI1NiJ9.eyJfc2QiOlsiYWJjIl19.sig~";
  const envelope = await encryptCrossDevicePayload(session.publicJwk, sdJwt);
  const fetchImpl = async (url, init) => {
    assert.ok(url.startsWith("https://docs.sorane.dev/api/relay/v1/inbox?"));
    assert.ok(init.headers["x-spot-signature"]);
    return new Response(
      JSON.stringify({
        ok: true,
        tenant_id: tenantId,
        items: [
          {
            envelope_id: "a".repeat(64),
            form_id: session.sessionId,
            envelope: `spot1:${JSON.stringify(envelope)}`,
            received_at: 1700000001000,
          },
        ],
      }),
      { status: 200, headers: { "content-type": "application/json" } }
    );
  };
  const outcome = await pollCrossDeviceRelayOnce({
    relayBase: "https://docs.sorane.dev",
    tenantId,
    signingKey,
    session,
    since: 0,
    fetchImpl,
  });
  assert.equal(outcome.found, true);
  assert.equal(outcome.credentialText, sdJwt);
  assert.equal(outcome.nextSince, 1700000001001);
});
