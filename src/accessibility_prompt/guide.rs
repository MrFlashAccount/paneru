use std::cell::Cell;
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{
    AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class,
    msg_send, sel,
};
use objc2_app_kit::{
    NSAlert, NSBackingStoreType, NSButton, NSColor, NSDragOperation, NSDraggingContext,
    NSDraggingItem, NSDraggingSession, NSDraggingSource, NSEvent, NSFloatingWindowLevel, NSFont,
    NSImage, NSImageScaling, NSImageView, NSPanel, NSTextAlignment, NSTextField,
    NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView, NSWindowCollectionBehavior,
    NSWindowStyleMask, NSWorkspace,
};
use objc2_foundation::{
    NSArray, NSBundle, NSCopying, NSObjectProtocol, NSPoint, NSRect, NSString, NSURL, ns_string,
};

use super::placement::{self, Arrow, Placement, SIZE};
use super::{app_icon, app_url, rect};

const LINK: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";
const STARTUP: Duration = Duration::from_secs(8);
const LIFETIME: Duration = Duration::from_secs(300);
const FOLLOW: Duration = Duration::from_millis(150);
const PROMPT_START: Duration = Duration::from_secs(2);
const PROMPT_RETURN: Duration = Duration::from_secs(60);

/// Exists only inside the paused loop. No observers, timers or AX calls
/// survive closing the guide, granting access, or quitting the app.
#[derive(Default)]
pub(crate) struct SettingsGuide(Option<Session>);

struct Session {
    url: Retained<NSURL>,
    opened: Instant,
    wait_until: Instant,
    next_sample: Instant,
    floating: Option<FloatingPanel>,
}

impl SettingsGuide {
    pub(crate) fn dragging(&self) -> bool {
        self.0.as_ref().is_some_and(|s| s.drag().active())
    }

    pub(crate) fn open(&mut self, mtm: MainThreadMarker) {
        if self.dragging() {
            return;
        }
        self.0 = None;
        let url = NSURL::URLWithString(&NSString::from_str(LINK));
        if !url.is_some_and(|url| NSWorkspace::sharedWorkspace().openURL(&url)) {
            let alert = NSAlert::new(mtm);
            alert.setMessageText(ns_string!("Couldn’t Open Accessibility Settings"));
            alert.setInformativeText(ns_string!("Open System Settings → Privacy & Security → Accessibility. Turn on Paneru or use + to add it."));
            alert.runModal();
            return;
        }
        let now = Instant::now();
        self.0 = app_url().map(|url| Session {
            url,
            opened: now,
            wait_until: now + STARTUP,
            next_sample: now,
            floating: None,
        });
    }

    pub(crate) fn next_wake(&mut self, mtm: MainThreadMarker, trust_check: Instant) -> Instant {
        let Some(session) = self.0.as_mut() else {
            return trust_check;
        };
        let now = Instant::now();
        if now < session.next_sample {
            return trust_check.min(session.next_sample);
        }
        if session.refresh(mtm, now) {
            trust_check.min(session.next_sample)
        } else {
            self.0 = None;
            trust_check
        }
    }
}

impl Session {
    fn drag(&self) -> Drag {
        self.floating
            .as_ref()
            .map_or(Drag::Idle, |p| p.icon.ivars().drag.get())
    }

    fn refresh(&mut self, mtm: MainThreadMarker, now: Instant) -> bool {
        let age = now.duration_since(self.opened);
        let drag = self.drag();
        // AppKit still owns a live drag. Do not move or release its source
        // when a system permission dialog temporarily takes foreground.
        if drag.active() {
            self.next_sample = now + FOLLOW;
            return true;
        }
        if age >= LIFETIME || self.floating.as_ref().is_some_and(|p| !p.panel.isVisible()) {
            return false;
        }
        self.next_sample = now + FOLLOW;
        let Some(position) = placement::find(mtm) else {
            // A prompt can outlive the drag (including a cancelled one).
            // Hide while Settings is away; only retry on this narrow path.
            if self.floating.is_some() {
                let Some(deadline) = drag.return_deadline(now) else {
                    return false;
                };
                self.wait_until = deadline;
                self.floating = None;
            }
            self.next_sample = now + Duration::from_millis(500);
            return now < self.wait_until;
        };
        match &mut self.floating {
            None => {
                let panel = FloatingPanel::new(mtm, &self.url, position);
                panel.panel.orderFrontRegardless();
                self.floating = Some(panel);
            }
            Some(panel) if panel.position != position => panel.place(position),
            Some(_) => self.next_sample = now + Duration::from_millis(500),
        }
        true
    }
}

