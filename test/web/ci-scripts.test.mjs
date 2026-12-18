import test from 'node:test';
import assert from 'node:assert/strict';

import {
  findBlockingRuns,
  waitForAppleRunner,
} from '../../scripts/wait-for-apple-runner.mjs';
import {
  isTransientAscError,
  withTransientRetry,
  pollPlatformBuilds,
} from '../../scripts/testflight-status.mjs';

test('findBlockingRuns serializes Desktop -> MAS -> iOS without deadlocking', () => {
  const runs = [
    { id: 100, path: '.github/workflows/desktop-ci.yml', status: 'in_progress' },
    { id: 101, path: '.github/workflows/mas-release.yml', status: 'in_progress' },
    { id: 102, path: '.github/workflows/ios-release.yml', status: 'in_progress' },
  ];
  const jobsByRunId = new Map([
    [100, [{ name: 'Wait for Apple runner', status: 'in_progress', labels: ['ubuntu-latest'] }]],
    [101, [{ name: 'Wait for Apple runner', status: 'in_progress', labels: ['ubuntu-latest'] }]],
    [102, [{ name: 'Wait for Apple runner', status: 'in_progress', labels: ['ubuntu-latest'] }]],
  ]);

  // Priority 0 (Desktop) must proceed immediately so the chain never deadlocks.
  assert.deepEqual(
    findBlockingRuns({ currentRunId: 100, currentPriority: 0, runs, jobsByRunId }),
    [],
  );
  // Priority 1 (MAS) yields to Desktop.
  const masBlockers = findBlockingRuns({ currentRunId: 101, currentPriority: 1, runs, jobsByRunId });
  assert.equal(masBlockers.length, 1);
  assert.equal(masBlockers[0].runId, 100);
  // Priority 2 (iOS) yields to Desktop and MAS.
  const iosBlockers = findBlockingRuns({ currentRunId: 102, currentPriority: 2, runs, jobsByRunId });
  assert.deepEqual(iosBlockers.map(b => b.runId), [100, 101]);
});

test('findBlockingRuns blocks even higher priority when an xcode-27 job is already running', () => {
  const runs = [
    { id: 200, path: '.github/workflows/desktop-ci.yml', status: 'in_progress' },
    { id: 199, path: '.github/workflows/mas-release.yml', status: 'in_progress' },
  ];
  const jobsByRunId = new Map([
    [200, [{ name: 'Wait for Apple runner', status: 'in_progress', labels: ['ubuntu-latest'] }]],
    [199, [{ name: 'macOS App Store (arm64)', status: 'in_progress', labels: ['xcode-27'] }]],
  ]);
  const blockers = findBlockingRuns({ currentRunId: 200, currentPriority: 0, runs, jobsByRunId });
  assert.equal(blockers.length, 1);
  assert.equal(blockers[0].runId, 199);
});

test('findBlockingRuns unblocks once Desktop Apple jobs finish even if Windows/Linux still run', () => {
  const runs = [
    { id: 300, path: '.github/workflows/desktop-ci.yml', status: 'in_progress' },
    { id: 301, path: '.github/workflows/mas-release.yml', status: 'in_progress' },
  ];
  const jobsByRunId = new Map([
    [300, [
      { name: 'Validate release source', status: 'completed', labels: ['ubuntu-latest'] },
      { name: 'Wait for Apple runner', status: 'completed', labels: ['ubuntu-latest'] },
      { name: 'macOS arm64', status: 'completed', labels: ['xcode-27'] },
      { name: 'iOS arm64', status: 'completed', labels: ['xcode-27'] },
      { name: 'Windows x64', status: 'in_progress', labels: ['windows-2022'] },
    ]],
    [301, [{ name: 'Wait for Apple runner', status: 'in_progress', labels: ['ubuntu-latest'] }]],
  ]);
  assert.deepEqual(
    findBlockingRuns({ currentRunId: 301, currentPriority: 1, runs, jobsByRunId }),
    [],
  );
});

