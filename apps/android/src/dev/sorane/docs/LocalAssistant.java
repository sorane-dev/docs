// SPDX-License-Identifier: AGPL-3.0-only
package dev.sorane.docs;

import android.content.Context;

import androidx.core.content.ContextCompat;

import com.google.common.util.concurrent.FutureCallback;
import com.google.common.util.concurrent.Futures;
import com.google.common.util.concurrent.ListenableFuture;
import com.google.mlkit.genai.common.DownloadCallback;
import com.google.mlkit.genai.common.FeatureStatus;
import com.google.mlkit.genai.common.GenAiException;
import com.google.mlkit.genai.prompt.GenerateContentRequest;
import com.google.mlkit.genai.prompt.Generation;
import com.google.mlkit.genai.prompt.TextPart;
import com.google.mlkit.genai.prompt.java.GenerativeModelFutures;

import java.util.function.Consumer;

/** ML Kit requests and callbacks run on the activity's main thread. */
final class LocalAssistant {
    private final Context context;
    private GenerativeModelFutures model;
    private long activeId;
    private ListenableFuture<?> request;

    LocalAssistant(Context context) {
        this.context = context;
    }

    void start(long id, String prompt) {
        if (activeId != 0) {
            IbisActivity.nativeOnLocalAssistantResult(id, false, "端末内モデルは処理中です。");
            return;
        }
        activeId = id;
        try {
            if (model == null) {
                model = GenerativeModelFutures.from(Generation.INSTANCE.getClient());
            }
            checkStatus(id, prompt, prompt.isEmpty());
        } catch (RuntimeException error) {
            finish(id, false, "端末内モデルの状態を確認できませんでした。");
        }
    }

    void cancel(long id) {
        if (id != activeId || id == 0) {
            return;
        }
        activeId = 0;
        if (request != null) {
            request.cancel(true);
            request = null;
        }
    }

    void close() {
        if (activeId != 0) {
            long id = activeId;
            cancel(id);
            IbisActivity.nativeOnLocalAssistantResult(id, false, "端末内モデルの処理を終了しました。");
        }
    }

    private void checkStatus(long id, String prompt, boolean allowDownload) {
        observe(id, model.checkStatus(), status -> {
            switch (status) {
                case FeatureStatus.AVAILABLE:
                    if (prompt.isEmpty()) {
                        finish(id, true, "端末内モデルの準備ができました。");
                    } else {
                        generate(id, prompt);
                    }
                    break;
                case FeatureStatus.DOWNLOADABLE:
                    if (allowDownload) {
                        download(id);
                    } else {
                        finish(id, false, "初回はモデルのダウンロードが必要です。モデル選択から「端末内モデルを準備」を選んでください。");
                    }
                    break;
                case FeatureStatus.DOWNLOADING:
                    finish(id, false, "端末内モデルをダウンロード中です。完了後にもう一度お試しください。");
                    break;
                default:
                    finish(id, false, "この端末では現在、端末内モデルを利用できません。モデル選択から Google または GitHub で接続できます。");
                    break;
            }
        }, "端末内モデルの状態を確認できませんでした。");
    }

    private void download(long id) {
        try {
            observe(id, model.download(new DownloadCallback() {
                @Override public void onDownloadStarted(long bytes) {}
                @Override public void onDownloadProgress(long bytes) {}
                @Override public void onDownloadCompleted() {}
                @Override public void onDownloadFailed(GenAiException error) {}
            }), ignored -> checkStatus(id, "", false), "端末内モデルのダウンロードを完了できませんでした。");
        } catch (RuntimeException error) {
            finish(id, false, "端末内モデルのダウンロードを完了できませんでした。");
        }
    }

    private void generate(long id, String prompt) {
        try {
            GenerateContentRequest.Builder builder = new GenerateContentRequest.Builder(new TextPart(prompt));
            builder.setCandidateCount(1);
            builder.setMaxOutputTokens(512);
            observe(id, model.generateContent(builder.build()), response -> {
                String text = response.getCandidates().isEmpty() ? "" : response.getCandidates().get(0).getText().trim();
                if (text.isEmpty()) {
                    finish(id, false, "端末内モデルで回答を生成できませんでした。");
                } else {
                    finish(id, true, text);
                }
            }, "端末内モデルで回答を生成できませんでした。");
        } catch (RuntimeException error) {
            finish(id, false, "端末内モデルで回答を生成できませんでした。");
        }
    }

    private void finish(long id, boolean success, String text) {
        activeId = 0;
        request = null;
        IbisActivity.nativeOnLocalAssistantResult(id, success, text);
    }

    private <T> void observe(long id, ListenableFuture<T> future, Consumer<T> success, String failure) {
        request = future;
        Futures.addCallback(future, new FutureCallback<T>() {
            @Override public void onSuccess(T result) {
                if (activeId == id) {
                    try {
                        success.accept(result);
                    } catch (RuntimeException error) {
                        finish(id, false, failure);
                    }
                }
            }

            @Override public void onFailure(Throwable error) {
                if (activeId == id) {
                    finish(id, false, failure);
                }
            }
        }, ContextCompat.getMainExecutor(context));
    }
}