struct FloatingPanel {
    panel: Retained<NSPanel>,
    icon: Retained<DragIcon>,
    arrow: Retained<NSImageView>,
    position: Placement,
}

impl Drop for FloatingPanel {
    fn drop(&mut self) {
        self.panel.orderOut(None);
    }
}

const HINT: &str = "If Paneru is missing, drag this icon into the list or use +. Then turn it on.";
const REPAIR: &str =
    "Select the old entry, click −, then drag Paneru back into the list and turn it on.";

impl FloatingPanel {
    fn new(mtm: MainThreadMarker, url: &NSURL, position: Placement) -> Self {
        let frame = NSRect::new(NSPoint::ZERO, SIZE);
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            NSRect::new(position.origin, SIZE),
            NSWindowStyleMask::NonactivatingPanel | NSWindowStyleMask::Borderless,
            NSBackingStoreType::Buffered,
            false,
        );
        // Ownership stays with FloatingPanel even if AppKit closes the window.
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setBecomesKeyOnlyIfNeeded(true);
        panel.setHidesOnDeactivate(false);
        panel.setOpaque(false);
        panel.setHasShadow(true);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setLevel(NSFloatingWindowLevel);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::Transient
                | NSWindowCollectionBehavior::IgnoresCycle
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::MoveToActiveSpace,
        );
        let content = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), frame);
        content.setMaterial(NSVisualEffectMaterial::Popover);
        content.setState(NSVisualEffectState::Active);
        content.setWantsLayer(true);
        if let Some(layer) = content.layer() {
            layer.setCornerRadius(22.);
            layer.setMasksToBounds(true);
        }
        panel.setContentView(Some(&content));

        let label = |text: &str, y, height, font: &NSFont| {
            let line = NSTextField::wrappingLabelWithString(&NSString::from_str(text), mtm);
            line.setFont(Some(font));
            line.setAlignment(NSTextAlignment::Center);
            line.setFrame(rect(14., y, SIZE.width - 28., height));
            content.addSubview(&line);
            line
        };
        label(
            "Turn on Paneru",
            201.,
            21.,
            &NSFont::boldSystemFontOfSize(15.),
        );
        let hint = label(HINT, 140., 56., &NSFont::systemFontOfSize(13.));
        let icon = DragIcon::new(mtm, url, hint);
        content.addSubview(&icon);
        if let Some(name) = url.lastPathComponent() {
            let name = label(&name.to_string(), 43., 19., &NSFont::systemFontOfSize(12.));
            name.setMaximumNumberOfLines(1);
        }

        let arrow = NSImageView::initWithFrame(NSImageView::alloc(mtm), rect(35., 90., 24., 24.));
        arrow.setContentTintColor(Some(&NSColor::secondaryLabelColor()));
        content.addSubview(&arrow);

        // These targets live with the panel: the icon is retained by its
        // content view and the close button orders out its owning window.
        let help = unsafe {
            NSButton::buttonWithTitle_target_action(
                ns_string!("Already on?"),
                Some(&icon),
                Some(sel!(toggleHelp:)),
                mtm,
            )
        };
        help.setBordered(false);
        help.setContentTintColor(Some(&NSColor::linkColor()));
        help.setFont(Some(&NSFont::systemFontOfSize(12.)));
        help.setFrame(rect(48., 10., 136., 27.));
        content.addSubview(&help);
        let close = unsafe {
            NSButton::buttonWithTitle_target_action(
                ns_string!("×"),
                Some(&panel),
                Some(sel!(orderOut:)),
                mtm,
            )
        };
        close.setBordered(false);
        close.setFont(Some(&NSFont::systemFontOfSize(17.)));
        close.setToolTip(Some(ns_string!("Close guide")));
        close.setFrame(rect(SIZE.width - 32., SIZE.height - 32., 26., 26.));
        content.addSubview(&close);
        let mut this = Self {
            panel,
            icon,
            arrow,
            position,
        };
        this.place(position);
        this
    }

    fn place(&mut self, position: Placement) {
        self.panel.setFrameOrigin(position.origin);
        let (x, symbol) = match position.arrow {
            Arrow::Left => (35., ns_string!("arrow.left")),
            Arrow::Right => (173., ns_string!("arrow.right")),
            Arrow::Up => (35., ns_string!("arrow.up")),
            Arrow::Down => (35., ns_string!("arrow.down")),
        };
        self.arrow.setFrameOrigin(NSPoint::new(x, 90.));
        let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(symbol, None);
        self.arrow.setImage(image.as_deref());
        self.position = position;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Drag {
    #[default]
    Idle,
    Pressed(NSPoint),
    Active,
    Ended(Instant),
}

impl Drag {
    fn active(self) -> bool {
        matches!(self, Self::Active)
    }

    fn return_deadline(self, now: Instant) -> Option<Instant> {
        match self {
            Self::Ended(end) if now.saturating_duration_since(end) <= PROMPT_START => {
                Some(end + PROMPT_RETURN)
            }
            _ => None,
        }
    }

    fn frame(self, bounds: NSRect, cursor: NSPoint) -> Option<NSRect> {
        let Self::Pressed(start) = self else {
            return None;
        };
        let dx = cursor.x - start.x;
        let dy = cursor.y - start.y;
        if dx.hypot(dy) < 3. {
            return None;
        }
        // The first drag event may already be far from the original click.
        // Keep the grabbed point of the icon directly under the pointer.
        Some(rect(
            bounds.origin.x + dx,
            bounds.origin.y + dy,
            bounds.size.width,
            bounds.size.height,
        ))
    }
}

struct IconData {
    url: Retained<NSURL>,
    hint: Retained<NSTextField>,
    showing_repair: Cell<bool>,
    drag: Cell<Drag>,
}

define_class!(
    #[unsafe(super(NSImageView))]
    #[thread_kind = MainThreadOnly]
    #[name = "PaneruSetupDragIcon"]
    #[ivars = IconData]
    struct DragIcon;

    unsafe impl NSObjectProtocol for DragIcon {}

    unsafe impl NSDraggingSource for DragIcon {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn operations(&self, _: &NSDraggingSession, _: NSDraggingContext) -> NSDragOperation {
            NSDragOperation::Copy
        }

        #[unsafe(method(draggingSession:endedAtPoint:operation:))]
        fn end_drag(&self, _: &NSDraggingSession, _: NSPoint, _: NSDragOperation) {
            // Both a drop and a cancellation must release the guide. Only
            // the trust probe decides whether window management can resume.
            self.ivars().drag.set(Drag::Ended(Instant::now()));
        }
    }

    impl DragIcon {
        #[unsafe(method(acceptsFirstMouse:))]
        fn first_mouse(&self, _: Option<&NSEvent>) -> bool { true }

        #[unsafe(method(mouseDown:))]
        fn press(&self, event: &NSEvent) {
            let point = self.convertPoint_fromView(event.locationInWindow(), None);
            self.ivars().drag.set(Drag::Pressed(point));
        }

        #[unsafe(method(mouseUp:))]
        fn release_press(&self, _: &NSEvent) {
            if matches!(self.ivars().drag.get(), Drag::Pressed(_)) {
                self.ivars().drag.set(Drag::Idle);
            }
        }

        #[unsafe(method(mouseDragged:))]
        fn start_drag(&self, event: &NSEvent) {
            let cursor = self.convertPoint_fromView(event.locationInWindow(), None);
            let Some(frame) = self.ivars().drag.get().frame(self.bounds(), cursor) else { return };
            let Some(item) = self.drag_item(frame) else { return };
            self.ivars().drag.set(Drag::Active);
            let session = self.beginDraggingSessionWithItems_event_source(
                &NSArray::from_retained_slice(&[item]),event,ProtocolObject::from_ref(self));
            session.setAnimatesToStartingPositionsOnCancelOrFail(false);
        }

        #[unsafe(method(toggleHelp:))]
        fn toggle_help(&self, sender: &NSButton) {
            let repair = !self.ivars().showing_repair.get();
            self.ivars().showing_repair.set(repair);
            self.ivars().hint.setStringValue(&NSString::from_str(if repair { REPAIR } else { HINT }));
            sender.setTitle(if repair { ns_string!("Back") } else { ns_string!("Already on?") });
        }
    }
);

impl DragIcon {
    fn drag_item(&self, frame: NSRect) -> Option<Retained<NSDraggingItem>> {
        let image = self.image()?;
        // NSURL writes a file URL for the actual running .app, not the
        // preview shown under the pointer. The drop is never proof of trust.
        let item = NSDraggingItem::initWithPasteboardWriter(
            NSDraggingItem::alloc(),
            ProtocolObject::from_ref(&*self.ivars().url),
        );
        // SAFETY: AppKit requires an NSImage here.
        unsafe { item.setDraggingFrame_contents(frame, Some(&image)) };
        Some(item)
    }

    fn new(mtm: MainThreadMarker, url: &NSURL, hint: Retained<NSTextField>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(IconData {
            url: url.retain(),
            hint,
            showing_repair: Cell::new(false),
            drag: Cell::default(),
        });
        let view: Retained<Self> =
            unsafe { msg_send![super(this), initWithFrame: rect(78., 63., 76., 76.)] };
        // NSWorkspace icons default to 32 pt. Load the multi-resolution .icns
        // and give the view and drag preview the same image and point size.
        // Never resize a shared workspace icon used by the status item.
        let image = NSBundle::bundleWithURL(url)
            .and_then(|bundle| {
                bundle.URLForResource_withExtension(
                    Some(ns_string!("AppIcon")),
                    Some(ns_string!("icns")),
                )
            })
            .and_then(|path| NSImage::initWithContentsOfURL(NSImage::alloc(), &path))
            .unwrap_or_else(|| app_icon().copy());
        image.setSize(view.bounds().size);
        view.setImageScaling(NSImageScaling::ScaleNone);
        view.setImage(Some(&image));
        view.setToolTip(Some(ns_string!("Drag Paneru to Accessibility")));
        view
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_preserves_the_grab_point_and_size_on_a_fast_first_move() {
        let bounds = rect(0., 0., 76., 76.);
        let start = NSPoint::new(29., 48.);
        let drag = Drag::Pressed(start);
        assert!(drag.frame(bounds, start).is_none());
        assert!(drag.frame(bounds, NSPoint::new(30., 49.)).is_none());
        let cursor = NSPoint::new(-65., 82.);
        let preview = drag.frame(bounds, cursor).unwrap();
        assert_eq!(preview.size, bounds.size);
        assert_eq!(preview.origin.x + start.x, cursor.x);
        assert_eq!(preview.origin.y + start.y, cursor.y);
    }

    #[test]
    fn one_press_starts_at_most_one_drag_and_cancel_allows_another() {
        let bounds = rect(0., 0., 76., 76.);
        let cursor = NSPoint::new(21., 21.);
        for state in [Drag::Idle, Drag::Active, Drag::Ended(Instant::now())] {
            assert!(state.frame(bounds, cursor).is_none());
        }
        assert!(Drag::Pressed(bounds.mid()).frame(bounds, cursor).is_some());
    }

    #[test]
    fn only_a_recently_finished_drag_can_restore_the_guide_after_a_prompt() {
        let end = Instant::now();
        let interrupted = end + Duration::from_millis(500);
        let finished = Drag::Ended(end);
        let deadline = finished.return_deadline(interrupted).unwrap();
        assert!(deadline > end + Duration::from_secs(10));
        assert!(deadline <= end + LIFETIME);
        assert!(
            finished
                .return_deadline(end + Duration::from_secs(10))
                .is_none()
        );
        assert!(Drag::Idle.return_deadline(interrupted).is_none());
        assert!(
            Drag::Pressed(NSPoint::ZERO)
                .return_deadline(interrupted)
                .is_none()
        );
    }
}
