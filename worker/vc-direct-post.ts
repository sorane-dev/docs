// SPDX-License-Identifier: AGPL-3.0-only
import { BodyTooLargeError, readBody, readJsonObject } from './request-body.js';
/**
 * Phase 4C: OID4VP `response_mode=direct_post` CORS Relay Worker
 *
 * Security invariants:
 * - Only `POST /api/vc/direct-post` with JSON `{ response_uri, form_body }` is accepted.
 * - Strict SSRF protection: only `https://` URLs with public hostnames/IPs are allowed.
 *   Loopback, private IPv4/IPv6 ranges, link-local / cloud metadata (`169.254.169.254`),
 *   CGNAT (`100.64.0.0/10`), `.local` / `.internal` hostnames, and userinfo (`@`) are rejected.
 * - `vp_token` / `form_body` contents are NEVER logged or persisted.
 */

const DIRECT_POST_PATH = '/api/vc/direct-post';
const MAX_URI_LEN = 2048;
const MAX_FORM_BODY_BYTES = 512 * 1024; // 512 KiB
const MAX_VERIFIER_RESPONSE_BYTES = 256 * 1024;

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: {
      'content-type': 'application/json; charset=utf-8',
      'cache-control': 'no-store',
    },
  });
}

function isPrivateOrReservedIpv4(host: string): boolean {
  const parts = host.split('.');
  if (parts.length !== 4) return false;
  const nums = parts.map((p) => (/^\d{1,3}$/.test(p) ? Number(p) : -1));
  if (nums.some((n) => n < 0 || n > 255)) return false;

  const [a, b] = nums;
  if (a === 0) return true; // 0.0.0.0/8
  if (a === 10) return true; // 10.0.0.0/8
  if (a === 127) return true; // 127.0.0.0/8 loopback
  if (a === 169 && b === 254) return true; // 169.254.0.0/16 link-local & metadata
  if (a === 172 && b >= 16 && b <= 31) return true; // 172.16.0.0/12
  if (a === 192 && b === 168) return true; // 192.168.0.0/16
  if (a === 100 && b >= 64 && b <= 127) return true; // 100.64.0.0/10 CGNAT
  if (a >= 224) return true; // multicast / reserved
  return false;
}

/** Expand an IPv6 literal (with or without brackets, optionally with a dotted IPv4 tail) into eight 16-bit groups. */
function parseIpv6(host: string): number[] | null {
  let text = host.startsWith('[') && host.endsWith(']') ? host.slice(1, -1) : host;
  text = text.toLowerCase();
  if (!text.includes(':')) return null;
  const zone = text.indexOf('%');
  if (zone >= 0) text = text.slice(0, zone);
  // A dotted IPv4 tail (`::ffff:127.0.0.1`) becomes two groups.
  const lastColon = text.lastIndexOf(':');
  const tail = text.slice(lastColon + 1);
  if (tail.includes('.')) {
    const parts = tail.split('.');
    if (parts.length !== 4 || parts.some((p) => !/^\d{1,3}$/.test(p) || Number(p) > 255)) return null;
    const [a, b, c, d] = parts.map(Number);
    text = `${text.slice(0, lastColon + 1)}${((a << 8) | b).toString(16)}:${((c << 8) | d).toString(16)}`;
  }
  const halves = text.split('::');
  if (halves.length > 2) return null;
  const toGroups = (part: string): number[] | null => {
    if (!part) return [];
    const groups = part.split(':');
    if (groups.some((g) => !/^[0-9a-f]{1,4}$/.test(g))) return null;
    return groups.map((g) => parseInt(g, 16));
  };
  const head = toGroups(halves[0]);
  const rest = halves.length === 2 ? toGroups(halves[1]) : [];
  if (!head || !rest) return null;
  if (halves.length === 1) return head.length === 8 ? head : null;
  const missing = 8 - head.length - rest.length;
  if (missing < 1) return null;
  return [...head, ...new Array<number>(missing).fill(0), ...rest];
}

function embeddedIpv4(hi: number, lo: number): string {
  return `${hi >> 8}.${hi & 0xff}.${lo >> 8}.${lo & 0xff}`;
}

