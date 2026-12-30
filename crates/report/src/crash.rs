//! Records a crash of FlintTrade's own code: which program, and where.

use std::panic::PanicHookInfo;
use std::path::PathBuf;

use crate::facts::{App, Facts, place};
use crate::reports::Reports;

/// From now on, a panic in this program leaves a report in `folder`, unless
/// the user chose never to send any. The hook set before still runs.
///
/// The panic's message is never read: it could hold an order, a symbol or a
/// path. A crash that ends the program at once, such as one inside a graphics
/// driver, leaves nothing.
pub fn record_crashes(app: App, folder: PathBuf) {
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info: &PanicHookInfo<'_>| {
        let place = info
            .location()
            .map(|location| place(location.file(), location.line()));
        // A disk that can't be written must not hide the crash itself.
        let _ = Reports::at(folder.clone()).crashed(Facts {
            crash: Some(app),
            place,
            ..Facts::default()
        });
        before(info);
    }));
}
