//! Every keyboard shortcut the desk has, in one table.
//!
//! [`bind`] makes the key bindings from [`SHORTCUTS`] and the Settings
//! window lists the same table, so the list and the bindings cannot drift.
//! The scalper's hotkeys (Shift with an arrow, off until turned on) and the
//! lock screen's own keys (Enter, Backspace and Escape) are handled by those
//! views' key handlers rather than bound, and are listed here for the
//! reader. So are the notice history's keys, which it reads while it has
//! the focus.
//! The ones that work all over the desk can be moved to the user's own keys
//! ([`OwnKeys`], kept in the desk's settings file).
//! `secondary` is Cmd on a Mac and Ctrl elsewhere.

use std::{collections::BTreeMap, rc::Rc};

use flinttrade_view::words::desk;
use gpui_kit::{
    Action, App, KeyBinding, KeyBindingContextPredicate, Keystroke, NoAction, OperatingSystem,
};

use crate::logbook;

gpui_kit::actions!(
    desk,
    [
        /// Locks the desk, when a PIN guards it.
        LockDesk,
        /// Opens the Settings window, or brings it to the front.
        OpenSettings,
        /// Presses the kill switch's first button: no new orders.
        StopNewOrders,
        /// Asks whether to quit the desk.
        QuitDesk,
        /// Closes the Settings window.
        CloseSettings,
        /// Hides the account's amounts, or shows them again.
        ToggleAmounts,
        /// Shows or hides the notice history.
        ToggleNotices,
        /// Opens the Journal window, or brings it to the front.
        OpenJournal,
        /// Closes the Journal window.
        CloseJournal,
        /// Opens the Automation window, or brings it to the front.
        OpenAutomation,
        /// Closes the Automation window.
        CloseAutomation,
        /// Opens the Evaluation window, or brings it to the front.
        OpenEvaluation,
        /// Closes the Evaluation window.
        CloseEvaluation,
        /// Opens the Strategies window, or brings it to the front.
        OpenStrategies,
        /// Closes the Strategies window.
        CloseStrategies,
        /// Opens the Learn window, or brings it to the front.
        OpenLearn,
        /// Closes the Learn window.
        CloseLearn,
        /// Closes the Live orders window.
        CloseLiveOrders,
        /// Opens the Studio window, or brings it to the front.
        OpenStudio,
        /// Closes the Studio window.
        CloseStudio,
    ]
);

/// The key context of the Settings window.
pub const SETTINGS_CONTEXT: &str = "DeskSettings";

/// The key context of the Journal window.
pub const JOURNAL_CONTEXT: &str = "DeskJournal";

/// The key context of the Automation window.
pub const AUTOMATION_CONTEXT: &str = "DeskAutomation";

/// The key context of the Evaluation window.
pub const EVALUATION_CONTEXT: &str = "DeskEvaluation";

/// The key context of the Strategies window.
pub const STRATEGIES_CONTEXT: &str = "DeskStrategies";

/// The key context of the Learn window.
pub const LEARN_CONTEXT: &str = "DeskLearn";

/// The key context of the Live orders window.
pub const LIVE_ORDERS_CONTEXT: &str = "DeskLiveOrders";

/// The key context of the Studio window.
pub const STUDIO_CONTEXT: &str = "DeskStudio";

/// One shortcut.
#[derive(Clone, Copy)]
pub struct Shortcut {
    /// The keys, as GPUI parses them: `secondary-shift-l`.
    pub keys: &'static str,
    /// What the keys do, in words.
    pub what: &'static str,
    /// The action the keys are bound to; `None` for keys a view handles
    /// itself, such as the lock screen's.
    pub action: Option<fn() -> Box<dyn Action>>,
    /// The key context the binding is limited to, if any.
    pub context: Option<&'static str>,
}

