//! How a screen's presses reach whoever runs it.
//!
//! On the desk the screens sit inside another window toolkit, so what the
//! user picks goes over NSH's host channel ([`nsh_core::prelude::host_post`]).
//! A root that runs in the same process as the screens (the phone, web,
//! Windows, macOS, Linux and terminal builds) has no such host: it calls
//! [`answer_here`] once and is told the same names and the same data
//! directly.
//!
//! What is said is the same either way, so a screen never knows which of
//! the two it is talking to.

use nsh_core::JsonValue;
use nsh_core::prelude::*;
use std::rc::Rc;

/// Who is told: the post's name and its data.
type Listener = Rc<dyn Fn(&str, JsonValue)>;

/// The surface's own listener, when its root runs in this process.
#[derive(Clone, Default)]
struct Local(Option<Listener>);

/// Tells `listener` every post of this surface's screens instead of the
/// host channel. The last call wins.
pub fn answer_here(listener: impl Fn(&str, JsonValue) + 'static) {
    global::<Local>().set(Local(Some(Rc::new(listener))));
}

/// Says `name` with `data` to this process's own root, else to the host.
pub(crate) fn tell(name: &'static str, data: JsonValue) {
    let here = untracked(|| global::<Local>().with(|Local(listener)| listener.clone()));
    match here {
        Some(listener) => listener(name, data),
        None => host_post(name, data),
    }
}
