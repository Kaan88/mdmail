#import <AppKit/AppKit.h>
#import <CFNetwork/CFNetwork.h>
#import <CoreServices/CoreServices.h>
#import <UserNotifications/UserNotifications.h>
#import <objc/runtime.h>
#include <math.h>
#include <stdbool.h>
#include <stdlib.h>
#include <string.h>

extern bool mdmail_receive_link(const char *value);
extern bool mdmail_reopen_window(void);
extern void mdmail_receive_notification(const char *action, const char *context, const char *profile, const char *reminder);
extern void mdmail_macos_notification_log(const char *message);

static NSString *const BundleID = @"com.kaan88.mdmail";
static NSString *const CalendarType = @"com.apple.ical.ics";

static bool packaged(void) {
    return [NSBundle.mainBundle.bundleIdentifier isEqualToString:BundleID];
}

static void notificationLog(NSString *message) {
    mdmail_macos_notification_log(message.UTF8String);
}

static void notificationError(NSString *operation, NSError *error) {
    notificationLog([NSString stringWithFormat:@"%@ failed (%@ %ld)", operation, error.domain, (long)error.code]);
}

static void authorize(UNUserNotificationCenter *center, BOOL diagnostics, void (^ready)(void)) {
    [center getNotificationSettingsWithCompletionHandler:^(UNNotificationSettings *settings) {
        if (diagnostics) {
            notificationLog([NSString stringWithFormat:@"authorization=%ld alert=%ld notificationCenter=%ld sound=%ld",
                (long)settings.authorizationStatus, (long)settings.alertSetting,
                (long)settings.notificationCenterSetting, (long)settings.soundSetting]);
        }
        switch (settings.authorizationStatus) {
            case UNAuthorizationStatusNotDetermined:
                notificationLog(@"requesting alert and sound authorization");
                [center requestAuthorizationWithOptions:(UNAuthorizationOptionAlert | UNAuthorizationOptionSound)
                    completionHandler:^(BOOL granted, NSError *error) {
                        if (error) notificationError(@"authorization request", error);
                        else notificationLog(granted ? @"authorization granted" : @"authorization declined");
                        if (granted && ready) ready();
                    }];
                break;
            case UNAuthorizationStatusDenied:
                notificationLog(@"authorization denied in System Settings > Notifications");
                break;
            default:
                if (ready) ready();
                break;
        }
    }];
}

static void deliver(UNUserNotificationCenter *center, UNNotificationRequest *request) {
    [center addNotificationRequest:request withCompletionHandler:^(NSError *error) {
        if (error) notificationError(@"notification submission", error);
    }];
}

static void openURLs(__unused id delegate, __unused SEL selector,
                     __unused NSApplication *app, NSArray<NSURL *> *urls) {
    for (NSURL *url in urls) {
        mdmail_receive_link(url.absoluteString.UTF8String);
    }
}

static void openFiles(__unused id delegate, __unused SEL selector,
                      NSApplication *app, NSArray<NSString *> *paths) {
    BOOL accepted = NO;
    for (NSString *path in paths) {
        if (mdmail_receive_link([NSURL fileURLWithPath:path].absoluteString.UTF8String)) {
            accepted = YES;
        }
    }
    [app replyToOpenOrPrint:accepted ? NSApplicationDelegateReplySuccess : NSApplicationDelegateReplyFailure];
}

static BOOL reopen(__unused id delegate, __unused SEL selector,
                   __unused NSApplication *app, BOOL visible) {
    if (visible) return YES;
    return mdmail_reopen_window() ? NO : YES;
}

@interface MDMailApplication : NSApplication
@end

@implementation MDMailApplication
- (void)setDelegate:(id<NSApplicationDelegate>)delegate {
    // winit supplies its own delegate. Install these optional methods before
    // AppKit inspects its capabilities, without replacing any methods it owns.
    if (delegate) {
        Class type = object_getClass(delegate);
        class_addMethod(type, @selector(application:openURLs:), (IMP)openURLs, "v@:@@");
        class_addMethod(type, @selector(application:openFiles:), (IMP)openFiles, "v@:@@");
        class_addMethod(type, @selector(applicationShouldHandleReopen:hasVisibleWindows:), (IMP)reopen,
                        @encode(BOOL)[0] == 'B' ? "B@:@B" : "c@:@c");
    }
    [super setDelegate:delegate];
}
@end