/// Every shortcut, in the order the Settings window lists them.
pub const SHORTCUTS: &[Shortcut] = &[
    Shortcut {
        keys: "secondary-,",
        what: desk::SHORTCUT_SETTINGS,
        action: Some(|| Box::new(OpenSettings)),
        context: None,
    },
    Shortcut {
        keys: "secondary-shift-j",
        what: desk::SHORTCUT_JOURNAL,
        action: Some(|| Box::new(OpenJournal)),
        context: None,
    },
    Shortcut {
        keys: "secondary-shift-a",
        what: desk::SHORTCUT_AUTOMATION,
        action: Some(|| Box::new(OpenAutomation)),
        context: None,
    },
    Shortcut {
        keys: "secondary-shift-e",
        what: desk::SHORTCUT_EVALUATION,
        action: Some(|| Box::new(OpenEvaluation)),
        context: None,
    },
    Shortcut {
        keys: "secondary-shift-s",
        what: desk::SHORTCUT_STRATEGIES,
        action: Some(|| Box::new(OpenStrategies)),
        context: None,
    },
    Shortcut {
        keys: "f1",
        what: desk::SHORTCUT_LEARN,
        action: Some(|| Box::new(OpenLearn)),
        context: None,
    },
    Shortcut {
        keys: "secondary-shift-u",
        what: desk::SHORTCUT_STUDIO,
        action: Some(|| Box::new(OpenStudio)),
        context: None,
    },
    Shortcut {
        keys: "secondary-shift-k",
        what: desk::SHORTCUT_KILL_STOP,
        action: Some(|| Box::new(StopNewOrders)),
        context: None,
    },
    Shortcut {
        keys: "secondary-shift-l",
        what: desk::SHORTCUT_LOCK,
        action: Some(|| Box::new(LockDesk)),
        context: None,
    },
    Shortcut {
        keys: "secondary-q",
        what: desk::SHORTCUT_QUIT,
        action: Some(|| Box::new(QuitDesk)),
        context: None,
    },
    Shortcut {
        keys: "secondary-shift-h",
        what: desk::SHORTCUT_HIDE_AMOUNTS,
        action: Some(|| Box::new(ToggleAmounts)),
        context: None,
    },
    Shortcut {
        keys: "secondary-shift-n",
        what: desk::SHORTCUT_NOTICES,
        action: Some(|| Box::new(ToggleNotices)),
        context: None,
    },
    Shortcut {
        keys: "escape",
        what: desk::SHORTCUT_CLOSE_SETTINGS,
        action: Some(|| Box::new(CloseSettings)),
        context: Some(SETTINGS_CONTEXT),
    },
    Shortcut {
        keys: "escape",
        what: desk::SHORTCUT_CLOSE_JOURNAL,
        action: Some(|| Box::new(CloseJournal)),
        context: Some(JOURNAL_CONTEXT),
    },
    Shortcut {
        keys: "escape",
        what: desk::SHORTCUT_CLOSE_AUTOMATION,
        action: Some(|| Box::new(CloseAutomation)),
        context: Some(AUTOMATION_CONTEXT),
    },
    Shortcut {
        keys: "escape",
        what: desk::SHORTCUT_CLOSE_EVALUATION,
        action: Some(|| Box::new(CloseEvaluation)),
        context: Some(EVALUATION_CONTEXT),
    },
    Shortcut {
        keys: "escape",
        what: desk::SHORTCUT_CLOSE_STRATEGIES,
        action: Some(|| Box::new(CloseStrategies)),
        context: Some(STRATEGIES_CONTEXT),
    },
    Shortcut {
        keys: "escape",
        what: desk::SHORTCUT_CLOSE_LEARN,
        action: Some(|| Box::new(CloseLearn)),
        context: Some(LEARN_CONTEXT),
    },
    Shortcut {
        keys: "escape",
        what: desk::SHORTCUT_CLOSE_LIVE_ORDERS,
        action: Some(|| Box::new(CloseLiveOrders)),
        context: Some(LIVE_ORDERS_CONTEXT),
    },
    Shortcut {
        keys: "escape",
        what: desk::SHORTCUT_CLOSE_STUDIO,
        action: Some(|| Box::new(CloseStudio)),
        context: Some(STUDIO_CONTEXT),
    },
    // The scalper reads these itself, only while hotkeys are on in
    // Settings; see crate::hotkeys.
    Shortcut {
        keys: "shift-up",
        what: desk::SHORTCUT_BUY_CALL,
        action: None,
        context: None,
    },
    Shortcut {
        keys: "shift-left",
        what: desk::SHORTCUT_SELL_CALL,
        action: None,
        context: None,
    },
    Shortcut {
        keys: "shift-down",
        what: desk::SHORTCUT_BUY_PUT,
        action: None,
        context: None,
    },
    Shortcut {
        keys: "shift-right",
        what: desk::SHORTCUT_SELL_PUT,
        action: None,
        context: None,
    },
    Shortcut {
        keys: "enter",
        what: desk::SHORTCUT_UNLOCK,
        action: None,
        context: None,
    },
    Shortcut {
        keys: "backspace",
        what: desk::SHORTCUT_REMOVE_DIGIT,
        action: None,
        context: None,
    },
    Shortcut {
        keys: "escape",
        what: desk::SHORTCUT_CLEAR_DIGITS,
        action: None,
        context: None,
    },
    // The notice history reads these itself while it has the focus; see
    // crate::notice_panel.
    Shortcut {
        keys: "up",
        what: desk::SHORTCUT_NOTICE_MOVE_UP,
        action: None,
        context: None,
    },
    Shortcut {
        keys: "down",
        what: desk::SHORTCUT_NOTICE_MOVE_DOWN,
        action: None,
        context: None,
    },
    Shortcut {
        keys: "enter",
        what: desk::SHORTCUT_NOTICE_OPEN,
        action: None,
        context: None,
    },
    Shortcut {
        keys: "r",
        what: desk::SHORTCUT_NOTICE_READ,
        action: None,
        context: None,
    },
    Shortcut {
        keys: "delete",
        what: desk::SHORTCUT_NOTICE_DISMISS,
        action: None,
        context: None,
    },
    Shortcut {
        keys: "escape",
        what: desk::SHORTCUT_NOTICE_CLOSE,
        action: None,
        context: None,
    },
];

