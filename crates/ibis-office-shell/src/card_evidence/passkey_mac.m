// SPDX-License-Identifier: AGPL-3.0-only
#import <AppKit/AppKit.h>
#import <AuthenticationServices/AuthenticationServices.h>
#import <Security/Security.h>
#import <Security/SecTask.h>

typedef void (*DocsPasskeyResult)(void *, const uint8_t *, size_t, const uint8_t *, size_t, const char *);

@interface DocsCardPasskeyOperation : NSObject <ASAuthorizationControllerDelegate, ASAuthorizationControllerPresentationContextProviding>
@property(nonatomic, strong) ASAuthorizationController *controller;
@property(nonatomic, strong) NSWindow *window;
@property(nonatomic) void *context;
@property(nonatomic) DocsPasskeyResult callback;
@end

static DocsCardPasskeyOperation *pending;

@implementation DocsCardPasskeyOperation
- (ASPresentationAnchor)presentationAnchorForAuthorizationController:(ASAuthorizationController *)controller {
    return self.window;
}

- (void)completeWithCredentialID:(NSData *)identifier output:(NSData *)output error:(NSString *)error {
    DocsPasskeyResult callback = self.callback;
    void *context = self.context;
    self.callback = NULL;
    pending = nil;
    if (callback) {
        callback(context, identifier.bytes, identifier.length, output.bytes, output.length, error.UTF8String);
    }
}

- (void)authorizationController:(ASAuthorizationController *)controller didCompleteWithAuthorization:(ASAuthorization *)authorization {
    if (@available(macOS 15.0, *)) {
        id credential = authorization.credential;
        if ([credential isKindOfClass:[ASAuthorizationPlatformPublicKeyCredentialRegistration class]]) {
            ASAuthorizationPlatformPublicKeyCredentialRegistration *registration = credential;
            if (!registration.prf.isSupported) {
                [self completeWithCredentialID:nil output:nil error:@"This Passkey provider did not enable PRF."];
                return;
            }
            [self completeWithCredentialID:registration.credentialID output:registration.prf.first error:nil];
            return;
        }
        if ([credential isKindOfClass:[ASAuthorizationPlatformPublicKeyCredentialAssertion class]]) {
            ASAuthorizationPlatformPublicKeyCredentialAssertion *assertion = credential;
            if (assertion.prf.first.length != 32) {
                [self completeWithCredentialID:nil output:nil error:@"The Passkey did not provide an encryption key."];
                return;
            }
            [self completeWithCredentialID:assertion.credentialID output:assertion.prf.first error:nil];
            return;
        }
    }
    [self completeWithCredentialID:nil output:nil error:@"Unexpected Passkey response."];
}

- (void)authorizationController:(ASAuthorizationController *)controller didCompleteWithError:(NSError *)error {
    [self completeWithCredentialID:nil output:nil error:error.localizedDescription];
}
@end

