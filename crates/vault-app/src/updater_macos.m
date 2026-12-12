#import <Foundation/Foundation.h>
#include <stdbool.h>
#include <stdio.h>

// Load Sparkle from the installed bundle, so cargo run needs neither a framework
// download nor a link-time dependency. These selectors are Sparkle 2's public API.
@protocol PMVSparkleUpdater <NSObject>
- (BOOL)startUpdater:(NSError **)error;
- (void)checkForUpdatesInBackground;
@property(readonly) BOOL canCheckForUpdates;
@property BOOL automaticallyChecksForUpdates;
@property BOOL automaticallyDownloadsUpdates;
@property BOOL sendsSystemProfile;
@end

@protocol PMVSparkleController <NSObject>
- (instancetype)initWithStartingUpdater:(BOOL)start updaterDelegate:(id)delegate userDriverDelegate:(id)driver;
- (void)checkForUpdates:(id)sender;
@property(readonly) id<PMVSparkleUpdater> updater;
@end

@interface PMVUpdateBridge : NSObject
@property(strong) id<PMVSparkleController> controller;
@property BOOL busy;
@property(copy) void (^resumeInstall)(void);
@end

@implementation PMVUpdateBridge
- (BOOL)updater:(id)updater shouldPostponeRelaunchForUpdate:(id)item untilInvokingBlock:(void (^)(void))handler {
    if (!self.busy) return NO;
    self.resumeInstall = handler;
    return YES;
}

// Even a saved user preference must not enable system profiling for this app.
- (NSArray *)allowedSystemProfileKeysForUpdater:(id)updater { return @[]; }
@end

void *pmv_updater_create(char *error, size_t capacity) {
    @autoreleasepool {
        NSBundle *host = NSBundle.mainBundle;
        if (![host.bundlePath.pathExtension isEqualToString:@"app"]) return NULL;
        NSString *path = [host.privateFrameworksPath stringByAppendingPathComponent:@"Sparkle.framework"];
        NSBundle *framework = [NSBundle bundleWithPath:path];
        NSError *failure = nil;
        if (!framework || ![framework loadAndReturnError:&failure]) {
            snprintf(error, capacity, "%s", failure.localizedDescription.UTF8String ?: "Sparkle.framework is missing");
            return NULL;
        }
        Class cls = NSClassFromString(@"SPUStandardUpdaterController");
        if (!cls) {
            snprintf(error, capacity, "Sparkle updater class is missing");
            return NULL;
        }
        PMVUpdateBridge *bridge = [PMVUpdateBridge new];
        bridge.controller = [(id<PMVSparkleController>)[cls alloc] initWithStartingUpdater:NO
                updaterDelegate:bridge userDriverDelegate:nil];
        id<PMVSparkleUpdater> updater = bridge.controller.updater;
        updater.sendsSystemProfile = NO;
        if (!updater || ![updater startUpdater:&failure]) {
            snprintf(error, capacity, "%s", failure.localizedDescription.UTF8String ?: "Could not start Sparkle");
            return NULL;
        }
        return (__bridge_retained void *)bridge;
    }
}

// Called once immediately after starting the updater, before Sparkle's first
// scheduled cycle. Sparkle's timer alone may wait a full interval; this makes
// every launch check once while still honoring the user's automatic-update
// setting (an opted-out install never contacts the feed here).
void pmv_updater_check_at_launch(void *ptr) {
    @autoreleasepool {
        id<PMVSparkleUpdater> updater = ((__bridge PMVUpdateBridge *)ptr).controller.updater;
        if (updater.automaticallyChecksForUpdates) [updater checkForUpdatesInBackground];
    }
}

void pmv_updater_release(void *ptr) { CFRelease(ptr); }
bool pmv_updater_can_check(void *ptr) {
    return ((__bridge PMVUpdateBridge *)ptr).controller.updater.canCheckForUpdates;
}
void pmv_updater_check(void *ptr) {
    [((__bridge PMVUpdateBridge *)ptr).controller checkForUpdates:nil];
}
bool pmv_updater_automatic(void *ptr) {
    id<PMVSparkleUpdater> updater = ((__bridge PMVUpdateBridge *)ptr).controller.updater;
    return updater.automaticallyChecksForUpdates && updater.automaticallyDownloadsUpdates;
}
void pmv_updater_set_automatic(void *ptr, bool enabled) {
    id<PMVSparkleUpdater> updater = ((__bridge PMVUpdateBridge *)ptr).controller.updater;
    // Sparkle ignores automaticallyDownloadsUpdates while automatic checks are off,
    // so enable checks first and disable downloads first.
    if (enabled) {
        updater.automaticallyChecksForUpdates = YES;
        updater.automaticallyDownloadsUpdates = YES;
    } else {
        updater.automaticallyDownloadsUpdates = NO;
        updater.automaticallyChecksForUpdates = NO;
    }
}
void pmv_updater_set_busy(void *ptr, bool busy) {
    PMVUpdateBridge *bridge = (__bridge PMVUpdateBridge *)ptr;
    bridge.busy = busy;
    if (!busy && bridge.resumeInstall) {
        void (^handler)(void) = bridge.resumeInstall;
        bridge.resumeInstall = nil;
        handler();
    }
}
