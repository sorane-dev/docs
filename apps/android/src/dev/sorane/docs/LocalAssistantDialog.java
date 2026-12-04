// SPDX-License-Identifier: AGPL-3.0-only
package dev.sorane.docs;

import android.app.AlertDialog;
import android.content.Context;
import android.text.InputFilter;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import androidx.core.content.ContextCompat;

import com.google.common.util.concurrent.FutureCallback;
import com.google.common.util.concurrent.Futures;
import com.google.common.util.concurrent.ListenableFuture;
import com.google.mlkit.genai.common.DownloadCallback;
import com.google.mlkit.genai.common.FeatureStatus;
import com.google.mlkit.genai.common.GenAiException;
import com.google.mlkit.genai.prompt.GenerateContentRequest;
import com.google.mlkit.genai.prompt.GenerateContentResponse;
import com.google.mlkit.genai.prompt.Generation;
import com.google.mlkit.genai.prompt.TextPart;
import com.google.mlkit.genai.prompt.java.GenerativeModelFutures;

/** Login-free setup help and a sample summarization using the system model. */
final class LocalAssistantDialog {
    private static final String SAMPLE = """
            次の例文を、事実を変えずに日本語一文で要約してください。
            12月8日の編集会議は10時に始まります。議事録は金曜までに共有し、契約書は法務の確認後に修正します。
            """;
    private static final String HELP = """
            soraneDocs の初期設定について日本語で二文以内で案内してください。利用者の設定や認証を実行する機能はありません。
            端末内の文書を開くのにログインは不要です。「文書を開く」を使います。
            端末内AIはこの画面で使えます。クラウドAIを使う場合は開始画面の「Gemini に接続」でGoogleアカウントを使います。
            Googleログインだけを希望されて用途が不明なら、クラウドAIを使いたいのか、文書を開きたいのか確認してください。
            これらの情報だけを使い、わからない操作を案内しないでください。
            質問：
            """;

    private final Context context;
    private final AlertDialog dialog;
    private final TextView status;
    private final TextView answer;
    private final EditText question;
    private final Button prepare;
    private final Button sample;
    private final Button ask;
    private GenerativeModelFutures model;
    private ListenableFuture<?> request;
    private boolean closed;

    LocalAssistantDialog(IbisActivity activity, Runnable onDismiss) {
        context = activity;
        LinearLayout body = new LinearLayout(context);
        body.setOrientation(LinearLayout.VERTICAL);
        int padding = Math.round(20 * context.getResources().getDisplayMetrics().density);
        body.setPadding(padding, padding, padding, padding);
        TextView guidance = new TextView(context);
        guidance.setText("端末の文書は「文書を開く」からログインなしで使えます。クラウド AI を使う場合は開始画面から Gemini に接続できます。");
        body.addView(guidance);
        status = new TextView(context);
        status.setAccessibilityLiveRegion(TextView.ACCESSIBILITY_LIVE_REGION_POLITE);
        body.addView(status);
        prepare = addButton(body, "モデルを準備");
        sample = addButton(body, "サンプルを要約");
        question = new EditText(context);
        question.setHint("初期設定について質問");
        question.setFilters(new InputFilter[] {new InputFilter.LengthFilter(500)});
        question.setMaxLines(3);
        body.addView(question);
        ask = addButton(body, "端末内 AI に質問");
        answer = new TextView(context);
        answer.setTextIsSelectable(true);
        answer.setAccessibilityLiveRegion(TextView.ACCESSIBILITY_LIVE_REGION_POLITE);
        body.addView(answer);
        body.setFocusableInTouchMode(true);
        body.requestFocus();

        ScrollView scroll = new ScrollView(context);
        scroll.addView(body);
        dialog = new AlertDialog.Builder(context)
                .setTitle("端末内 AI を試す")
                .setView(scroll)
                .setPositiveButton(android.R.string.ok, null)
                .create();
        prepare.setOnClickListener(view -> checkOrDownload(true));
        sample.setOnClickListener(view -> generate(SAMPLE));
        ask.setOnClickListener(view -> {
            String text = question.getText().toString().trim();
            if (text.isEmpty()) {
                question.setError("質問を入力してください");
                return;
            }
            generate(HELP + text);
        });
        dialog.setOnDismissListener(ignored -> {
            cancelRequest();
            onDismiss.run();
        });
    }

