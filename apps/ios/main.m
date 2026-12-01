#import <UIKit/UIKit.h>
#import <QuartzCore/CAMetalLayer.h>
#import <CoreText/CoreText.h>
#import <CoreNFC/CoreNFC.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#import <Security/Security.h>
#include <stdlib.h>
#include <string.h>

extern void ibis_ios_start(void *ui_view, float logical_width, float logical_height, float scale_factor);
extern void ibis_ios_tick(void);
extern void ibis_ios_resize(float logical_width, float logical_height, float scale_factor);
extern void ibis_ios_touch(uint64_t id, uint8_t phase, float x, float y);
extern void ibis_ios_pinch(float x, float y, float delta, uint8_t phase);
extern void ibis_ios_lifecycle(uint8_t phase);
extern void ibis_ios_memory_warning(void);
extern void ibis_ios_on_file_picked(int64_t request_id, const char *path);
extern void ibis_ios_on_save_path_picked(int64_t request_id, const char *path);
extern void ibis_ios_on_open_path(const char *path);
extern void ibis_ios_on_open_url(const char *url);
extern void ibis_ios_ime_commit(const char *text);
extern void ibis_ios_ime_backspace(void);
extern void ibis_ios_ime_enter(void);

@interface IbisMetalView : UIView <UIKeyInput>
@property (nonatomic, assign) CGFloat lastPinchScale;
@end

static IbisMetalView *g_metalView = nil;
static UIViewController *g_rootVC = nil;
static NSMutableDictionary<NSString *, NSURL *> *g_exportUrlByTempPath = nil;

@implementation IbisMetalView

+ (Class)layerClass {
    return [CAMetalLayer class];
}

- (instancetype)initWithFrame:(CGRect)frame {
    self = [super initWithFrame:frame];
    if (self) {
        self.multipleTouchEnabled = YES;
        self.contentScaleFactor = [UIScreen mainScreen].scale;
        CAMetalLayer *metalLayer = (CAMetalLayer *)self.layer;
        metalLayer.contentsScale = self.contentScaleFactor;

        UIPinchGestureRecognizer *pinch = [[UIPinchGestureRecognizer alloc] initWithTarget:self action:@selector(handlePinch:)];
        [self addGestureRecognizer:pinch];
    }
    return self;
}

- (BOOL)canBecomeFirstResponder {
    return YES;
}

- (BOOL)hasText {
    return YES;
}

- (void)insertText:(NSString *)text {
    if ([text isEqualToString:@"\n"]) {
        ibis_ios_ime_enter();
    } else if (text.length > 0) {
        ibis_ios_ime_commit([text UTF8String]);
    }
}

- (void)deleteBackward {
    ibis_ios_ime_backspace();
}

- (void)layoutSubviews {
    [super layoutSubviews];
    CGSize size = self.bounds.size;
    if (size.width > 0 && size.height > 0) {
        CGFloat scale = self.contentScaleFactor > 0 ? self.contentScaleFactor : [UIScreen mainScreen].scale;
        CAMetalLayer *metalLayer = (CAMetalLayer *)self.layer;
        metalLayer.contentsScale = scale;
        metalLayer.drawableSize = CGSizeMake(size.width * scale, size.height * scale);
        ibis_ios_resize((float)size.width, (float)size.height, (float)scale);
    }
}

- (void)touchesBegan:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    for (UITouch *touch in touches) {
        CGPoint pt = [touch locationInView:self];
        ibis_ios_touch((uint64_t)(uintptr_t)touch, 0, (float)pt.x, (float)pt.y);
    }
}

- (void)touchesMoved:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    for (UITouch *touch in touches) {
        CGPoint pt = [touch locationInView:self];
        ibis_ios_touch((uint64_t)(uintptr_t)touch, 1, (float)pt.x, (float)pt.y);
    }
}

- (void)touchesEnded:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    for (UITouch *touch in touches) {
        CGPoint pt = [touch locationInView:self];
        ibis_ios_touch((uint64_t)(uintptr_t)touch, 2, (float)pt.x, (float)pt.y);
    }
}

