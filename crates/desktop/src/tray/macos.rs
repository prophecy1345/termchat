use std::ptr;

use objc2::rc::Retained;
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, sel};
use objc2_app_kit::{
    NSApplication, NSBitmapFormat, NSBitmapImageRep, NSButton, NSCalibratedRGBColorSpace,
    NSEventMask, NSEventModifierFlags, NSEventType, NSImage, NSMenu, NSMenuItem, NSStatusBar,
    NSStatusBarButton, NSStatusItem, NSVariableStatusItemLength,
};
use objc2_foundation::{NSObject, NSPoint, NSSize, NSString};

use super::{Action, Events, OPEN, QUIT, TITLE};

struct TargetState {
    events: Events,
    menu: Retained<NSMenu>,
}

define_class!(
    // SAFETY: NSObject has no subclass requirements, and the actions below match AppKit's ABI.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = TargetState]
    struct Target;

    impl Target {
        #[unsafe(method(trayClick:))]
        fn click(&self, button: &NSButton) {
            let app = NSApplication::sharedApplication(self.mtm());
            if let Some(event) = app.currentEvent()
                && (event.r#type() == NSEventType::RightMouseUp
                    || event.modifierFlags().contains(NSEventModifierFlags::Control))
            {
                let y = if button.isFlipped() { button.bounds().size.height } else { 0.0 };
                self.ivars().menu.popUpMenuPositioningItem_atLocation_inView(
                    None,
                    NSPoint::new(0.0, y),
                    Some(button),
                );
            } else {
                self.open();
            }
        }

        #[unsafe(method(trayOpen:))]
        fn menu_open(&self, _sender: &NSMenuItem) {
            self.open();
        }

        #[unsafe(method(trayQuit:))]
        fn menu_quit(&self, _sender: &NSMenuItem) {
            self.ivars().events.send(Action::Quit);
        }
    }
);

impl Target {
    fn open(&self) {
        self.ivars().events.send(Action::Open);
    }
}

pub(super) struct Platform {
    bar: Retained<NSStatusBar>,
    item: Retained<NSStatusItem>,
    button: Retained<NSStatusBarButton>,
    _target: Retained<Target>,
    images: [Retained<NSImage>; 2],
}

impl Platform {
    pub(super) fn new(events: Events, _: &eframe::CreationContext<'_>) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let images = [image(false)?, image(true)?];
        let menu = NSMenu::new(mtm);
        let target = Target::alloc(mtm).set_ivars(TargetState {
            events,
            menu: menu.clone(),
        });
        // SAFETY: NSObject's init initializes this allocated subclass after its ivars are set.
        let target: Retained<Target> = unsafe { objc2::msg_send![super(target), init] };
        for (label, action) in [(OPEN, sel!(trayOpen:)), (QUIT, sel!(trayQuit:))] {
            // SAFETY: Both selectors take one NSMenuItem sender and return void.
            let item = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(mtm),
                    &NSString::from_str(label),
                    Some(action),
                    &NSString::from_str(""),
                )
            };
            // SAFETY: Platform owns the target for as long as the menu is in use.
            unsafe { item.setTarget(Some(&target)) };
            menu.addItem(&item);
        }

        let bar = NSStatusBar::systemStatusBar();
        let item = bar.statusItemWithLength(NSVariableStatusItemLength);
        let Some(button) = item.button(mtm) else {
            bar.removeStatusItem(&item);
            return None;
        };
        // SAFETY: The retained target implements trayClick: for this NSButton subclass.
        unsafe {
            button.setTarget(Some(&target));
            button.setAction(Some(sel!(trayClick:)));
        }
        button.sendActionOn(NSEventMask::LeftMouseUp | NSEventMask::RightMouseUp);
        button.setToolTip(Some(&NSString::from_str(TITLE)));
        button.setImage(Some(&images[0]));
        Some(Self {
            bar,
            item,
            button,
            _target: target,
            images,
        })
    }

    pub(super) fn can_hide(&self) -> bool {
        true
    }

    pub(super) fn show(&mut self, unread: bool) {
        self.button
            .setImage(Some(&self.images[usize::from(unread)]));
    }
}

impl Drop for Platform {
    fn drop(&mut self) {
        self.bar.removeStatusItem(&self.item);
    }
}

fn image(unread: bool) -> Option<Retained<NSImage>> {
    let icon = super::icon(unread);
    let w = icon.width as isize;
    let h = icon.height as isize;
    // SAFETY: Null asks AppKit to allocate its own packed RGBA buffer, w*4 bytes per row.
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bitmapFormat_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(), ptr::null_mut(), w, h, 8, 4, true, false,
            NSCalibratedRGBColorSpace, NSBitmapFormat::AlphaNonpremultiplied, w * 4, 32,
        )
    }?;
    let data = rep.bitmapData();
    if data.is_null() {
        return None;
    }
    // SAFETY: The above buffer has the same dimensions and stride as the source icon.
    unsafe { ptr::copy_nonoverlapping(icon.rgba.as_ptr(), data, icon.rgba.len()) };
    let image = NSImage::initWithSize(NSImage::alloc(), NSSize::new(20.0, 20.0));
    image.addRepresentation(&rep);
    image.setAccessibilityDescription(Some(&NSString::from_str(TITLE)));
    // A template: the menu bar draws it white or black to match itself.
    image.setTemplate(true);
    Some(image)
}
