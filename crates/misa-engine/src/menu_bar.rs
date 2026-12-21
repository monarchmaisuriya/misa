//! The menu-bar icon (macOS). Draws `tray_menu::menu_entries` with AppKit and
//! hands each click to `tray_menu::apply_menu_choice`. The menu is rebuilt
//! every 5 s and after each click, so the status line follows permission
//! changes and pauses made elsewhere.

use crate::recorder_permissions::{missing_permissions, SystemPermissions};
use crate::tray_menu::{apply_menu_choice, menu_entries, LiveRecorder, MenuChoice, MenuEntry, TrayStatus};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{define_class, msg_send, sel, AnyThread, DefinedClass, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSCellImagePosition, NSControlStateValueOff,
    NSControlStateValueOn, NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem, NSVariableStatusItemLength,
};
use objc2_foundation::{MainThreadMarker, NSData, NSObject, NSSize, NSString, NSTimer};
use std::cell::RefCell;
use std::path::PathBuf;

const REFRESH_SECONDS: f64 = 5.0;

const ICON_PNG: &[u8] = include_bytes!("../../../app/menu-bar.png");
const ICON_HEIGHT: f64 = 16.0;

struct MenuState {
    data_dir: PathBuf,
    status_item: Retained<NSStatusItem>,
    /// The choice behind each clickable item; an item's tag is its index here.
    choices: RefCell<Vec<MenuChoice>>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and MenuTarget does
    // not implement Drop.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = MenuState]
    struct MenuTarget;

    impl MenuTarget {
        #[unsafe(method(choose:))]
        fn choose(&self, sender: &NSMenuItem) {
            let choice = self.ivars().choices.borrow().get(sender.tag() as usize).copied();
            if let Some(choice) = choice {
                if let Err(e) = apply_menu_choice(&self.ivars().data_dir, choice, &LiveRecorder) {
                    tracing::warn!("menu bar: {}", e);
                }
            }
            self.refresh();
        }

        #[unsafe(method(refresh:))]
        fn refresh_on_timer(&self, _timer: &AnyObject) {
            self.refresh();
        }
    }
);

impl MenuTarget {
    fn new(mtm: MainThreadMarker, data_dir: PathBuf, status_item: Retained<NSStatusItem>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(MenuState {
            data_dir,
            status_item,
            choices: RefCell::new(Vec::new()),
        });
        // SAFETY: NSObject's init has this signature.
        unsafe { msg_send![super(this), init] }
    }

    fn refresh(&self) {
        let mtm = self.mtm();
        let missing = missing_permissions(&SystemPermissions, crate::live_settings::microphone_required());
        let config = crate::live_settings::current_config();
        let status = TrayStatus::from_state(missing, crate::live_settings::recording_paused(), config.is_some());
        let last_note_failure = crate::live_settings::last_note_failure();
        let entries = menu_entries(
            &status,
            crate::live_settings::user_paused(),
            config.as_ref(),
            last_note_failure.as_deref(),
        );

        let mut choices = Vec::new();
        let menu = self.build_menu(mtm, &entries, &mut choices);
        *self.ivars().choices.borrow_mut() = choices;

        let status_item = &self.ivars().status_item;
        if let Some(button) = status_item.button(mtm) {
            button.setTitle(&NSString::from_str(status.button_title()));
        }
        status_item.setMenu(Some(&menu));
    }

    fn build_menu(
        &self,
        mtm: MainThreadMarker,
        entries: &[MenuEntry],
        choices: &mut Vec<MenuChoice>,
    ) -> Retained<NSMenu> {
        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);
        for entry in entries {
            let item = match entry {
                MenuEntry::Separator => NSMenuItem::separatorItem(mtm),
                MenuEntry::Label(text) => {
                    let item = new_item(mtm, text, None);
                    item.setEnabled(false);
                    item
                }
                MenuEntry::Item {
                    title,
                    choice,
                    checked,
                    enabled,
                } => {
                    let item = new_item(mtm, title, Some(sel!(choose:)));
                    let target: &AnyObject = self;
                    // SAFETY: MenuTarget implements `choose:`, and the status
                    // item keeps the target alive while the menu exists.
                    unsafe { item.setTarget(Some(target)) };
                    item.setTag(choices.len() as isize);
                    choices.push(*choice);
                    item.setEnabled(*enabled);
                    item.setState(if *checked {
                        NSControlStateValueOn
                    } else {
                        NSControlStateValueOff
                    });
                    item
                }
                MenuEntry::Submenu { title, entries } => {
                    let item = new_item(mtm, title, None);
                    let submenu = self.build_menu(mtm, entries, choices);
                    item.setSubmenu(Some(&submenu));
                    item
                }
            };
            menu.addItem(&item);
        }
        menu
    }
}

fn new_item(mtm: MainThreadMarker, title: &str, action: Option<Sel>) -> Retained<NSMenuItem> {
    // SAFETY: the action, when given, is a selector MenuTarget implements.
    unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            action,
            &NSString::from_str(""),
        )
    }
}

/// The icon as a template image: macOS uses only its shape and picks the
/// colour that fits the menu bar.
fn icon() -> Option<Retained<NSImage>> {
    let image = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(ICON_PNG))?;
    let size = image.size();
    image.setSize(NSSize::new(ICON_HEIGHT * size.width / size.height, ICON_HEIGHT));
    image.setTemplate(true);
    image.setAccessibilityDescription(Some(&NSString::from_str("misa")));
    Some(image)
}

/// Shows the icon and runs the AppKit event loop on the main thread. Returns
/// only if AppKit stops; Quit ends the process from the recorder side.
pub fn run(data_dir: PathBuf) {
    let mtm = MainThreadMarker::new().expect("the menu bar must run on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    let status_item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
    if let Some(button) = status_item.button(mtm) {
        button.setImage(icon().as_deref());
        button.setImagePosition(NSCellImagePosition::ImageLeading);
    }
    let target = MenuTarget::new(mtm, data_dir, status_item);
    target.refresh();
    let target_object: &AnyObject = &target;
    // SAFETY: MenuTarget implements `refresh:`; the run loop retains the timer
    // and the timer retains its target.
    let _timer = unsafe {
        NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
            REFRESH_SECONDS,
            target_object,
            sel!(refresh:),
            None,
            true,
        )
    };
    app.run();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_loads_as_a_template_that_fits_the_menu_bar() {
        let icon = icon().expect("the built-in image can be read");
        assert!(icon.isTemplate());
        assert_eq!(icon.size().height, ICON_HEIGHT);
        assert!((10.0..=24.0).contains(&icon.size().width));
    }
}