/// The user's own keys, by [`Shortcut::name`].
pub type OwnKeys = BTreeMap<String, String>;

/// Keys that text boxes use, which no shortcut may take.
const TYPING: [&str; 7] = [
    "secondary-a",
    "secondary-c",
    "secondary-v",
    "secondary-x",
    "secondary-y",
    "secondary-z",
    "secondary-shift-z",
];

impl Shortcut {
    /// What it is saved under: its action's name.
    #[must_use]
    pub fn name(&self) -> Option<&'static str> {
        let name = (self.action?)().name();
        Some(name.strip_prefix("desk::").unwrap_or(name))
    }

    /// Whether the user can change its keys: those that work all over the
    /// desk. Esc closes each window, and some keys a view reads itself.
    #[must_use]
    pub fn editable(&self) -> bool {
        self.action.is_some() && self.context.is_none()
    }

    /// Its keys: the user's own where they chose some that can be used.
    #[must_use]
    pub fn keys_in<'a>(&self, own: &'a OwnKeys) -> &'a str {
        let chosen = self
            .name()
            .filter(|_| self.editable())
            .and_then(|name| own.get(name))
            .filter(|keys| parsed(keys).is_some());
        chosen.map_or(self.keys, String::as_str)
    }
}

/// `keys` as this computer reads them.
fn parsed(keys: &str) -> Option<Keystroke> {
    let here = if cfg!(target_os = "macos") {
        OperatingSystem::Mac
    } else if cfg!(target_os = "windows") {
        OperatingSystem::Windows
    } else {
        OperatingSystem::Linux
    };
    Keystroke::parse_with_os(keys, here)
        .ok()
        .filter(|stroke| !stroke.key.is_empty())
}

/// Whether two sets of keys are the same press here.
fn same(a: &str, b: &str) -> bool {
    matches!((parsed(a), parsed(b)), (Some(a), Some(b))
        if a.modifiers == b.modifiers && a.key == b.key)
}

/// The keys in `pressed` as they are saved, such as `ctrl-shift-h`. `None`
/// for a modifier pressed alone.
#[must_use]
pub fn keys_of(pressed: &Keystroke) -> Option<String> {
    let key = pressed.key.to_lowercase();
    if key.is_empty()
        || [
            "ctrl", "control", "alt", "shift", "cmd", "platform", "super", "fn", "function",
        ]
        .contains(&key.as_str())
    {
        return None;
    }
    let m = pressed.modifiers;
    let held = [
        (m.control, "ctrl-"),
        (m.alt, "alt-"),
        (m.platform, "cmd-"),
        (m.shift, "shift-"),
    ];
    let held: String = held.iter().filter(|(on, _)| *on).map(|(_, k)| *k).collect();
    Some(format!("{held}{key}"))
}

/// Why `keys` cannot be the shortcut `name`'s, in words; `None` when they
/// can.
#[must_use]
pub fn problem(keys: &str, name: &str, own: &OwnKeys) -> Option<String> {
    let Some(stroke) = parsed(keys) else {
        return Some(desk::KEYS_NEED_HELD.to_owned());
    };
    let m = stroke.modifiers;
    let number = stroke
        .key
        .strip_prefix('f')
        .and_then(|n| n.parse::<u8>().ok());
    let alone = number.is_some_and(|n| (1..=12).contains(&n));
    if !(m.control || m.alt || m.platform || alone) {
        return Some(desk::KEYS_NEED_HELD.to_owned());
    }
    if TYPING.iter().any(|&typing| same(typing, keys)) {
        return Some(desk::KEYS_FOR_TYPING.to_owned());
    }
    SHORTCUTS
        .iter()
        .filter(|s| s.name() != Some(name))
        .find(|s| same(s.keys_in(own), keys))
        .map(|s| desk::keys_taken(s.what))
}

