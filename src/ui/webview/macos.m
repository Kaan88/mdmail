#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>
#import <WebKit/WebKit.h>
#include <math.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

extern bool mdmail_wk_key(const void *context, uint32_t key, uint8_t flags, bool repeat);
extern void mdmail_wk_snapshot_done(void *context, const uint8_t *bytes, size_t length);

static uint32_t accelerator(NSEvent *event) {
    NSString *characters = event.charactersIgnoringModifiers;
    if (characters.length != 1) return 0;
    unichar key = [characters characterAtIndex:0];
    if (key >= NSF1FunctionKey && key <= NSF12FunctionKey) return 0x70 + key - NSF1FunctionKey;
    if (key >= 'a' && key <= 'z') return key - 'a' + 'A';
    if ((key >= 'A' && key <= 'Z') || (key >= '0' && key <= '9')) return key;
    switch (key) {
        case 0x1b: return 0x1b;
        case NSDeleteFunctionKey: return 0x2e;
        case NSLeftArrowFunctionKey: return 0x25;
        case NSRightArrowFunctionKey: return 0x27;
        case '[': return 0xdb;
        case ']': return 0xdd;
        default: return 0;
    }
}

void *mdmail_wk_monitor(const void *rawView, const void *context, bool file) {
    __weak NSView *child = (__bridge NSView *)rawView;
    NSEventMask mask = NSEventMaskKeyDown;
    if (file) mask |= NSEventMaskRightMouseDown | NSEventMaskLeftMouseDown;
    id monitor = [NSEvent addLocalMonitorForEventsMatchingMask:mask handler:^NSEvent *(NSEvent *event) {
        NSView *view = child;
        NSWindow *window = view.window;
        if (!window || event.window != window || view.hidden || !window.isKeyWindow) return event;

        if (event.type != NSEventTypeKeyDown) {
            // File previews use the app's own Download action. Keep PDFKit's
            // right-click menu, including Control-click, out of the preview.
            if (event.type == NSEventTypeLeftMouseDown && !(event.modifierFlags & NSEventModifierFlagControl)) return event;
            NSPoint point = [view convertPoint:event.locationInWindow fromView:nil];
            return NSPointInRect(point, view.visibleRect) ? nil : event;
        }

        NSResponder *responder = window.firstResponder;
        if (![responder isKindOfClass:NSView.class] || ![(NSView *)responder isDescendantOf:view]) return event;
        NSEventModifierFlags mods = event.modifierFlags;
        uint32_t key = accelerator(event);
        if ((mods & NSEventModifierFlagCommand) && (key == 'Q' || key == 'W')) return event;
        uint8_t flags = ((mods & (NSEventModifierFlagControl | NSEventModifierFlagCommand)) ? 1 : 0)
            | ((mods & NSEventModifierFlagShift) ? 2 : 0) | ((mods & NSEventModifierFlagOption) ? 4 : 0);
        return key && mdmail_wk_key(context, key, flags, event.isARepeat) ? nil : event;
    }];
    return (__bridge_retained void *)monitor;
}

void mdmail_wk_unmonitor(void *token) {
    if (token) [NSEvent removeMonitor:CFBridgingRelease(token)];
}

