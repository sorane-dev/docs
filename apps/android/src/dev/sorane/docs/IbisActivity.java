package dev.sorane.docs;

import android.Manifest;
import android.app.Activity;
import android.app.NativeActivity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.content.res.Configuration;
import android.database.Cursor;
import android.graphics.Color;
import android.media.AudioAttributes;
import android.media.AudioFormat;
import android.media.AudioRecord;
import android.media.AudioTrack;
import android.media.MediaRecorder;
import android.net.Uri;
import android.nfc.NfcAdapter;
import android.nfc.Tag;
import android.nfc.tech.IsoDep;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.provider.OpenableColumns;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.speech.RecognitionListener;
import android.speech.RecognizerIntent;
import android.speech.SpeechRecognizer;
import android.speech.tts.TextToSpeech;
import android.speech.tts.UtteranceProgressListener;
import android.util.AtomicFile;
import android.system.Os;
import android.text.InputType;
import android.util.Base64;
import android.util.Log;
import android.view.KeyEvent;
import android.view.PointerIcon;
import android.view.View;
import android.view.Window;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputMethodManager;
import android.widget.FrameLayout;
import android.window.OnBackInvokedDispatcher;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.BufferedInputStream;
import java.io.ByteArrayOutputStream;
import java.io.EOFException;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.math.BigInteger;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.security.KeyPairGenerator;
import java.security.KeyStore;
import java.security.MessageDigest;
import java.security.PrivateKey;
import java.security.PublicKey;
import java.security.SecureRandom;
import java.security.Signature;
import java.security.interfaces.ECPublicKey;
import java.security.spec.ECGenParameterSpec;
import java.security.spec.ECPoint;
import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;
import javax.net.ssl.SSLSocket;
import javax.net.ssl.SSLSocketFactory;
import java.util.Locale;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;

public class IbisActivity extends NativeActivity {
    private static final String TAG = "ibisOffice";
    private static final int REQ_OPEN_DOCUMENT = 1001;
    private static final int REQ_CREATE_DOCUMENT = 1002;
    private static final int REQ_RECORD_AUDIO = 1003;
    private static final int REQ_SPEECH_RECORD_AUDIO = 1004;

    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private ImeBridgeView imeView;
    private long pendingOpenRequestId = 0;
    private long pendingSaveRequestId = 0;
    private volatile boolean nativeReady = false;
    private volatile IsoDep activeIsoDep = null;
    private volatile CountDownLatch nfcTagLatch = null;
    private Uri pendingOpenUri = null;
    private static volatile boolean workingCopiesSwept = false;
    private static final String ORIGINALS_PREFS = "ibis_originals";
    private final ConcurrentHashMap<String, Uri> exportUriByTempPath = new ConcurrentHashMap<>();
    private volatile GeminiLiveSession liveSession = null;
    private final LocalAssistant localAssistant = new LocalAssistant(this);
    private volatile PendingLiveStart pendingLiveStart = null;
    private SpeechRecognizer speechRecognizer = null;
    private TextToSpeech textToSpeech = null;
    private volatile boolean ttsReady = false;
    private volatile String pendingSpeechLang = null;
    private volatile String pendingTtsText = null;
    private volatile String pendingTtsLang = "ja-JP";
    private volatile float pendingTtsRate = 1.0f;
    private long ttsUtteranceSeq = 0;

    public static native void nativeOnFilePicked(long requestId, String path);
    public static native void nativeOnSavePathPicked(long requestId, String path);
    public static native void nativeOnOpenPath(String path);
    public static native void nativeOnOpenUrl(String url);
    public static native void nativeOnImeCommit(String text);
    public static native void nativeOnImeComposing(String text);
    public static native void nativeOnImeFinishComposing();
    public static native float[] nativeSafeArea(int[] raw, float density);
    public static native void nativeOnKeyboardChanged(float heightDp, int kind, float duration);
    public static native void nativeOnImeBackspace();
    public static native void nativeOnImeEnter();
    public static native void nativeOnBack();
    public static native boolean nativeOnImeKey(int keyCode, int unicode);
    public static native boolean nativeOnKeyBeforeIme(int keyCode, boolean ctrl, boolean shift, boolean alt, boolean meta, boolean composing);
    public static native void nativeOnGeminiLiveEvent(String eventJson);
    public static native void nativeOnSpeechEvent(String eventJson);

    public static native void nativeOnLocalAssistantResult(long id, boolean success, String text);
    public static native void nativeOnAppearanceChanged(boolean isDark);
    public static native void nativeOnMultiWindowChanged(boolean inMultiWindow);
    public static native void nativeOnDensityChanged(float density);

    public void runLocalAssistant(long id, String prompt) {
        runOnUiThread(() -> {
            if (isFinishing() || isDestroyed()) {
                nativeOnLocalAssistantResult(id, false, "端末内モデルを起動できませんでした。");
            } else {
                localAssistant.start(id, prompt);
            }
        });
    }

    public void cancelLocalAssistant(long id) {
        runOnUiThread(() -> localAssistant.cancel(id));
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        sweepWorkingCopies();
        try {
            File filesDir = getFilesDir();
            File dataDir = new File(filesDir, "data");
            File configDir = new File(filesDir, "config");
            dataDir.mkdirs();
            configDir.mkdirs();
            Os.setenv("HOME", filesDir.getAbsolutePath(), true);
            Os.setenv("XDG_DATA_HOME", dataDir.getAbsolutePath(), true);
            Os.setenv("XDG_CONFIG_HOME", configDir.getAbsolutePath(), true);
            String langTag = Locale.getDefault().toLanguageTag().replace('-', '_');
            Os.setenv("LANG", langTag + ".UTF-8", true);
        } catch (Throwable t) {
            Log.w(TAG, "Failed to set env", t);
        }

        super.onCreate(savedInstanceState);
        if (Build.VERSION.SDK_INT >= 33) {
            getOnBackInvokedDispatcher().registerOnBackInvokedCallback(
                    OnBackInvokedDispatcher.PRIORITY_DEFAULT, this::onBackPressed);
        }

        Window window = getWindow();
        if (window != null) {
            window.setStatusBarColor(Color.WHITE);
            window.setNavigationBarColor(Color.WHITE);
            View decor = window.getDecorView();
            if (decor != null) {
                int flags = decor.getSystemUiVisibility();
                flags |= View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR;
                flags |= View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR;
                decor.setSystemUiVisibility(flags);
            }
        }
        View content = findViewById(android.R.id.content);
        if (content instanceof FrameLayout) {
            FrameLayout frame = (FrameLayout) content;
            frame.setOnApplyWindowInsetsListener((v, insets) -> {
                int top = insets.getSystemWindowInsetTop();
                int bottom = insets.getSystemWindowInsetBottom();
                if (frame.getChildCount() > 0) {
                    View nativeView = frame.getChildAt(0);
                    if (nativeView.getLayoutParams() instanceof FrameLayout.LayoutParams) {
                        FrameLayout.LayoutParams lp = (FrameLayout.LayoutParams) nativeView.getLayoutParams();
                        if (lp.topMargin != top || lp.bottomMargin != bottom) {
                            lp.topMargin = top;
                            lp.bottomMargin = bottom;
                            nativeView.setLayoutParams(lp);
                        }
                    }
                }
                return insets.consumeSystemWindowInsets();
            });
        }

        imeView = new ImeBridgeView(this);
        addContentView(imeView, new FrameLayout.LayoutParams(1, 1));
        handleOpenIntent(getIntent());
    }

