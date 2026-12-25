//! The menu-bar icon (macOS). Draws `tray_menu::menu_entries` with AppKit and
//! hands each click to `tray_menu::apply_menu_choice`. The menu is rebuilt
//! every 5 s and after each click, so the status line and the icon follow
//! permission changes and pauses made elsewhere.

use crate::permission_watch::{self, PermissionWatch};
use crate::recorder_permissions::{missing_permissions, SystemPermissions};
use crate::tray_menu::{apply_menu_choice, menu_entries, LiveRecorder, IMAGE_EXTENSIONS, LoginItemState, MenuChoice, MenuEntry, RecorderControls, TrayStatus};
use misa_config::MenuBarIcon;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{define_class, msg_send, sel, AnyThread, DefinedClass, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSControlStateValueOff, NSControlStateValueOn,
    NSImage, NSMenu, NSMenuItem, NSMenuItemBadge, NSModalResponseOK, NSOpenPanel, NSStatusBar, NSStatusItem,
    NSVariableStatusItemLength,
};
use objc2_foundation::{MainThreadMarker, NSArray, NSData, NSObject, NSObjectProtocol, NSSize, NSString, NSTimer};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};

const REFRESH_SECONDS: f64 = 5.0;

const ICON_PNG: &[u8] = include_bytes!("../../../app/menu-bar.png");
const DIMMED_ICON_PNG: &[u8] = include_bytes!("../../../app/menu-bar-dimmed.png");
const ICON_HEIGHT: f64 = 14.0;
/// Keeps a wide image from pushing other icons off the menu bar.
const ICON_MAX_WIDTH: f64 = 40.0;
/// `NSMenuItem.ImageVisibility.visible`, which the AppKit bindings do not have yet.
const IMAGE_VISIBLE: isize = 1;