- (void)touchesCancelled:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    for (UITouch *touch in touches) {
        CGPoint pt = [touch locationInView:self];
        ibis_ios_touch((uint64_t)(uintptr_t)touch, 3, (float)pt.x, (float)pt.y);
    }
}

- (void)handlePinch:(UIPinchGestureRecognizer *)gesture {
    CGPoint center = [gesture locationInView:self];
    if (gesture.state == UIGestureRecognizerStateBegan) {
        self.lastPinchScale = 1.0;
        ibis_ios_pinch((float)center.x, (float)center.y, 0.0f, 0);
    } else if (gesture.state == UIGestureRecognizerStateChanged) {
        CGFloat prev = self.lastPinchScale > 0.0 ? self.lastPinchScale : 1.0;
        float delta = (float)(gesture.scale / prev - 1.0);
        self.lastPinchScale = gesture.scale;
        ibis_ios_pinch((float)center.x, (float)center.y, delta, 1);
    } else if (gesture.state == UIGestureRecognizerStateEnded) {
        ibis_ios_pinch((float)center.x, (float)center.y, 0.0f, 2);
    } else if (gesture.state == UIGestureRecognizerStateCancelled || gesture.state == UIGestureRecognizerStateFailed) {
        ibis_ios_pinch((float)center.x, (float)center.y, 0.0f, 3);
    }
}

@end

@interface IbisViewController : UIViewController <UIDocumentPickerDelegate>
@property (nonatomic, strong) CADisplayLink *displayLink;
@property (nonatomic, assign) BOOL started;
@property (nonatomic, assign) int64_t pendingOpenRequestId;
@property (nonatomic, assign) int64_t pendingSaveRequestId;
@property (nonatomic, assign) BOOL pickingForSave;
@end

static NSString *CopyUrlToOpenedStorage(NSURL *url) {
    BOOL scoped = [url startAccessingSecurityScopedResource];
    NSString *name = url.lastPathComponent ?: @"document";
    NSArray<NSString *> *paths = NSSearchPathForDirectoriesInDomains(NSDocumentDirectory, NSUserDomainMask, YES);
    NSString *docs = paths.firstObject ?: NSTemporaryDirectory();
    NSString *dir = [docs stringByAppendingPathComponent:@"opened"];
    [[NSFileManager defaultManager] createDirectoryAtPath:dir withIntermediateDirectories:YES attributes:nil error:nil];
    NSString *dest = [dir stringByAppendingPathComponent:[NSString stringWithFormat:@"%lld_%@", (long long)([[NSDate date] timeIntervalSince1970] * 1000), name]];
    NSError *err = nil;
    [[NSFileManager defaultManager] removeItemAtPath:dest error:nil];
    BOOL ok = [[NSFileManager defaultManager] copyItemAtURL:url toURL:[NSURL fileURLWithPath:dest] error:&err];
    if (scoped) [url stopAccessingSecurityScopedResource];
    if (!ok) {
        NSLog(@"Failed to copy picked document: %@", err);
        return nil;
    }
    if (!g_exportUrlByTempPath) g_exportUrlByTempPath = [NSMutableDictionary new];
    g_exportUrlByTempPath[dest] = url;
    return dest;
}

@implementation IbisViewController

- (void)viewDidLoad {
    [super viewDidLoad];
    self.view.backgroundColor = [UIColor whiteColor];

    IbisMetalView *metalView = [[IbisMetalView alloc] initWithFrame:self.view.bounds];
    metalView.translatesAutoresizingMaskIntoConstraints = NO;
    [self.view addSubview:metalView];
    UILayoutGuide *safe = self.view.safeAreaLayoutGuide;
    [NSLayoutConstraint activateConstraints:@[
        [metalView.topAnchor constraintEqualToAnchor:safe.topAnchor],
        [metalView.bottomAnchor constraintEqualToAnchor:safe.bottomAnchor],
        [metalView.leadingAnchor constraintEqualToAnchor:safe.leadingAnchor],
        [metalView.trailingAnchor constraintEqualToAnchor:safe.trailingAnchor],
    ]];
    g_metalView = metalView;
    g_rootVC = self;

    self.displayLink = [CADisplayLink displayLinkWithTarget:self selector:@selector(onFrame:)];
    [self.displayLink addToRunLoop:[NSRunLoop mainRunLoop] forMode:NSRunLoopCommonModes];
}

