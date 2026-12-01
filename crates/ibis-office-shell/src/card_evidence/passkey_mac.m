// SPDX-License-Identifier: AGPL-3.0-only
#import <AppKit/AppKit.h>
#import <AuthenticationServices/AuthenticationServices.h>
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
