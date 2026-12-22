//! The scalper's hotkeys: Shift with an arrow key buys or sells the call or
//! the put on the scalper's own strikes.
//!
//! They are off until turned on in Settings, Shortcuts. A key held down
//! sends one order, not one per repeat. The scalper's NSH screen reads the
//! key itself while it has the keyboard
//! ([`flinttrade_screens::tracking::scalper::hotkey`]; these keys are not
//! bound actions, so they reach a text field unchanged) and asks the
//! widget, which sends the order through the desk's one order function
//! only while the hotkeys are on. In Practice the order function sends it
//! to the engine's Practice account and otherwise sends nothing.

use flinttrade_core::codes::{OptionKind, Side};
use flinttrade_view::words::desk;

/// One hotkey.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hotkey {
    /// The keys, as GPUI parses them.
    pub keys: &'static str,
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
        kind: OptionKind::Call,
        side: Side::Buy,
        what: desk::SHORTCUT_BUY_CALL,
    },
    Hotkey {
        keys: "shift-left",
        kind: OptionKind::Call,
        side: Side::Sell,
        what: desk::SHORTCUT_SELL_CALL,
    },
    Hotkey {
        keys: "shift-down",
        kind: OptionKind::Put,
        side: Side::Buy,
        what: desk::SHORTCUT_BUY_PUT,
    },
    Hotkey {
        keys: "shift-right",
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shortcuts::SHORTCUTS;

    #[::core::prelude::v1::test]
    fn the_screen_reads_each_hotkey_as_the_list_names_it() {
        use flinttrade_screens::tracking::scalper::{Leg, Modifiers, Side as ScreenSide, hotkey};
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        for h in SCALPER_HOTKEYS {
            assert_eq!(hotkey_for(h.kind, h.side), &h);
            // The web's name of the arrow, as NSH reports it.
            let arrow = h.keys.strip_prefix("shift-").expect("Shift and a key");
            let web = format!("Arrow{}{}", arrow[..1].to_uppercase(), &arrow[1..]);
            let leg = match h.kind {
                OptionKind::Call => Leg::Call,
                OptionKind::Put => Leg::Put,
            };
            let side = match h.side {
                Side::Buy => ScreenSide::Buy,
                Side::Sell => ScreenSide::Sell,
            };
            assert_eq!(
                hotkey(true, &web, shift, false),
                Some((leg, side)),
                "{}",
                h.keys
            );
            // Off, or a key the system repeats while held: nothing.
            assert_eq!(hotkey(false, &web, shift, false), None);
            assert_eq!(hotkey(true, &web, shift, true), None);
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
