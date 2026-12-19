// Read-only App Store Connect status for soraneDocs. No third-party dependencies.
import { createPrivateKey, sign } from 'node:crypto';
import { appendFileSync } from 'node:fs';
import { setTimeout as delay } from 'node:timers/promises';
import { pathToFileURL } from 'node:url';

const api = 'https://api.appstoreconnect.apple.com';
const bundleId = 'dev.sorane.docs';
const encode = value => Buffer.from(JSON.stringify(value)).toString('base64url');

export function isTransientAscError(error) {
  if (!error) return false;
  if (error.transient === true) return true;
  if (error.name === 'TimeoutError' || error.name === 'AbortError') return true;
  if (error instanceof TypeError) return true;
  return false;
}

export async function withTransientRetry(
  fn,
  { maxAttempts = 3, baseDelayMs = 2000, sleep = delay, onRetry = () => {} } = {},
) {
  let attempt = 0;
  for (;;) {
    attempt += 1;
    try {
      return await fn();
    } catch (error) {
      if (!isTransientAscError(error) || attempt >= maxAttempts) {
        throw error;
      }
      const waitMs = baseDelayMs * attempt;
      onRetry(error, attempt, waitMs);
      await sleep(waitMs);
    }
  }
}

function createAscClient({
  keyBase64 = process.env.ASC_API_KEY_P8_BASE64,
  keyId = process.env.ASC_API_KEY_ID,
  issuerId = process.env.ASC_API_ISSUER_ID,
  fetchImpl = fetch,
  sleep = delay,
} = {}) {
  const key = createPrivateKey(Buffer.from(keyBase64, 'base64'));
  return async function get(path, params) {
    return withTransientRetry(
      async () => {
        const url = new URL(path, api);
        if (url.origin !== api) throw new Error('Unexpected App Store Connect pagination URL');
        if (params) url.search = new URLSearchParams(params);
        const now = Math.floor(Date.now() / 1000);
        const header = encode({ alg: 'ES256', kid: keyId, typ: 'JWT' });
        const claims = encode({ iss: issuerId, aud: 'appstoreconnect-v1', iat: now, exp: now + 300 });
        const payload = header + '.' + claims;
        const signature = sign('sha256', Buffer.from(payload), { key, dsaEncoding: 'ieee-p1363' });
        const response = await fetchImpl(url, {
          headers: { Authorization: 'Bearer ' + payload + '.' + signature.toString('base64url') },
          redirect: 'error',
          signal: AbortSignal.timeout(30000),
        });
        if (!response.ok) {
          const errorBody = await response.json().catch(() => ({}));
          const detail = (errorBody.errors ?? []).map(e => e.code + ' ' + e.detail).join(', ');
          const err = new Error('App Store Connect HTTP ' + response.status + ': ' + detail);
          err.status = response.status;
          err.transient = response.status === 408 || response.status === 429 || response.status >= 500;
          throw err;
        }
        return response.json();
      },
      {
        sleep,
        onRetry: (error, attempt, waitMs) => {
          console.warn(
            `App Store Connect request transient failure (attempt ${attempt}): ${error?.message ?? error}; retrying in ${waitMs}ms`,
          );
        },
      },
    );
  };
}

function report(line) {
  console.log(line);
  if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, line + '\n');
}

export async function pollPlatformBuilds({
  get,
  appId,
  platform,
  marketingVersion,
  buildNumber,
  timeoutMs = 20 * 60000,
  pollIntervalMs = 30000,
  sleep = delay,
  now = () => Date.now(),
  emit = report,
  log = console.log,
  warn = console.warn,
}) {
  const exact = Boolean(buildNumber);
  const params = {
    'filter[app]': appId,
    'filter[preReleaseVersion.platform]': platform,
    include: 'preReleaseVersion,buildBetaDetail,betaGroups',
    'fields[betaGroups]': 'isInternalGroup',
    sort: '-uploadedDate',
    limit: '50',
  };
  if (exact) {
    params['filter[version]'] = buildNumber;
    params['filter[preReleaseVersion.version]'] = marketingVersion;
  } else {
    params['filter[expired]'] = 'false';
  }

  emit('### ' + platform + ' TestFlight');
  const deadline = now() + timeoutMs;
  for (;;) {
    let found = false;
    let processing = false;
    try {
      let page = await get('/v1/builds', params);
      do {
        for (const build of page.data) {
          found = true;
          const attrs = build.attributes;
          const related = name => {
            const ref = build.relationships[name]?.data;
            return page.included?.find(item => item.type === ref?.type && item.id === ref.id)?.attributes;
          };
          const beta = related('buildBetaDetail') ?? {};
          const version = related('preReleaseVersion')?.version;
          const groups = build.relationships.betaGroups;
          const line = `- ${version ?? '?'} (${attrs.version}), processing=${attrs.processingState}, internal=${beta.internalBuildState ?? '?'}, external=${beta.externalBuildState ?? '?'}, groups=${groups?.meta?.paging?.total ?? groups?.data?.length ?? '?'}, expires=${attrs.expirationDate ?? '?'}`;
          processing = attrs.processingState === 'PROCESSING' ||
            (attrs.processingState === 'VALID' && (!beta.internalBuildState || beta.internalBuildState === 'PROCESSING'));
          if (exact && processing) log(line);
          else emit(line);
          if (exact && !processing && (attrs.expired || attrs.processingState !== 'VALID' ||
              !['IN_BETA_TESTING', 'READY_FOR_BETA_TESTING'].includes(beta.internalBuildState))) {
            throw new Error('The uploaded build requires attention in App Store Connect');
          }
          if (exact && beta.internalBuildState === 'READY_FOR_BETA_TESTING') {
            log('::warning::Apple reports the build is ready. Internal testing has not started.');
          }
        }
        page = page.links?.next ? await get(page.links.next) : null;
      } while (page);
    } catch (error) {
      if (!exact || !isTransientAscError(error) || now() >= deadline) {
        throw error;
      }
      warn(`Transient App Store Connect poll error (${error?.message ?? error}); retrying in ${Math.round(pollIntervalMs / 1000)}s`);
      await sleep(pollIntervalMs);
      continue;
    }
    if (!exact || (found && !processing)) {
      if (!found) emit('- No unexpired builds.');
      break;
    }
    if (now() >= deadline) throw new Error('Timed out waiting for the uploaded build');
    await sleep(pollIntervalMs);
  }
}

async function main() {
  const get = createAscClient();
  const apps = await get('/v1/apps', { 'filter[bundleId]': bundleId });
  if (apps.data.length !== 1) throw new Error('Expected one accessible app for ' + bundleId);
  const appId = apps.data[0].id;
  const { PLATFORM, MARKETING_VERSION, BUILD_NUMBER } = process.env;
  const exact = Boolean(BUILD_NUMBER);
  if (exact && (!MARKETING_VERSION || !PLATFORM)) throw new Error('Missing version or platform');
  for (const platform of PLATFORM ? [PLATFORM] : ['MAC_OS', 'IOS']) {
    await pollPlatformBuilds({
      get,
      appId,
      platform,
      marketingVersion: MARKETING_VERSION,
      buildNumber: BUILD_NUMBER,
    });
  }
}

const isMain = process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href;
if (isMain) {
  await main();
}
