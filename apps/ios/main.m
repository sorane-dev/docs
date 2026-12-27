#import <UIKit/UIKit.h>
#import <QuartzCore/CAMetalLayer.h>
#import <CoreText/CoreText.h>
#import <CoreNFC/CoreNFC.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#import <Security/Security.h>
#import <CommonCrypto/CommonDigest.h>
#include <TargetConditionals.h>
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
extern void ibis_ios_ime_composing(const char *text);
extern void ibis_ios_ime_finish_composing(void);
extern void ibis_ios_ime_backspace(void);
extern void ibis_ios_ime_enter(void);
extern void ibis_ios_key_event(const char *key, const char *key_char, uint32_t modifiers, bool is_down);
extern void ibis_ios_keyboard_changed(float height, int32_t kind, float duration);

@interface IbisTextPosition : UITextPosition
@property (nonatomic, assign) NSUInteger index;
+ (instancetype)positionWithIndex:(NSUInteger)index;
@end

@interface IbisTextRange : UITextRange
@property (nonatomic, assign) NSRange range;
+ (instancetype)rangeWithNSRange:(NSRange)range;
@end

@interface IbisMetalView : UIView <UIKeyInput, UITextInput>
@property (nonatomic, assign) CGFloat lastPinchScale;
@property (nonatomic, assign) UIKeyboardType keyboardType;
@property (nonatomic, strong) NSMutableString *backingText;
@property (nonatomic, assign) NSRange markedRangeInternal;
@property (nonatomic, assign) NSRange selectedRangeInternal;
@property (nonatomic, strong) UITextInputStringTokenizer *textTokenizer;
@property (nonatomic, weak) id<UITextInputDelegate> inputDelegate;
@property (nonatomic, copy) NSDictionary<NSAttributedStringKey, id> *markedTextStyle;
@end

static IbisMetalView *g_metalView = nil;
@class IbisViewController;
static IbisViewController *g_rootVC = nil;
static NSMutableDictionary<NSString *, NSURL *> *g_exportUrlByTempPath = nil;

@implementation IbisTextPosition
+ (instancetype)positionWithIndex:(NSUInteger)index {
    IbisTextPosition *pos = [[IbisTextPosition alloc] init];
    pos.index = index;
    return pos;
}
@end

@implementation IbisTextRange
+ (instancetype)rangeWithNSRange:(NSRange)range {
    IbisTextRange *r = [[IbisTextRange alloc] init];
    r.range = range;
    return r;
}
- (UITextPosition *)start {
    return [IbisTextPosition positionWithIndex:self.range.location == NSNotFound ? 0 : self.range.location];
}
- (UITextPosition *)end {
    if (self.range.location == NSNotFound) {
        return [IbisTextPosition positionWithIndex:0];
    }
    return [IbisTextPosition positionWithIndex:self.range.location + self.range.length];
}
- (BOOL)isEmpty {
    return self.range.location == NSNotFound || self.range.length == 0;
}
@end

static uint32_t IbisModifiersFromUIKeyFlags(UIKeyModifierFlags flags) {
    uint32_t m = 0;
    if (flags & UIKeyModifierShift) m |= 1u;
    if (flags & UIKeyModifierControl) m |= 2u;
    if (flags & UIKeyModifierAlternate) m |= 4u;
    if (flags & UIKeyModifierCommand) m |= 8u;
    return m;
}

static const char *IbisSpecialKeyName(UIKeyboardHIDUsage code) {
    switch (code) {
        case UIKeyboardHIDUsageKeyboardUpArrow: return "up";
        case UIKeyboardHIDUsageKeyboardDownArrow: return "down";
        case UIKeyboardHIDUsageKeyboardLeftArrow: return "left";
        case UIKeyboardHIDUsageKeyboardRightArrow: return "right";
        case UIKeyboardHIDUsageKeyboardEscape: return "escape";
        case UIKeyboardHIDUsageKeyboardTab: return "tab";
        case UIKeyboardHIDUsageKeyboardDeleteForward: return "delete";
        case UIKeyboardHIDUsageKeyboardHome: return "home";
        case UIKeyboardHIDUsageKeyboardEnd: return "end";
        case UIKeyboardHIDUsageKeyboardPageUp: return "pageup";
        case UIKeyboardHIDUsageKeyboardPageDown: return "pagedown";
        default: return NULL;
    }
}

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
        self.backingText = [NSMutableString string];
        self.markedRangeInternal = NSMakeRange(NSNotFound, 0);
        self.selectedRangeInternal = NSMakeRange(0, 0);
        self.textTokenizer = [[UITextInputStringTokenizer alloc] initWithTextInput:self];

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

- (NSUInteger)clampedIndex:(NSUInteger)idx {
    return MIN(idx, self.backingText.length);
}

- (NSRange)clampedRange:(NSRange)range {
    if (range.location == NSNotFound) {
        return NSMakeRange(NSNotFound, 0);
    }
    NSUInteger start = MIN(range.location, self.backingText.length);
    NSUInteger maxLen = self.backingText.length - start;
    return NSMakeRange(start, MIN(range.length, maxLen));
}

