// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

import { CORE_OCR_LICENSES, CORE_OCR_MODELS, OCR_PROXY_PREFIX } from '../www/ml-models.js';
import {
  buildAllowedModelAssets,
  dispatchModelAssets,
  type AllowedModelAsset,
} from './ml-models.js';

export const ALLOWED_OCR_ASSETS: Readonly<Record<string, AllowedModelAsset>> =
  buildAllowedModelAssets(CORE_OCR_MODELS, CORE_OCR_LICENSES);

export function dispatchOcrModels(
  request: Request,
  fetchFn: typeof fetch = fetch,
): Promise<Response | null> {
  return dispatchModelAssets(request, OCR_PROXY_PREFIX, ALLOWED_OCR_ASSETS, fetchFn);
}