- (void)viewDidLayoutSubviews {
    [super viewDidLayoutSubviews];
    if (!self.started && g_metalView.bounds.size.width > 0 && g_metalView.bounds.size.height > 0) {
        self.started = YES;
        CGFloat scale = g_metalView.contentScaleFactor > 0 ? g_metalView.contentScaleFactor : [UIScreen mainScreen].scale;
        ibis_ios_start((__bridge void *)g_metalView, (float)g_metalView.bounds.size.width, (float)g_metalView.bounds.size.height, (float)scale);
    }
}

- (void)onFrame:(CADisplayLink *)link {
    if (self.started) {
        ibis_ios_tick();
    }
}

- (void)documentPicker:(UIDocumentPickerViewController *)controller didPickDocumentsAtURLs:(NSArray<NSURL *> *)urls {
    NSURL *url = urls.firstObject;
    if (self.pickingForSave) {
        int64_t reqId = self.pendingSaveRequestId;
        self.pendingSaveRequestId = 0;
        self.pickingForSave = NO;
        ibis_ios_on_save_path_picked(reqId, NULL);
        (void)url;
    } else {
        int64_t reqId = self.pendingOpenRequestId;
        self.pendingOpenRequestId = 0;
        NSString *path = url ? CopyUrlToOpenedStorage(url) : nil;
        ibis_ios_on_file_picked(reqId, path ? [path UTF8String] : NULL);
    }
}

- (void)documentPickerWasCancelled:(UIDocumentPickerViewController *)controller {
    if (self.pickingForSave) {
        int64_t reqId = self.pendingSaveRequestId;
        self.pendingSaveRequestId = 0;
        self.pickingForSave = NO;
        ibis_ios_on_save_path_picked(reqId, NULL);
    } else {
        int64_t reqId = self.pendingOpenRequestId;
        self.pendingOpenRequestId = 0;
        ibis_ios_on_file_picked(reqId, NULL);
    }
}

@end

@interface IbisSceneDelegate : UIResponder <UIWindowSceneDelegate>
@property (nonatomic, strong) UIWindow *window;
@end

static void DispatchSceneUrl(NSURL *url) {
    if ([url.scheme.lowercaseString isEqualToString:@"dev.sorane.docs"]) {
        ibis_ios_on_open_url(url.absoluteString.UTF8String);
        return;
    }
    NSString *path = CopyUrlToOpenedStorage(url);
    if (path) {
        ibis_ios_on_open_path(path.UTF8String);
    }
}

@implementation IbisSceneDelegate

- (void)scene:(UIScene *)scene willConnectToSession:(UISceneSession *)session options:(UISceneConnectionOptions *)connectionOptions {
    if (![scene isKindOfClass:[UIWindowScene class]]) {
        return;
    }
    UIWindowScene *windowScene = (UIWindowScene *)scene;
    self.window = [[UIWindow alloc] initWithWindowScene:windowScene];
    self.window.rootViewController = [[IbisViewController alloc] init];
    [self.window makeKeyAndVisible];

    for (UIOpenURLContext *ctx in connectionOptions.URLContexts) {
        DispatchSceneUrl(ctx.URL);
    }
}

- (void)scene:(UIScene *)scene openURLContexts:(NSSet<UIOpenURLContext *> *)URLContexts {
    for (UIOpenURLContext *ctx in URLContexts) {
        DispatchSceneUrl(ctx.URL);
    }
}

- (void)sceneDidBecomeActive:(UIScene *)scene {
    ibis_ios_lifecycle(0);
}

- (void)sceneWillResignActive:(UIScene *)scene {
    ibis_ios_lifecycle(1);
}

- (void)sceneDidEnterBackground:(UIScene *)scene {
    ibis_ios_lifecycle(2);
}