- (void)insertText:(NSString *)text {
    if (!text) return;
    NSRange target = self.markedRangeInternal.location != NSNotFound
        ? [self clampedRange:self.markedRangeInternal]
        : [self clampedRange:self.selectedRangeInternal];
    if (target.location != NSNotFound) {
        [self.backingText replaceCharactersInRange:target withString:text];
        self.selectedRangeInternal = NSMakeRange(target.location + text.length, 0);
    }
    self.markedRangeInternal = NSMakeRange(NSNotFound, 0);
    if (self.backingText.length > 4096) {
        NSUInteger trim = self.backingText.length - 2048;
        [self.backingText deleteCharactersInRange:NSMakeRange(0, trim)];
        self.selectedRangeInternal = NSMakeRange(
            self.selectedRangeInternal.location > trim ? self.selectedRangeInternal.location - trim : 0,
            0
        );
    }

    if ([text isEqualToString:@"\n"] || [text isEqualToString:@"\r"]) {
        ibis_ios_ime_enter();
    } else if (text.length > 0) {
        if ([text hasSuffix:@"\n"] || [text hasSuffix:@"\r"]) {
            NSString *prefix = [text substringToIndex:text.length - 1];
            if (prefix.length > 0) {
                ibis_ios_ime_commit([prefix UTF8String]);
            }
            ibis_ios_ime_enter();
        } else {
            ibis_ios_ime_commit([text UTF8String]);
        }
    }
}

- (void)deleteBackward {
    if (self.markedRangeInternal.location != NSNotFound) {
        NSRange marked = [self clampedRange:self.markedRangeInternal];
        if (marked.length > 0) {
            NSRange del = [self.backingText rangeOfComposedCharacterSequenceAtIndex:marked.location + marked.length - 1];
            [self.backingText deleteCharactersInRange:del];
            NSUInteger newLen = marked.length > del.length ? marked.length - del.length : 0;
            if (newLen > 0) {
                self.markedRangeInternal = NSMakeRange(marked.location, newLen);
                self.selectedRangeInternal = NSMakeRange(marked.location + newLen, 0);
                NSString *remaining = [self.backingText substringWithRange:self.markedRangeInternal];
                ibis_ios_ime_composing([remaining UTF8String]);
            } else {
                self.markedRangeInternal = NSMakeRange(NSNotFound, 0);
                self.selectedRangeInternal = NSMakeRange(marked.location, 0);
                ibis_ios_ime_composing("");
                ibis_ios_ime_finish_composing();
            }
            return;
        }
        self.markedRangeInternal = NSMakeRange(NSNotFound, 0);
    }
    NSRange sel = [self clampedRange:self.selectedRangeInternal];
    if (sel.length > 0) {
        [self.backingText deleteCharactersInRange:sel];
        self.selectedRangeInternal = NSMakeRange(sel.location, 0);
    } else if (sel.location > 0) {
        NSRange del = [self.backingText rangeOfComposedCharacterSequenceAtIndex:sel.location - 1];
        [self.backingText deleteCharactersInRange:del];
        self.selectedRangeInternal = NSMakeRange(del.location, 0);
    }
    ibis_ios_ime_backspace();
}

// MARK: - UITextInput

- (id<UITextInputTokenizer>)tokenizer {
    return self.textTokenizer;
}

- (UITextPosition *)beginningOfDocument {
    return [IbisTextPosition positionWithIndex:0];
}

- (UITextPosition *)endOfDocument {
    return [IbisTextPosition positionWithIndex:self.backingText.length];
}

- (UITextRange *)selectedTextRange {
    return [IbisTextRange rangeWithNSRange:[self clampedRange:self.selectedRangeInternal]];
}

- (void)setSelectedTextRange:(UITextRange *)selectedTextRange {
    if ([selectedTextRange isKindOfClass:[IbisTextRange class]]) {
        self.selectedRangeInternal = [self clampedRange:((IbisTextRange *)selectedTextRange).range];
    }
}

- (UITextRange *)markedTextRange {
    if (self.markedRangeInternal.location == NSNotFound) {
        return nil;
    }
    return [IbisTextRange rangeWithNSRange:[self clampedRange:self.markedRangeInternal]];
}

- (void)setMarkedText:(NSString *)markedText selectedRange:(NSRange)selectedRange {
    NSString *text = markedText ?: @"";
    NSRange target = self.markedRangeInternal.location != NSNotFound
        ? [self clampedRange:self.markedRangeInternal]
        : [self clampedRange:self.selectedRangeInternal];
    if (target.location == NSNotFound) {
        target = NSMakeRange(self.backingText.length, 0);
    }
    [self.backingText replaceCharactersInRange:target withString:text];
    if (text.length > 0) {
        self.markedRangeInternal = NSMakeRange(target.location, text.length);
        NSUInteger selLoc = target.location + MIN(selectedRange.location, text.length);
        NSUInteger selLen = MIN(selectedRange.length, target.location + text.length - selLoc);
        self.selectedRangeInternal = NSMakeRange(selLoc, selLen);
    } else {
        self.markedRangeInternal = NSMakeRange(NSNotFound, 0);
        self.selectedRangeInternal = NSMakeRange(target.location, 0);
    }
    ibis_ios_ime_composing([text UTF8String]);
}

