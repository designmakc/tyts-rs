use super::*;

fn release() -> Update {
    Update {
        version: "1.2.3".into(),
        file: tyts_core::Pinned {
            size: 50_100_000,
            url: String::new(),
            sha256: String::new(),
        },
    }
}

pub fn ready(updates: &mut Updates) {
    updates.status = Status::Ready(Package {
        file: PathBuf::new(),
        release: release(),
    });
}

pub fn offer(updates: &mut Updates) {
    updates.checked(false, Ok(Some(release())));
}

#[test]
fn later_dismisses_an_offer_and_a_cancelled_quit_never_starts_an_update() {
    let mut updates = Updates::default();
    offer(&mut updates);
    updates.dismiss();
    assert!(matches!(updates.status, Status::Idle));
    updates.status = Status::Restart(Package {
        file: PathBuf::new(),
        release: release(),
    });
    updates.stay();
    assert!(matches!(updates.status, Status::Ready(_)));
    updates.dismiss();
    assert!(matches!(updates.status, Status::Idle));
}

#[test]
fn only_one_automatic_check_in_a_day_even_across_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("last");
    let now = 1_800_000_000;
    assert!(due(&path, now));
    stamp(&path, now).unwrap();
    assert!(!due(&path, now));
    assert!(!due(&path, now + DAY - 1));
    assert!(due(&path, now + DAY));
    assert!(due(&path, now - DAY * 2));
    std::fs::write(&path, b"broken").unwrap();
    assert!(due(&path, now));
}

#[test]
fn a_failed_automatic_check_stays_quiet() {
    let mut updates = Updates::default();
    updates.checked(true, Err(DownloadError::Offline));
    assert!(matches!(updates.status, Status::Idle));
    updates.checked(false, Err(DownloadError::Offline));
    assert!(matches!(updates.status, Status::Failed(_)));
    updates.checked(false, Ok(None));
    assert!(matches!(updates.status, Status::Current));
    updates.checked(true, Ok(None));
    assert!(matches!(updates.status, Status::Idle));
}