@interface MDMailNotifications : NSObject <UNUserNotificationCenterDelegate>
@end

@implementation MDMailNotifications
- (void)userNotificationCenter:(UNUserNotificationCenter *)center
 willPresentNotification:(UNNotification *)notification
 withCompletionHandler:(void (^)(UNNotificationPresentationOptions))done {
    static dispatch_once_t presented;
    dispatch_once(&presented, ^{ notificationLog(@"received foreground presentation callback"); });
    UNNotificationPresentationOptions options = UNNotificationPresentationOptionBanner | UNNotificationPresentationOptionList;
    if (notification.request.content.sound) options |= UNNotificationPresentationOptionSound;
    done(options);
}

- (void)userNotificationCenter:(UNUserNotificationCenter *)center
 didReceiveNotificationResponse:(UNNotificationResponse *)response
 withCompletionHandler:(void (^)(void))done {
    NSString *action = response.actionIdentifier;
    if (![action isEqualToString:UNNotificationDismissActionIdentifier]) {
        if ([action isEqualToString:UNNotificationDefaultActionIdentifier]) action = @"open";
        NSDictionary *info = response.notification.request.content.userInfo;
        NSString *context = info[@"context"];
        NSString *profile = info[@"profile"];
        NSString *reminder = info[@"reminder"];
        mdmail_receive_notification(action.UTF8String, context.UTF8String, profile.UTF8String, reminder.UTF8String);
    }
    done();
}
@end

void mdmail_macos_initialize(bool notifications) {
    @autoreleasepool {
        [MDMailApplication sharedApplication];
        if (notifications && !packaged()) notificationLog(@"unavailable outside the packaged app (expected bundle ID com.kaan88.mdmail)");
        if (notifications && packaged()) {
            static MDMailNotifications *delegate;
            delegate = [MDMailNotifications new];
            UNUserNotificationCenter *center = UNUserNotificationCenter.currentNotificationCenter;
            center.delegate = delegate;
            [NSNotificationCenter.defaultCenter addObserverForName:NSApplicationDidFinishLaunchingNotification
                object:NSApp queue:nil usingBlock:^(__unused NSNotification *notice) {
                    authorize(center, YES, nil);
                }];
        }
    }
}

void mdmail_macos_notify(const char *json) {
    @autoreleasepool {
        if (!packaged()) return;
        NSData *bytes = [NSData dataWithBytes:json length:strlen(json)];
        NSDictionary *note = [NSJSONSerialization JSONObjectWithData:bytes options:0 error:NULL];
        if (!note) {
            notificationLog(@"could not decode notification request");
            return;
        }
        dispatch_async(dispatch_get_main_queue(), ^{
            UNUserNotificationCenter *center = UNUserNotificationCenter.currentNotificationCenter;
            UNMutableNotificationContent *content = [UNMutableNotificationContent new];
            content.title = note[@"title"];
            content.body = note[@"body"];
            content.threadIdentifier = note[@"group"];
            content.userInfo = @{@"context": note[@"context"], @"profile": note[@"profile"], @"reminder": note[@"reminder"]};
            if ([note[@"sound"] boolValue]) content.sound = UNNotificationSound.defaultSound;

            NSMutableArray<UNNotificationAction *> *actions = [NSMutableArray array];
            NSMutableArray<NSString *> *actionIDs = [NSMutableArray array];
            for (NSArray<NSString *> *pair in note[@"actions"]) {
                NSString *identifier = pair[0];
                UNNotificationActionOptions options = UNNotificationActionOptionForeground;
                if ([identifier isEqualToString:@"delete"]) options |= UNNotificationActionOptionDestructive;
                [actions addObject:[UNNotificationAction actionWithIdentifier:identifier title:pair[1] options:options]];
                [actionIDs addObject:identifier];
            }
            UNNotificationCategory *category = nil;
            if (actions.count) {
                content.categoryIdentifier = [actionIDs componentsJoinedByString:@"."];
                category = [UNNotificationCategory categoryWithIdentifier:content.categoryIdentifier
                    actions:actions intentIdentifiers:@[] options:0];
            }
            NSString *identifier = [@[note[@"profile"], note[@"group"], note[@"id"]] componentsJoinedByString:@"|"];
            UNNotificationRequest *request = [UNNotificationRequest requestWithIdentifier:identifier content:content trigger:nil];
            authorize(center, NO, ^{
                    if (!category) {
                        deliver(center, request);
                        return;
                    }
                    [center getNotificationCategoriesWithCompletionHandler:^(NSSet<UNNotificationCategory *> *registered) {
                        dispatch_async(dispatch_get_main_queue(), ^{
                            static NSMutableDictionary<NSString *, UNNotificationCategory *> *categories;
                            if (!categories) categories = [NSMutableDictionary dictionary];
                            for (UNNotificationCategory *old in registered) {
                                if (!categories[old.identifier]) categories[old.identifier] = old;
                            }
                            categories[category.identifier] = category;
                            [center setNotificationCategories:[NSSet setWithArray:categories.allValues]];
                            deliver(center, request);
                        });
                    }];
                });
        });
    }
}

