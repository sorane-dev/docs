// Serialize xcode-27 runner acquisition across Apple CI workflows without
// consuming macOS runner capacity while waiting. No third-party dependencies.
import { setTimeout as delay } from 'node:timers/promises';
import { pathToFileURL } from 'node:url';

export const APPLE_WORKFLOW_PRIORITIES = new Map([
  ['.github/workflows/desktop-ci.yml', 0],
  ['.github/workflows/mas-release.yml', 1],
  ['.github/workflows/ios-release.yml', 2],
]);

const ACTIVE_RUN_STATUSES = new Set([
  'in_progress',
  'queued',
  'waiting',
  'pending',
  'requested',
]);

const APPLE_JOB_NAMES = new Set([
  'macOS arm64',
  'iOS arm64',
  'macOS App Store (arm64)',
  'iOS / iPadOS App Store (arm64)',
]);

export function isAppleRunnerJob(job) {
  if (!job || typeof job !== 'object') return false;
  if (Array.isArray(job.labels) && job.labels.some(l => l === 'xcode-27' || l.startsWith('macos-'))) {
    return true;
  }
  return APPLE_JOB_NAMES.has(job.name);
}

export function isHigherPriority(otherPriority, otherRunId, currentPriority, currentRunId) {
  if (otherPriority !== currentPriority) return otherPriority < currentPriority;
  return otherRunId < currentRunId;
}

/**
 * Determine which active Apple-workflow runs should block this run from
 * acquiring an `xcode-27` runner right now.
 *
 * Rules:
 * 1. If another active run has any non-completed Apple runner job (running or
 *    queued), always wait so we never stack multiple `xcode-27` requests at once.
 * 2. If a higher-priority active run has not yet finished its Apple runner work
 *    (still starting up, validating source, or waiting in its own gate job),
 *    yield to it so strict priority order prevents deadlocks.
 * 3. Once a run's Apple runner jobs are all completed (e.g., only Windows x64
 *    remains in Desktop build CI, or appimage_only skipped Apple jobs), it no
 *    longer blocks.
 */
export function findBlockingRuns({ currentRunId, currentPriority, runs, jobsByRunId }) {
  const blockers = [];
  for (const run of runs) {
    if (!run || run.id === currentRunId) continue;
    if (!ACTIVE_RUN_STATUSES.has(run.status)) continue;
    const otherPriority = APPLE_WORKFLOW_PRIORITIES.get(run.path);
    if (otherPriority === undefined) continue;

    const jobs = jobsByRunId.get(run.id) ?? [];
    const activeAppleJobs = jobs.filter(j => isAppleRunnerJob(j) && j.status !== 'completed');
    if (activeAppleJobs.length > 0) {
      blockers.push({
        runId: run.id,
        workflow: run.path,
        reason: `active Apple job(s): ${activeAppleJobs.map(j => `${j.name} [${j.status}]`).join(', ')}`,
      });
      continue;
    }

    if (!isHigherPriority(otherPriority, run.id, currentPriority, currentRunId)) {
      continue;
    }

    // A higher-priority run that has already completed at least one Apple job
    // and has no remaining active Apple jobs (for example, Windows x64 is the
    // only remaining job in Desktop build CI) should not block us.
    const completedAppleJobs = jobs.filter(j => isAppleRunnerJob(j) && j.status === 'completed');
    if (completedAppleJobs.length > 0) {
      // Desktop build CI runs `macOS arm64` first and `iOS arm64` after `desktop`.
      // While `desktop` (Windows x64) is still running and `iOS arm64` hasn't
      // started yet, `iOS arm64` will still need `xcode-27` unless skipped.
      const hasPendingIosInDesktop =
        run.path === '.github/workflows/desktop-ci.yml' &&
        !jobs.some(j => j.name === 'iOS arm64' && j.status === 'completed') &&
        jobs.some(j => j.name === 'Windows x64' && j.status !== 'completed');
      if (hasPendingIosInDesktop) {
        blockers.push({
          runId: run.id,
          workflow: run.path,
          reason: 'waiting for Desktop build CI iOS arm64 phase',
        });
      }
      continue;
    }

    // Higher-priority run hasn't created or finished its Apple jobs yet.
    const stillSettingUp =
      jobs.length === 0 ||
      jobs.some(
        j =>
          (j.name === 'Validate release source' || j.name === 'Wait for Apple runner') &&
          j.status !== 'completed',
      );
    if (stillSettingUp) {
      blockers.push({
        runId: run.id,
        workflow: run.path,
        reason: 'higher-priority Apple workflow starting',
      });
    }
  }
  return blockers;
}

