//! Permission UI has no dependency on the window manager or AX observers.
mod guide;
mod placement;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::Bool;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertThirdButtonReturn, NSApplication, NSBezierPath,
    NSColor, NSFont, NSImage, NSImageView, NSTextField, NSView, NSWorkspace,
};
use objc2_foundation::{NSArray, NSBundle, NSPoint, NSRect, NSSize, NSString, NSURL};

pub(crate) use guide::SettingsGuide;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AccessReason {
    Required,
    Revoked,
}

fn rect(x: f64, y: f64, width: f64, height: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
}

fn app_url() -> Option<Retained<NSURL>> {
    let url = NSBundle::mainBundle().bundleURL();
    // Never offer a build directory as a draggable app when running via Cargo.
    let suffix = url.pathExtension()?;
    (url.isFileURL() && suffix.isEqualToString(objc2_foundation::ns_string!("app"))).then_some(url)
}

fn app_icon() -> Retained<NSImage> {
    NSWorkspace::sharedWorkspace().iconForFile(&NSBundle::mainBundle().bundlePath())
}

pub(crate) fn paused_icon(_mtm: MainThreadMarker) -> Retained<NSImage> {
    let icon = app_icon();
    let draw = RcBlock::new(move |bounds: NSRect| {
        icon.drawInRect(bounds);
        let dot = NSBezierPath::bezierPathWithOvalInRect(rect(12.5, 0.75, 6., 6.));
        NSColor::systemYellowColor().setFill();
        dot.fill();
        NSColor::blackColor()
            .colorWithAlphaComponent(0.55)
            .setStroke();
        dot.setLineWidth(0.75);
        dot.stroke();
        Bool::YES
    });
    let image = NSImage::imageWithSize_flipped_drawingHandler(NSSize::new(20., 20.), false, &draw);
    image.setAccessibilityDescription(Some(&NSString::from_str(
        "Paneru paused — Accessibility required",
    )));
    image
}

pub(crate) fn menu_header(mtm: MainThreadMarker, reason: AccessReason) -> Retained<NSView> {
    let header = NSView::initWithFrame(NSView::alloc(mtm), rect(0., 0., 280., 58.));
    let icon = NSImageView::initWithFrame(NSImageView::alloc(mtm), rect(10., 8., 42., 42.));
    icon.setImage(Some(&app_icon()));
    header.addSubview(&icon);
    let title = NSTextField::labelWithString(&NSString::from_str("Paneru is paused"), mtm);
    title.setFont(Some(&NSFont::boldSystemFontOfSize(14.)));
    title.setFrame(rect(60., 30., 216., 18.));
    header.addSubview(&title);
    let reason = match reason {
        AccessReason::Required => "Accessibility access is required.",
        AccessReason::Revoked => "Accessibility access was revoked.",
    };
    let detail = NSTextField::labelWithString(&NSString::from_str(reason), mtm);
    detail.setFont(Some(&NSFont::systemFontOfSize(12.)));
    detail.setTextColor(Some(&NSColor::secondaryLabelColor()));
    detail.setFrame(rect(60., 11., 216., 17.));
    header.addSubview(&detail);
    header
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AccessibilitySetupAction {
    OpenSettings,
    NotNow,
}

pub(crate) fn show_accessibility_setup(
    main_thread_marker: MainThreadMarker,
) -> AccessibilitySetupAction {
    let app = NSApplication::sharedApplication(main_thread_marker);
    app.activate();

    let alert = NSAlert::new(main_thread_marker);
    alert.setMessageText(&NSString::from_str("Restore Accessibility Access"));
    alert.setInformativeText(&NSString::from_str(
        "In System Settings → Privacy & Security → Accessibility, turn on Paneru so it can move and resize windows.\n\n\
         If it’s already on but Paneru is still paused, select the old entry, click −, \
         then add the current app with + and turn it on.",
    ));
    alert.addButtonWithTitle(&NSString::from_str("Open Settings"));
    alert
        .addButtonWithTitle(&NSString::from_str("Not Now"))
        .setKeyEquivalent(&NSString::from_str("\u{1b}"));
    let bundle = app_url();
    if bundle.is_some() {
        alert.addButtonWithTitle(&NSString::from_str("Show Paneru in Finder"));
    }

    let choice = alert.runModal();
    if choice == NSAlertFirstButtonReturn {
        return AccessibilitySetupAction::OpenSettings;
    }
    if choice == NSAlertThirdButtonReturn
        && let Some(url) = bundle
    {
        NSWorkspace::sharedWorkspace()
            .activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[url]));
    }
    AccessibilitySetupAction::NotNow
}