test('waitForAppleRunner retries transient API errors and unblocks when runner clears', async () => {
  let poll = 0;
  let clock = 0;
  const fetchFn = async (_base, _token, path) => {
    if (path.includes('status=in_progress')) {
      poll += 1;
      if (poll === 1) {
        const err = new Error('transient');
        err.name = 'TimeoutError';
        throw err;
      }
      if (poll === 2) {
        return { workflow_runs: [{ id: 10, path: '.github/workflows/desktop-ci.yml', status: 'in_progress' }] };
      }
      return { workflow_runs: [] };
    }
    if (path.includes('status=queued')) return { workflow_runs: [] };
    if (path.includes('/runs/10/jobs')) {
      return { jobs: [{ name: 'macOS arm64', status: 'in_progress', labels: ['xcode-27'] }] };
    }
    throw new Error(`unexpected path: ${path}`);
  };
  const result = await waitForAppleRunner({
    token: 'tok',
    repository: 'sorane-dev/docs',
    currentRunId: 20,
    currentPriority: 1,
    maxWaitMinutes: 10,
    pollIntervalMs: 1000,
    fetchFn,
    sleep: async ms => { clock += ms; },
    now: () => clock,
    log: () => {},
  });
  assert.equal(result.timedOut, false);
  assert.equal(poll, 3);
  assert.equal(clock, 2000);
});

test('testflight-status retries transient TimeoutError during polling and succeeds', async () => {
  let calls = 0;
  let clock = 0;
  const emitted = [];
  const warnings = [];
  const get = async () => {
    calls += 1;
    if (calls === 1) {
      const err = new DOMException('The operation was aborted due to timeout', 'TimeoutError');
      throw err;
    }
    if (calls === 2) {
      return {
        data: [{
          attributes: { version: '541', processingState: 'VALID', expired: false, expirationDate: '2027-03-17' },
          relationships: {
            preReleaseVersion: { data: { type: 'preReleaseVersions', id: 'v1' } },
            buildBetaDetail: { data: { type: 'buildBetaDetails', id: 'b1' } },
            betaGroups: { data: [] },
          },
        }],
        included: [
          { type: 'preReleaseVersions', id: 'v1', attributes: { version: '0.8.12' } },
          { type: 'buildBetaDetails', id: 'b1', attributes: { internalBuildState: 'PROCESSING' } },
        ],
        links: {},
      };
    }
    return {
      data: [{
        attributes: { version: '541', processingState: 'VALID', expired: false, expirationDate: '2027-03-17' },
        relationships: {
          preReleaseVersion: { data: { type: 'preReleaseVersions', id: 'v1' } },
          buildBetaDetail: { data: { type: 'buildBetaDetails', id: 'b1' } },
          betaGroups: { data: [{ id: 'g1' }] },
        },
      }],
      included: [
        { type: 'preReleaseVersions', id: 'v1', attributes: { version: '0.8.12' } },
        { type: 'buildBetaDetails', id: 'b1', attributes: { internalBuildState: 'IN_BETA_TESTING' } },
      ],
      links: {},
    };
  };

  await pollPlatformBuilds({
    get,
    appId: 'app-1',
    platform: 'IOS',
    marketingVersion: '0.8.12',
    buildNumber: '541',
    timeoutMs: 120_000,
    pollIntervalMs: 1000,
    sleep: async ms => { clock += ms; },
    now: () => clock,
    emit: line => emitted.push(line),
    log: () => {},
    warn: msg => warnings.push(msg),
  });

  assert.equal(calls, 3);
  assert.equal(warnings.length, 1);
  assert.ok(emitted.some(l => l.includes('IN_BETA_TESTING')));
});

test('withTransientRetry fails immediately on non-transient HTTP 401', async () => {
  let attempts = 0;
  await assert.rejects(
    () => withTransientRetry(
      async () => {
        attempts += 1;
        const err = new Error('App Store Connect HTTP 401');
        err.status = 401;
        err.transient = false;
        throw err;
      },
      { maxAttempts: 3, sleep: async () => {} },
    ),
    /HTTP 401/,
  );
  assert.equal(attempts, 1);
  assert.equal(isTransientAscError(new DOMException('timeout', 'TimeoutError')), true);
});