double mdmail_macos_title_inset(const void *nativeView) {
    @autoreleasepool {
        NSView *view = (__bridge NSView *)nativeView;
        NSWindow *window = view.window;
        if (window.styleMask & NSWindowStyleMaskFullScreen) return 0;
        CGFloat right = 0;
        for (NSNumber *kind in @[@(NSWindowCloseButton), @(NSWindowMiniaturizeButton), @(NSWindowZoomButton)]) {
            NSButton *button = [window standardWindowButton:kind.unsignedIntegerValue];
            if (!button || [button isHiddenOrHasHiddenAncestor]) continue;
            NSRect bounds = [view convertRect:[button convertRect:button.bounds toView:nil] fromView:nil];
            right = MAX(right, NSMaxX(bounds) - NSMinX(view.bounds));
        }
        return right > 0 ? ceil(right) + 8 : 0;
    }
}

void mdmail_macos_badge(int64_t unread) {
    @autoreleasepool {
        NSApp.dockTile.badgeLabel = unread > 0 ? @(unread).stringValue : nil;
    }
}

static bool sameBundle(CFStringRef identifier) {
    if (!identifier) return false;
    BOOL same = [(__bridge NSString *)identifier isEqualToString:BundleID];
    CFRelease(identifier);
    return same;
}

bool mdmail_macos_default_handler(bool calendar) {
    @autoreleasepool {
        if (!calendar) return sameBundle(LSCopyDefaultHandlerForURLScheme(CFSTR("mailto")));
        return sameBundle(LSCopyDefaultHandlerForURLScheme(CFSTR("webcal")))
            && sameBundle(LSCopyDefaultHandlerForURLScheme(CFSTR("webcals")))
            && sameBundle(LSCopyDefaultRoleHandlerForContentType((__bridge CFStringRef)CalendarType, kLSRolesViewer));
    }
}

bool mdmail_macos_is_bundled(void) {
    @autoreleasepool { return packaged(); }
}

int32_t mdmail_macos_set_default(bool calendar) {
    @autoreleasepool {
        if (!packaged()) return kLSApplicationNotFoundErr;
        OSStatus status = LSRegisterURL((__bridge CFURLRef)NSBundle.mainBundle.bundleURL, false);
        if (status) return status;
        CFStringRef app = (__bridge CFStringRef)BundleID;
        if (!calendar) return LSSetDefaultHandlerForURLScheme(CFSTR("mailto"), app);
        status = LSSetDefaultHandlerForURLScheme(CFSTR("webcal"), app);
        if (status) return status;
        status = LSSetDefaultHandlerForURLScheme(CFSTR("webcals"), app);
        if (status) return status;
        return LSSetDefaultRoleHandlerForContentType((__bridge CFStringRef)CalendarType, kLSRolesViewer, app);
    }
}

