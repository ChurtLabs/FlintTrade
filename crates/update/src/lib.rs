//! New versions of FlintTrade: found on GitHub, proved, installed, and undone.
//!
//! Nothing is installed unless the user asks. The steps are:
//!
//! 1. [`Updates::look`] asks GitHub for a later release.
//! 2. [`Updates::prepare`] downloads its installer, and this version's own as
//!    the way back. An installer counts only with GitHub's proof
//!    ([`proof`]) that this repository's release workflow built it from that
//!    version's tag. FlintTrade holds no signing key.
//! 3. [`Updates::begin`] starts a helper, a copy of the running engine, and
//!    the desk closes.
//! 4. The helper ([`helper::finish`]) saves the workspace, makes the user's
//!    encrypted backup, installs, and opens the new version. If that does not
//!    start, the helper puts the old version and its files back.
//!
//! Going back a version later is the same job, the other way round.
//!
//! The order rules and charges change more often than FlintTrade does, so
//! [`rules`] brings newer tables of them on their own, with the same proof.
//! [`notices`] brings warnings about a version that is not safe to use.

pub mod helper;
pub mod machine;
pub mod notices;
pub mod proof;
mod published;
mod release;
pub mod rules;
mod state;
mod updates;

pub use machine::Package;
pub use release::Found;
pub use state::Settings;
pub use state::{Installed, Job, Kept, Outcome, Result as Ended, Stage};
pub use updates::{HELPER_ARGUMENT, UpdateError, Updates};