/// Binds every shortcut in [`SHORTCUTS`] that has an action, on the user's
/// own keys where they chose some.
pub fn bind(own: &OwnKeys, cx: &mut App) {
    for shortcut in SHORTCUTS {
        let Some(make) = shortcut.action else {
            continue;
        };
        bind_one(shortcut.keys_in(own), make(), shortcut.context, cx);
    }
}

/// Moves the shortcuts from the keys in `before` to those in `now`. Keys
/// no longer used do nothing; later bindings win over earlier ones.
pub fn rebind(before: &OwnKeys, now: &OwnKeys, cx: &mut App) {
    for shortcut in SHORTCUTS.iter().filter(|s| s.editable()) {
        let keys = shortcut.keys_in(before);
        if !same(keys, shortcut.keys_in(now)) {
            bind_one(keys, Box::new(NoAction), None, cx);
        }
    }
    bind(now, cx);
}

fn bind_one(keys: &str, action: Box<dyn Action>, context: Option<&str>, cx: &mut App) {
    let context = context
        .and_then(|c| KeyBindingContextPredicate::parse(c).ok())
        .map(Rc::new);
    match KeyBinding::load(keys, action, context, false, None, cx) {
        Ok(binding) => cx.bind_keys([binding]),
        Err(e) => logbook::note(&format!("shortcuts: cannot bind {keys} ({e})")),
    }
}