    @Override
    public void onBackPressed() {
        if (nativeReady) {
            nativeOnBack();
        } else {
            super.onBackPressed();
        }
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        handleOpenIntent(intent);
    }

    public void onNativeReady() {
        final Uri uri;
        synchronized (this) {
            nativeReady = true;
            uri = pendingOpenUri;
            pendingOpenUri = null;
        }
        Configuration config = getResources().getConfiguration();
        boolean isDark = (config.uiMode & Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES;
        nativeOnAppearanceChanged(isDark);
        nativeOnMultiWindowChanged(isInMultiWindowMode());
        nativeOnDensityChanged(getResources().getDisplayMetrics().density);
        if (uri != null) {
            dispatchOpenUri(uri);
        }
    }

    @Override
    public void onConfigurationChanged(Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        if (nativeReady) {
            boolean isDark = (newConfig.uiMode & Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES;
            nativeOnAppearanceChanged(isDark);
            nativeOnDensityChanged(getResources().getDisplayMetrics().density);
        }
    }

    @Override
    public void onMultiWindowModeChanged(boolean isInMultiWindowMode, Configuration newConfig) {
        super.onMultiWindowModeChanged(isInMultiWindowMode, newConfig);
        if (nativeReady) {
            nativeOnMultiWindowChanged(isInMultiWindowMode);
        }
    }

    public void setPointerIcon(final int iconType) {
        runOnUiThread(() -> {
            Window window = getWindow();
            View decor = window != null ? window.getDecorView() : null;
            if (decor != null) {
                decor.setPointerIcon(PointerIcon.getSystemIcon(this, iconType));
            }
        });
    }

    public void setWindowTitle(final String title) {
        runOnUiThread(() -> {
            if (title != null) {
                setTitle(title);
            }
        });
    }

    private void handleOpenIntent(Intent intent) {
        if (intent == null) return;
        final Uri uri;
        if (Intent.ACTION_VIEW.equals(intent.getAction())) {
            uri = intent.getData();
        } else if (Intent.ACTION_SEND.equals(intent.getAction())
                && intent.getType() != null) {
            Object stream = intent.getParcelableExtra(Intent.EXTRA_STREAM);
            uri = stream instanceof Uri ? (Uri) stream : null;
        } else {
            return;
        }
        if (uri == null) return;
        synchronized (this) {
            if (!nativeReady) {
                pendingOpenUri = uri;
                return;
            }
        }
        dispatchOpenUri(uri);
    }

    private void dispatchOpenUri(final Uri uri) {
        if ("dev.sorane.docs".equals(uri.getScheme())) {
            nativeOnOpenUrl(uri.toString());
            return;
        }
        new Thread(() -> {
            String path = copyUriToStorage(uri);
            if (path != null) {
                nativeOnOpenPath(path);
            }
        }).start();
    }

    private static final String GOOGLE_SESSION_ALIAS = "dev.sorane.docs.google-gemini";

    private AtomicFile googleSessionFile() {
        return new AtomicFile(new File(getNoBackupFilesDir(), "google-gemini.session"));
    }

    public String loadGoogleSession() {
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            SecretKey key = (SecretKey) keys.getKey(GOOGLE_SESSION_ALIAS, null);
            if (key == null) return null;
            byte[] encrypted = googleSessionFile().readFully();
            if (encrypted.length <= 28) return null;
            Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
            cipher.init(Cipher.DECRYPT_MODE, key, new GCMParameterSpec(128, encrypted, 0, 12));
            return new String(cipher.doFinal(encrypted, 12, encrypted.length - 12), StandardCharsets.UTF_8);
        } catch (Exception e) {
            return null;
        }
    }

    public boolean storeGoogleSession(String value) {
        AtomicFile file = googleSessionFile();
        FileOutputStream out = null;
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (value == null) {
                keys.deleteEntry(GOOGLE_SESSION_ALIAS);
                file.delete();
                return true;
            }
            SecretKey key = (SecretKey) keys.getKey(GOOGLE_SESSION_ALIAS, null);
            if (key == null) {
                KeyGenerator generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore");
                generator.init(new KeyGenParameterSpec.Builder(GOOGLE_SESSION_ALIAS,
                        KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                        .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                        .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                        .build());
                key = generator.generateKey();
            }
            Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
            cipher.init(Cipher.ENCRYPT_MODE, key);
            byte[] iv = cipher.getIV();
            if (iv.length != 12) return false;
            byte[] encrypted = cipher.doFinal(value.getBytes(StandardCharsets.UTF_8));
            out = file.startWrite();
            out.write(iv);
            out.write(encrypted);
            file.finishWrite(out);
            return true;
        } catch (Exception e) {
            if (out != null) file.failWrite(out);
            return false;
        }
    }

    private static byte[] toFixed32(BigInteger value) {
        byte[] raw = value.toByteArray();
        byte[] out = new byte[32];
        int srcPos = 0;
        int len = raw.length;
        if (len == 33 && raw[0] == 0) {
            srcPos = 1;
            len = 32;
        }
        if (len > 32) {
            throw new IllegalArgumentException("EC coordinate exceeds 32 bytes");
        }
        System.arraycopy(raw, srcPos, out, 32 - len, len);
        return out;
    }

    private static String sha256HexPrefix(String text) throws Exception {
        MessageDigest md = MessageDigest.getInstance("SHA-256");
        byte[] hash = md.digest(text.getBytes(StandardCharsets.UTF_8));
        StringBuilder sb = new StringBuilder(32);
        for (int i = 0; i < 16; i++) {
            sb.append(String.format(Locale.US, "%02x", hash[i] & 0xff));
        }
        return sb.toString();
    }

    private void ensureHardwareEcKey(KeyStore keys, String alias) throws Exception {
        if (keys.containsAlias(alias)) {
            return;
        }
        if (Build.VERSION.SDK_INT >= 28) {
            try {
                KeyPairGenerator kpg = KeyPairGenerator.getInstance(
                        KeyProperties.KEY_ALGORITHM_EC, "AndroidKeyStore");
                KeyGenParameterSpec spec = new KeyGenParameterSpec.Builder(
                        alias, KeyProperties.PURPOSE_SIGN)
                        .setAlgorithmParameterSpec(new ECGenParameterSpec("secp256r1"))
                        .setDigests(KeyProperties.DIGEST_SHA256)
                        .setIsStrongBoxBacked(true)
                        .build();
                kpg.initialize(spec);
                kpg.generateKeyPair();
                return;
            } catch (Exception ignored) {
                // Fall back to TEE-backed AndroidKeyStore when StrongBox is unavailable.
            }
        }
        KeyPairGenerator kpg = KeyPairGenerator.getInstance(
                KeyProperties.KEY_ALGORITHM_EC, "AndroidKeyStore");
        KeyGenParameterSpec spec = new KeyGenParameterSpec.Builder(
                alias, KeyProperties.PURPOSE_SIGN)
                .setAlgorithmParameterSpec(new ECGenParameterSpec("secp256r1"))
                .setDigests(KeyProperties.DIGEST_SHA256)
                .build();
        kpg.initialize(spec);
        kpg.generateKeyPair();
    }

    public byte[] hwEcPublicKey(String alias) {
        if (alias == null || alias.isEmpty()) return null;
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            ensureHardwareEcKey(keys, alias);
            java.security.cert.Certificate cert = keys.getCertificate(alias);
            if (cert == null) return null;
            PublicKey pub = cert.getPublicKey();
            if (!(pub instanceof ECPublicKey)) return null;
            ECPoint w = ((ECPublicKey) pub).getW();
            byte[] x = toFixed32(w.getAffineX());
            byte[] y = toFixed32(w.getAffineY());
            byte[] sec1 = new byte[65];
            sec1[0] = 0x04;
            System.arraycopy(x, 0, sec1, 1, 32);
            System.arraycopy(y, 0, sec1, 33, 32);
            return sec1;
        } catch (Exception e) {
            Log.w(TAG, "hwEcPublicKey failed", e);
            return null;
        }
    }

