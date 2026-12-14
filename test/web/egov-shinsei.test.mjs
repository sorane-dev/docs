import assert from 'node:assert/strict';
import test from 'node:test';
import { dispatchEgovShinsei } from '../../worker/egov-shinsei.js';

const env = { EGOV_CLIENT_ID: 'sorane-client', EGOV_CLIENT_SECRET: 'server-secret', EGOV_SHINSEI_TOKEN_URL: 'https://auth.example.test/oauth2/token' };
const VERIFIER = 'sorane-egov-pkce-code-verifier-example-1234567890';

function tokenRequest(body, headers = {}) {
  return new Request('https://docs.sorane.dev/api/egov-shinsei/token', {
    method: 'POST',
    headers: { 'Content-Type': 'application/x-www-form-urlencoded', ...headers },
    body,
  });
}

const unexpected = () => {
  throw new Error('unexpected egress');
};

test('egov-shinsei token exchange forwards a PKCE authorization_code request with the server secret', async () => {
  const body = `grant_type=authorization_code&code=abc&redirect_uri=${encodeURIComponent('https://docs.sorane.dev/oauth/callback')}&client_id=sorane-client&code_verifier=${VERIFIER}`;
  const res = await dispatchEgovShinsei(tokenRequest(body), env, async (url, init) => {
    assert.equal(url, 'https://auth.example.test/oauth2/token');
    assert.equal(init.redirect, 'manual');
    const sent = new URLSearchParams(init.body);
    assert.equal(sent.get('client_secret'), 'server-secret');
    assert.equal(sent.get('client_id'), 'sorane-client');
    assert.equal(sent.get('code_verifier'), VERIFIER);
    return new Response('{"access_token":"t","token_type":"Bearer"}', { headers: { 'Content-Type': 'application/json' } });
  });
  assert.equal(res.status, 200);
  assert.equal(res.headers.get('Cache-Control'), 'no-store');
  assert.equal(await res.text(), '{"access_token":"t","token_type":"Bearer"}');
});

test('egov-shinsei token exchange accepts same-origin browser requests and refresh_token grants', async () => {
  const res = await dispatchEgovShinsei(
    tokenRequest('grant_type=refresh_token&refresh_token=r1&client_id=sorane-client', { Origin: 'https://docs.sorane.dev' }),
    env,
    async (_url, init) => {
      const sent = new URLSearchParams(init.body);
      assert.equal(sent.get('refresh_token'), 'r1');
      assert.equal(sent.get('client_secret'), 'server-secret');
      return new Response('{"access_token":"t2"}');
    },
  );
  assert.equal(res.status, 200);
});

test('egov-shinsei token exchange rejects cross-origin, non-PKCE and unexpected requests without egress', async () => {
  const good = `grant_type=authorization_code&code=abc&redirect_uri=x&code_verifier=${VERIFIER}`;
  const cases = [
    [tokenRequest(good, { Origin: 'https://evil.example' }), 403],
    [tokenRequest(good, { Origin: 'null' }), 403],
    [tokenRequest('grant_type=authorization_code&code=abc&redirect_uri=x'), 400],
    [tokenRequest('grant_type=authorization_code&code=abc&redirect_uri=x&code_verifier=short'), 400],
    [tokenRequest(`grant_type=authorization_code&redirect_uri=x&code_verifier=${VERIFIER}`), 400],
    [tokenRequest(`grant_type=authorization_code&code=abc&code_verifier=${VERIFIER}`), 400],
    [tokenRequest(`${good}&code=def`), 400],
    [tokenRequest(`${good}&scope=openid`), 400],
    [tokenRequest('grant_type=refresh_token'), 400],
    [tokenRequest('grant_type=client_credentials'), 400],
    [tokenRequest('grant_type=password&username=a&password=b'), 400],
    [new Request('https://docs.sorane.dev/api/egov-shinsei/token'), 405],
  ];
  for (const [req, status] of cases) {
    const res = await dispatchEgovShinsei(req, env, unexpected);
    assert.equal(res.status, status);
    assert.doesNotMatch(await res.text(), /server-secret/);
  }
});