/// `keys` as a person reads them: `Ctrl+Shift+L`, or `Cmd+Shift+L` on a Mac.
#[must_use]
pub fn display(keys: &str, mac: bool) -> String {
    keys.split('-')
        .enumerate()
        .map(|(i, part)| match part {
            // "secondary-," splits into "secondary" and ","; "-" itself
            // would split into two empty parts, which no shortcut uses.
            "secondary" => if mac { "Cmd" } else { "Ctrl" }.to_owned(),
            "cmd" | "platform" => "Cmd".to_owned(),
            "ctrl" => "Ctrl".to_owned(),
            "alt" => if mac { "Option" } else { "Alt" }.to_owned(),
            "shift" => "Shift".to_owned(),
            "escape" => "Esc".to_owned(),
            "enter" => "Enter".to_owned(),
            "backspace" => "Backspace".to_owned(),
            "delete" => "Delete".to_owned(),
            "space" => "Space".to_owned(),
            "tab" => "Tab".to_owned(),
            "up" => "Up".to_owned(),
            "down" => "Down".to_owned(),
            "left" => "Left".to_owned(),
            "right" => "Right".to_owned(),
            // A letter, or F1 to F12.
            other if i > 0 || other.len() <= 3 => other.to_uppercase(),
            other => other.to_owned(),
        })
        .collect::<Vec<_>>()
        .join("+")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shortcut for `action`, if the table binds one.
    fn keys_for(action: &dyn Action) -> Option<&'static str> {
        SHORTCUTS
            .iter()
            .find(|s| s.action.is_some_and(|make| make().name() == action.name()))
            .map(|s| s.keys)
    }

    #[::core::prelude::v1::test]
    fn every_desk_action_is_in_the_table() {
        let listed: Vec<&str> = SHORTCUTS
            .iter()
            .filter_map(|s| s.action.map(|make| make().name()))
            .collect();
        let registered: Vec<&str> = gpui_kit::generate_list_of_all_registered_actions()
            .map(|a| a.name)
            .filter(|name| name.starts_with("desk::"))
            .collect();
        assert!(!registered.is_empty());
        for name in &registered {
            assert!(listed.contains(name), "{name} has no shortcut in the table");
        }
        for name in &listed {
            assert!(registered.contains(name), "{name} is not a desk action");
        }
    }

    #[::core::prelude::v1::test]
    fn every_shortcut_parses_and_says_what_it_does() {
        for s in SHORTCUTS {
            assert!(!s.what.is_empty());
            for os in [
                gpui_kit::OperatingSystem::Linux,
                gpui_kit::OperatingSystem::Mac,
                gpui_kit::OperatingSystem::Windows,
            ] {
                for stroke in s.keys.split(' ') {
                    assert!(
                        gpui_kit::Keystroke::parse_with_os(stroke, os).is_ok(),
                        "{} does not parse",
                        s.keys
                    );
                }
            }
            if let Some(context) = s.context {
                assert!(KeyBindingContextPredicate::parse(context).is_ok());
            }
        }
        // No two bound shortcuts share keys in the same context.
        let bound: Vec<_> = SHORTCUTS
            .iter()
            .filter(|s| s.action.is_some())
            .map(|s| (s.keys, s.context))
            .collect();
        assert!(
            bound
                .iter()
                .enumerate()
                .all(|(i, a)| !bound[i + 1..].contains(a))
        );
    }

    #[::core::prelude::v1::test]
    fn a_shortcut_takes_the_users_keys_and_falls_back_on_its_own() {
        let journal = SHORTCUTS
            .iter()
            .find(|s| s.name() == Some("OpenJournal"))
            .expect("the journal's");
        let own = |keys: &str| OwnKeys::from([("OpenJournal".to_owned(), keys.to_owned())]);
        assert_eq!(journal.keys_in(&OwnKeys::new()), "secondary-shift-j");
        assert_eq!(journal.keys_in(&own("alt-j")), "alt-j");
        // A file edited by hand into nonsense keeps the usual keys.
        assert_eq!(journal.keys_in(&own("")), "secondary-shift-j");
        // Esc stays what closes a window.
        let close = SHORTCUTS.iter().find(|s| s.context.is_some());
        assert!(close.is_some_and(|s| !s.editable()));
    }

    #[::core::prelude::v1::test]
    fn keys_already_in_use_or_used_for_typing_are_refused() {
        let none = OwnKeys::new();
        assert_eq!(problem("alt-j", "OpenJournal", &none), None);
        assert_eq!(problem("f2", "OpenJournal", &none), None);
        // Its own keys again.
        assert_eq!(problem("secondary-shift-j", "OpenJournal", &none), None);
        for keys in ["j", "shift-j", "shift-up", "escape", "f20"] {
            assert_eq!(
                problem(keys, "OpenJournal", &none).as_deref(),
                Some(desk::KEYS_NEED_HELD),
                "{keys}"
            );
        }
        assert_eq!(
            problem("secondary-c", "OpenJournal", &none).as_deref(),
            Some(desk::KEYS_FOR_TYPING)
        );
        assert_eq!(
            problem("secondary-shift-k", "OpenJournal", &none),
            Some(desk::keys_taken(desk::SHORTCUT_KILL_STOP))
        );
        // Keys another shortcut left are free; the ones it took are not.
        let moved = OwnKeys::from([("StopNewOrders".to_owned(), "alt-k".to_owned())]);
        assert_eq!(problem("secondary-shift-k", "OpenJournal", &moved), None);
        assert!(problem("alt-k", "OpenJournal", &moved).is_some());
    }

    #[::core::prelude::v1::test]
    fn what_was_pressed_is_saved_as_keys_that_parse() {
        for keys in ["ctrl-shift-h", "alt-j", "f2", "ctrl-,"] {
            let stroke = parsed(keys).expect("keys");
            assert_eq!(keys_of(&stroke).as_deref(), Some(keys));
        }
        let mut alone = parsed("ctrl-shift-h").expect("keys");
        alone.key = "shift".to_owned();
        assert_eq!(keys_of(&alone), None);
    }

    #[::core::prelude::v1::test]
    fn the_lock_and_settings_shortcuts_are_the_expected_keys() {
        assert_eq!(keys_for(&LockDesk), Some("secondary-shift-l"));
        assert_eq!(keys_for(&OpenSettings), Some("secondary-,"));
        assert_eq!(keys_for(&QuitDesk), Some("secondary-q"));
        assert_eq!(keys_for(&ToggleNotices), Some("secondary-shift-n"));
    }

    #[::core::prelude::v1::test]
    fn keys_read_the_platform_way() {
        assert_eq!(display("secondary-shift-l", false), "Ctrl+Shift+L");
        assert_eq!(display("secondary-shift-l", true), "Cmd+Shift+L");
        assert_eq!(display("secondary-,", false), "Ctrl+,");
        assert_eq!(display("secondary-,", true), "Cmd+,");
        assert_eq!(display("secondary-q", false), "Ctrl+Q");
        assert_eq!(display("escape", false), "Esc");
        assert_eq!(display("enter", true), "Enter");
        assert_eq!(display("backspace", false), "Backspace");
        assert_eq!(display("delete", false), "Delete");
        assert_eq!(display("secondary-shift-n", true), "Cmd+Shift+N");
        assert_eq!(display("r", false), "R");
        assert_eq!(display("alt-x", true), "Option+X");
        assert_eq!(display("shift-up", false), "Shift+Up");
        assert_eq!(display("shift-right", true), "Shift+Right");
    }
}