    public byte[] hwEcSign(String alias, byte[] payload) {
        if (alias == null || alias.isEmpty() || payload == null) return null;
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            PrivateKey priv = (PrivateKey) keys.getKey(alias, null);
            if (priv == null) return null;
            Signature sig = Signature.getInstance("SHA256withECDSA");
            sig.initSign(priv);
            sig.update(payload);
            return sig.sign();
        } catch (Exception e) {
            Log.w(TAG, "hwEcSign failed", e);
            return null;
        }
    }

    public byte[] hwStorageKey(String alias) {
        if (alias == null || alias.isEmpty()) return null;
        FileOutputStream out = null;
        AtomicFile file = null;
        try {
            String wrapAlias = alias + ".wrap";
            file = new AtomicFile(new File(getNoBackupFilesDir(), "mdoc-key-" + sha256HexPrefix(alias) + ".bin"));
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            SecretKey wrapKey = (SecretKey) keys.getKey(wrapAlias, null);
            if (wrapKey != null && file.getBaseFile().exists()) {
                byte[] encrypted = file.readFully();
                if (encrypted.length > 28) {
                    Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
                    cipher.init(Cipher.DECRYPT_MODE, wrapKey, new GCMParameterSpec(128, encrypted, 0, 12));
                    byte[] raw = cipher.doFinal(encrypted, 12, encrypted.length - 12);
                    if (raw.length == 32) {
                        return raw;
                    }
                }
            }
            if (wrapKey == null) {
                KeyGenerator generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore");
                generator.init(new KeyGenParameterSpec.Builder(wrapAlias,
                        KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                        .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                        .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                        .build());
                wrapKey = generator.generateKey();
            }
            byte[] dek = new byte[32];
            new SecureRandom().nextBytes(dek);
            Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
            cipher.init(Cipher.ENCRYPT_MODE, wrapKey);
            byte[] iv = cipher.getIV();
            if (iv.length != 12) return null;
            byte[] encrypted = cipher.doFinal(dek);
            out = file.startWrite();
            out.write(iv);
            out.write(encrypted);
            file.finishWrite(out);
            return dek;
        } catch (Exception e) {
            if (out != null && file != null) file.failWrite(out);
            Log.w(TAG, "hwStorageKey failed", e);
            return null;
        }
    }

    public void showKeyboard() {
        mainHandler.post(() -> {
            if (imeView == null) return;
            imeView.requestFocus();
            InputMethodManager imm = (InputMethodManager) getSystemService(Context.INPUT_METHOD_SERVICE);
            if (imm != null) {
                imm.showSoftInput(imeView, InputMethodManager.SHOW_IMPLICIT);
            }
        });
    }

    public void hideKeyboard() {
        mainHandler.post(() -> {
            if (imeView == null) return;
            InputMethodManager imm = (InputMethodManager) getSystemService(Context.INPUT_METHOD_SERVICE);
            if (imm != null) {
                imm.hideSoftInputFromWindow(imeView.getWindowToken(), 0);
            }
        });
    }

    public void openUrl(String url) {
        mainHandler.post(() -> {
            try {
                Intent intent = new Intent(Intent.ACTION_VIEW, Uri.parse(url));
                startActivity(intent);
            } catch (Throwable t) {
                Log.w(TAG, "Failed to open URL: " + url, t);
            }
        });
    }

    public void shareText(String subject, String text) {
        mainHandler.post(() -> {
            try {
                Intent send = new Intent(Intent.ACTION_SEND);
                send.setType("text/plain");
                if (subject != null && !subject.isEmpty()) {
                    send.putExtra(Intent.EXTRA_SUBJECT, subject);
                }
                send.putExtra(Intent.EXTRA_TEXT, text != null ? text : "");
                Intent chooser = Intent.createChooser(send, subject);
                startActivity(chooser);
            } catch (Throwable t) {
                Log.w(TAG, "Failed to share text", t);
            }
        });
    }

    public String getClipboardText() {
        final String[] result = new String[1];
        final Object lock = new Object();
        Runnable task = () -> {
            synchronized (lock) {
                try {
                    ClipboardManager cm = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
                    if (cm != null && cm.hasPrimaryClip()) {
                        ClipData clip = cm.getPrimaryClip();
                        if (clip != null && clip.getItemCount() > 0) {
                            CharSequence cs = clip.getItemAt(0).coerceToText(this);
                            if (cs != null) {
                                result[0] = cs.toString();
                            }
                        }
                    }
                } catch (Throwable t) {
                    Log.w(TAG, "Clipboard read failed", t);
                }
                lock.notifyAll();
            }
        };
        if (Looper.myLooper() == Looper.getMainLooper()) {
            task.run();
        } else {
            synchronized (lock) {
                mainHandler.post(task);
                try {
                    lock.wait(1000);
                } catch (InterruptedException ignored) {}
            }
        }
        return result[0];
    }

    public void setClipboardText(String text) {
        mainHandler.post(() -> {
            try {
                ClipboardManager cm = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
                if (cm != null) {
                    cm.setPrimaryClip(ClipData.newPlainText("ibisOffice", text));
                }
            } catch (Throwable t) {
                Log.w(TAG, "Clipboard write failed", t);
            }
        });
    }

    public void pickFileForOpen(long requestId) {
        mainHandler.post(() -> {
            pendingOpenRequestId = requestId;
            Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
            intent.addCategory(Intent.CATEGORY_OPENABLE);
            intent.setType("*/*");
            startActivityForResult(intent, REQ_OPEN_DOCUMENT);
        });
    }

    public void pickPathForSave(long requestId, String suggestedName) {
        mainHandler.post(() -> {
            pendingSaveRequestId = requestId;
            Intent intent = new Intent(Intent.ACTION_CREATE_DOCUMENT);
            intent.addCategory(Intent.CATEGORY_OPENABLE);
            intent.setType("*/*");
            if (suggestedName != null && !suggestedName.isEmpty()) {
                intent.putExtra(Intent.EXTRA_TITLE, suggestedName);
            }
            startActivityForResult(intent, REQ_CREATE_DOCUMENT);
        });
    }

    private static String key(String path) {
        if (path == null) return "";
        try {
            return new File(path).getCanonicalPath();
        } catch (IOException e) {
            return new File(path).getAbsolutePath();
        }
    }

    private static String originalHash(Uri uri) {
        try {
            java.security.MessageDigest md = java.security.MessageDigest.getInstance("SHA-256");
            byte[] digest = md.digest(uri.toString().getBytes(java.nio.charset.StandardCharsets.UTF_8));
            StringBuilder sb = new StringBuilder(32);
            for (int i = 0; i < 16 && i < digest.length; i++) {
                sb.append(String.format("%02x", digest[i] & 0xff));
            }
            return sb.toString();
        } catch (java.security.NoSuchAlgorithmException e) {
            return Long.toHexString(uri.toString().hashCode());
        }
    }

    private static void deleteTree(File node) {
        if (node == null || !node.exists()) return;
        File[] children = node.listFiles();
        if (children != null) {
            for (File child : children) {
                deleteTree(child);
            }
        }
        node.delete();
    }

    private void sweepWorkingCopies() {
        if (!workingCopiesSwept) {
            workingCopiesSwept = true;
            deleteTree(new File(getFilesDir(), "opened"));
        }
    }

    private Uri originalOf(String localPath) {
        String k = key(localPath);
        Uri uri = exportUriByTempPath.get(k);
        if (uri == null) {
            uri = exportUriByTempPath.get(localPath);
        }
        if (uri != null) {
            return uri;
        }
        SharedPreferences prefs = getSharedPreferences(ORIGINALS_PREFS, MODE_PRIVATE);
        String saved = prefs.getString(k, null);
        if (saved == null) {
            saved = prefs.getString(localPath, null);
        }
        return saved != null ? Uri.parse(saved) : null;
    }

    private void rememberOriginal(String localPath, Uri uri) {
        String k = key(localPath);
        exportUriByTempPath.put(k, uri);
        getSharedPreferences(ORIGINALS_PREFS, MODE_PRIVATE)
                .edit()
                .putString(k, uri.toString())
                .apply();
    }

    public boolean hasOriginal(String localPath) {
        return originalOf(localPath) != null;
    }

    public String refreshFromOriginal(String localPath) {
        Uri uri = originalOf(localPath);
        if (uri == null) {
            return "none";
        }
        File target = new File(localPath);
        File parent = target.getParentFile();
        if (parent != null) {
            parent.mkdirs();
        }
        try (InputStream in = getContentResolver().openInputStream(uri)) {
            if (in == null) {
                target.delete();
                return "error";
            }
            Files.copy(in, target.toPath(), java.nio.file.StandardCopyOption.REPLACE_EXISTING);
            return "";
        } catch (Throwable t) {
            target.delete();
            Log.e(TAG, "Failed to refresh working copy from original URI", t);
            return "error";
        }
    }

    public void releaseWorkingCopy(String localPath) {
        File target = new File(localPath);
        target.delete();
        File parent = target.getParentFile();
        if (parent != null && parent.getName().startsWith("open-")) {
            String[] remaining = parent.list();
            if (remaining != null && remaining.length == 0) {
                parent.delete();
            }
        }
    }

    public boolean syncSavedFile(String localPath) {
        Uri uri = originalOf(localPath);
        if (uri == null) {
            return false;
        }
        try (InputStream in = new FileInputStream(localPath);
             OutputStream out = getContentResolver().openOutputStream(uri, "wt")) {
            if (out == null) return false;
            byte[] buf = new byte[16384];
            int n;
            while ((n = in.read(buf)) >= 0) {
                out.write(buf, 0, n);
            }
            out.flush();
            return true;
        } catch (Throwable t) {
            Log.e(TAG, "Failed to sync saved file to SAF URI", t);
            return false;
        }
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode == REQ_OPEN_DOCUMENT) {
            final long reqId = pendingOpenRequestId;
            pendingOpenRequestId = 0;
            final Uri pickedUri = (resultCode == Activity.RESULT_OK && data != null) ? data.getData() : null;
            if (pickedUri == null) {
                nativeOnFilePicked(reqId, null);
            } else {
                try {
                    int flags = data.getFlags() & (Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION);
                    if (flags != 0) {
                        getContentResolver().takePersistableUriPermission(pickedUri, flags);
                    }
                } catch (SecurityException ignored) {
                }
                new Thread(() -> nativeOnFilePicked(reqId, copyUriToStorage(pickedUri))).start();
            }
        } else if (requestCode == REQ_CREATE_DOCUMENT) {
            long reqId = pendingSaveRequestId;
            pendingSaveRequestId = 0;
            String tempPath = null;
            if (resultCode == Activity.RESULT_OK && data != null && data.getData() != null) {
                Uri uri = data.getData();
                String name = queryDisplayName(uri);
                if (name == null || name.isEmpty()) name = "document.docx";
                File dir = new File(getCacheDir(), "saf_save");
                dir.mkdirs();
                File outFile = new File(dir, System.currentTimeMillis() + "_" + name);
                tempPath = outFile.getAbsolutePath();
                rememberOriginal(tempPath, uri);
            }
            nativeOnSavePathPicked(reqId, tempPath);
        }
    }

    private String copyUriToStorage(Uri uri) {
        String displayName = queryDisplayName(uri);
        String name = displayName == null ? "" : new File(displayName).getName();
        if (name.isEmpty() || name.equals(".") || name.equals("..")) {
            name = "document";
        }
        File dir = new File(getFilesDir(), "opened");
        File copyDir = new File(dir, originalHash(uri));
        File outFile = null;
        try (InputStream in = getContentResolver().openInputStream(uri)) {
            if (in == null) return null;
            Files.createDirectories(copyDir.toPath());
            outFile = new File(copyDir, name);
            Files.copy(in, outFile.toPath(), java.nio.file.StandardCopyOption.REPLACE_EXISTING);
            String path = outFile.getAbsolutePath();
            rememberOriginal(path, uri);
            return path;
        } catch (Throwable t) {
            if (outFile != null) outFile.delete();
            if (copyDir != null) copyDir.delete();
            Log.e(TAG, "Failed to copy picked URI to cache", t);
            return null;
        }
    }

    public boolean nfcIsAvailable() {
        NfcAdapter adapter = NfcAdapter.getDefaultAdapter(this);
        return adapter != null && adapter.isEnabled();
    }

    public boolean nfcWaitForTag(int timeoutMs) {
        final NfcAdapter adapter = NfcAdapter.getDefaultAdapter(this);
        if (adapter == null || !adapter.isEnabled()) {
            return false;
        }
        nfcClose();
        final CountDownLatch latch = new CountDownLatch(1);
        nfcTagLatch = latch;
        mainHandler.post(() -> {
            int flags = NfcAdapter.FLAG_READER_NFC_A
                    | NfcAdapter.FLAG_READER_NFC_B
                    | NfcAdapter.FLAG_READER_SKIP_NDEF_CHECK;
            adapter.enableReaderMode(this, tag -> {
                try {
                    IsoDep iso = IsoDep.get(tag);
                    if (iso != null) {
                        iso.connect();
                        iso.setTimeout(5000);
                        activeIsoDep = iso;
                        latch.countDown();
                    }
                } catch (Exception e) {
                    Log.w(TAG, "IsoDep connect failed", e);
                }
            }, flags, null);
        });
        try {
            return latch.await(timeoutMs > 0 ? timeoutMs : 60000, TimeUnit.MILLISECONDS)
                    && activeIsoDep != null;
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            return false;
        }
    }

    public byte[] nfcTransceive(byte[] apdu) {
        IsoDep iso = activeIsoDep;
        if (iso == null || !iso.isConnected() || apdu == null) {
            return null;
        }
        try {
            return iso.transceive(apdu);
        } catch (Exception e) {
            Log.w(TAG, "IsoDep transceive failed", e);
            return null;
        }
    }

    public void nfcClose() {
        IsoDep iso = activeIsoDep;
        activeIsoDep = null;
        nfcTagLatch = null;
        if (iso != null) {
            try {
                iso.close();
            } catch (Exception ignored) {
            }
        }
        final NfcAdapter adapter = NfcAdapter.getDefaultAdapter(this);
        if (adapter != null) {
            mainHandler.post(() -> {
                try {
                    adapter.disableReaderMode(this);
                } catch (Exception ignored) {
                }
            });
        }
    }

    private String queryDisplayName(Uri uri) {
        try (Cursor cursor = getContentResolver().query(uri, new String[]{OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (cursor != null && cursor.moveToFirst()) {
                int idx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME);
                if (idx >= 0) return cursor.getString(idx);
            }
        } catch (Throwable ignored) {}
        String last = uri.getLastPathSegment();
        return last != null ? new File(last).getName() : null;
    }

    public boolean startGeminiLive(String host, int port, String path, String bearerToken, String setupJson) {
        stopGeminiLive();
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            pendingLiveStart = new PendingLiveStart(host, port, path, bearerToken, setupJson);
            mainHandler.post(() -> requestPermissions(new String[]{Manifest.permission.RECORD_AUDIO}, REQ_RECORD_AUDIO));
            return true;
        }
        launchGeminiLiveSession(host, port, path, bearerToken, setupJson);
        return true;
    }

    private void launchGeminiLiveSession(String host, int port, String path, String bearerToken, String setupJson) {
        GeminiLiveSession session = new GeminiLiveSession(host, port, path, bearerToken, setupJson);
        liveSession = session;
        session.start();
    }

    public void sendGeminiLiveJson(String json) {
        GeminiLiveSession session = liveSession;
        if (session != null && json != null) {
            session.sendText(json);
        }
    }

    public void setGeminiLiveMuted(boolean muted) {
        GeminiLiveSession session = liveSession;
        if (session != null) {
            session.setMuted(muted);
        }
    }

    public void stopGeminiLive() {
        pendingLiveStart = null;
        GeminiLiveSession session = liveSession;
        liveSession = null;
        if (session != null) {
            session.close();
        }
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (requestCode == REQ_RECORD_AUDIO) {
            PendingLiveStart pending = pendingLiveStart;
            pendingLiveStart = null;
            if (pending != null) {
                if (grantResults.length > 0 && grantResults[0] == PackageManager.PERMISSION_GRANTED) {
                    launchGeminiLiveSession(pending.host, pending.port, pending.path, pending.bearerToken, pending.setupJson);
                } else {
                    emitGeminiLiveError("マイク権限が許可されませんでした。");
                }
            }
        } else if (requestCode == REQ_SPEECH_RECORD_AUDIO) {
            String lang = pendingSpeechLang;
            pendingSpeechLang = null;
            if (lang != null) {
                if (grantResults.length > 0 && grantResults[0] == PackageManager.PERMISSION_GRANTED) {
                    launchSpeechRecognizer(lang);
                } else {
                    emitSpeechEvent("stt_error", "permission_denied");
                    emitSpeechEvent("stt_end", null);
                }
            }
        }
    }

    public int speechCapabilities() {
        int bits = 2; // Android TextToSpeech is standard on platform devices.
        try {
            if (SpeechRecognizer.isRecognitionAvailable(this)) {
                bits |= 1;
            }
        } catch (Throwable ignored) {
        }
        return bits;
    }

    public boolean speechStartListen(String lang) {
        final String targetLang = (lang != null && !lang.isEmpty()) ? lang : "ja-JP";
        try {
            if (!SpeechRecognizer.isRecognitionAvailable(this)) {
                return false;
            }
        } catch (Throwable ignored) {
            return false;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M
                && checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            pendingSpeechLang = targetLang;
            runOnUiThread(() -> requestPermissions(new String[]{Manifest.permission.RECORD_AUDIO}, REQ_SPEECH_RECORD_AUDIO));
            return true;
        }
        launchSpeechRecognizer(targetLang);
        return true;
    }

    private void launchSpeechRecognizer(String lang) {
        runOnUiThread(() -> {
            if (isFinishing() || isDestroyed()) {
                return;
            }
            try {
                if (speechRecognizer != null) {
                    speechRecognizer.destroy();
                    speechRecognizer = null;
                }
                speechRecognizer = SpeechRecognizer.createSpeechRecognizer(this);
                speechRecognizer.setRecognitionListener(new RecognitionListener() {
                    @Override public void onReadyForSpeech(Bundle params) {}
                    @Override public void onBeginningOfSpeech() {}
                    @Override public void onRmsChanged(float rmsdB) {}
                    @Override public void onBufferReceived(byte[] buffer) {}
                    @Override public void onEndOfSpeech() {}
                    @Override public void onEvent(int eventType, Bundle params) {}

                    @Override
                    public void onError(int error) {
                        if (error != SpeechRecognizer.ERROR_CLIENT) {
                            emitSpeechEvent("stt_error", "android_error_" + error);
                        }
                        emitSpeechEvent("stt_end", null);
                    }

                    @Override
                    public void onPartialResults(Bundle partialResults) {
                        if (partialResults == null) return;
                        java.util.ArrayList<String> list = partialResults.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION);
                        if (list != null && !list.isEmpty() && list.get(0) != null && !list.get(0).trim().isEmpty()) {
                            emitSpeechEvent("stt_interim", list.get(0).trim());
                        }
                    }

                    @Override
                    public void onResults(Bundle results) {
                        if (results != null) {
                            java.util.ArrayList<String> list = results.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION);
                            if (list != null && !list.isEmpty() && list.get(0) != null && !list.get(0).trim().isEmpty()) {
                                emitSpeechEvent("stt_final", list.get(0).trim());
                            }
                        }
                        emitSpeechEvent("stt_end", null);
                    }
                });
                Intent intent = new Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH);
                intent.putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM);
                intent.putExtra(RecognizerIntent.EXTRA_LANGUAGE, lang);
                intent.putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true);
                intent.putExtra(RecognizerIntent.EXTRA_MAX_RESULTS, 1);
                speechRecognizer.startListening(intent);
            } catch (Throwable err) {
                emitSpeechEvent("stt_error", err.getMessage());
                emitSpeechEvent("stt_end", null);
            }
        });
    }

    public void speechStopListen() {
        pendingSpeechLang = null;
        runOnUiThread(() -> {
            if (speechRecognizer != null) {
                try {
                    speechRecognizer.stopListening();
                    speechRecognizer.cancel();
                } catch (Throwable ignored) {
                }
            }
        });
    }

    public boolean speechSpeak(String text, String lang, float rate) {
        if (text == null || text.trim().isEmpty()) {
            return false;
        }
        final String trimmed = text.trim();
        final String targetLang = (lang != null && !lang.isEmpty()) ? lang : "ja-JP";
        final float clampedRate = Math.max(0.5f, Math.min(2.0f, rate));
        runOnUiThread(() -> {
            if (isFinishing() || isDestroyed()) {
                return;
            }
            if (textToSpeech == null) {
                pendingTtsText = trimmed;
                pendingTtsLang = targetLang;
                pendingTtsRate = clampedRate;
                textToSpeech = new TextToSpeech(this, status -> {
                    if (status == TextToSpeech.SUCCESS) {
                        ttsReady = true;
                        installTtsListener();
                        String queued = pendingTtsText;
                        pendingTtsText = null;
                        if (queued != null) {
                            speakNowOnUiThread(queued, pendingTtsLang, pendingTtsRate);
                        }
                    } else {
                        ttsReady = false;
                        pendingTtsText = null;
                        emitSpeechEvent("tts_error", "tts_init_failed");
                    }
                });
            } else if (!ttsReady) {
                pendingTtsText = trimmed;
                pendingTtsLang = targetLang;
                pendingTtsRate = clampedRate;
            } else {
                speakNowOnUiThread(trimmed, targetLang, clampedRate);
            }
        });
        return true;
    }

    private void installTtsListener() {
        if (textToSpeech == null) return;
        textToSpeech.setOnUtteranceProgressListener(new UtteranceProgressListener() {
            @Override
            public void onStart(String utteranceId) {
                emitSpeechEvent("tts_start", null);
            }

            @Override
            public void onDone(String utteranceId) {
                emitSpeechEvent("tts_end", null);
            }

            @Override
            public void onError(String utteranceId) {
                emitSpeechEvent("tts_error", "tts_error");
            }
        });
    }

    private void speakNowOnUiThread(String text, String lang, float rate) {
        if (textToSpeech == null || !ttsReady) return;
        try {
            textToSpeech.setLanguage(Locale.forLanguageTag(lang));
            textToSpeech.setSpeechRate(rate);
            String utteranceId = "sorane-tts-" + (++ttsUtteranceSeq);
            textToSpeech.speak(text, TextToSpeech.QUEUE_FLUSH, null, utteranceId);
        } catch (Throwable err) {
            emitSpeechEvent("tts_error", err.getMessage());
        }
    }

    public void speechStopSpeak() {
        pendingTtsText = null;
        runOnUiThread(() -> {
            if (textToSpeech != null) {
                try {
                    textToSpeech.stop();
                } catch (Throwable ignored) {
                }
            }
        });
    }

    private static void emitSpeechEvent(String type, String payload) {
        try {
            JSONObject obj = new JSONObject();
            obj.put("type", type);
            if ("stt_interim".equals(type) || "stt_final".equals(type)) {
                obj.put("text", payload != null ? payload : "");
            } else if ("stt_error".equals(type) || "tts_error".equals(type)) {
                obj.put("error", payload != null ? payload : "unknown");
            }
            nativeOnSpeechEvent(obj.toString());
        } catch (Throwable ignored) {
        }
    }

    @Override
    protected void onDestroy() {
        localAssistant.close();
        stopGeminiLive();
        if (speechRecognizer != null) {
            try {
                speechRecognizer.destroy();
            } catch (Throwable ignored) {
            }
            speechRecognizer = null;
        }
        if (textToSpeech != null) {
            try {
                textToSpeech.stop();
                textToSpeech.shutdown();
            } catch (Throwable ignored) {
            }
            textToSpeech = null;
            ttsReady = false;
        }
        super.onDestroy();
    }

    private static void emitGeminiLiveError(String message) {
        try {
            JSONObject obj = new JSONObject();
            obj.put("type", "error");
            obj.put("message", message != null ? message : "unknown error");
            nativeOnGeminiLiveEvent(obj.toString());
        } catch (Throwable ignored) {
        }
    }

    private static void emitGeminiLiveClosed(int code, String reason) {
        try {
            JSONObject obj = new JSONObject();
            obj.put("type", "closed");
            obj.put("code", code);
            obj.put("reason", reason != null ? reason : "");
            nativeOnGeminiLiveEvent(obj.toString());
        } catch (Throwable ignored) {
        }
    }

    private static final class PendingLiveStart {
        final String host;
        final int port;
        final String path;
        final String bearerToken;
        final String setupJson;

        PendingLiveStart(String host, int port, String path, String bearerToken, String setupJson) {
            this.host = host;
            this.port = port;
            this.path = path;
            this.bearerToken = bearerToken;
            this.setupJson = setupJson;
        }
    }

    private static final class GeminiLiveSession {
        private static final int INPUT_SAMPLE_RATE = 16000;
        private static final int OUTPUT_SAMPLE_RATE = 24000;

        private final String host;
        private final int port;
        private final String path;
        private final String bearerToken;
        private final String setupJson;
        private final Object writeLock = new Object();
        private final SecureRandom rng = new SecureRandom();
        private final LinkedBlockingQueue<byte[]> playbackQueue = new LinkedBlockingQueue<>();

        private volatile boolean closed = false;
        private volatile boolean muted = false;
        private volatile boolean micStarted = false;
        private SSLSocket socket;
        private OutputStream wsOut;
        private AudioRecord audioRecord;
        private AudioTrack audioTrack;

        GeminiLiveSession(String host, int port, String path, String bearerToken, String setupJson) {
            this.host = host;
            this.port = port;
            this.path = path;
            this.bearerToken = bearerToken;
            this.setupJson = setupJson;
        }

        void setMuted(boolean muted) {
            this.muted = muted;
        }

        void start() {
            Thread t = new Thread(this::runSession, "gemini-live-ws");
            t.setDaemon(true);
            t.start();
        }

        void close() {
            if (closed) return;
            closed = true;
            playbackQueue.clear();
            playbackQueue.offer(new byte[0]);
            if (socket != null) {
                try {
                    sendFrameLocked(0x8, new byte[0]);
                } catch (Throwable ignored) {
                }
                try {
                    socket.close();
                } catch (Throwable ignored) {
                }
            }
            if (audioRecord != null) {
                try {
                    audioRecord.stop();
                } catch (Throwable ignored) {
                }
                try {
                    audioRecord.release();
                } catch (Throwable ignored) {
                }
            }
            if (audioTrack != null) {
                try {
                    audioTrack.pause();
                    audioTrack.flush();
                    audioTrack.release();
                } catch (Throwable ignored) {
                }
            }
        }

        private void runSession() {
            int closeCode = 1000;
            String closeReason = "";
            try {
                SSLSocketFactory factory = (SSLSocketFactory) SSLSocketFactory.getDefault();
                SSLSocket s = (SSLSocket) factory.createSocket();
                s.connect(new InetSocketAddress(host, port), 15000);
                s.setSoTimeout(15000);
                s.startHandshake();
                socket = s;

                byte[] keyBytes = new byte[16];
                rng.nextBytes(keyBytes);
                String wsKey = Base64.encodeToString(keyBytes, Base64.NO_WRAP);

                OutputStream out = s.getOutputStream();
                wsOut = out;
                StringBuilder req = new StringBuilder();
                req.append("GET ").append(path).append(" HTTP/1.1\r\n");
                req.append("Host: ").append(host).append("\r\n");
                req.append("Upgrade: websocket\r\n");
                req.append("Connection: Upgrade\r\n");
                req.append("Sec-WebSocket-Key: ").append(wsKey).append("\r\n");
                req.append("Sec-WebSocket-Version: 13\r\n");
                req.append("Origin: https://").append(host).append("\r\n");
                if (bearerToken != null && !bearerToken.isEmpty()) {
                    req.append("Authorization: Bearer ").append(bearerToken).append("\r\n");
                }
                req.append("\r\n");
                out.write(req.toString().getBytes(StandardCharsets.US_ASCII));
                out.flush();

                BufferedInputStream in = new BufferedInputStream(s.getInputStream());
                String statusLine = readAsciiLine(in);
                if (statusLine == null || !statusLine.contains(" 101 ")) {
                    emitGeminiLiveError("Live API 接続失敗: " + (statusLine != null ? statusLine : "応答なし"));
                    return;
                }
                while (true) {
                    String line = readAsciiLine(in);
                    if (line == null || line.isEmpty()) break;
                }
                s.setSoTimeout(0);

                initAudioTrack();
                sendText(setupJson);

                ByteArrayOutputStream fragmented = null;
                int fragmentedOpcode = 0;

                while (!closed) {
                    int b0 = in.read();
                    if (b0 < 0) break;
                    int b1 = in.read();
                    if (b1 < 0) break;

                    boolean fin = (b0 & 0x80) != 0;
                    int opcode = b0 & 0x0f;
                    boolean masked = (b1 & 0x80) != 0;
                    long len = b1 & 0x7f;
                    if (len == 126) {
                        len = ((in.read() & 0xff) << 8) | (in.read() & 0xff);
                    } else if (len == 127) {
                        len = 0;
                        for (int i = 0; i < 8; i++) {
                            int b = in.read();
                            if (b < 0) throw new EOFException();
                            len = (len << 8) | (b & 0xff);
                        }
                    }
                    if (len < 0 || len > 16 * 1024 * 1024) {
                        throw new IOException("Frame too large: " + len);
                    }
                    byte[] mask = null;
                    if (masked) {
                        mask = new byte[4];
                        readFully(in, mask, 4);
                    }
                    byte[] payload = new byte[(int) len];
                    readFully(in, payload, (int) len);
                    if (mask != null) {
                        for (int i = 0; i < payload.length; i++) {
                            payload[i] ^= mask[i & 3];
                        }
                    }

                    if (opcode == 0x8) { // Close
                        if (payload.length >= 2) {
                            closeCode = ((payload[0] & 0xff) << 8) | (payload[1] & 0xff);
                            if (payload.length > 2) {
                                closeReason = new String(payload, 2, payload.length - 2, StandardCharsets.UTF_8);
                            }
                        }
                        break;
                    } else if (opcode == 0x9) { // Ping
                        sendFrameLocked(0xA, payload);
                        continue;
                    } else if (opcode == 0xA) { // Pong
                        continue;
                    } else if (opcode == 0x1 || opcode == 0x2) { // Text or Binary
                        if (fin) {
                            handleServerMessage(new String(payload, StandardCharsets.UTF_8));
                        } else {
                            fragmented = new ByteArrayOutputStream();
                            fragmented.write(payload);
                            fragmentedOpcode = opcode;
                        }
                    } else if (opcode == 0x0 && fragmented != null) { // Continuation
                        fragmented.write(payload);
                        if (fin) {
                            byte[] full = fragmented.toByteArray();
                            fragmented = null;
                            if (fragmentedOpcode == 0x1 || fragmentedOpcode == 0x2) {
                                handleServerMessage(new String(full, StandardCharsets.UTF_8));
                            }
                        }
                    }
                }
            } catch (Throwable t) {
                if (!closed) {
                    emitGeminiLiveError("音声セッションエラー: " + t.getMessage());
                }
            } finally {
                close();
                emitGeminiLiveClosed(closeCode, closeReason);
            }
        }

        private void handleServerMessage(String rawJson) {
            try {
                JSONObject msg = new JSONObject(rawJson);
                if (msg.optBoolean("setupComplete", false) || msg.has("setupComplete")) {
                    startMicCapture();
                }
                JSONObject sc = msg.optJSONObject("serverContent");
                if (sc != null) {
                    if (sc.optBoolean("interrupted", false)) {
                        clearPlayback();
                    }
                    JSONObject modelTurn = sc.optJSONObject("modelTurn");
                    if (modelTurn != null) {
                        JSONArray parts = modelTurn.optJSONArray("parts");
                        if (parts != null) {
                            for (int i = 0; i < parts.length(); i++) {
                                JSONObject part = parts.optJSONObject(i);
                                if (part == null) continue;
                                JSONObject inlineData = part.optJSONObject("inlineData");
                                if (inlineData != null) {
                                    String mime = inlineData.optString("mimeType", "");
                                    String data = inlineData.optString("data", "");
                                    if (mime.startsWith("audio/pcm") && !data.isEmpty()) {
                                        byte[] pcm = Base64.decode(data, Base64.DEFAULT);
                                        if (pcm.length > 0) {
                                            playbackQueue.offer(pcm);
                                        }
                                        inlineData.remove("data");
                                    }
                                }
                            }
                        }
                    }
                }
                nativeOnGeminiLiveEvent(msg.toString());
            } catch (Throwable t) {
                Log.w(TAG, "Failed to handle Live server message", t);
            }
        }

        private void initAudioTrack() {
            int minBuf = AudioTrack.getMinBufferSize(
                    OUTPUT_SAMPLE_RATE,
                    AudioFormat.CHANNEL_OUT_MONO,
                    AudioFormat.ENCODING_PCM_16BIT);
            int bufSize = Math.max(minBuf, OUTPUT_SAMPLE_RATE / 5 * 2);
            AudioTrack track = new AudioTrack.Builder()
                    .setAudioAttributes(new AudioAttributes.Builder()
                            .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
                            .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                            .build())
                    .setAudioFormat(new AudioFormat.Builder()
                            .setSampleRate(OUTPUT_SAMPLE_RATE)
                            .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                            .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                            .build())
                    .setBufferSizeInBytes(bufSize)
                    .setTransferMode(AudioTrack.MODE_STREAM)
                    .build();
            track.play();
            audioTrack = track;

            Thread playThread = new Thread(() -> {
                while (!closed) {
                    try {
                        byte[] chunk = playbackQueue.take();
                        if (closed || chunk.length == 0) continue;
                        AudioTrack tr = audioTrack;
                        if (tr != null && !closed) {
                            tr.write(chunk, 0, chunk.length);
                        }
                    } catch (InterruptedException e) {
                        Thread.currentThread().interrupt();
                        break;
                    } catch (Throwable ignored) {
                    }
                }
            }, "gemini-live-play");
            playThread.setDaemon(true);
            playThread.start();
        }

        private void clearPlayback() {
            playbackQueue.clear();
            AudioTrack tr = audioTrack;
            if (tr != null) {
                try {
                    tr.pause();
                    tr.flush();
                    tr.play();
                } catch (Throwable ignored) {
                }
            }
        }

        private synchronized void startMicCapture() {
            if (micStarted || closed) return;
            micStarted = true;
            Thread micThread = new Thread(() -> {
                int minBuf = AudioRecord.getMinBufferSize(
                        INPUT_SAMPLE_RATE,
                        AudioFormat.CHANNEL_IN_MONO,
                        AudioFormat.ENCODING_PCM_16BIT);
                int bufSize = Math.max(minBuf, 6400);
                AudioRecord rec;
                try {
                    rec = new AudioRecord(
                            MediaRecorder.AudioSource.VOICE_COMMUNICATION,
                            INPUT_SAMPLE_RATE,
                            AudioFormat.CHANNEL_IN_MONO,
                            AudioFormat.ENCODING_PCM_16BIT,
                            bufSize);
                } catch (SecurityException error) {
                    emitGeminiLiveError("マイク権限が許可されませんでした。");
                    return;
                }
                if (rec.getState() != AudioRecord.STATE_INITIALIZED) {
                    emitGeminiLiveError("マイクの初期化に失敗しました。");
                    rec.release();
                    return;
                }
                try {
                    rec.startRecording();
                } catch (SecurityException error) {
                    rec.release();
                    emitGeminiLiveError("マイク権限が許可されませんでした。");
                    return;
                }
                audioRecord = rec;
                byte[] buf = new byte[3200]; // 100ms @ 16kHz 16-bit mono
                while (!closed) {
                    int n = rec.read(buf, 0, buf.length);
                    if (n <= 0) continue;
                    if (muted) continue;
                    String b64 = Base64.encodeToString(buf, 0, n, Base64.NO_WRAP);
                    String chunkJson = "{\"realtimeInput\":{\"mediaChunks\":[{\"mimeType\":\"audio/pcm;rate=16000\",\"data\":\""
                            + b64 + "\"}]}}";
                    sendText(chunkJson);
                }
            }, "gemini-live-mic");
            micThread.setDaemon(true);
            micThread.start();
        }

        void sendText(String text) {
            if (closed || text == null) return;
            byte[] payload = text.getBytes(StandardCharsets.UTF_8);
            try {
                sendFrameLocked(0x1, payload);
            } catch (Throwable t) {
                if (!closed) {
                    Log.w(TAG, "Failed to send WebSocket text frame", t);
                }
            }
        }

        private void sendFrameLocked(int opcode, byte[] payload) throws IOException {
            synchronized (writeLock) {
                OutputStream out = wsOut;
                if (out == null || closed && opcode != 0x8) return;
                ByteArrayOutputStream frame = new ByteArrayOutputStream(14 + payload.length);
                frame.write(0x80 | (opcode & 0x0f));
                int len = payload.length;
                if (len < 126) {
                    frame.write(0x80 | len);
                } else if (len <= 0xffff) {
                    frame.write(0x80 | 126);
                    frame.write((len >> 8) & 0xff);
                    frame.write(len & 0xff);
                } else {
                    frame.write(0x80 | 127);
                    long l = len;
                    for (int i = 7; i >= 0; i--) {
                        frame.write((int) ((l >> (i * 8)) & 0xff));
                    }
                }
                byte[] mask = new byte[4];
                rng.nextBytes(mask);
                frame.write(mask);
                for (int i = 0; i < payload.length; i++) {
                    frame.write(payload[i] ^ mask[i & 3]);
                }
                out.write(frame.toByteArray());
                out.flush();
            }
        }

        private static String readAsciiLine(InputStream in) throws IOException {
            ByteArrayOutputStream buf = new ByteArrayOutputStream();
            while (true) {
                int b = in.read();
                if (b < 0) return buf.size() == 0 ? null : buf.toString("US-ASCII");
                if (b == '\n') {
                    byte[] arr = buf.toByteArray();
                    int len = arr.length;
                    if (len > 0 && arr[len - 1] == '\r') len--;
                    return new String(arr, 0, len, StandardCharsets.US_ASCII);
                }
                buf.write(b);
            }
        }

        private static void readFully(InputStream in, byte[] dst, int len) throws IOException {
            int off = 0;
            while (off < len) {
                int n = in.read(dst, off, len - off);
                if (n < 0) throw new EOFException();
                off += n;
            }
        }
    }

    private static final class ImeBridgeView extends View {
        private boolean composing = false;

        ImeBridgeView(Context context) {
            super(context);
            setFocusable(true);
            setFocusableInTouchMode(true);
        }

        @Override
        public boolean onKeyPreIme(int keyCode, KeyEvent event) {
            if (event.getAction() == KeyEvent.ACTION_DOWN
                    && nativeOnKeyBeforeIme(
                        keyCode,
                        event.isCtrlPressed(),
                        event.isShiftPressed(),
                        event.isAltPressed(),
                        event.isMetaPressed(),
                        composing)) {
                return true;
            }
            return super.onKeyPreIme(keyCode, event);
        }

        @Override
        public boolean onCheckIsTextEditor() {
            return true;
        }

        @Override
        public InputConnection onCreateInputConnection(EditorInfo outAttrs) {
            outAttrs.inputType = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_MULTI_LINE;
            outAttrs.imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI | EditorInfo.IME_ACTION_NONE;
            return new BaseInputConnection(this, false) {
                @Override
                public boolean commitText(CharSequence text, int newCursorPosition) {
                    composing = false;
                    nativeOnImeCommit(text != null ? text.toString() : "");
                    return true;
                }

                @Override
                public boolean setComposingText(CharSequence text, int newCursorPosition) {
                    composing = text != null && text.length() > 0;
                    nativeOnImeComposing(text != null ? text.toString() : "");
                    return true;
                }

                @Override
                public boolean finishComposingText() {
                    composing = false;
                    nativeOnImeFinishComposing();
                    return true;
                }

                @Override
                public boolean deleteSurroundingText(int beforeLength, int afterLength) {
                    for (int i = 0; i < beforeLength; i++) {
                        nativeOnImeBackspace();
                    }
                    return true;
                }

                @Override
                public boolean sendKeyEvent(KeyEvent event) {
                    if (event.getAction() == KeyEvent.ACTION_DOWN) {
                        int code = event.getKeyCode();
                        if (code == KeyEvent.KEYCODE_DEL) {
                            nativeOnImeBackspace();
                            return true;
                        } else if (code == KeyEvent.KEYCODE_ENTER) {
                            nativeOnImeEnter();
                            return true;
                        } else if (nativeOnImeKey(code, event.getUnicodeChar())) {
                            return true;
                        }
                    }
                    return super.sendKeyEvent(event);
                }
            };
        }
    }
}