- (void)unmarkText {
    if (self.markedRangeInternal.location != NSNotFound) {
        NSRange marked = [self clampedRange:self.markedRangeInternal];
        self.selectedRangeInternal = NSMakeRange(marked.location + marked.length, 0);
        self.markedRangeInternal = NSMakeRange(NSNotFound, 0);
    }
    ibis_ios_ime_finish_composing();
}

- (NSString *)textInRange:(UITextRange *)range {
    if (![range isKindOfClass:[IbisTextRange class]]) return nil;
    NSRange r = [self clampedRange:((IbisTextRange *)range).range];
    if (r.location == NSNotFound) return nil;
    return [self.backingText substringWithRange:r];
}

- (void)replaceRange:(UITextRange *)range withText:(NSString *)text {
    if (![range isKindOfClass:[IbisTextRange class]]) return;
    NSRange r = [self clampedRange:((IbisTextRange *)range).range];
    if (r.location == NSNotFound) return;
    NSString *replacement = text ?: @"";
    [self.backingText replaceCharactersInRange:r withString:replacement];
    self.selectedRangeInternal = NSMakeRange(r.location + replacement.length, 0);
    self.markedRangeInternal = NSMakeRange(NSNotFound, 0);
    if (replacement.length > 0) {
        ibis_ios_ime_commit([replacement UTF8String]);
    }
}

- (UITextRange *)textRangeFromPosition:(UITextPosition *)fromPosition toPosition:(UITextPosition *)toPosition {
    NSUInteger fromIdx = [fromPosition isKindOfClass:[IbisTextPosition class]] ? [self clampedIndex:((IbisTextPosition *)fromPosition).index] : 0;
    NSUInteger toIdx = [toPosition isKindOfClass:[IbisTextPosition class]] ? [self clampedIndex:((IbisTextPosition *)toPosition).index] : 0;
    NSUInteger start = MIN(fromIdx, toIdx);
    NSUInteger len = MAX(fromIdx, toIdx) - start;
    return [IbisTextRange rangeWithNSRange:NSMakeRange(start, len)];
}

- (UITextPosition *)positionFromPosition:(UITextPosition *)position offset:(NSInteger)offset {
    NSUInteger idx = [position isKindOfClass:[IbisTextPosition class]] ? ((IbisTextPosition *)position).index : 0;
    NSInteger next = (NSInteger)idx + offset;
    if (next < 0 || next > (NSInteger)self.backingText.length) {
        return nil;
    }
    return [IbisTextPosition positionWithIndex:(NSUInteger)next];
}

- (UITextPosition *)positionFromPosition:(UITextPosition *)position inDirection:(UITextLayoutDirection)direction offset:(NSInteger)offset {
    NSInteger delta = (direction == UITextLayoutDirectionLeft || direction == UITextLayoutDirectionUp) ? -offset : offset;
    return [self positionFromPosition:position offset:delta];
}

- (NSComparisonResult)comparePosition:(UITextPosition *)position toPosition:(UITextPosition *)other {
    NSUInteger a = [position isKindOfClass:[IbisTextPosition class]] ? ((IbisTextPosition *)position).index : 0;
    NSUInteger b = [other isKindOfClass:[IbisTextPosition class]] ? ((IbisTextPosition *)other).index : 0;
    if (a < b) return NSOrderedAscending;
    if (a > b) return NSOrderedDescending;
    return NSOrderedSame;
}

- (NSInteger)offsetFromPosition:(UITextPosition *)from toPosition:(UITextPosition *)toPosition {
    NSUInteger a = [from isKindOfClass:[IbisTextPosition class]] ? ((IbisTextPosition *)from).index : 0;
    NSUInteger b = [toPosition isKindOfClass:[IbisTextPosition class]] ? ((IbisTextPosition *)toPosition).index : 0;
    return (NSInteger)b - (NSInteger)a;
}

- (UITextPosition *)positionWithinRange:(UITextRange *)range farthestInDirection:(UITextLayoutDirection)direction {
    if (![range isKindOfClass:[IbisTextRange class]]) return [self beginningOfDocument];
    NSRange r = [self clampedRange:((IbisTextRange *)range).range];
    if (r.location == NSNotFound) return [self beginningOfDocument];
    if (direction == UITextLayoutDirectionLeft || direction == UITextLayoutDirectionUp) {
        return [IbisTextPosition positionWithIndex:r.location];
    }
    return [IbisTextPosition positionWithIndex:r.location + r.length];
}

