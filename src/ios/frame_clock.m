#import "bridge.h"
#import <objc/runtime.h>

// The GPUI window supplies the render callback. The reader chrome only signals
// the beginning and end of a scroll; the clock owns the ProMotion display link.
@interface OrgScrollFrameClock : NSObject
@property(nonatomic, copy) void (^frame)(void);
@property(nonatomic, strong) CADisplayLink *link;
- (void)tick:(CADisplayLink *)link;
@end

@implementation OrgScrollFrameClock
- (void)tick:(CADisplayLink *__unused)link {
    self.frame();
}
@end

static char OrgScrollFrameClockKey;

static OrgScrollFrameClock *clockForCanvas(UIView *canvas) {
    return objc_getAssociatedObject(canvas, &OrgScrollFrameClockKey);
}

void OrgSetScrollFrame(void *view, void (^frame)(void)) {
    UIView *canvas = (__bridge UIView *)view;
    OrgScrollFrameClock *clock = clockForCanvas(canvas);
    if (!clock) {
        clock = [OrgScrollFrameClock new];
        objc_setAssociatedObject(canvas, &OrgScrollFrameClockKey, clock, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
    }
    clock.frame = frame;
}

bool OrgScrollFramesActive(void *view) {
    return clockForCanvas((__bridge UIView *)view).link != nil;
}

void OrgBeginScrollFrames(UIView *canvas) {
    OrgScrollFrameClock *clock = clockForCanvas(canvas);
    UIScreen *screen = canvas.window.windowScene.screen;
    float peak = screen.maximumFramesPerSecond;
    if (!clock || clock.link || peak <= 60)
        return;
    clock.link = [screen displayLinkWithTarget:clock selector:@selector(tick:)];
    clock.link.preferredFrameRateRange = CAFrameRateRangeMake(peak, peak, peak);
    [clock.link addToRunLoop:NSRunLoop.mainRunLoop forMode:NSRunLoopCommonModes];
}

void OrgEndScrollFrames(UIView *canvas) {
    OrgScrollFrameClock *clock = clockForCanvas(canvas);
    [clock.link invalidate];
    clock.link = nil;
}