// Always finishes through the callback, even when no OS request can start.
void docs_card_passkey(
    const char *rp_id, const uint8_t *challenge_bytes, const uint8_t *salt_bytes,
    const uint8_t *user_bytes, const uint8_t *credential_bytes, size_t credential_size,
    void *context, DocsPasskeyResult callback
) {
    if (!NSThread.isMainThread || pending) {
        callback(context, NULL, 0, NULL, 0, "Another Passkey request is active.");
        return;
    }
    if (@available(macOS 15.0, *)) {
        NSString *domain = [@"webcredentials:" stringByAppendingString:@(rp_id)];
        SecTaskRef task = SecTaskCreateFromSelf(NULL);
        NSArray *domains = task ? CFBridgingRelease(SecTaskCopyValueForEntitlement(
            task, CFSTR("com.apple.developer.associated-domains"), NULL)) : nil;
        if (task) CFRelease(task);
        if (![domains isKindOfClass:[NSArray class]] || ![domains containsObject:domain]) {
            callback(context, NULL, 0, NULL, 0, "This Docs build is missing the Apple Associated Domains entitlement for Passkey.");
            return;
        }
        NSWindow *window = NSApp.keyWindow ?: NSApp.mainWindow;
        if (!window) {
            callback(context, NULL, 0, NULL, 0, "No window is available for Passkey verification.");
            return;
        }
        ASAuthorizationPlatformPublicKeyCredentialProvider *provider =
            [[ASAuthorizationPlatformPublicKeyCredentialProvider alloc] initWithRelyingPartyIdentifier:@(rp_id)];
        NSData *challenge = [NSData dataWithBytes:challenge_bytes length:32];
        NSData *salt = [NSData dataWithBytes:salt_bytes length:32];
        ASAuthorizationPublicKeyCredentialPRFAssertionInputValues *values =
            [[ASAuthorizationPublicKeyCredentialPRFAssertionInputValues alloc] initWithSaltInput1:salt saltInput2:nil];
        ASAuthorizationRequest *request;
        if (credential_size == 0) {
            NSData *user = [NSData dataWithBytes:user_bytes length:32];
            ASAuthorizationPlatformPublicKeyCredentialRegistrationRequest *registration =
                [provider createCredentialRegistrationRequestWithChallenge:challenge name:@"Sorane Docs card evidence" userID:user];
            registration.userVerificationPreference = ASAuthorizationPublicKeyCredentialUserVerificationPreferenceRequired;
            registration.prf = [[ASAuthorizationPublicKeyCredentialPRFRegistrationInput alloc] initWithInputValues:values];
            request = registration;
        } else {
            NSData *credential = [NSData dataWithBytes:credential_bytes length:credential_size];
            ASAuthorizationPlatformPublicKeyCredentialAssertionRequest *assertion =
                [provider createCredentialAssertionRequestWithChallenge:challenge];
            assertion.userVerificationPreference = ASAuthorizationPublicKeyCredentialUserVerificationPreferenceRequired;
            assertion.allowedCredentials = @[[[ASAuthorizationPlatformPublicKeyCredentialDescriptor alloc] initWithCredentialID:credential]];
            assertion.prf = [[ASAuthorizationPublicKeyCredentialPRFAssertionInput alloc]
                initWithInputValues:nil perCredentialInputValues:@{credential: values}];
            request = assertion;
        }

        DocsCardPasskeyOperation *operation = [DocsCardPasskeyOperation new];
        operation.window = window;
        operation.context = context;
        operation.callback = callback;
        operation.controller = [[ASAuthorizationController alloc] initWithAuthorizationRequests:@[request]];
        operation.controller.delegate = operation;
        operation.controller.presentationContextProvider = operation;
        pending = operation;
        [operation.controller performRequests];
        return;
    }
    callback(context, NULL, 0, NULL, 0, "Passkey PRF requires macOS 15 or later.");
}

typedef void (*DocsFolderResult)(void *, const char *, void *, const char *);

// Choose a directory so the user's selection grants the temporary file and
// its final name access in the sandbox. The initial location is only a hint.
void docs_card_choose_folder(
    const char *initial, const char *prompt, void *context, DocsFolderResult callback
) {
    if (!NSThread.isMainThread) {
        callback(context, NULL, NULL, "The folder picker requires the main thread.");
        return;
    }
    NSOpenPanel *panel = [NSOpenPanel openPanel];
    if (!panel) {
        callback(context, NULL, NULL, "Could not open the folder picker.");
        return;
    }
    panel.canChooseFiles = NO;
    panel.canChooseDirectories = YES;
    panel.allowsMultipleSelection = NO;
    panel.canCreateDirectories = YES;
    panel.resolvesAliases = NO;
    panel.prompt = @(prompt);
    if (initial) {
        panel.directoryURL = [NSURL fileURLWithFileSystemRepresentation:initial
                                                           isDirectory:YES
                                                         relativeToURL:nil];
    }
    void (^complete)(NSModalResponse) = ^(NSModalResponse response) {
        if (response != NSModalResponseOK) {
            callback(context, NULL, NULL, NULL);
            return;
        }
        NSURL *url = panel.URL;
        const char *path = url.isFileURL ? url.fileSystemRepresentation : NULL;
        if (path) {
            callback(context, path, (__bridge_retained void *)url, NULL);
        } else {
            [url stopAccessingSecurityScopedResource];
            callback(context, NULL, NULL, "The folder picker returned no local folder.");
        }
    };
    NSWindow *window = NSApp.keyWindow ?: NSApp.mainWindow;
    if (window) {
        [panel beginSheetModalForWindow:window completionHandler:complete];
    } else {
        [panel beginWithCompletionHandler:complete];
    }
}

void docs_card_release_folder(void *grant) {
    NSURL *url = CFBridgingRelease(grant);
    [url stopAccessingSecurityScopedResource];
}

// ---------------------------------------------------------------------------
// macOS Secure Enclave EC P-256 Device Key & Keychain Storage Key Bridge
// ---------------------------------------------------------------------------

static NSData *DocsMacHwKeyTag(const char *alias) {
    NSString *full = [@"dev.sorane.docs.hw-ec." stringByAppendingString:[NSString stringWithUTF8String:alias]];
    return [full dataUsingEncoding:NSUTF8StringEncoding];
}

