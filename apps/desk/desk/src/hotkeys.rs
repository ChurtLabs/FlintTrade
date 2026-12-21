//! The scalper's hotkeys: Shift with an arrow key buys or sells the call or
//! the put on the scalper's own strikes.
//!
//! They are off until turned on in Settings, Shortcuts. A key held down
//! sends one order, not one per repeat. The scalper widget reads the key
//! itself (these keys are not bound actions, so they reach a text field
//! unchanged) and sends the order through the desk's one order function,
//! which in Practice sends it to the engine's Practice account and
//! otherwise sends nothing.

use flinttrade_core::codes::{OptionKind, Side};
use flinttrade_view::words::desk;
use gpui_kit::Keystroke;

/// One hotkey.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hotkey {
    /// The keys, as GPUI parses them.
    pub keys: &'static str,
    /// The key GPUI reports, without the modifier.
    pub key: &'static str,
    /// Which option.
    pub kind: OptionKind,
    /// Buy or sell.
    pub side: Side,
    /// What the keys do, in words.
    pub what: &'static str,
}

/// Every scalper hotkey.
pub const SCALPER_HOTKEYS: [Hotkey; 4] = [
    Hotkey {
        keys: "shift-up",
        key: "up",
        kind: OptionKind::Call,
        side: Side::Buy,
        what: desk::SHORTCUT_BUY_CALL,
    },
    Hotkey {
        keys: "shift-left",
        key: "left",
        kind: OptionKind::Call,
        side: Side::Sell,
        what: desk::SHORTCUT_SELL_CALL,
    },
    Hotkey {
        keys: "shift-down",
        key: "down",
        kind: OptionKind::Put,
        side: Side::Buy,
        what: desk::SHORTCUT_BUY_PUT,
    },
    Hotkey {
        keys: "shift-right",
        key: "right",
        kind: OptionKind::Put,
        side: Side::Sell,
        what: desk::SHORTCUT_SELL_PUT,
    },
];

/// The hotkey for `kind` and `side`.
#[must_use]
pub fn hotkey_for(kind: OptionKind, side: Side) -> &'static Hotkey {
    SCALPER_HOTKEYS
        .iter()
        .find(|h| h.kind == kind && h.side == side)
        .unwrap_or(&SCALPER_HOTKEYS[0])
}

/// The order a key press asks for, if any: only when hotkeys are on, only
/// Shift with an arrow and no other modifier, and never a key the system
/// repeats while it is held.
#[must_use]
pub fn hotkey_order(
    enabled: bool,
    keystroke: &Keystroke,
    is_held: bool,
) -> Option<(OptionKind, Side)> {
    if !enabled || is_held {
        return None;
    }
    let m = &keystroke.modifiers;
    if !m.shift || m.control || m.alt || m.platform || m.function {
        return None;
    }
    SCALPER_HOTKEYS
        .iter()
        .find(|h| h.key == keystroke.key)
        .map(|h| (h.kind, h.side))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shortcuts::SHORTCUTS;

    fn press(keys: &'static str) -> Keystroke {
        Keystroke::parse(keys).expect("keystroke")
    }

    #[::core::prelude::v1::test]
    fn shift_and_an_arrow_buy_and_sell_the_call_and_the_put() {
        assert_eq!(
            hotkey_order(true, &press("shift-up"), false),
            Some((OptionKind::Call, Side::Buy))
        );
        assert_eq!(
            hotkey_order(true, &press("shift-left"), false),
            Some((OptionKind::Call, Side::Sell))
        );
        assert_eq!(
            hotkey_order(true, &press("shift-down"), false),
            Some((OptionKind::Put, Side::Buy))
        );
        assert_eq!(
            hotkey_order(true, &press("shift-right"), false),
            Some((OptionKind::Put, Side::Sell))
        );
        for h in SCALPER_HOTKEYS {
            assert_eq!(hotkey_for(h.kind, h.side), &h);
            assert_eq!(press(h.keys).key, h.key);
        }
    }

    #[::core::prelude::v1::test]
    fn hotkeys_are_off_by_default_and_ignore_repeats_and_other_keys() {
        // Off: nothing.
        assert_eq!(hotkey_order(false, &press("shift-up"), false), None);
        // A key the system repeats while held: nothing.
        assert_eq!(hotkey_order(true, &press("shift-up"), true), None);
        // An arrow alone, another modifier with it, or another key: nothing.
        for keys in [
            "up",
            "left",
            "ctrl-shift-up",
            "alt-shift-down",
            "cmd-shift-left",
            "shift-a",
            "shift-pageup",
        ] {
            assert_eq!(hotkey_order(true, &press(keys), false), None, "{keys}");
        }
        assert!(!crate::settings::Prefs::default().scalper_hotkeys);
    }

    #[::core::prelude::v1::test]
    fn the_shortcut_list_shows_every_hotkey_unbound() {
        for h in SCALPER_HOTKEYS {
            let listed = SHORTCUTS
                .iter()
                .find(|s| s.keys == h.keys)
                .unwrap_or_else(|| panic!("{} is not in the shortcut list", h.keys));
            assert_eq!(listed.what, h.what);
            // Read by the scalper itself, so they are never bound actions.
            assert!(listed.action.is_none());
        }
    }
}