struct MenuState {
    data_dir: PathBuf,
    status_item: Retained<NSStatusItem>,
    /// The choice behind each clickable item; an item's tag is its index here.
    choices: RefCell<Vec<MenuChoice>>,
    permissions: RefCell<PermissionWatch>,
    /// True once a reopen is on its way, so it is asked for only once.
    reopening: Cell<bool>,
    /// The icon on the button. None makes the next refresh load it again.
    shown_icon: RefCell<Option<MenuBarIcon>>,
    /// The chosen image file, when it could not be read.
    unreadable_icon: RefCell<Option<PathBuf>>,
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
            let choice = self.ivars().choices.borrow().get(sender.tag() as usize).cloned();
            if let Some(choice) = choice {
                if let Err(e) = apply_menu_choice(&self.ivars().data_dir, choice, &LiveRecorder) {
                    tracing::warn!("menu bar: {}", e);
                }
                // A new image can have the same name as the old one.
                *self.ivars().shown_icon.borrow_mut() = None;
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
            permissions: RefCell::new(PermissionWatch::default()),
            reopening: Cell::new(false),
            shown_icon: RefCell::new(None),
            unreadable_icon: RefCell::new(None),
        });
        // SAFETY: NSObject's init has this signature.
        unsafe { msg_send![super(this), init] }
    }

    fn refresh(&self) {
        let mtm = self.mtm();
        let microphone_required = crate::live_settings::microphone_required();
        let permissions = self.ivars().permissions.borrow_mut().check(
            missing_permissions(&SystemPermissions, microphone_required),
            microphone_required,
            permission_watch::missing_in_fresh_process,
        );
        let bundle = permission_watch::bundle_to_reopen();
        let config = crate::live_settings::current_config();
        if let Some(config) = config.as_ref() {
            crate::voice::sync_shortcut(config.voice.shortcut);
            crate::popups::sync(&config.shortcuts);
        }
        let status = TrayStatus::from_state(
            permissions,
            crate::live_settings::recording_paused(),
            config.is_some(),
            bundle.is_some(),
        );
        if let (TrayStatus::NeedsReopen { automatic: true }, Some(bundle)) = (&status, &bundle) {
            self.reopen(bundle);
        }
        // While Misa starts, the settings are only in the file.
        let icons = config
            .clone()
            .or_else(|| misa_config::load_user_config(&self.ivars().data_dir).ok())
            .unwrap_or_default();
        self.show_icon(mtm, status.icon(&icons));
        let last_note_failure = crate::live_settings::last_note_failure();
        let login_item = config.as_ref().map_or(LoginItemState::Off, |_| crate::login_item::state());
        crate::live_settings::publish_menu_snapshot(crate::live_settings::MenuSnapshot {
            status_line: status.status_line(),
            login_item,
        });
        let entries = menu_entries(
            &status,
            crate::live_settings::user_paused(),
            config.as_ref(),
            last_note_failure.as_deref(),
            self.ivars().unreadable_icon.borrow().as_deref(),
            login_item,
        );

        let mut choices = Vec::new();
        let menu = self.build_menu(mtm, &entries, &mut choices);
        *self.ivars().choices.borrow_mut() = choices;

        self.ivars().status_item.setMenu(Some(&menu));
    }

    /// Quits, with a helper left behind that opens the app again.
    fn reopen(&self, bundle: &Path) {
        if self.ivars().reopening.get() {
            return;
        }
        match permission_watch::open_after_exit(std::process::id(), bundle) {
            Ok(()) => {
                tracing::info!("a permission was allowed after launch, reopening {}", bundle.display());
                self.ivars().reopening.set(true);
                LiveRecorder.quit();
            }
            Err(e) => tracing::warn!("could not reopen {}: {}", bundle.display(), e),
        }
    }

    /// Puts `wanted` on the button. An image that cannot be read is replaced by
    /// the Misa icon and named in the menu.
    fn show_icon(&self, mtm: MainThreadMarker, wanted: &MenuBarIcon) {
        let state = self.ivars();
        if state.shown_icon.borrow().as_ref() == Some(wanted) {
            return;
        }
        let image = load_icon(wanted);
        *state.unreadable_icon.borrow_mut() = match (&image, wanted) {
            (None, MenuBarIcon::Image(path)) => Some(path.clone()),
            _ => None,
        };
        if let Some(button) = state.status_item.button(mtm) {
            button.setImage(image.or_else(|| load_icon(&MenuBarIcon::Misa)).as_deref());
        }
        *state.shown_icon.borrow_mut() = Some(wanted.clone());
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
                    symbol,
                    choice,
                    checked,
                    enabled,
                } => {
                    let item = new_item(mtm, title, Some(sel!(choose:)));
                    let target: &AnyObject = self;
                    // SAFETY: MenuTarget implements `choose:`, and the status
                    // item keeps the target alive while the menu exists.
                    unsafe { item.setTarget(Some(target)) };
                    show_symbol(&item, *symbol);
                    item.setTag(choices.len() as isize);
                    choices.push(choice.clone());
                    item.setEnabled(*enabled);
                    item.setState(if *checked {
                        NSControlStateValueOn
                    } else {
                        NSControlStateValueOff
                    });
                    if *checked {
                        show_check_after_title(&item);
                    }
                    item
                }
                MenuEntry::Submenu { title, symbol, entries } => {
                    let item = new_item(mtm, title, None);
                    show_symbol(&item, *symbol);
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

/// Puts a symbol beside the item's title. From macOS 27 on, AppKit hides menu
/// item images unless each item asks for its own to stay visible.
fn show_symbol(item: &NSMenuItem, symbol: Option<&str>) {
    let Some(image) = symbol.and_then(load_symbol) else { return };
    item.setImage(Some(&image));
    if item.respondsToSelector(sel!(setPreferredImageVisibility:)) {
        // SAFETY: the property takes an NSInteger enum.
        unsafe { msg_send![item, setPreferredImageVisibility: IMAGE_VISIBLE] }
    }
}

/// Moves a checked item's check mark from the left of its title to the right.
/// The item keeps its on state, so VoiceOver still reads it as checked. Menu
/// item badges arrive in macOS 14; on macOS 13 the check stays on the left.
fn show_check_after_title(item: &NSMenuItem) {
    if !item.respondsToSelector(sel!(setBadge:)) {
        return;
    }
    let badge = NSMenuItemBadge::initWithString(NSMenuItemBadge::alloc(), &NSString::from_str("✓"));
    // SAFETY: a nil on-state image is allowed and means no image is drawn.
    unsafe { item.setOnStateImage(None) };
    item.setBadge(Some(&badge));
}

fn load_symbol(name: &str) -> Option<Retained<NSImage>> {
    NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None)
}

/// Loads an icon at menu bar size. The built-in ones are template images:
/// macOS uses only their shape and picks the colour that fits the menu bar. An
/// image file keeps its own colours unless its name ends in `Template`.
fn load_icon(icon: &MenuBarIcon) -> Option<Retained<NSImage>> {
    let from_bytes = |bytes: &[u8]| NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(bytes));
    let image = match icon {
        MenuBarIcon::Misa => from_bytes(ICON_PNG),
        MenuBarIcon::MisaDimmed => from_bytes(DIMMED_ICON_PNG),
        MenuBarIcon::Eye => load_symbol("eye"),
        MenuBarIcon::EyeClosed => load_symbol("eye.slash"),
        MenuBarIcon::CircleFilled => load_symbol("circle.fill"),
        MenuBarIcon::CircleEmpty => load_symbol("circle"),
        MenuBarIcon::Image(path) => std::fs::read(path).ok().and_then(|bytes| from_bytes(&bytes)),
    }?;
    let size = image.size();
    if size.width <= 0.0 || size.height <= 0.0 {
        return None;
    }
    let scale = (ICON_HEIGHT / size.height).min(ICON_MAX_WIDTH / size.width);
    image.setSize(NSSize::new(size.width * scale, size.height * scale));
    let template = match icon {
        MenuBarIcon::Image(path) => {
            path.file_stem().is_some_and(|stem| stem.to_string_lossy().ends_with("Template"))
        }
        _ => true,
    };
    image.setTemplate(template);
    image.setAccessibilityDescription(Some(&NSString::from_str("Misa")));
    Some(image)
}

