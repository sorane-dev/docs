// SPDX-License-Identifier: AGPL-3.0-only
import { dispatchAuthHub, type AuthHubEnv } from './auth-hub';
import { dispatchGitHubVault, type GitHubVaultEnv } from './github-vault';
import { dispatchGoogleVault, type GoogleVaultEnv } from './google-vault';
import { redirectLegacyHost } from './legacy-redirect';
import { serveBrotliWasm } from './wasm-delivery';
import { serveServiceWorker } from './sw-headers';
import { dispatchPublicPki } from './public-pki';
import { dispatchEgovLaw } from './egov-law';
import { dispatchEgovShinsei, type EgovShinseiEnv } from './egov-shinsei';
import { dispatchOcrModels } from './ocr-models';
import { dispatchAsrModels } from './asr-models';
import { applySecurityHeaders } from './security-headers';

export default {
  async fetch(request: Request, env: CloudflareEnv): Promise<Response> {
    const response = await handleRequest(request, env);
    return applySecurityHeaders(request, response);
  },
} satisfies ExportedHandler<CloudflareEnv>;

async function handleRequest(request: Request, env: CloudflareEnv): Promise<Response> {
  const legacyRedirect = redirectLegacyHost(request);
  if (legacyRedirect) return legacyRedirect;
  const url = new URL(request.url);
  if (url.hostname === 'docs.sorane.dev' && url.pathname === '/.well-known/apple-app-site-association') {
    if (request.method !== 'GET' && request.method !== 'HEAD') {
      return new Response(null, { status: 405, headers: { Allow: 'GET, HEAD' } });
    }
    return new Response(request.method === 'HEAD' ? null : JSON.stringify({
      webcredentials: { apps: ['B9XQU4JP48.dev.sorane.docs'] },
    }), { headers: { 'Content-Type': 'application/json', 'Cache-Control': 'public, max-age=300' } });
  }
  const swResponse = await serveServiceWorker(request, env.ASSETS);
  if (swResponse) return swResponse;
  const wasmResponse = await serveBrotliWasm(request, env.ASSETS);
  if (wasmResponse) return wasmResponse;
  const publicPkiResponse = await dispatchPublicPki(request);
  if (publicPkiResponse) return publicPkiResponse;
  const egovLawResponse = await dispatchEgovLaw(request);
  if (egovLawResponse) return egovLawResponse;
  const egovShinseiResponse = await dispatchEgovShinsei(request, env as unknown as EgovShinseiEnv);
  if (egovShinseiResponse) return egovShinseiResponse;
  const ocrModelsResponse = await dispatchOcrModels(request);
  if (ocrModelsResponse) return ocrModelsResponse;
  const asrModelsResponse = await dispatchAsrModels(request);
  if (asrModelsResponse) return asrModelsResponse;

  const authHubResponse = await dispatchAuthHub(request, env as unknown as AuthHubEnv);
  if (authHubResponse) return authHubResponse;
  const githubResponse = await dispatchGitHubVault(request, env as unknown as GitHubVaultEnv);
  if (githubResponse) return githubResponse;
  const googleResponse = await dispatchGoogleVault(request, env as unknown as GoogleVaultEnv);
  if (googleResponse) return googleResponse;
  return env.ASSETS.fetch(request);
}