bool mdmail_macos_write_agent(const char *path, const char *exe, const char *profile) {
    @autoreleasepool {
        NSString *program = [NSString stringWithUTF8String:exe];
        NSString *destination = [NSString stringWithUTF8String:path];
        NSString *profileName = [NSString stringWithUTF8String:profile];
        if (!program.length || !destination.length || !profileName.length) return false;
        NSDictionary *agent = @{
            @"Label": BundleID,
            @"ProgramArguments": @[program, @"--autostart"],
            @"RunAtLoad": @YES,
            @"LimitLoadToSessionType": @"Aqua",
            @"EnvironmentVariables": @{@"MDMAIL_PROFILE": profileName}
        };
        NSData *plist = [NSPropertyListSerialization dataWithPropertyList:agent
            format:NSPropertyListXMLFormat_v1_0 options:0 error:NULL];
        return [plist writeToFile:destination atomically:YES];
    }
}

struct PACResult { CFArrayRef proxies; };

static void pacFinished(void *data, CFArrayRef proxies, __unused CFErrorRef error) {
    struct PACResult *result = data;
    result->proxies = proxies ? CFRetain(proxies) : NULL;
    CFRunLoopStop(CFRunLoopGetCurrent());
}

static NSArray *proxiesForPAC(NSDictionary *proxy, NSURL *target) {
    NSString *script = proxy[(__bridge NSString *)kCFProxyAutoConfigurationJavaScriptKey];
    NSURL *url = proxy[(__bridge NSString *)kCFProxyAutoConfigurationURLKey];
    struct PACResult result = {NULL};
    CFStreamClientContext context = {0, &result, NULL, NULL, NULL};
    CFRunLoopSourceRef source = script
        ? CFNetworkExecuteProxyAutoConfigurationScript((__bridge CFStringRef)script, (__bridge CFURLRef)target, pacFinished, &context)
        : url ? CFNetworkExecuteProxyAutoConfigurationURL((__bridge CFURLRef)url, (__bridge CFURLRef)target, pacFinished, &context) : NULL;
    if (!source) return nil;
    CFStringRef mode = CFSTR("mdmail.proxy");
    CFRunLoopAddSource(CFRunLoopGetCurrent(), source, mode);
    CFRunLoopRunInMode(mode, 4.0, false);
    CFRunLoopSourceInvalidate(source);
    CFRelease(source);
    return CFBridgingRelease(result.proxies);
}

char *mdmail_macos_proxy(const char *value) {
    @autoreleasepool {
        NSURL *target = [NSURL URLWithString:[NSString stringWithUTF8String:value]];
        if (!target) return NULL;
        NSDictionary *settings = CFBridgingRelease(CFNetworkCopySystemProxySettings());
        if (!settings) return NULL;
        NSArray *proxies = CFBridgingRelease(CFNetworkCopyProxiesForURL((__bridge CFURLRef)target, (__bridge CFDictionaryRef)settings));
        NSString *const typeKey = (__bridge NSString *)kCFProxyTypeKey;
        NSMutableArray *ordered = [proxies mutableCopy];
        bool resolvedPAC = false;
        while (ordered.count) {
            NSDictionary *proxy = ordered.firstObject;
            [ordered removeObjectAtIndex:0];
            NSString *type = proxy[typeKey];
            if ([type isEqualToString:(__bridge NSString *)kCFProxyTypeNone]) return NULL;
            if (!resolvedPAC && ([type isEqualToString:(__bridge NSString *)kCFProxyTypeAutoConfigurationURL]
                                || [type isEqualToString:(__bridge NSString *)kCFProxyTypeAutoConfigurationJavaScript])) {
                resolvedPAC = true;
                NSArray *choices = proxiesForPAC(proxy, target);
                if (choices.count) [ordered insertObjects:choices atIndexes:[NSIndexSet indexSetWithIndexesInRange:NSMakeRange(0, choices.count)]];
                continue;
            }
            if (![type isEqualToString:(__bridge NSString *)kCFProxyTypeHTTP]
                && ![type isEqualToString:(__bridge NSString *)kCFProxyTypeHTTPS]) continue;
            NSString *host = proxy[(__bridge NSString *)kCFProxyHostNameKey];
            NSNumber *port = proxy[(__bridge NSString *)kCFProxyPortNumberKey];
            if (!host.length || port.integerValue <= 0 || port.integerValue > 65535) continue;
            NSURLComponents *parts = [NSURLComponents new];
            parts.scheme = @"http";
            parts.host = host;
            parts.port = port;
            NSString *answer = parts.URL.absoluteString;
            if (answer) return strdup(answer.UTF8String);
        }
        return NULL;
    }
}