- (void)sceneWillEnterForeground:(UIScene *)scene {
    ibis_ios_lifecycle(3);
}

@end

@interface IbisAppDelegate : UIResponder <UIApplicationDelegate>
@end

@implementation IbisAppDelegate

- (BOOL)application:(UIApplication *)application didFinishLaunchingWithOptions:(NSDictionary *)launchOptions {
    NSArray<NSString *> *langs = [NSLocale preferredLanguages];
    if (langs.count > 0) {
        NSString *lang = [langs.firstObject stringByReplacingOccurrencesOfString:@"-" withString:@"_"];
        setenv("LANG", [[lang stringByAppendingString:@".UTF-8"] UTF8String], 1);
    }
    return YES;
}

- (UISceneConfiguration *)application:(UIApplication *)application configurationForConnectingSceneSession:(UISceneSession *)connectingSceneSession options:(UISceneConnectionOptions *)options {
    return [[UISceneConfiguration alloc] initWithName:@"Default Configuration" sessionRole:connectingSceneSession.role];
}

- (void)applicationDidReceiveMemoryWarning:(UIApplication *)application {
    ibis_ios_memory_warning();
}

@end

void ibis_ios_wake_main(void) {
    dispatch_async(dispatch_get_main_queue(), ^{
        ibis_ios_tick();
    });
}

void ibis_ios_show_keyboard(void) {
    dispatch_async(dispatch_get_main_queue(), ^{
        [g_metalView becomeFirstResponder];
    });
}

void ibis_ios_hide_keyboard(void) {
    dispatch_async(dispatch_get_main_queue(), ^{
        [g_metalView resignFirstResponder];
    });
}

void ibis_ios_open_url(const char *url) {
    if (!url) return;
    NSString *str = [NSString stringWithUTF8String:url];
    dispatch_async(dispatch_get_main_queue(), ^{
        NSURL *nsurl = [NSURL URLWithString:str];
        if (nsurl) {
            [[UIApplication sharedApplication] openURL:nsurl options:@{} completionHandler:nil];
        }
    });
}

char *ibis_ios_get_clipboard_text(void) {
    NSString *text = [UIPasteboard generalPasteboard].string;
    if (!text) return NULL;
    return strdup([text UTF8String]);
}

void ibis_ios_free_c_string(char *ptr) {
    free(ptr);
}

static NSDictionary *GoogleSessionKeychainQuery(void) {
    return @{
        (__bridge id)kSecClass: (__bridge id)kSecClassGenericPassword,
        (__bridge id)kSecAttrService: @"dev.sorane.docs.google-gemini",
        (__bridge id)kSecAttrAccount: @"session",
    };
}

char *ibis_ios_load_google_session(void) {
    NSMutableDictionary *query = [GoogleSessionKeychainQuery() mutableCopy];
    query[(__bridge id)kSecReturnData] = @YES;
    CFTypeRef result = NULL;
    if (SecItemCopyMatching((__bridge CFDictionaryRef)query, &result) != errSecSuccess) {
        return NULL;
    }
    NSData *data = CFBridgingRelease(result);
    NSString *value = [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding];
    return value ? strdup(value.UTF8String) : NULL;
}

bool ibis_ios_store_google_session(const char *value) {
    NSDictionary *query = GoogleSessionKeychainQuery();
    if (!value) {
        OSStatus status = SecItemDelete((__bridge CFDictionaryRef)query);
        return status == errSecSuccess || status == errSecItemNotFound;
    }
    NSData *data = [[NSString stringWithUTF8String:value] dataUsingEncoding:NSUTF8StringEncoding];
    NSDictionary *attributes = @{(__bridge id)kSecValueData: data};
    OSStatus status = SecItemUpdate((__bridge CFDictionaryRef)query, (__bridge CFDictionaryRef)attributes);
    if (status != errSecItemNotFound) return status == errSecSuccess;
    NSMutableDictionary *entry = [query mutableCopy];
    [entry addEntriesFromDictionary:attributes];
    entry[(__bridge id)kSecAttrAccessible] = (__bridge id)kSecAttrAccessibleWhenUnlockedThisDeviceOnly;
    return SecItemAdd((__bridge CFDictionaryRef)entry, NULL) == errSecSuccess;
}

