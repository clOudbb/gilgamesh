// Headless smoke test for the bundled Sparkle configuration and native choices.
#import "../src/update/sparkle.m"
#include <assert.h>

static int idle;
static int notices;
static int claim(void) { return idle; }
static void releaseSlot(void) { idle = 1; }

@interface TestDriver : GilgameshDriver
@end
@implementation TestDriver
- (void)showBusyNotice { notices++; }
@end

int main(void) {
    @autoreleasepool {
        assert(gilgamesh_updater_start(claim, releaseSlot));
        assert(updater.canCheckForUpdates);
        assert(!updater.automaticallyDownloadsUpdates);
        assert(!updater.automaticallyChecksForUpdates);
        TestDriver *test = [[TestDriver alloc] initWithHostBundle:NSBundle.mainBundle delegate:nil];
        test.beginInstall = claim;
        test.cancelInstall = releaseSlot;
        assert([test validateChoice:SPUUserUpdateChoiceInstall ready:NO] == SPUUserUpdateChoiceDismiss);
        assert([test validateChoice:SPUUserUpdateChoiceInstall ready:YES] == SPUUserUpdateChoiceSkip);
        assert([test validateChoice:SPUUserUpdateChoiceDismiss ready:YES] == SPUUserUpdateChoiceSkip);
        assert([test validateChoice:SPUUserUpdateChoiceDismiss ready:NO] == SPUUserUpdateChoiceDismiss);
        assert(![test updaterShouldRelaunchApplication:updater]);
        assert(notices == 2);
        idle = 1;
        assert([test validateChoice:SPUUserUpdateChoiceInstall ready:NO] == SPUUserUpdateChoiceInstall);
        idle = 0;
        assert([test updaterShouldRelaunchApplication:updater]);
        [test updater:updater didFinishUpdateCycleForUpdateCheck:SPUUpdateCheckUpdates error:nil];
        assert(idle && ![test updaterShouldRelaunchApplication:updater]);
    }
    return 0;
}