- (UITextRange *)characterRangeByExtendingPosition:(UITextPosition *)position inDirection:(UITextLayoutDirection)direction {
    NSUInteger idx = [position isKindOfClass:[IbisTextPosition class]] ? [self clampedIndex:((IbisTextPosition *)position).index] : 0;
    if (direction == UITextLayoutDirectionLeft || direction == UITextLayoutDirectionUp) {
        return [IbisTextRange rangeWithNSRange:NSMakeRange(0, idx)];
    }
    return [IbisTextRange rangeWithNSRange:NSMakeRange(idx, self.backingText.length - idx)];
}

- (NSWritingDirection)baseWritingDirectionForPosition:(UITextPosition *)position inDirection:(UITextStorageDirection)direction {
    return NSWritingDirectionLeftToRight;
}

- (void)setBaseWritingDirection:(NSWritingDirection)writingDirection forRange:(UITextRange *)range {
}

- (CGRect)firstRectForRange:(UITextRange *)range {
    return CGRectMake(20.0, self.bounds.size.height * 0.5, 1.0, 20.0);
}

- (CGRect)caretRectForPosition:(UITextPosition *)position {
    return CGRectMake(20.0, self.bounds.size.height * 0.5, 2.0, 20.0);
}

- (NSArray<UITextSelectionRect *> *)selectionRectsForRange:(UITextRange *)range {
    return @[];
}

- (UITextPosition *)closestPositionToPoint:(CGPoint)point {
    return [self endOfDocument];
}

- (UITextPosition *)closestPositionToPoint:(CGPoint)point withinRange:(UITextRange *)range {
    return [self closestPositionToPoint:point];
}

- (UITextRange *)characterRangeAtPoint:(CGPoint)point {
    return [IbisTextRange rangeWithNSRange:NSMakeRange(self.backingText.length, 0)];
}

// MARK: - Hardware Keyboard

- (BOOL)handleHardwarePress:(UIPress *)press isDown:(BOOL)isDown {
    UIKey *key = press.key;
    if (!key) return NO;
    UIKeyModifierFlags flags = key.modifierFlags;
    uint32_t mods = IbisModifiersFromUIKeyFlags(flags);
    BOOL hasShortcutMod = (flags & (UIKeyModifierCommand | UIKeyModifierControl | UIKeyModifierAlternate)) != 0;
    const char *special = IbisSpecialKeyName(key.keyCode);
    if (special != NULL) {
        ibis_ios_key_event(special, NULL, mods, isDown);
        return YES;
    }
    if ((key.keyCode == UIKeyboardHIDUsageKeyboardReturnOrEnter || key.keyCode == UIKeyboardHIDUsageKeypadEnter)
        && ((flags & UIKeyModifierShift) != 0 || hasShortcutMod)) {
        ibis_ios_key_event("enter", NULL, mods, isDown);
        return YES;
    }
    if (key.keyCode == UIKeyboardHIDUsageKeyboardDeleteOrBackspace && hasShortcutMod) {
        ibis_ios_key_event("backspace", NULL, mods, isDown);
        return YES;
    }
    if (hasShortcutMod) {
        NSString *chars = key.charactersIgnoringModifiers.lowercaseString;
        if (chars.length > 0) {
            ibis_ios_key_event([chars UTF8String], NULL, mods, isDown);
            return YES;
        }
    }
    return NO;
}

- (void)pressesBegan:(NSSet<UIPress *> *)presses withEvent:(UIPressesEvent *)event {
    NSMutableSet<UIPress *> *unhandled = [NSMutableSet set];
    for (UIPress *press in presses) {
        if (![self handleHardwarePress:press isDown:YES]) {
            [unhandled addObject:press];
        }
    }
    if (unhandled.count > 0) {
        [super pressesBegan:unhandled withEvent:event];
    }
}