char *ibis_ios_find_font_path(const char *name) {
    if (!name) return NULL;
    CFStringRef cfName = CFStringCreateWithCString(kCFAllocatorDefault, name, kCFStringEncodingUTF8);
    if (!cfName) return NULL;
    CTFontRef font = CTFontCreateWithName(cfName, 14.0, NULL);
    CFRelease(cfName);
    if (!font) return NULL;
    CFURLRef url = (CFURLRef)CTFontCopyAttribute(font, kCTFontURLAttribute);
    CFRelease(font);
    if (!url) return NULL;
    NSString *path = [(__bridge NSURL *)url path];
    CFRelease(url);
    if (!path) return NULL;
    return strdup([path UTF8String]);
}

void ibis_ios_set_clipboard_text(const char *text) {
    if (!text) return;
    NSString *str = [NSString stringWithUTF8String:text];
    dispatch_async(dispatch_get_main_queue(), ^{
        [UIPasteboard generalPasteboard].string = str;
    });
}

void ibis_ios_pick_file_for_open(int64_t request_id) {
    dispatch_async(dispatch_get_main_queue(), ^{
        IbisViewController *vc = (IbisViewController *)g_rootVC;
        if (!vc) {
            ibis_ios_on_file_picked(request_id, NULL);
            return;
        }
        vc.pendingOpenRequestId = request_id;
        vc.pickingForSave = NO;
        UIDocumentPickerViewController *picker = [[UIDocumentPickerViewController alloc] initForOpeningContentTypes:@[UTTypeItem]];
        picker.delegate = vc;
        [vc presentViewController:picker animated:YES completion:nil];
    });
}

void ibis_ios_pick_path_for_save(int64_t request_id, const char *suggested_name) {
    NSString *name = suggested_name ? [NSString stringWithUTF8String:suggested_name] : @"document.docx";
    NSArray<NSString *> *paths = NSSearchPathForDirectoriesInDomains(NSDocumentDirectory, NSUserDomainMask, YES);
    NSString *docs = paths.firstObject ?: NSTemporaryDirectory();
    NSString *dest = [docs stringByAppendingPathComponent:name];
    ibis_ios_on_save_path_picked(request_id, [dest UTF8String]);
}

bool ibis_ios_sync_saved_file(const char *path) {
    if (!path) return false;
    NSString *localPath = [NSString stringWithUTF8String:path];
    NSURL *url = g_exportUrlByTempPath[localPath];
    if (!url) return false;
    BOOL scoped = [url startAccessingSecurityScopedResource];
    NSData *data = [NSData dataWithContentsOfFile:localPath];
    BOOL ok = NO;
    if (data) {
        ok = [data writeToURL:url atomically:YES];
    }
    if (scoped) [url stopAccessingSecurityScopedResource];
    return ok;
}

void ibis_ios_free_bytes(uint8_t *bytes) {
    free(bytes);
}