    void show() {
        dialog.show();
        checkOrDownload(false);
    }

    void close() {
        cancelRequest();
        dialog.dismiss();
    }

    private void cancelRequest() {
        closed = true;
        if (request != null) {
            request.cancel(true);
            request = null;
        }
    }

    private Button addButton(ViewGroup body, String text) {
        Button button = new Button(context);
        button.setText(text);
        body.addView(button);
        return button;
    }

    private void renderStatus(String message, boolean ready, String prepareLabel) {
        status.setText(message);
        sample.setEnabled(ready);
        ask.setEnabled(ready);
        question.setEnabled(ready);
        prepare.setVisibility(prepareLabel == null ? Button.GONE : Button.VISIBLE);
        if (prepareLabel != null) {
            prepare.setText(prepareLabel);
        }
    }

    private void checkOrDownload(boolean allowDownload) {
        renderStatus("利用できるか確認しています…", false, null);
        try {
            if (model == null) {
                model = GenerativeModelFutures.from(Generation.INSTANCE.getClient());
            }
            observe(model.checkStatus(), feature -> {
                switch (feature) {
                    case FeatureStatus.AVAILABLE:
                        renderStatus("準備完了。質問やサンプルは端末内で処理されます。", true, null);
                        break;
                    case FeatureStatus.DOWNLOADABLE:
                        if (allowDownload) {
                            download();
                        } else {
                            renderStatus("初回はモデルのダウンロードが必要です。", false, "モデルを準備");
                        }
                        break;
                    case FeatureStatus.DOWNLOADING:
                        renderStatus("モデルをダウンロード中です。", false, "状態を再確認");
                        break;
                    default:
                        renderStatus("この端末では現在、端末内 AI を利用できません。", false, "状態を再確認");
                        break;
                }
            }, () -> renderStatus("端末内 AI の状態を確認できませんでした。", false, "状態を再確認"));
        } catch (RuntimeException error) {
            renderStatus("端末内 AI の状態を確認できませんでした。", false, "状態を再確認");
        }
    }

    private void download() {
        renderStatus("モデルをダウンロード中です…", false, null);
        try {
            observe(model.download(new DownloadCallback() {
                @Override public void onDownloadStarted(long bytes) {}
                @Override public void onDownloadProgress(long bytes) {}
                @Override public void onDownloadCompleted() {}
                @Override public void onDownloadFailed(GenAiException error) {}
            }), ignored -> checkOrDownload(false), this::showDownloadFailure);
        } catch (RuntimeException error) {
            showDownloadFailure();
        }
    }

    private void showDownloadFailure() {
        renderStatus("ダウンロードを完了できませんでした。", false, "モデルを準備");
    }

    private void generate(String prompt) {
        renderStatus("端末内 AI が回答を作成しています…", false, null);
        answer.setText("");
        // The sample or typed question is the complete input. No document or account data is read.
        try {
            GenerateContentRequest.Builder builder = new GenerateContentRequest.Builder(new TextPart(prompt));
            builder.setCandidateCount(1);
            builder.setMaxOutputTokens(256);
            observe(model.generateContent(builder.build()), this::showAnswer, this::showGenerationFailure);
        } catch (RuntimeException error) {
            showGenerationFailure();
        }
    }

    private void showAnswer(GenerateContentResponse response) {
        if (response.getCandidates().isEmpty() || response.getCandidates().get(0).getText().trim().isEmpty()) {
            showGenerationFailure();
            return;
        }
        renderStatus("端末内 AI", true, null);
        answer.setText(response.getCandidates().get(0).getText());
    }

    private void showGenerationFailure() {
        renderStatus("回答を生成できませんでした。再試行できます。", true, "状態を再確認");
    }

    private <T> void observe(ListenableFuture<T> future, java.util.function.Consumer<T> success, Runnable failure) {
        request = future;
        Futures.addCallback(future, new FutureCallback<T>() {
            @Override public void onSuccess(T result) {
                if (!closed) {
                    success.accept(result);
                }
            }

            @Override public void onFailure(Throwable error) {
                if (!closed) {
                    failure.run();
                }
            }
        }, ContextCompat.getMainExecutor(context));
    }
}