/// Shows the system's open panel for one image file.
pub fn pick_image() -> Option<PathBuf> {
    let mtm = MainThreadMarker::new()?;
    // Without this the panel opens behind the window in use, because Misa is
    // not a normal foreground app.
    NSApplication::sharedApplication(mtm).activate();
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setMessage(Some(&NSString::from_str("Choose a menu bar icon for Misa")));
    let extensions = IMAGE_EXTENSIONS.map(NSString::from_str);
    // The replacement needs one more framework binding for the same filter.
    #[allow(deprecated)]
    panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&extensions)));
    if panel.runModal() != NSModalResponseOK {
        return None;
    }
    panel.URL()?.path().map(|path| PathBuf::from(path.to_string()))
}

/// Shows the icon and runs the AppKit event loop on the main thread. Returns
/// only if AppKit stops; Quit ends the process from the recorder side.
pub fn run(data_dir: PathBuf) {
    let mtm = MainThreadMarker::new().expect("the menu bar must run on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    // Only a setting read from config.toml may change the login item: with
    // an unreadable file the user's choice is unknown, so macOS is left as is.
    match misa_config::load_user_config(&data_dir) {
        Ok(config) => {
            if let Err(e) = crate::login_item::apply_if_changed(&data_dir, config.start_at_login) {
                tracing::warn!("menu bar: {}", e);
            }
        }
        Err(e) => tracing::warn!("menu bar: login item left as it is, config.toml cannot be read: {}", e),
    }

    crate::popups::start(data_dir.clone());
    crate::writing::service::start(data_dir.clone(), misa_jobs::RunnerPrograms::default());
    let status_item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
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
    fn every_built_in_icon_loads_as_a_template_that_fits_the_menu_bar() {
        for choice in MenuBarIcon::BUILT_IN {
            let icon = load_icon(&choice).unwrap_or_else(|| panic!("{choice:?} cannot be read"));
            assert!(icon.isTemplate(), "{choice:?}");
            assert_eq!(icon.size().height, ICON_HEIGHT, "{choice:?}");
            assert!((10.0..=24.0).contains(&icon.size().width), "{choice:?} {:?}", icon.size());
        }
    }

    #[test]
    fn every_main_menu_item_has_a_symbol_that_macos_can_draw() {
        let config = misa_config::UserConfig::default();
        for paused in [false, true] {
            for entry in menu_entries(&TrayStatus::Recording, paused, Some(&config), None, None, LoginItemState::Off) {
                if let MenuEntry::Item { title, symbol, .. } | MenuEntry::Submenu { title, symbol, .. } = entry {
                    assert!(symbol.and_then(load_symbol).is_some(), "{title}: {symbol:?}");
                }
            }
        }
    }

    #[test]
    fn menu_item_symbols_ask_macos_to_stay_visible() {
        // SAFETY: the test only builds an item; nothing is shown on screen.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let item = new_item(mtm, "Start", None);
        show_symbol(&item, Some("play.fill"));
        assert!(item.image().is_some());
        if item.respondsToSelector(sel!(preferredImageVisibility)) {
            let visibility: isize = unsafe { msg_send![&item, preferredImageVisibility] };
            assert_eq!(visibility, IMAGE_VISIBLE);
        }
    }

    #[test]
    fn an_image_file_keeps_its_colours_unless_its_name_ends_in_template() {
        let dir = tempfile::tempdir().unwrap();
        for (name, template) in [("away.png", false), ("awayTemplate.png", true)] {
            let path = dir.path().join(name);
            std::fs::write(&path, ICON_PNG).unwrap();
            let icon = load_icon(&MenuBarIcon::Image(path)).expect(name);
            assert_eq!(icon.isTemplate(), template, "{name}");
            assert_eq!(icon.size().height, ICON_HEIGHT);
        }
    }

    #[test]
    fn a_missing_or_broken_image_file_gives_no_icon() {
        let dir = tempfile::tempdir().unwrap();
        let broken = dir.path().join("broken.png");
        std::fs::write(&broken, "not an image").unwrap();
        assert!(load_icon(&MenuBarIcon::Image(broken)).is_none());
        assert!(load_icon(&MenuBarIcon::Image(dir.path().join("missing.png"))).is_none());
    }
}