uint8_t *ibis_ios_raster_glyph(
    const char *name,
    uint16_t glyph,
    float px,
    int32_t *left,
    int32_t *top,
    uint32_t *width,
    uint32_t *height
) {
    if (!name || px <= 0.0f || !left || !top || !width || !height) return NULL;
    NSString *nsName = [NSString stringWithUTF8String:name];
    if (!nsName) return NULL;
    CTFontRef font = CTFontCreateWithName((__bridge CFStringRef)nsName, (CGFloat)px, NULL);
    if (!font) return NULL;
    CGGlyph cgGlyph = (CGGlyph)glyph;
    CGRect bbox = CTFontGetBoundingRectsForGlyphs(font, kCTFontOrientationDefault, &cgGlyph, NULL, 1);
    if (CGRectIsEmpty(bbox) || bbox.size.width <= 0.0 || bbox.size.height <= 0.0) {
        CFRelease(font);
        return NULL;
    }
    int32_t x0 = (int32_t)floor(CGRectGetMinX(bbox));
    int32_t y0 = (int32_t)floor(CGRectGetMinY(bbox));
    int32_t x1 = (int32_t)ceil(CGRectGetMaxX(bbox));
    int32_t y1 = (int32_t)ceil(CGRectGetMaxY(bbox));
    if (x1 <= x0 || y1 <= y0) {
        CFRelease(font);
        return NULL;
    }
    uint32_t w = (uint32_t)(x1 - x0);
    uint32_t h = (uint32_t)(y1 - y0);
    if (w > 4096 || h > 4096) {
        CFRelease(font);
        return NULL;
    }
    size_t count = (size_t)w * (size_t)h;
    uint8_t *buf = (uint8_t *)calloc(count, 4);
    if (!buf) {
        CFRelease(font);
        return NULL;
    }
    CGColorSpaceRef cs = CGColorSpaceCreateDeviceRGB();
    CGContextRef ctx = CGBitmapContextCreate(
        buf, w, h, 8, (size_t)w * 4, cs,
        (CGBitmapInfo)kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big
    );
    CGColorSpaceRelease(cs);
    if (!ctx) {
        free(buf);
        CFRelease(font);
        return NULL;
    }
    CGPoint pos = CGPointMake((CGFloat)(-x0), (CGFloat)(-y0));
    CTFontDrawGlyphs(font, &cgGlyph, &pos, 1, ctx);
    CGContextRelease(ctx);
    CFRelease(font);

    for (size_t i = 0; i < count; i++) {
        uint8_t a = buf[i * 4 + 3];
        if (a > 0 && a < 255) {
            for (size_t c = 0; c < 3; c++) {
                uint32_t v = ((uint32_t)buf[i * 4 + c] * 255u) / (uint32_t)a;
                buf[i * 4 + c] = v > 255u ? 255u : (uint8_t)v;
            }
        }
    }
    *left = x0;
    *top = y1;
    *width = w;
    *height = h;
    return buf;
}

// ---------------------------------------------------------------------------
// CoreNFC ISO 7816 Bridge (called from gpui-ios / ibis-office-shell)
// ---------------------------------------------------------------------------

@interface IbisNfcDelegate : NSObject <NFCTagReaderSessionDelegate>
@property (nonatomic, strong) NFCTagReaderSession *session;
@property (nonatomic, strong) id<NFCISO7816Tag> isoTag;
@property (nonatomic, strong) dispatch_semaphore_t connectSem;
@property (nonatomic, assign) BOOL connectOk;
@end

@implementation IbisNfcDelegate

- (void)tagReaderSessionDidBecomeActive:(NFCTagReaderSession *)session {
}

- (void)tagReaderSession:(NFCTagReaderSession *)session didInvalidateWithError:(NSError *)error {
    self.isoTag = nil;
    self.session = nil;
    if (self.connectSem) {
        self.connectOk = NO;
        dispatch_semaphore_signal(self.connectSem);
    }
}

- (void)tagReaderSession:(NFCTagReaderSession *)session didDetectTags:(NSArray<__kindof id<NFCTag>> *)tags {
    id<NFCTag> firstTag = tags.firstObject;
    if (!firstTag || firstTag.type != NFCTagTypeISO7816Compatible) {
        [session restartPolling];
        return;
    }
    id<NFCISO7816Tag> iso7816Tag = (id<NFCISO7816Tag>)firstTag;
    [session connectToTag:firstTag completionHandler:^(NSError * _Nullable error) {
        if (error) {
            [session restartPolling];
            return;
        }
        self.isoTag = iso7816Tag;
        self.connectOk = YES;
        if (self.connectSem) {
            dispatch_semaphore_signal(self.connectSem);
        }
    }];
}

@end

static IbisNfcDelegate *g_nfcDelegate = nil;

bool ibis_ios_nfc_is_available(void) {
    return NFCTagReaderSession.readingAvailable;
}

