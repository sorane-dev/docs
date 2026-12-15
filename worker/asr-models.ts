// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

import { ASR_PROXY_PREFIX, CORE_ASR_LICENSES, CORE_ASR_MODELS } from '../www/ml-models.js';
import {
  buildAllowedModelAssets,
  dispatchModelAssets,
  type AllowedModelAsset,
} from './ml-models.js';

export const ALLOWED_ASR_ASSETS: Readonly<Record<string, AllowedModelAsset>> =
  buildAllowedModelAssets(CORE_ASR_MODELS, CORE_ASR_LICENSES);

export function dispatchAsrModels(
  request: Request,
  fetchFn: typeof fetch = fetch,
): Promise<Response | null> {
  return dispatchModelAssets(request, ASR_PROXY_PREFIX, ALLOWED_ASR_ASSETS, fetchFn);
}