function isPrivateOrReservedIpv6(host: string): boolean {
  const g = parseIpv6(host);
  if (!g) {
    // Anything that looks like an IPv6 literal but does not parse is refused rather than allowed.
    return host.includes(':');
  }
  const zeros = (from: number, to: number) => g.slice(from, to).every((x) => x === 0);
  if (zeros(0, 8)) return true; // :: unspecified
  if (zeros(0, 7) && g[7] === 1) return true; // ::1 loopback
  // IPv4-mapped (::ffff:0:0/96) and IPv4-compatible (::/96): the URL parser writes these in hex (`[::ffff:7f00:1]`).
  if (zeros(0, 5) && (g[5] === 0xffff || g[5] === 0)) return true;
  // NAT64 well-known prefix 64:ff9b::/96 and local-use 64:ff9b:1::/48 reach IPv4 through a translator.
  if (g[0] === 0x64 && g[1] === 0xff9b) {
    if (g[2] === 1) return true;
    if (zeros(2, 6) && isPrivateOrReservedIpv4(embeddedIpv4(g[6], g[7]))) return true;
  }
  // 6to4 (2002::/16) carries an IPv4 address in its second and third groups.
  if (g[0] === 0x2002 && isPrivateOrReservedIpv4(embeddedIpv4(g[1], g[2]))) return true;
  if ((g[0] & 0xfe00) === 0xfc00) return true; // fc00::/7 unique local
  if ((g[0] & 0xffc0) === 0xfe80) return true; // fe80::/10 link-local
  if ((g[0] & 0xffc0) === 0xfec0) return true; // fec0::/10 site-local (deprecated)
  if ((g[0] & 0xff00) === 0xff00) return true; // ff00::/8 multicast
  return false;
}

export function validateRelayTargetUri(raw: string): { ok: true; url: URL } | { ok: false; error: string } {
  const trimmed = raw.trim();
  if (!trimmed || trimmed.length > MAX_URI_LEN) {
    return { ok: false, error: 'response_uri が空または長すぎます。' };
  }
  if (/[\s"'\\<>]/.test(trimmed)) {
    return { ok: false, error: 'response_uri に使用できない文字が含まれています。' };
  }
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return { ok: false, error: 'response_uri の URL 形式が不正です。' };
  }
  if (parsed.protocol !== 'https:') {
    return { ok: false, error: 'Relay 送信先は https:// のみ許可されています。' };
  }
  if (parsed.username || parsed.password) {
    return { ok: false, error: 'userinfo を含む URL は許可されていません。' };
  }
  const hostname = parsed.hostname.toLowerCase();
  if (!hostname || hostname === 'localhost' || hostname.endsWith('.localhost') || hostname.endsWith('.local') || hostname.endsWith('.internal')) {
    return { ok: false, error: 'ローカルまたは内部ホストへの Relay 送信は禁止されています。' };
  }
  if (isPrivateOrReservedIpv4(hostname) || isPrivateOrReservedIpv6(hostname)) {
    return { ok: false, error: 'プライベート IP / メタデータ IP への Relay 送信は禁止されています。' };
  }
  return { ok: true, url: parsed };
}

export async function dispatchVcDirectPost(request: Request): Promise<Response | null> {
  const url = new URL(request.url);
  if (url.pathname !== DIRECT_POST_PATH) {
    return null;
  }

  if (request.method !== 'POST') {
    return jsonResponse({ error: 'Method Not Allowed' }, 405);
  }

  const payload = await readJsonObject(request, 6 * (MAX_FORM_BODY_BYTES + MAX_URI_LEN) + 1024).catch(error => {
    if (error instanceof BodyTooLargeError) return 'too_large' as const;
    throw error;
  });
  if (payload === 'too_large') return jsonResponse({ error: 'payload_too_large' }, 413);
  if (!payload) return jsonResponse({ error: 'JSON リクエストの解析に失敗しました。' }, 400);

  if (typeof payload.response_uri !== 'string' || typeof payload.form_body !== 'string') {
    return jsonResponse({ error: 'response_uri と form_body は文字列である必要があります。' }, 400);
  }

  if (new TextEncoder().encode(payload.form_body).byteLength > MAX_FORM_BODY_BYTES) {
    return jsonResponse({ error: 'form_body がサイズ上限 (512 KiB) を超えています。' }, 413);
  }

  const target = validateRelayTargetUri(payload.response_uri);
  if (!target.ok) {
    return jsonResponse({ error: target.error }, 400);
  }

  try {
    const upstream = await fetch(target.url.toString(), {
      method: 'POST',
      headers: {
        'content-type': 'application/x-www-form-urlencoded',
        'user-agent': 'soraneDocs-OID4VP-Relay/1.0',
      },
      body: payload.form_body,
      redirect: 'manual',
    });

    const bodyText = new TextDecoder().decode(await readBody(upstream, MAX_VERIFIER_RESPONSE_BYTES));
    let redirectUri: string | null = upstream.headers.get('location');
    if (!redirectUri && bodyText.trim().startsWith('{')) {
      try {
        const parsed = JSON.parse(bodyText) as { redirect_uri?: unknown };
        if (typeof parsed.redirect_uri === 'string') {
          redirectUri = parsed.redirect_uri;
        }
      } catch {
        // Ignore non-JSON or malformed JSON body
      }
    }

    return jsonResponse({
      status: upstream.status,
      response_uri: target.url.toString(),
      body: bodyText.slice(0, 64 * 1024),
      redirect_uri: redirectUri,
      relayed: true,
    });
  } catch (err) {
    if (err instanceof BodyTooLargeError) return jsonResponse({ error: 'verifier_response_too_large' }, 502);
    const message = err instanceof Error ? err.message : 'Upstream fetch failed';
    return jsonResponse({ error: `Verifier への Relay 送信に失敗しました: ${message}` }, 502);
  }
}