bool ibis_ios_nfc_wait_for_tag(const char *alert_msg) {
    if (!NFCTagReaderSession.readingAvailable) {
        return false;
    }
    if (!g_nfcDelegate) {
        g_nfcDelegate = [[IbisNfcDelegate alloc] init];
    }
    g_nfcDelegate.isoTag = nil;
    g_nfcDelegate.connectOk = NO;
    g_nfcDelegate.connectSem = dispatch_semaphore_create(0);

    dispatch_queue_t queue = dispatch_queue_create("dev.sorane.docs.nfc", DISPATCH_QUEUE_SERIAL);
    NFCTagReaderSession *session = [[NFCTagReaderSession alloc]
        initWithPollingOption:NFCPollingISO14443
                     delegate:g_nfcDelegate
                        queue:queue];
    if (!session) {
        return false;
    }
    session.alertMessage = alert_msg
        ? [NSString stringWithUTF8String:alert_msg]
        : @"ICカードをiPhoneの上部に近づけてください";
    g_nfcDelegate.session = session;
    [session beginSession];

    dispatch_time_t timeout = dispatch_time(DISPATCH_TIME_NOW, (int64_t)(60 * NSEC_PER_SEC));
    long res = dispatch_semaphore_wait(g_nfcDelegate.connectSem, timeout);
    g_nfcDelegate.connectSem = nil;
    if (res != 0 || !g_nfcDelegate.connectOk || !g_nfcDelegate.isoTag) {
        [session invalidateSessionWithErrorMessage:@"カード検出がタイムアウトしました"];
        g_nfcDelegate.session = nil;
        return false;
    }
    return true;
}

int32_t ibis_ios_nfc_transceive(
    const uint8_t *apdu,
    uint32_t apdu_len,
    uint8_t *resp_buf,
    uint32_t resp_cap
) {
    if (!g_nfcDelegate || !g_nfcDelegate.isoTag || !apdu || apdu_len < 4) {
        return -1;
    }
    NSData *apduData = [NSData dataWithBytes:apdu length:apdu_len];
    NFCISO7816APDU *cmd = [[NFCISO7816APDU alloc] initWithData:apduData];
    if (!cmd) {
        return -1;
    }

    __block NSData *outData = nil;
    __block uint8_t outSw1 = 0;
    __block uint8_t outSw2 = 0;
    __block BOOL ok = NO;
    dispatch_semaphore_t sem = dispatch_semaphore_create(0);

    [g_nfcDelegate.isoTag sendCommandAPDU:cmd
                        completionHandler:^(NSData * _Nonnull responseData, uint8_t sw1, uint8_t sw2, NSError * _Nullable error) {
        if (!error) {
            outData = responseData;
            outSw1 = sw1;
            outSw2 = sw2;
            ok = YES;
        }
        dispatch_semaphore_signal(sem);
    }];

    dispatch_time_t timeout = dispatch_time(DISPATCH_TIME_NOW, (int64_t)(10 * NSEC_PER_SEC));
    if (dispatch_semaphore_wait(sem, timeout) != 0 || !ok) {
        return -1;
    }
    uint32_t total = (uint32_t)outData.length + 2;
    if (total > resp_cap || !resp_buf) {
        return -1;
    }
    if (outData.length > 0) {
        memcpy(resp_buf, outData.bytes, outData.length);
    }
    resp_buf[outData.length] = outSw1;
    resp_buf[outData.length + 1] = outSw2;
    return (int32_t)total;
}

void ibis_ios_nfc_close(const char *error_msg) {
    if (!g_nfcDelegate || !g_nfcDelegate.session) {
        return;
    }
    if (error_msg && error_msg[0] != '\0') {
        [g_nfcDelegate.session invalidateSessionWithErrorMessage:[NSString stringWithUTF8String:error_msg]];
    } else {
        [g_nfcDelegate.session invalidateSession];
    }
    g_nfcDelegate.isoTag = nil;
    g_nfcDelegate.session = nil;
}

int main(int argc, char *argv[]) {
    @autoreleasepool {
        return UIApplicationMain(argc, argv, nil, NSStringFromClass([IbisAppDelegate class]));
    }
}
