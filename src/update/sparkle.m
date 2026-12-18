#import <AppKit/AppKit.h>
#import <Sparkle/Sparkle.h>

// Keep Sparkle's native UI, but claim the idle slot before it can stage an
// install-on-quit. A veto at relaunch alone is too late for that guarantee.
@interface GilgameshDriver : SPUStandardUserDriver <SPUUpdaterDelegate>
@property(nonatomic) int (*beginInstall)(void);
@property(nonatomic) void (*cancelInstall)(void);
@property(nonatomic) BOOL reserved;
@property(nonatomic) BOOL relaunching;
@end

@implementation GilgameshDriver
- (BOOL)reserve {
    if (self.reserved || self.beginInstall()) {
        self.reserved = YES;
        return YES;
    }
    [self showBusyNotice];
    return NO;
}

- (void)showBusyNotice {
    NSAlert *alert = [[NSAlert alloc] init];
    alert.messageText = @"暂时无法安装更新";
    alert.informativeText = @"当前有下载任务正在运行，请等待任务完成后再安装更新。";
    [alert addButtonWithTitle:@"知道了"];
    [alert runModal];
}

- (SPUUserUpdateChoice)validateChoice:(SPUUserUpdateChoice)choice ready:(BOOL)ready {
    if (choice == SPUUserUpdateChoiceInstall && [self reserve]) {
        return choice;
    }
    // Once staged, Dismiss would still install on quit. Use Skip to cancel.
    // A resumed, already-installing version can still be checked manually.
    if (ready || choice == SPUUserUpdateChoiceSkip) {
        return SPUUserUpdateChoiceSkip;
    }
    return SPUUserUpdateChoiceDismiss;
}

- (void)showUpdateFoundWithAppcastItem:(SUAppcastItem *)item
                                 state:(SPUUserUpdateState *)state
                                 reply:(void (^)(SPUUserUpdateChoice))reply {
    BOOL staged = state.stage == SPUUserUpdateStageInstalling;
    [super showUpdateFoundWithAppcastItem:item state:state reply:^(SPUUserUpdateChoice choice) {
        reply([self validateChoice:choice ready:staged]);
    }];
}

- (void)showReadyToInstallAndRelaunch:(void (^)(SPUUserUpdateChoice))reply {
    [super showReadyToInstallAndRelaunch:^(SPUUserUpdateChoice choice) {
        reply([self validateChoice:choice ready:YES]);
    }];
}

- (BOOL)updaterShouldRelaunchApplication:(SPUUpdater *)updater {
    return self.reserved;
}

- (void)updaterWillRelaunchApplication:(SPUUpdater *)updater {
    self.relaunching = YES;
}

- (void)updater:(SPUUpdater *)updater didFinishUpdateCycleForUpdateCheck:(SPUUpdateCheck)check
          error:(NSError *)error {
    if (self.reserved && (!self.relaunching || error)) {
        self.reserved = NO;
        self.relaunching = NO;
        self.cancelInstall();
    }
}
@end

static GilgameshDriver *driver;
static SPUUpdater *updater;

int gilgamesh_updater_start(int (*install)(void), void (*cancel)(void)) {
    NSBundle *bundle = NSBundle.mainBundle;
    if (![NSThread isMainThread] || ![bundle objectForInfoDictionaryKey:@"SUPublicEDKey"]) {
        return 0;
    }
    driver = [[GilgameshDriver alloc] initWithHostBundle:bundle delegate:nil];
    driver.beginInstall = install;
    driver.cancelInstall = cancel;
    updater = [[SPUUpdater alloc] initWithHostBundle:bundle applicationBundle:bundle
                                         userDriver:driver delegate:driver];
    return [updater startUpdater:NULL];
}

int gilgamesh_updater_check(int manual) {
    if (![NSThread isMainThread] || !updater.canCheckForUpdates) {
        return 0;
    }
    if (manual) {
        [updater checkForUpdates];
    } else if (!updater.sessionInProgress) {
        [updater checkForUpdatesInBackground];
    } else {
        return 0;
    }
    return 1;
}
