//! macOS: an accessory NSApplication (menu bar icon, no Dock icon) whose
//! events are pumped on the main thread between the app's own messages. The
//! menu bar item and the Carbon hot keys both need this loop.

use std::sync::mpsc::Receiver;

use objc2::rc::autoreleasepool;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSEventMask};
use objc2_foundation::{NSDate, NSDefaultRunLoopMode};

pub use super::muda_menu::Tray;
use super::{drain, App, Main};

pub fn init() {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    app.finishLaunching();
}

/// The loop polls the channel every 50 ms, which is soon enough.
pub fn wake() {}

pub fn run_loop(mut app: App, rx: Receiver<Main>) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let ns = NSApplication::sharedApplication(mtm);
    loop {
        autoreleasepool(|_| {
            let until = NSDate::dateWithTimeIntervalSinceNow(0.05);
            while let Some(ev) =
                ns.nextEventMatchingMask_untilDate_inMode_dequeue(NSEventMask::Any, Some(&until), unsafe { NSDefaultRunLoopMode }, true)
            {
                ns.sendEvent(&ev);
            }
        });
        if !drain(&mut app, &rx) {
            return;
        }
        app.tick();
    }
}
