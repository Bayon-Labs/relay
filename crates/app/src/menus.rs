//! The native menu bar and app-wide key bindings.

use gpui::{App, KeyBinding, Menu, MenuItem, OsAction, SystemMenuType, actions};
use gpui_component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};

actions!(
    vidpipe,
    [Quit, Hide, HideOthers, ShowAll, Minimize, Zoom, ResetLayout]
);
actions!(
    queue,
    [
        NextForReview,
        PreviousForReview,
        MoveJobUp,
        MoveJobDown,
        CancelJob,
        RemoveJob
    ]
);

/// The key context of the main window, outside text fields.
pub const WORKSPACE: &str = "Workspace";

pub fn install(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());

    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("cmd-m", Minimize, None),
        // ⌘V anywhere adds the clipboard's TikTok links to the Queue. Text
        // inputs bind ⌘V in their own context, which takes precedence.
        KeyBinding::new("cmd-v", Paste, None),
        // Queue controls act on the selected Job. Text fields bind some of
        // these keys in their own context, which takes precedence.
        KeyBinding::new("cmd-]", NextForReview, Some(WORKSPACE)),
        KeyBinding::new("cmd-[", PreviousForReview, Some(WORKSPACE)),
        KeyBinding::new("alt-cmd-up", MoveJobUp, Some(WORKSPACE)),
        KeyBinding::new("alt-cmd-down", MoveJobDown, Some(WORKSPACE)),
        KeyBinding::new("cmd-.", CancelJob, Some(WORKSPACE)),
        KeyBinding::new("cmd-backspace", RemoveJob, Some(WORKSPACE)),
    ]);

    cx.set_menus([
        Menu::new("Relay").items([
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action("Hide Relay", Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::separator(),
            MenuItem::action("Quit Relay", Quit),
        ]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", Undo, OsAction::Undo),
            MenuItem::os_action("Redo", Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", Cut, OsAction::Cut),
            MenuItem::os_action("Copy", Copy, OsAction::Copy),
            MenuItem::os_action("Paste", Paste, OsAction::Paste),
            MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
        ]),
        Menu::new("Queue").items([
            MenuItem::action("Next Job for Review", NextForReview),
            MenuItem::action("Previous Job for Review", PreviousForReview),
            MenuItem::separator(),
            MenuItem::action("Move Job Up", MoveJobUp),
            MenuItem::action("Move Job Down", MoveJobDown),
            MenuItem::separator(),
            MenuItem::action("Cancel Job", CancelJob),
            MenuItem::action("Remove Job", RemoveJob),
        ]),
        Menu::new("View").items([MenuItem::action("Reset Layout", ResetLayout)]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Zoom", Zoom),
        ]),
    ]);
}
