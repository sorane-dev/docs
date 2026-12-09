import assert from 'node:assert/strict';
import test from 'node:test';
import { dispatchEgovLaw } from '../../worker/egov-law.js';

test('egov-law proxy forwards validated keyword, laws, and law_data GET requests without credentials', async () => {
  const kwReq = new Request(
    'https://docs.sorane.dev/api/egov-law/keyword?keyword=%E7%A3%81%E6%B0%97%E3%83%87%E3%82%A3%E3%82%B9%E3%82%AF&asof=2023-03-06&limit=3',
    { headers: { Cookie: 'session=secret', Authorization: 'Bearer token' } },
  );
  const kwRes = await dispatchEgovLaw(kwReq, async (url, init) => {
    assert.equal(
      url,
      'https://laws.e-gov.go.jp/api/2/keyword?keyword=%E7%A3%81%E6%B0%97%E3%83%87%E3%82%A3%E3%82%B9%E3%82%AF&asof=2023-03-06&limit=3&offset=0&response_format=json',
    );
    assert.equal(init.redirect, 'manual');
    assert.equal(init.headers, undefined);
    return new Response('{"total_count":1,"items":[]}', { headers: { 'Set-Cookie': 'u=1' } });
  });
  assert.equal(kwRes.status, 200);
  assert.equal(kwRes.headers.get('Content-Type'), 'application/json; charset=utf-8');
  assert.equal(kwRes.headers.get('Set-Cookie'), null);
  assert.equal(await kwRes.text(), '{"total_count":1,"items":[]}');

  const dataReq = new Request(
    'https://docs.sorane.dev/api/egov-law/law_data/405AC0000000088?response_format=json&law_full_text_format=xml',
  );
  const dataRes = await dispatchEgovLaw(dataReq, async (url) => {
    assert.equal(
      url,
      'https://laws.e-gov.go.jp/api/2/law_data/405AC0000000088?response_format=json&law_full_text_format=xml',
    );
    return new Response('{"law_info":{"law_id":"405AC0000000088"}}');
  });
  assert.equal(dataRes.status, 200);

  const unexpected = () => {
    throw new Error('unexpected egress');
  };
  assert.equal(
    (await dispatchEgovLaw(new Request('https://docs.sorane.dev/api/egov-law/keyword', { method: 'POST' }), unexpected))
      .status,
    405,
  );
  assert.equal(
    (await dispatchEgovLaw(new Request('https://docs.sorane.dev/api/egov-law/keyword?keyword=a&asof=bad'), unexpected))
      .status,
    400,
  );
  assert.equal(
    (await dispatchEgovLaw(new Request('https://docs.sorane.dev/api/egov-law/law_data/%2e%2e%2fetc'), unexpected))
      .status,
    404,
  );
  assert.equal(
    (await dispatchEgovLaw(new Request('https://docs.sorane.dev/api/egov-law/unknown'), unexpected)).status,
    404,
  );
});

test('egov-law proxy rejects redirects and oversized upstream bodies', async () => {
  const req = new Request('https://docs.sorane.dev/api/egov-law/law_data/405AC0000000088');
  const redirected = await dispatchEgovLaw(req, async () => Response.redirect('https://example.org/'));
  assert.equal(redirected.status, 502);

  const oversized = await dispatchEgovLaw(
    req,
    async () =>
      new Response(
        new ReadableStream({
          start(controller) {
            controller.enqueue(new Uint8Array(3 * 1024 * 1024));
            controller.enqueue(new Uint8Array(2 * 1024 * 1024));
            controller.close();
          },
        }),
      ),
  );
  assert.equal(oversized.status, 413);
});