static SecKeyRef DocsMacCopyExistingHwEcKey(NSData *tag, BOOL dataProtection) {
    NSMutableDictionary *query = [@{
        (__bridge id)kSecClass: (__bridge id)kSecClassKey,
        (__bridge id)kSecAttrApplicationTag: tag,
        (__bridge id)kSecAttrKeyType: (__bridge id)kSecAttrKeyTypeECSECPrimeRandom,
        (__bridge id)kSecAttrKeyClass: (__bridge id)kSecAttrKeyClassPrivate,
        (__bridge id)kSecReturnRef: @YES,
    } mutableCopy];
    if (dataProtection) {
        if (@available(macOS 10.15, *)) {
            query[(__bridge id)kSecUseDataProtectionKeychain] = @YES;
        }
    }
    CFTypeRef existing = NULL;
    if (SecItemCopyMatching((__bridge CFDictionaryRef)query, &existing) == errSecSuccess && existing != NULL) {
        return (SecKeyRef)existing;
    }
    return NULL;
}

static SecKeyRef DocsMacCopyOrCreateHwEcKey(const char *alias) {
    if (!alias || alias[0] == '\0') return NULL;
    NSData *tag = DocsMacHwKeyTag(alias);
    SecKeyRef existing = DocsMacCopyExistingHwEcKey(tag, YES);
    if (existing) return existing;
    existing = DocsMacCopyExistingHwEcKey(tag, NO);
    if (existing) return existing;

    CFErrorRef err = NULL;
    if (@available(macOS 10.15, *)) {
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
                (__bridge id)kSecUseDataProtectionKeychain: @YES,
                (__bridge id)kSecPrivateKeyAttrs: @{
                    (__bridge id)kSecAttrIsPermanent: @YES,
                    (__bridge id)kSecAttrApplicationTag: tag,
                    (__bridge id)kSecAttrAccessControl: (__bridge id)access,
                },
            };
            SecKeyRef seKey = SecKeyCreateRandomKey((__bridge CFDictionaryRef)seAttrs, &err);
            CFRelease(access);
            if (seKey) return seKey;
            if (err) {
                CFRelease(err);
                err = NULL;
            }
        }

        // Fallback 1: Data Protection Keychain EC P-256 key (e.g. non-T2 Mac or VM).
        NSDictionary *dpAttrs = @{
            (__bridge id)kSecAttrKeyType: (__bridge id)kSecAttrKeyTypeECSECPrimeRandom,
            (__bridge id)kSecAttrKeySizeInBits: @256,
            (__bridge id)kSecUseDataProtectionKeychain: @YES,
            (__bridge id)kSecPrivateKeyAttrs: @{
                (__bridge id)kSecAttrIsPermanent: @YES,
                (__bridge id)kSecAttrApplicationTag: tag,
                (__bridge id)kSecAttrAccessible: (__bridge id)kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
            },
        };
        SecKeyRef dpKey = SecKeyCreateRandomKey((__bridge CFDictionaryRef)dpAttrs, &err);
        if (dpKey) return dpKey;
        if (err) {
            CFRelease(err);
            err = NULL;
        }
    }

    // Fallback 2: File-based login Keychain EC P-256 key (e.g. ad-hoc signed local build without keychain-access-groups).
    NSDictionary *kcAttrs = @{
        (__bridge id)kSecAttrKeyType: (__bridge id)kSecAttrKeyTypeECSECPrimeRandom,
        (__bridge id)kSecAttrKeySizeInBits: @256,
        (__bridge id)kSecPrivateKeyAttrs: @{
            (__bridge id)kSecAttrIsPermanent: @YES,
            (__bridge id)kSecAttrApplicationTag: tag,
        },
    };
    SecKeyRef kcKey = SecKeyCreateRandomKey((__bridge CFDictionaryRef)kcAttrs, &err);
    if (err) CFRelease(err);
    return kcKey;
}

int32_t docs_mac_hw_ec_public_key(const char *alias, uint8_t *out_buf, uint32_t out_cap) {
    if (!alias || !out_buf || out_cap < 65) return -1;
    SecKeyRef privKey = DocsMacCopyOrCreateHwEcKey(alias);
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

int32_t docs_mac_hw_ec_sign(
    const char *alias,
    const uint8_t *data,
    uint32_t data_len,
    uint8_t *out_buf,
    uint32_t out_cap
) {
    if (!alias || !data || !out_buf || out_cap < 72) return -1;
    SecKeyRef privKey = DocsMacCopyOrCreateHwEcKey(alias);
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

bool docs_mac_hw_storage_key(const char *alias, uint8_t *out_key_32) {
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

