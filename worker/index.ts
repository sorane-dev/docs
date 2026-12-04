// SPDX-License-Identifier: AGPL-3.0-only
import { dispatchGitHubVault, type GitHubVaultEnv } from './github-vault';
import { dispatchGoogleVault, type GoogleVaultEnv } from './google-vault';
import { dispatchDeliveryRelay, deliveryRelayOptionsFromEnv } from './delivery-relay';
import { dispatchSpotRelay, type SpotRelayEnv } from './spot-relay';
import {
  SpotTenantRelay,
  createDurableDeliveryStore,
  createDurableDeliveryThreadStore,
  createDurableStore,
  createR2BlobStore,
} from './spot-entry';
import { redirectLegacyHost } from './legacy-redirect';
import { serveBrotliWasm } from './wasm-delivery';
import { serveServiceWorker } from './sw-headers';
import { dispatchPublicPki } from './public-pki';
import { dispatchVcDirectPost } from './vc-direct-post';

export { SpotTenantRelay };

interface WorkerEnv extends CloudflareEnv {
  VC_TRUSTED_ISSUER_JWKS?: string;
  TRUSTED_VC_ISSUERS?: string;
  DELIVERY_TENANT_AUTH_TOKENS?: string;
  DELIVERY_BLIND_READ_TOKEN?: string;
}

export default {
  async fetch(request: Request, env: WorkerEnv): Promise<Response> {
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
    const vcDirectPostResponse = await dispatchVcDirectPost(request);
    if (vcDirectPostResponse) return vcDirectPostResponse;

    const spotStore = env.SPOT_RELAY_DO ? createDurableStore(env.SPOT_RELAY_DO) : undefined;
    const spotResponse = await dispatchSpotRelay(request, env as unknown as SpotRelayEnv, spotStore);
    if (spotResponse) return spotResponse;

    const deliveryStore = env.SPOT_RELAY_DO ? createDurableDeliveryStore(env.SPOT_RELAY_DO) : undefined;
    const threadStore = env.SPOT_RELAY_DO ? createDurableDeliveryThreadStore(env.SPOT_RELAY_DO) : undefined;
    const blobStore = env.DELIVERY_BLOBS ? createR2BlobStore(env.DELIVERY_BLOBS) : undefined;
    const deliveryResponse = await dispatchDeliveryRelay(
      request,
      deliveryStore,
      deliveryRelayOptionsFromEnv(env as unknown as Record<string, unknown>, { blobStore, threadStore }),
    );
    if (deliveryResponse) return deliveryResponse;

    const githubResponse = await dispatchGitHubVault(request, env as unknown as GitHubVaultEnv);
    if (githubResponse) return githubResponse;
    const googleResponse = await dispatchGoogleVault(request, env as unknown as GoogleVaultEnv);
    if (googleResponse) return googleResponse;
    return env.ASSETS.fetch(request);
  },
} satisfies ExportedHandler<WorkerEnv>;
