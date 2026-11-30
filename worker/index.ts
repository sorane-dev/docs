// SPDX-License-Identifier: AGPL-3.0-only
import { dispatchGitHubVault, type GitHubVaultEnv } from './github-vault';
import { dispatchGoogleVault, type GoogleVaultEnv } from './google-vault';
import { dispatchDeliveryRelay, parseTrustedIssuerJwksEnv } from './delivery-relay';
import { redirectLegacyHost } from './legacy-redirect';
import { serveBrotliWasm } from './wasm-delivery';
import { serveServiceWorker } from './sw-headers';
import { dispatchVcDirectPost } from './vc-direct-post';

export default {
  async fetch(request: Request, env: CloudflareEnv): Promise<Response> {
    const legacyRedirect = redirectLegacyHost(request);
    if (legacyRedirect) return legacyRedirect;
    const swResponse = await serveServiceWorker(request, env.ASSETS);
    if (swResponse) return swResponse;
    const wasmResponse = await serveBrotliWasm(request, env.ASSETS);
    if (wasmResponse) return wasmResponse;
    const vcDirectPostResponse = await dispatchVcDirectPost(request);
    if (vcDirectPostResponse) return vcDirectPostResponse;
    const trustedIssuerJwks = parseTrustedIssuerJwksEnv(
      (env as unknown as { VC_TRUSTED_ISSUER_JWKS?: string }).VC_TRUSTED_ISSUER_JWKS,
    );
    const deliveryResponse = await dispatchDeliveryRelay(request, undefined, { trustedIssuerJwks });
    if (deliveryResponse) return deliveryResponse;
    const githubResponse = await dispatchGitHubVault(request, env as unknown as GitHubVaultEnv);
    if (githubResponse) return githubResponse;
    const googleResponse = await dispatchGoogleVault(request, env as unknown as GoogleVaultEnv);
    if (googleResponse) return googleResponse;
    return env.ASSETS.fetch(request);
  },
} satisfies ExportedHandler<CloudflareEnv>;