async function githubGet(apiBase, token, path) {
  const url = new URL(path, apiBase);
  const response = await fetch(url, {
    headers: {
      Accept: 'application/vnd.github+json',
      Authorization: `Bearer ${token}`,
      'X-GitHub-Api-Version': '2022-11-28',
      'User-Agent': 'sorane-docs-apple-runner-gate',
    },
    signal: AbortSignal.timeout(30000),
  });
  if (!response.ok) {
    const err = new Error(`GitHub API HTTP ${response.status} for ${path}`);
    err.status = response.status;
    err.transient = response.status === 429 || response.status >= 500;
    throw err;
  }
  return response.json();
}

export async function waitForAppleRunner({
  apiBase = process.env.GITHUB_API_URL || 'https://api.github.com',
  token = process.env.GITHUB_TOKEN || '',
  repository = process.env.GITHUB_REPOSITORY || '',
  currentRunId = Number(process.env.GITHUB_RUN_ID || '0'),
  currentPriority = Number(process.env.CURRENT_WORKFLOW_PRIORITY ?? '1'),
  maxWaitMinutes = Number(process.env.MAX_WAIT_MINUTES || '180'),
  pollIntervalMs = Number(process.env.POLL_INTERVAL_SECONDS || '30') * 1000,
  fetchFn = githubGet,
  sleep = delay,
  now = () => Date.now(),
  log = console.log,
} = {}) {
  if (!token || !repository || !currentRunId) {
    log('Apple runner gate: missing GitHub context; proceeding immediately.');
    return { waitedMs: 0, timedOut: false };
  }

  const startMs = now();
  const deadlineMs = startMs + maxWaitMinutes * 60_000;

  for (;;) {
    try {
      const [inProgress, queued] = await Promise.all([
        fetchFn(apiBase, token, `/repos/${repository}/actions/runs?status=in_progress&per_page=50`),
        fetchFn(apiBase, token, `/repos/${repository}/actions/runs?status=queued&per_page=50`),
      ]);
      const byId = new Map();
      for (const run of [...(inProgress.workflow_runs ?? []), ...(queued.workflow_runs ?? [])]) {
        if (APPLE_WORKFLOW_PRIORITIES.has(run.path)) {
          byId.set(run.id, run);
        }
      }
      const runs = [...byId.values()];
      const jobsByRunId = new Map();
      await Promise.all(
        runs
          .filter(r => r.id !== currentRunId)
          .map(async run => {
            const data = await fetchFn(
              apiBase,
              token,
              `/repos/${repository}/actions/runs/${run.id}/jobs?per_page=50`,
            );
            jobsByRunId.set(run.id, data.jobs ?? []);
          }),
      );

      const blockers = findBlockingRuns({
        currentRunId,
        currentPriority,
        runs,
        jobsByRunId,
      });
      if (blockers.length === 0) {
        const waitedMs = now() - startMs;
        log(`Apple runner gate clear (waited ${Math.round(waitedMs / 1000)}s).`);
        return { waitedMs, timedOut: false };
      }

      const summary = blockers.map(b => `#${b.runId} (${b.workflow}: ${b.reason})`).join('; ');
      if (now() >= deadlineMs) {
        log(`::warning::Apple runner gate reached ${maxWaitMinutes}m limit while blocked by ${summary}; proceeding anyway.`);
        return { waitedMs: now() - startMs, timedOut: true };
      }
      log(`Waiting ${Math.round(pollIntervalMs / 1000)}s for Apple runner slot — blocked by ${summary}`);
    } catch (error) {
      if (now() >= deadlineMs) {
        log(`::warning::Apple runner gate error at timeout (${error?.message ?? error}); proceeding anyway.`);
        return { waitedMs: now() - startMs, timedOut: true };
      }
      log(`::warning::Apple runner gate transient error (${error?.message ?? error}); retrying in ${Math.round(pollIntervalMs / 1000)}s.`);
    }

    await sleep(pollIntervalMs);
  }
}

const isMain = process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href;
if (isMain) {
  await waitForAppleRunner();
}
