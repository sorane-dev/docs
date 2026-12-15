// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
// AUTO-GENERATED from data/ml-models.json by scripts/sync-ml-models.py. Do not edit manually.

export interface MlModelManifestEntry {
  readonly id: string;
  readonly filename: string;
  readonly sha256: string;
  readonly approxSizeBytes: number;
  readonly directUrl: string;
  readonly contentType: string;
}

export interface MlLicenseAssetEntry {
  readonly filename: string;
  readonly upstreamUrl: string;
  readonly contentType: string;
}

export const NDL_DIRECT_BASE_URL = 'https://lab.ndl.go.jp/dataset/ndlocr-lite/onnx/v2';
export const OCR_PROXY_PREFIX = '/api/ocr-models/';
export const ASR_PROXY_PREFIX = '/api/asr-models/';

export const CORE_OCR_MODELS: readonly MlModelManifestEntry[] = Object.freeze([
  {
    id: 'ndlocr-det-v2',
    filename: 'deim-s-1024x1024-261124.onnx',
    sha256: 'f9a41c8453dd687f370bee199fd6d47ecf583cc14f1d839a0b416db39b356e8c',
    approxSizeBytes: 39000000,
    directUrl: 'https://lab.ndl.go.jp/dataset/ndlocr-lite/onnx/v2/deim-s-1024x1024-261124.onnx',
    contentType: 'application/octet-stream',
  },
  {
    id: 'ndlocr-rec30-v2',
    filename: 'parseq-ndl-24x256-30-tiny-499epoch-261124.onnx',
    sha256: '063ec5b3201bce79d56c3ad73b5726cf76ec6a82f42e11a89466ae683755296c',
    approxSizeBytes: 36000000,
    directUrl: 'https://lab.ndl.go.jp/dataset/ndlocr-lite/onnx/v2/parseq-ndl-24x256-30-tiny-499epoch-261124.onnx',
    contentType: 'application/octet-stream',
  },
  {
    id: 'ndlocr-rec50-v2',
    filename: 'parseq-ndl-24x384-50-tiny-278epoch-261124.onnx',
    sha256: 'd3dd9e7733aeff5c9f50687c7da6e8d01915a0bf07cfbefe1d9ac58241c61471',
    approxSizeBytes: 37000000,
    directUrl: 'https://lab.ndl.go.jp/dataset/ndlocr-lite/onnx/v2/parseq-ndl-24x384-50-tiny-278epoch-261124.onnx',
    contentType: 'application/octet-stream',
  },
  {
    id: 'ndlocr-rec100-v2',
    filename: 'parseq-ndl-24x768-100-tiny-153epoch-261124.onnx',
    sha256: '06462b0dbd5b0b8508545c8c3d485cf20dbf4ffa652fe145e69c9e7457080602',
    approxSizeBytes: 41000000,
    directUrl: 'https://lab.ndl.go.jp/dataset/ndlocr-lite/onnx/v2/parseq-ndl-24x768-100-tiny-153epoch-261124.onnx',
    contentType: 'application/octet-stream',
  },
]);

export const CORE_OCR_LICENSES: readonly MlLicenseAssetEntry[] = Object.freeze([
  {
    filename: 'LICENCE-NDLOCR.txt',
    upstreamUrl: 'https://raw.githubusercontent.com/ndl-lab/ndlocr-lite/master/LICENCE',
    contentType: 'text/plain; charset=utf-8',
  },
  {
    filename: 'LICENCE-DINOV3.md',
    upstreamUrl: 'https://raw.githubusercontent.com/facebookresearch/dinov3/main/LICENSE.md',
    contentType: 'text/plain; charset=utf-8',
  },
]);

export const CORE_ASR_MODELS: readonly MlModelManifestEntry[] = Object.freeze([
  {
    id: 'whisper-tiny-encoder',
    filename: 'whisper_tiny_encoder.onnx',
    sha256: '6642befb640f950d4a8cbbd17834d59e7e75f575b81ccf213e06b050623ab1dd',
    approxSizeBytes: 33500000,
    directUrl: 'https://huggingface.co/onnx-community/whisper-tiny/resolve/main/onnx/encoder_model.onnx',
    contentType: 'application/octet-stream',
  },
  {
    id: 'whisper-tiny-decoder',
    filename: 'whisper_tiny_decoder.onnx',
    sha256: 'ab79e3f2a9a3d98f159f853a3172120a38af7eb5f7863d706aa7d39c228f009e',
    approxSizeBytes: 118500000,
    directUrl: 'https://huggingface.co/onnx-community/whisper-tiny/resolve/main/onnx/decoder_model.onnx',
    contentType: 'application/octet-stream',
  },
  {
    id: 'whisper-tiny-tokenizer',
    filename: 'tokenizer.json',
    sha256: '27fc476bfe7f17299480be2273fc0608e4d5a99aba2ab5dec5374b4482d1a566',
    approxSizeBytes: 2500000,
    directUrl: 'https://huggingface.co/onnx-community/whisper-tiny/resolve/main/tokenizer.json',
    contentType: 'application/json; charset=utf-8',
  },
]);

export const CORE_ASR_LICENSES: readonly MlLicenseAssetEntry[] = Object.freeze([
  {
    filename: 'LICENCE-WHISPER.txt',
    upstreamUrl: 'https://huggingface.co/openai/whisper-tiny/raw/main/LICENSE',
    contentType: 'text/plain; charset=utf-8',
  },
]);