void mdmail_wk_snapshot(const void *rawView, void *context) {
    WKWebView *view = (__bridge WKWebView *)rawView;
    WKSnapshotConfiguration *config = [WKSnapshotConfiguration new];
    // Cap the allocation on large or very high-DPI windows.
    config.snapshotWidth = @(MIN(view.bounds.size.width, 1800.0));
    [view takeSnapshotWithConfiguration:config completionHandler:^(NSImage *image, __unused NSError *error) {
        NSBitmapImageRep *bitmap = image ? [NSBitmapImageRep imageRepWithData:image.TIFFRepresentation] : nil;
        NSData *png = [bitmap representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
        mdmail_wk_snapshot_done(context, png.bytes, png.length);
    }];
}

static void mdmail_servo_release_pixels(void *info, const void *data, size_t size) {
    (void)info;
    (void)size;
    free((void *)data);
}

// Layer-hosting NSView that presents Servo's premultiplied BGRA frames in Core Animation inside
// mdshared-ui's AppKit composition layer (`LayerTarget::visual`). Pointer and scroll events are
// not overridden so they bubble up the responder chain to winit's view (`Shell::page_pointer`),
// and `acceptsFirstResponder` stays NO so winit keeps keyboard focus (`Shell::servo_keys`).
@interface MdmailServoView : NSView
@property (nonatomic, strong) CALayer *imageLayer;
@property (nonatomic, assign) CGSize imagePoints;
@end

@implementation MdmailServoView
- (instancetype)initWithFrame:(NSRect)frame {
    self = [super initWithFrame:frame];
    if (self) {
        CALayer *root = [CALayer layer];
        root.masksToBounds = YES;
        CALayer *img = [CALayer layer];
        img.anchorPoint = CGPointMake(0.0, 0.0);
        [root addSublayer:img];
        self.imageLayer = img;
        self.layer = root;
        self.wantsLayer = YES;
        self.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
    }
    return self;
}

- (BOOL)mouseDownCanMoveWindow {
    return NO;
}

- (void)updateImageFrame {
    if (!self.imageLayer) return;
    CGFloat w = self.imagePoints.width;
    CGFloat h = self.imagePoints.height;
    CGFloat topY = self.bounds.size.height - h;
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    self.imageLayer.frame = CGRectMake(0.0, topY, w, h);
    [CATransaction commit];
}

- (void)setFrameSize:(NSSize)newSize {
    [super setFrameSize:newSize];
    [self updateImageFrame];
}
@end

void *mdmail_servo_layer_attach(void *rawTarget) {
    if (!rawTarget) return NULL;
    NSView *target = (__bridge NSView *)rawTarget;
    MdmailServoView *view = [[MdmailServoView alloc] initWithFrame:target.bounds];
    [target addSubview:view];
    return (__bridge_retained void *)view;
}

void mdmail_servo_layer_present(
    void *rawView,
    const uint8_t *bgra,
    uint32_t width,
    uint32_t height,
    uint32_t stride,
    double scale
) {
    if (!rawView || !bgra || width == 0 || height == 0) return;
    if ((uint64_t)stride < (uint64_t)width * 4) return;
    if ((size_t)height > SIZE_MAX / (size_t)stride) return;
    size_t len = (size_t)stride * (size_t)height;
    uint8_t *copy = (uint8_t *)malloc(len);
    if (!copy) return;
    memcpy(copy, bgra, len);

    CGDataProviderRef provider = CGDataProviderCreateWithData(NULL, copy, len, mdmail_servo_release_pixels);
    if (!provider) {
        free(copy);
        return;
    }
    CGColorSpaceRef space = CGColorSpaceCreateDeviceRGB();
    if (!space) {
        CGDataProviderRelease(provider);
        return;
    }
    CGBitmapInfo info = (CGBitmapInfo)kCGImageAlphaPremultipliedFirst | (CGBitmapInfo)kCGBitmapByteOrder32Little;
    CGImageRef image = CGImageCreate(
        width,
        height,
        8,
        32,
        stride,
        space,
        info,
        provider,
        NULL,
        false,
        kCGRenderingIntentDefault
    );
    CGColorSpaceRelease(space);
    CGDataProviderRelease(provider);
    if (!image) return;

    MdmailServoView *view = (__bridge MdmailServoView *)rawView;
    double s = (scale > 0.0 && isfinite(scale)) ? scale : 1.0;
    CGFloat wPt = (CGFloat)width / (CGFloat)s;
    CGFloat hPt = (CGFloat)height / (CGFloat)s;
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    view.imagePoints = CGSizeMake(wPt, hPt);
    view.imageLayer.contentsScale = (CGFloat)s;
    view.imageLayer.contents = (__bridge id)image;
    view.imageLayer.frame = CGRectMake(0.0, view.bounds.size.height - hPt, wPt, hPt);
    [CATransaction commit];
    CGImageRelease(image);
}

void mdmail_servo_layer_detach(void *rawView) {
    if (!rawView) return;
    MdmailServoView *view = CFBridgingRelease(rawView);
    [view removeFromSuperview];
}