- (void)pressesEnded:(NSSet<UIPress *> *)presses withEvent:(UIPressesEvent *)event {
    NSMutableSet<UIPress *> *unhandled = [NSMutableSet set];
    for (UIPress *press in presses) {
        if (![self handleHardwarePress:press isDown:NO]) {
            [unhandled addObject:press];
        }
    }
    if (unhandled.count > 0) {
        [super pressesEnded:unhandled withEvent:event];
    }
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
@property (nonatomic, strong) UIView *topSafeAreaFill;
@property (nonatomic, strong) UIView *bottomSafeAreaFill;
@property (nonatomic, assign) BOOL started;
@property (nonatomic, assign) int64_t pendingOpenRequestId;
@property (nonatomic, assign) int64_t pendingSaveRequestId;
@property (nonatomic, assign) BOOL pickingForSave;
@end

static NSString *IbisKey(NSString *path) {
    if (!path) return @"";
    return [[path stringByStandardizingPath] stringByResolvingSymlinksInPath];
}

static NSString *IbisOriginalHash(NSURL *url) {
    NSData *bytes = [url.absoluteString dataUsingEncoding:NSUTF8StringEncoding];
    unsigned char digest[CC_SHA1_DIGEST_LENGTH];
    CC_SHA1(bytes.bytes, (CC_LONG)bytes.length, digest);
    NSMutableString *hex = [NSMutableString stringWithCapacity:CC_SHA1_DIGEST_LENGTH * 2];
    for (int i = 0; i < CC_SHA1_DIGEST_LENGTH; i++) {
        [hex appendFormat:@"%02x", digest[i]];
    }
    return hex;
}

static NSString *CopyUrlToOpenedStorage(NSURL *url) {
    BOOL scoped = [url startAccessingSecurityScopedResource];
    NSString *name = url.lastPathComponent ?: @"document";
    NSArray<NSString *> *paths = NSSearchPathForDirectoriesInDomains(NSDocumentDirectory, NSUserDomainMask, YES);
    NSString *docs = paths.firstObject ?: NSTemporaryDirectory();
    NSString *dir = [[docs stringByAppendingPathComponent:@"opened"] stringByAppendingPathComponent:IbisOriginalHash(url)];
    [[NSFileManager defaultManager] createDirectoryAtPath:dir withIntermediateDirectories:YES attributes:nil error:nil];
    NSString *dest = [dir stringByAppendingPathComponent:name];
    NSError *err = nil;
    [[NSFileManager defaultManager] removeItemAtPath:dest error:nil];
    BOOL ok = [[NSFileManager defaultManager] copyItemAtURL:url toURL:[NSURL fileURLWithPath:dest] error:&err];
    if (scoped) [url stopAccessingSecurityScopedResource];
    if (!ok) {
        NSLog(@"Failed to copy picked document: %@", err);
        return nil;
    }
    NSString *key = IbisKey(dest);
    if (!g_exportUrlByTempPath) g_exportUrlByTempPath = [NSMutableDictionary new];
    g_exportUrlByTempPath[key] = url;
    NSData *bookmark = [url bookmarkDataWithOptions:NSURLBookmarkCreationMinimalBookmark
                     includingResourceValuesForKeys:nil
                                      relativeToURL:nil
                                              error:nil];
    if (bookmark) {
        NSUserDefaults *defaults = [NSUserDefaults standardUserDefaults];
        NSMutableDictionary *saved = [[defaults dictionaryForKey:@"ibis_ios_originals"] mutableCopy] ?: [NSMutableDictionary new];
        saved[key] = bookmark;
        [defaults setObject:saved forKey:@"ibis_ios_originals"];
    }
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
    self.topSafeAreaFill = [UIView new];
    self.bottomSafeAreaFill = [UIView new];
    for (UIView *fill in @[self.topSafeAreaFill, self.bottomSafeAreaFill]) {
        fill.translatesAutoresizingMaskIntoConstraints = NO;
        fill.userInteractionEnabled = NO;
        [self.view insertSubview:fill belowSubview:metalView];
    }
    [NSLayoutConstraint activateConstraints:@[
        [self.topSafeAreaFill.topAnchor constraintEqualToAnchor:self.view.topAnchor],
        [self.topSafeAreaFill.bottomAnchor constraintEqualToAnchor:safe.topAnchor],
        [self.topSafeAreaFill.leadingAnchor constraintEqualToAnchor:self.view.leadingAnchor],
        [self.topSafeAreaFill.trailingAnchor constraintEqualToAnchor:self.view.trailingAnchor],
        [self.bottomSafeAreaFill.topAnchor constraintEqualToAnchor:safe.bottomAnchor],
        [self.bottomSafeAreaFill.bottomAnchor constraintEqualToAnchor:self.view.bottomAnchor],
        [self.bottomSafeAreaFill.leadingAnchor constraintEqualToAnchor:self.view.leadingAnchor],
        [self.bottomSafeAreaFill.trailingAnchor constraintEqualToAnchor:self.view.trailingAnchor],
        [metalView.topAnchor constraintEqualToAnchor:safe.topAnchor],
        [metalView.bottomAnchor constraintEqualToAnchor:safe.bottomAnchor],
        [metalView.leadingAnchor constraintEqualToAnchor:safe.leadingAnchor],
        [metalView.trailingAnchor constraintEqualToAnchor:safe.trailingAnchor],
    ]];
    g_metalView = metalView;
    g_rootVC = self;

    self.displayLink = [CADisplayLink displayLinkWithTarget:self selector:@selector(onFrame:)];
    [self.displayLink addToRunLoop:[NSRunLoop mainRunLoop] forMode:NSRunLoopCommonModes];

    NSNotificationCenter *nc = [NSNotificationCenter defaultCenter];
    [nc addObserver:self selector:@selector(keyboardWillChangeFrame:) name:UIKeyboardWillChangeFrameNotification object:nil];
    [nc addObserver:self selector:@selector(keyboardWillHide:) name:UIKeyboardWillHideNotification object:nil];
}

- (void)dealloc {
    [[NSNotificationCenter defaultCenter] removeObserver:self];
}

- (void)keyboardWillChangeFrame:(NSNotification *)note {
    if (!g_metalView) return;
    NSDictionary *info = note.userInfo;
    CGRect endFrame = [info[UIKeyboardFrameEndUserInfoKey] CGRectValue];
    NSTimeInterval duration = [info[UIKeyboardAnimationDurationUserInfoKey] doubleValue];
    CGRect localFrame = [g_metalView convertRect:endFrame fromView:nil];
    CGRect overlap = CGRectIntersection(g_metalView.bounds, localFrame);
    CGFloat height = CGRectIsNull(overlap) ? 0.0 : overlap.size.height;
    int32_t kind = 0;
    if (height > 0.5) {
        if (localFrame.size.width < g_metalView.bounds.size.width * 0.9 ||
            CGRectGetMaxY(localFrame) < CGRectGetMaxY(g_metalView.bounds) - 1.0) {
            kind = 1;
        } else if (height <= 60.0) {
            kind = 2;
        } else if ([UIDevice currentDevice].userInterfaceIdiom == UIUserInterfaceIdiomPad) {
            kind = 3;
        }
    }
    ibis_ios_keyboard_changed((float)height, kind, (float)duration);
}

- (void)keyboardWillHide:(NSNotification *)note {
    NSTimeInterval duration = [note.userInfo[UIKeyboardAnimationDurationUserInfoKey] doubleValue];
    ibis_ios_keyboard_changed(0.0f, 0, (float)duration);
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
    static BOOL workingCopiesSwept = NO;
    if (!workingCopiesSwept) {
        workingCopiesSwept = YES;
        NSString *docs = NSSearchPathForDirectoriesInDomains(NSDocumentDirectory, NSUserDomainMask, YES).firstObject ?: NSTemporaryDirectory();
        [[NSFileManager defaultManager] removeItemAtPath:[docs stringByAppendingPathComponent:@"opened"] error:nil];
    }
    self.window = [[UIWindow alloc] initWithWindowScene:windowScene];
    self.window.rootViewController = [[IbisViewController alloc] init];
    [self.window makeKeyAndVisible];

#if TARGET_OS_SIMULATOR
    // simctl can stage a sample inside Documents without driving the Files UI.
    NSString *sample = NSProcessInfo.processInfo.environment[@"IBIS_PREVIEW_DOCUMENT"];
    if (sample.length > 0 && [sample isEqualToString:sample.lastPathComponent] &&
        ![sample isEqualToString:@"."] && ![sample isEqualToString:@".."]) {
        NSString *documents = NSSearchPathForDirectoriesInDomains(NSDocumentDirectory, NSUserDomainMask, YES).firstObject;
        NSString *path = [documents stringByAppendingPathComponent:sample];
        if ([[NSFileManager defaultManager] fileExistsAtPath:path]) {
            ibis_ios_on_open_path(path.UTF8String);
        }
    }
#endif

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

void ibis_ios_set_keyboard_type(int32_t kind) {
    dispatch_async(dispatch_get_main_queue(), ^{
        if (!g_metalView || g_metalView.keyboardType == (UIKeyboardType)kind) return;
        g_metalView.keyboardType = (UIKeyboardType)kind;
        if (g_metalView.isFirstResponder) {
            [g_metalView reloadInputViews];
        }
    });
}

static UIColor *IbisColorFromRGB(uint32_t rgb) {
    return [UIColor colorWithRed:((rgb >> 16) & 0xff) / 255.0
                           green:((rgb >> 8) & 0xff) / 255.0
                            blue:(rgb & 0xff) / 255.0
                           alpha:1.0];
}

void ibis_ios_set_edge_colors(uint32_t top, uint32_t bottom) {
    dispatch_async(dispatch_get_main_queue(), ^{
        g_rootVC.topSafeAreaFill.backgroundColor = IbisColorFromRGB(top);
        g_rootVC.bottomSafeAreaFill.backgroundColor = IbisColorFromRGB(bottom);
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

void ibis_ios_pick_photo_for_open(int64_t request_id) {
    ibis_ios_pick_file_for_open(request_id);
}

void ibis_ios_pick_image_file_for_open(int64_t request_id) {
    ibis_ios_pick_file_for_open(request_id);
}

void ibis_ios_pick_path_for_save(int64_t request_id, const char *suggested_name) {
    NSString *name = suggested_name ? [NSString stringWithUTF8String:suggested_name] : @"document.docx";
    NSArray<NSString *> *paths = NSSearchPathForDirectoriesInDomains(NSDocumentDirectory, NSUserDomainMask, YES);
    NSString *docs = paths.firstObject ?: NSTemporaryDirectory();
    NSString *dest = [docs stringByAppendingPathComponent:name];
    ibis_ios_on_save_path_picked(request_id, [dest UTF8String]);
}

static NSURL *IbisOriginalOf(NSString *localPath) {
    NSString *key = IbisKey(localPath);
    NSURL *url = g_exportUrlByTempPath[key] ?: g_exportUrlByTempPath[localPath];
    if (url) return url;
    NSDictionary *saved = [[NSUserDefaults standardUserDefaults] dictionaryForKey:@"ibis_ios_originals"];
    NSData *bookmark = saved[key] ?: saved[localPath];
    if (![bookmark isKindOfClass:[NSData class]]) return nil;
    BOOL stale = NO;
    url = [NSURL URLByResolvingBookmarkData:bookmark
                                    options:0
                              relativeToURL:nil
                        bookmarkDataIsStale:&stale
                                      error:nil];
    if (url) {
        if (!g_exportUrlByTempPath) g_exportUrlByTempPath = [NSMutableDictionary new];
        g_exportUrlByTempPath[key] = url;
    }
    return url;
}

bool ibis_ios_sync_saved_file(const char *path) {
    if (!path) return false;
    NSString *localPath = [NSString stringWithUTF8String:path];
    NSURL *url = IbisOriginalOf(localPath);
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

bool ibis_ios_has_original(const char *path) {
    if (!path) return false;
    NSString *localPath = [NSString stringWithUTF8String:path];
    return IbisOriginalOf(localPath) != nil;
}

char *ibis_ios_original_place(const char *path) {
    if (!path) return NULL;
    NSString *localPath = [NSString stringWithUTF8String:path];
    NSURL *url = IbisOriginalOf(localPath);
    NSString *place = url.URLByDeletingLastPathComponent.lastPathComponent;
    const char *utf8 = place.UTF8String;
    return utf8 ? strdup(utf8) : NULL;
}

int ibis_ios_refresh_from_original(const char *path) {
    if (!path) return 1;
    NSString *localPath = [NSString stringWithUTF8String:path];
    NSURL *url = IbisOriginalOf(localPath);
    if (!url) return 1;
    BOOL scoped = [url startAccessingSecurityScopedResource];
    NSData *data = [NSData dataWithContentsOfURL:url];
    BOOL ok = NO;
    if (data) {
        ok = [data writeToFile:localPath atomically:YES];
    } else {
        [[NSFileManager defaultManager] removeItemAtPath:localPath error:nil];
    }
    if (scoped) [url stopAccessingSecurityScopedResource];
    return ok ? 0 : -1;
}

void ibis_ios_release_working_copy(const char *path) {
    if (!path) return;
    NSString *localPath = [NSString stringWithUTF8String:path];
    [[NSFileManager defaultManager] removeItemAtPath:localPath error:nil];
    [g_exportUrlByTempPath removeObjectForKey:localPath];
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

// ---------------------------------------------------------------------------
// Secure Enclave EC P-256 Device Key & Keychain Storage Key Bridge
// ---------------------------------------------------------------------------

static NSData *IbisHwKeyTag(const char *alias) {
    NSString *full = [@"dev.sorane.docs.hw-ec." stringByAppendingString:[NSString stringWithUTF8String:alias]];
    return [full dataUsingEncoding:NSUTF8StringEncoding];
}

static SecKeyRef IbisCopyOrCreateHwEcKey(const char *alias) {
    if (!alias || alias[0] == '\0') return NULL;
    NSData *tag = IbisHwKeyTag(alias);
    NSDictionary *query = @{
        (__bridge id)kSecClass: (__bridge id)kSecClassKey,
        (__bridge id)kSecAttrApplicationTag: tag,
        (__bridge id)kSecAttrKeyType: (__bridge id)kSecAttrKeyTypeECSECPrimeRandom,
        (__bridge id)kSecAttrKeyClass: (__bridge id)kSecAttrKeyClassPrivate,
        (__bridge id)kSecReturnRef: @YES,
    };
    CFTypeRef existing = NULL;
    if (SecItemCopyMatching((__bridge CFDictionaryRef)query, &existing) == errSecSuccess && existing != NULL) {
        return (SecKeyRef)existing;
    }

    CFErrorRef err = NULL;
    SecAccessControlRef access = SecAccessControlCreateWithFlags(
        kCFAllocatorDefault,
        kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
        kSecAccessControlPrivateKeyUsage,
        &err
    );
    if (err) {
        CFRelease(err);
        err = NULL;
    }
    if (access) {
        NSDictionary *seAttrs = @{
            (__bridge id)kSecAttrKeyType: (__bridge id)kSecAttrKeyTypeECSECPrimeRandom,
            (__bridge id)kSecAttrKeySizeInBits: @256,
            (__bridge id)kSecAttrTokenID: (__bridge id)kSecAttrTokenIDSecureEnclave,
            (__bridge id)kSecPrivateKeyAttrs: @{
                (__bridge id)kSecAttrIsPermanent: @YES,
                (__bridge id)kSecAttrApplicationTag: tag,
                (__bridge id)kSecAttrAccessControl: (__bridge id)access,
            },
        };
        SecKeyRef seKey = SecKeyCreateRandomKey((__bridge CFDictionaryRef)seAttrs, &err);
        CFRelease(access);
        if (seKey) {
            return seKey;
        }
        if (err) {
            CFRelease(err);
            err = NULL;
        }
    }

    // Fallback to non-extractable Keychain EC P-256 key when Secure Enclave is unavailable (e.g. Simulator).
    NSDictionary *kcAttrs = @{
        (__bridge id)kSecAttrKeyType: (__bridge id)kSecAttrKeyTypeECSECPrimeRandom,
        (__bridge id)kSecAttrKeySizeInBits: @256,
        (__bridge id)kSecPrivateKeyAttrs: @{
            (__bridge id)kSecAttrIsPermanent: @YES,
            (__bridge id)kSecAttrApplicationTag: tag,
            (__bridge id)kSecAttrAccessible: (__bridge id)kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
        },
    };
    SecKeyRef kcKey = SecKeyCreateRandomKey((__bridge CFDictionaryRef)kcAttrs, &err);
    if (err) CFRelease(err);
    return kcKey;
}

int32_t ibis_ios_hw_ec_public_key(const char *alias, uint8_t *out_buf, uint32_t out_cap) {
    if (!alias || !out_buf || out_cap < 65) return -1;
    SecKeyRef privKey = IbisCopyOrCreateHwEcKey(alias);
    if (!privKey) return -1;
    SecKeyRef pubKey = SecKeyCopyPublicKey(privKey);
    CFRelease(privKey);
    if (!pubKey) return -1;
    CFErrorRef err = NULL;
    CFDataRef raw = SecKeyCopyExternalRepresentation(pubKey, &err);
    CFRelease(pubKey);
    if (err) CFRelease(err);
    if (!raw) return -1;
    CFIndex len = CFDataGetLength(raw);
    const uint8_t *bytes = CFDataGetBytePtr(raw);
    if (len != 65 || !bytes || bytes[0] != 0x04) {
        CFRelease(raw);
        return -1;
    }
    memcpy(out_buf, bytes, 65);
    CFRelease(raw);
    return 65;
}

int32_t ibis_ios_hw_ec_sign(
    const char *alias,
    const uint8_t *data,
    uint32_t data_len,
    uint8_t *out_buf,
    uint32_t out_cap
) {
    if (!alias || !data || !out_buf || out_cap < 72) return -1;
    SecKeyRef privKey = IbisCopyOrCreateHwEcKey(alias);
    if (!privKey) return -1;
    CFDataRef msg = CFDataCreate(kCFAllocatorDefault, data, (CFIndex)data_len);
    if (!msg) {
        CFRelease(privKey);
        return -1;
    }
    CFErrorRef err = NULL;
    CFDataRef sig = SecKeyCreateSignature(
        privKey,
        kSecKeyAlgorithmECDSASignatureMessageX962SHA256,
        msg,
        &err
    );
    CFRelease(msg);
    CFRelease(privKey);
    if (err) CFRelease(err);
    if (!sig) return -1;
    CFIndex len = CFDataGetLength(sig);
    if (len <= 0 || (uint32_t)len > out_cap) {
        CFRelease(sig);
        return -1;
    }
    memcpy(out_buf, CFDataGetBytePtr(sig), (size_t)len);
    CFRelease(sig);
    return (int32_t)len;
}

bool ibis_ios_hw_storage_key(const char *alias, uint8_t *out_key_32) {
    if (!alias || alias[0] == '\0' || !out_key_32) return false;
    NSString *account = [NSString stringWithUTF8String:alias];
    NSDictionary *baseQuery = @{
        (__bridge id)kSecClass: (__bridge id)kSecClassGenericPassword,
        (__bridge id)kSecAttrService: @"dev.sorane.docs.mdoc-store",
        (__bridge id)kSecAttrAccount: account,
    };
    NSMutableDictionary *readQuery = [baseQuery mutableCopy];
    readQuery[(__bridge id)kSecReturnData] = @YES;
    CFTypeRef result = NULL;
    if (SecItemCopyMatching((__bridge CFDictionaryRef)readQuery, &result) == errSecSuccess && result != NULL) {
        NSData *data = CFBridgingRelease(result);
        if (data.length == 32) {
            memcpy(out_key_32, data.bytes, 32);
            return true;
        }
    }
    uint8_t raw[32];
    if (SecRandomCopyBytes(kSecRandomDefault, 32, raw) != errSecSuccess) {
        return false;
    }
    NSData *keyData = [NSData dataWithBytes:raw length:32];
    NSMutableDictionary *entry = [baseQuery mutableCopy];
    entry[(__bridge id)kSecValueData] = keyData;
    entry[(__bridge id)kSecAttrAccessible] = (__bridge id)kSecAttrAccessibleWhenUnlockedThisDeviceOnly;
    OSStatus status = SecItemAdd((__bridge CFDictionaryRef)entry, NULL);
    if (status == errSecDuplicateItem) {
        status = SecItemUpdate((__bridge CFDictionaryRef)baseQuery, (__bridge CFDictionaryRef)@{(__bridge id)kSecValueData: keyData});
    }
    if (status != errSecSuccess) {
        memset(raw, 0, sizeof(raw));
        return false;
    }
    memcpy(out_key_32, raw, 32);
    memset(raw, 0, sizeof(raw));
    return true;
}

int main(int argc, char *argv[]) {
    @autoreleasepool {
        return UIApplicationMain(argc, argv, nil, NSStringFromClass([IbisAppDelegate class]));
    }
}
