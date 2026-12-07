#import <AppKit/AppKit.h>
#import <WebKit/WebKit.h>
#include <stdbool.h>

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
