//! The daily backup: made once a day, and never in the way.

use std::fs;

use flinttrade_host::daily_backup::DailyBackup;
use flinttrade_store::Workspace;
use flinttrade_store::backup::{Backups, Choices, Reason, SecretString};

#[tokio::test]
async fn the_daily_backup_is_made_once_and_only_when_set_up() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("flinttrade");
    let drive = dir.path().join("drive");
    fs::create_dir_all(&root).expect("workspace");
    fs::create_dir_all(&drive).expect("drive");
    fs::write(root.join("notes.txt"), "mine").expect("notes");
    let backups = || Backups::new(&Workspace::at(&root).expect("workspace"), None);
    let daily = DailyBackup::with(backups());
    assert!(daily.look().await.is_none());

    let choices = Choices {
        folder: Some(drive.clone()),
        ..Choices::default()
    };
    backups()
        .set_up_with(&SecretString::from("monsoon ledger 2026"), choices, 4)
        .expect("set up");
    // The drive is away: the host starts all the same.
    fs::rename(&drive, dir.path().join("away")).expect("unplug");
    daily.before_start().await;
    assert!(backups().last_try().expect("tried").error.is_some());

    fs::rename(dir.path().join("away"), &drive).expect("plug in");
    let made = daily.look().await.expect("made");
    assert_eq!(made.files, 1);
    assert!(daily.look().await.is_none());
    let list = backups().list().expect("list");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].reason, Reason::Daily);
}
