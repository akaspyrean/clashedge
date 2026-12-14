//! Fault-injection checks for the launcher update transaction.
//!
//! These simulate every kill point of the journal state machine and assert
//! that the next start recovers to a runnable state (never a mixed or missing
//! App/launcher). They run both as regular `cargo test` cases and from the
//! packaged executable (`ClashEdge.exe --test-recovery`), so the real release
//! artifact is verified, not only the source tree.

#![cfg(windows)]

use crate::data::{rebase, sync_default_data};
use crate::hash::sha256_file;
use crate::junction::{ensure_data_junction, validate_junction_target};
use crate::platform::{acquire_launcher_gate, is_inner_app_running};
use crate::update::{
    app_dir_valid, journal_state, recover_interrupted_update, transaction_id, write_journal,
    write_journal_state, Journal,
};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

struct Check {
    total: u32,
    failures: u32,
}

impl Check {
    fn new() -> Self {
        Check {
            total: 0,
            failures: 0,
        }
    }

    fn check(&mut self, name: &str, ok: bool) {
        self.total += 1;
        if !ok {
            self.failures += 1;
        }
        let _ = writeln!(
            std::io::stdout(),
            "{}. {name}: {}",
            self.total,
            if ok { "PASS" } else { "FAIL" }
        );
    }
}

fn test_root(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "clashedge-launcher-test-{tag}-{}",
        transaction_id()
    ));
    fs::create_dir_all(dir.join("Data")).unwrap();
    let exe = dir.join("App").join("ClashEdge").join("ClashEdge.exe");
    fs::create_dir_all(exe.parent().unwrap()).unwrap();
    fs::write(exe, "dummy").unwrap();
    dir
}

fn cleanup(dir: &Path) {
    let _ = fs::remove_dir_all(dir);
}

fn read_text(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok()
}

fn pending(c: &mut Check) {
    let root = test_root("pending");
    fs::create_dir_all(root.join("Data").join("update-staging")).unwrap();
    fs::write(
        root.join("Data")
            .join("update-staging")
            .join("pending.json"),
        "{}",
    )
    .unwrap();
    write_journal_state(&root, "pending").unwrap();
    recover_interrupted_update(&root, true);
    c.check("pending: app valid", app_dir_valid(&root));
    c.check(
        "pending: staging cleaned",
        !root.join("Data").join("update-staging").exists(),
    );
    c.check("pending: journal cleared", journal_state(&root).is_empty());
    cleanup(&root);
}

fn verified(c: &mut Check) {
    let root = test_root("verified");
    write_journal_state(&root, "verified").unwrap();
    recover_interrupted_update(&root, true);
    c.check("verified: app valid", app_dir_valid(&root));
    c.check("verified: journal cleared", journal_state(&root).is_empty());
    cleanup(&root);
}

fn swapping_valid(c: &mut Check) {
    let root = test_root("swapping-valid");
    let backup = root.join(format!("App.old-{}", transaction_id()));
    let backup_exe = backup.join("ClashEdge").join("ClashEdge.exe");
    fs::create_dir_all(backup_exe.parent().unwrap()).unwrap();
    fs::write(&backup_exe, "old").unwrap();
    write_journal_state(&root, "swapping").unwrap();
    recover_interrupted_update(&root, true);
    c.check("swapping-valid: app valid", app_dir_valid(&root));
    c.check("swapping-valid: backup removed", !backup.exists());
    c.check(
        "swapping-valid: journal cleared",
        journal_state(&root).is_empty(),
    );
    cleanup(&root);
}

fn swapping_invalid(c: &mut Check) {
    let root = test_root("swapping-invalid");
    fs::remove_dir_all(root.join("App")).unwrap();
    let backup = root.join(format!("App.old-{}", transaction_id()));
    let old_exe = backup.join("ClashEdge").join("ClashEdge.exe");
    fs::create_dir_all(old_exe.parent().unwrap()).unwrap();
    fs::write(&old_exe, "restored").unwrap();
    write_journal_state(&root, "swapping").unwrap();
    recover_interrupted_update(&root, true);
    c.check("swapping-invalid: app restored", app_dir_valid(&root));
    c.check(
        "swapping-invalid: journal cleared",
        journal_state(&root).is_empty(),
    );
    cleanup(&root);
}

fn swapping_nobackup(c: &mut Check) {
    let root = test_root("swapping-nobackup");
    write_journal_state(&root, "swapping").unwrap();
    recover_interrupted_update(&root, true);
    c.check("swapping-nobackup: app valid", app_dir_valid(&root));
    c.check(
        "swapping-nobackup: journal cleared",
        journal_state(&root).is_empty(),
    );
    cleanup(&root);
}

fn committed(c: &mut Check) {
    let root = test_root("committed");
    write_journal_state(&root, "committed").unwrap();
    recover_interrupted_update(&root, true);
    c.check("committed: app valid", app_dir_valid(&root));
    c.check(
        "committed: journal cleared",
        journal_state(&root).is_empty(),
    );
    cleanup(&root);
}

fn no_journal(c: &mut Check) {
    let root = test_root("nojournal");
    recover_interrupted_update(&root, true);
    c.check("nojournal: app valid", app_dir_valid(&root));
    cleanup(&root);
}

fn launcher_stage(c: &mut Check) {
    let root = test_root("l1-stage");
    let root_exe = root.join("ClashEdge.exe");
    fs::write(&root_exe, "old-launcher").unwrap();
    let staged_new = root.join("ClashEdge.exe.new-111");
    fs::write(&staged_new, "new-launcher").unwrap();
    write_journal(
        &root,
        &Journal {
            state: "launcher-stage".into(),
            launcher_new: Some(staged_new.to_string_lossy().into_owned()),
            launcher_sha: Some(sha256_file(&staged_new).unwrap()),
            ..Default::default()
        },
    )
    .unwrap();
    recover_interrupted_update(&root, true);
    c.check("T-l1: root exe exists", root_exe.is_file());
    c.check(
        "T-l1: root content kept",
        read_text(&root_exe).as_deref() == Some("old-launcher"),
    );
    c.check("T-l1: new residue cleaned", !staged_new.exists());
    c.check("T-l1: journal cleared", journal_state(&root).is_empty());
    cleanup(&root);
}

fn launcher_swap_old_no_new(c: &mut Check) {
    let root = test_root("l2-swapold-no-new");
    let root_exe = root.join("ClashEdge.exe");
    let staged_old = root.join("ClashEdge.exe.old-222");
    fs::write(&staged_old, "old-launcher").unwrap();
    write_journal(
        &root,
        &Journal {
            state: "launcher-swap-old".into(),
            launcher_old: Some(staged_old.to_string_lossy().into_owned()),
            launcher_new: Some(
                root.join("ClashEdge.exe.new-222")
                    .to_string_lossy()
                    .into_owned(),
            ),
            ..Default::default()
        },
    )
    .unwrap();
    recover_interrupted_update(&root, true);
    c.check("T-l2: root exe exists", root_exe.is_file());
    c.check(
        "T-l2: old restored",
        read_text(&root_exe).as_deref() == Some("old-launcher"),
    );
    c.check("T-l2: old consumed", !staged_old.exists());
    c.check("T-l2: journal cleared", journal_state(&root).is_empty());
    cleanup(&root);
}

fn launcher_swap_old_both(c: &mut Check) {
    let root = test_root("l3-swapold-both");
    let root_exe = root.join("ClashEdge.exe");
    let staged_old = root.join("ClashEdge.exe.old-333");
    let staged_new = root.join("ClashEdge.exe.new-333");
    fs::write(&staged_old, "old-launcher").unwrap();
    fs::write(&staged_new, "new-launcher").unwrap();
    write_journal(
        &root,
        &Journal {
            state: "launcher-swap-old".into(),
            launcher_old: Some(staged_old.to_string_lossy().into_owned()),
            launcher_new: Some(staged_new.to_string_lossy().into_owned()),
            launcher_sha: Some(sha256_file(&staged_new).unwrap()),
            ..Default::default()
        },
    )
    .unwrap();
    recover_interrupted_update(&root, true);
    c.check("T-l3: root exe exists", root_exe.is_file());
    c.check(
        "T-l3: new promoted",
        read_text(&root_exe).as_deref() == Some("new-launcher"),
    );
    c.check("T-l3: old cleaned", !staged_old.exists());
    c.check("T-l3: journal cleared", journal_state(&root).is_empty());
    cleanup(&root);
}

fn launcher_truncated_new(c: &mut Check) {
    let root = test_root("l4-truncated-new");
    let root_exe = root.join("ClashEdge.exe");
    fs::write(&root_exe, "old-launcher").unwrap();
    let staged_old = root.join("ClashEdge.exe.old-444");
    let staged_new = root.join("ClashEdge.exe.new-444");
    fs::write(&staged_old, "old-launcher").unwrap();
    fs::write(&staged_new, "new").unwrap();
    write_journal(
        &root,
        &Journal {
            state: "launcher-swap-old".into(),
            launcher_old: Some(staged_old.to_string_lossy().into_owned()),
            launcher_new: Some(staged_new.to_string_lossy().into_owned()),
            launcher_sha: Some(sha256_file(&staged_new).unwrap()),
            ..Default::default()
        },
    )
    .unwrap();
    recover_interrupted_update(&root, true);
    c.check("T-l4: root exe exists", root_exe.is_file());
    c.check(
        "T-l4: root unchanged",
        read_text(&root_exe).as_deref() == Some("old-launcher"),
    );
    c.check("T-l4: new residue cleaned", !staged_new.exists());
    c.check("T-l4: journal cleared", journal_state(&root).is_empty());
    cleanup(&root);
}

fn launcher_swap_new_done(c: &mut Check) {
    let root = test_root("l5-swapnew-done");
    let root_exe = root.join("ClashEdge.exe");
    fs::write(&root_exe, "new-launcher").unwrap();
    let staged_old = root.join("ClashEdge.exe.old-555");
    let staged_new = root.join("ClashEdge.exe.new-555");
    fs::write(&staged_old, "old-launcher").unwrap();
    write_journal(
        &root,
        &Journal {
            state: "launcher-swap-old".into(),
            launcher_old: Some(staged_old.to_string_lossy().into_owned()),
            launcher_new: Some(staged_new.to_string_lossy().into_owned()),
            ..Default::default()
        },
    )
    .unwrap();
    recover_interrupted_update(&root, true);
    c.check("T-l5: root exe exists", root_exe.is_file());
    c.check(
        "T-l5: new kept",
        read_text(&root_exe).as_deref() == Some("new-launcher"),
    );
    c.check("T-l5: old cleaned", !staged_old.exists());
    c.check("T-l5: journal cleared", journal_state(&root).is_empty());
    cleanup(&root);
}

fn launcher_commit(c: &mut Check) {
    let root = test_root("l6-commit");
    let root_exe = root.join("ClashEdge.exe");
    fs::write(&root_exe, "new-launcher").unwrap();
    let staged_old = root.join("ClashEdge.exe.old-666");
    let staged_new = root.join("ClashEdge.exe.new-666");
    fs::write(&staged_old, "old-launcher").unwrap();
    fs::write(&staged_new, "garbage").unwrap();
    write_journal(
        &root,
        &Journal {
            state: "launcher-commit".into(),
            launcher_old: Some(staged_old.to_string_lossy().into_owned()),
            ..Default::default()
        },
    )
    .unwrap();
    recover_interrupted_update(&root, true);
    c.check("T-l6: root exe exists", root_exe.is_file());
    c.check(
        "T-l6: new kept",
        read_text(&root_exe).as_deref() == Some("new-launcher"),
    );
    c.check("T-l6: old cleaned", !staged_old.exists());
    c.check("T-l6: new residue cleaned", !staged_new.exists());
    c.check("T-l6: journal cleared", journal_state(&root).is_empty());
    cleanup(&root);
}

fn launcher_combined(c: &mut Check) {
    let root = test_root("l7-app-committed");
    let root_exe = root.join("ClashEdge.exe");
    let staged_old = root.join("ClashEdge.exe.old-777");
    fs::write(&staged_old, "old-launcher").unwrap();
    write_journal(
        &root,
        &Journal {
            state: "launcher-swap-old".into(),
            launcher_old: Some(staged_old.to_string_lossy().into_owned()),
            launcher_new: Some(
                root.join("ClashEdge.exe.new-777")
                    .to_string_lossy()
                    .into_owned(),
            ),
            ..Default::default()
        },
    )
    .unwrap();
    recover_interrupted_update(&root, true);
    c.check("T-l7: app valid", app_dir_valid(&root));
    c.check("T-l7: root exe exists", root_exe.is_file());
    c.check(
        "T-l7: root content",
        read_text(&root_exe).as_deref() == Some("old-launcher"),
    );
    c.check("T-l7: journal cleared", journal_state(&root).is_empty());
    cleanup(&root);
}

fn launcher_corrupt_new(c: &mut Check) {
    let root = test_root("l8-corrupt-new");
    let root_exe = root.join("ClashEdge.exe");
    let staged_old = root.join("ClashEdge.exe.old-888");
    let staged_new = root.join("ClashEdge.exe.new-888");
    fs::write(&staged_old, "old-launcher").unwrap();
    fs::write(&staged_new, "corrupt").unwrap();
    write_journal(
        &root,
        &Journal {
            state: "launcher-swap-old".into(),
            launcher_old: Some(staged_old.to_string_lossy().into_owned()),
            launcher_new: Some(staged_new.to_string_lossy().into_owned()),
            launcher_sha: Some(
                sha256_file(&root.join("App").join("ClashEdge").join("ClashEdge.exe")).unwrap(),
            ),
            ..Default::default()
        },
    )
    .unwrap();
    recover_interrupted_update(&root, true);
    c.check("T-l8: root exe exists", root_exe.is_file());
    c.check(
        "T-l8: old fallback",
        read_text(&root_exe).as_deref() == Some("old-launcher"),
    );
    c.check("T-l8: corrupt new cleaned", !staged_new.exists());
    c.check("T-l8: journal cleared", journal_state(&root).is_empty());
    cleanup(&root);
}

fn junction_roundtrip(c: &mut Check) {
    let root = test_root("junction %PATH% x");
    let target = root.join("Data");
    let link = root.join("App").join("ClashEdge").join("data");
    fs::write(target.join("probe.txt"), "hello").unwrap();
    let created = ensure_data_junction(&link, &target).is_ok();
    c.check("T-j1: junction created", created);
    c.check("T-j1: junction resolves", link.join("probe.txt").is_file());
    c.check(
        "T-j1: junction target validated",
        created && validate_junction_target(&link, &target).is_ok(),
    );
    c.check(
        "T-j1: junction idempotent",
        ensure_data_junction(&link, &target).is_ok(),
    );
    let _ = fs::remove_dir(&link);
    c.check(
        "T-j1: target survives unlink",
        target.join("probe.txt").is_file(),
    );
    cleanup(&root);
}

fn journal_roundtrip(c: &mut Check) {
    let nasty = r#"C:\Users\<user>\Clash "Edge"\Data\a.zip"#;
    let journal = Journal {
        state: "launcher-replace".into(),
        launcher_old: Some(nasty.to_string()),
        launcher_new: Some("C:\\staged".into()),
        launcher_sha: Some("abc".into()),
        ..Default::default()
    };
    let text = serde_json::to_string(&journal).unwrap();
    let parsed: Journal = serde_json::from_str(&text).unwrap();
    c.check(
        "T-s1: path roundtrip",
        parsed.launcher_old.as_deref() == Some(nasty),
    );
    c.check(
        "T-s1: sibling field",
        parsed.launcher_sha.as_deref() == Some("abc"),
    );

    // Journals written by the historical C# launcher (plain JSON strings).
    let legacy = "{\n  \"state\": \"swapping\",\n  \"time\": \"2026-01-01 00:00:00\",\n  \"launcher_old\": \"C:\\\\old.exe\"\n}";
    let parsed: Journal = serde_json::from_str(legacy).unwrap();
    c.check("T-s1: legacy journal state", parsed.state == "swapping");
    c.check(
        "T-s1: legacy journal path",
        parsed.launcher_old.as_deref() == Some(r"C:\old.exe"),
    );
    c.check("T-s1: absent field is none", parsed.launcher_new.is_none());
}

fn rebase_prefix(c: &mut Check) {
    c.check(
        "T-r1: rebase prefix only",
        rebase(
            Path::new(r"data\data\x.txt"),
            Path::new("data"),
            Path::new("out"),
        )
        .to_string_lossy()
            == r"out\data\x.txt",
    );
    c.check(
        "T-r1: rebase absolute",
        rebase(
            Path::new(r"C:\ab\sub\x.txt"),
            Path::new(r"C:\ab"),
            Path::new(r"D:\b"),
        )
        .to_string_lossy()
            == r"D:\b\sub\x.txt",
    );
}

fn default_data_sync(c: &mut Check) {
    let root = test_root("defaultdata");
    let default_dir = root.join("App").join("DefaultData");
    let data_dir = root.join("Data");
    fs::create_dir_all(default_dir.join("rules")).unwrap();
    fs::create_dir_all(data_dir.join("rules")).unwrap();
    fs::write(default_dir.join("rules").join("ai.yaml"), "v1").unwrap();
    fs::write(default_dir.join("rules").join("ad.yaml"), "v1").unwrap();
    sync_default_data(&default_dir, &data_dir).unwrap();
    c.check(
        "T-d1: first copy",
        read_text(&data_dir.join("rules").join("ai.yaml")).as_deref() == Some("v1"),
    );
    fs::write(
        data_dir.join("rules").join("ad.yaml"),
        "updated-by-signed-updater",
    )
    .unwrap();
    fs::write(default_dir.join("rules").join("ai.yaml"), "v2").unwrap();
    fs::write(default_dir.join("rules").join("ad.yaml"), "v2").unwrap();
    sync_default_data(&default_dir, &data_dir).unwrap();
    c.check(
        "T-d1: untouched file upgraded",
        read_text(&data_dir.join("rules").join("ai.yaml")).as_deref() == Some("v2"),
    );
    c.check(
        "T-d1: modified file preserved",
        read_text(&data_dir.join("rules").join("ad.yaml")).as_deref()
            == Some("updated-by-signed-updater"),
    );
    let _ = fs::remove_file(data_dir.join(".default-hashes.txt"));
    fs::write(data_dir.join("rules").join("ai.yaml"), "user-edited").unwrap();
    fs::write(default_dir.join("rules").join("ai.yaml"), "v3").unwrap();
    sync_default_data(&default_dir, &data_dir).unwrap();
    c.check(
        "T-d1: no record + differs kept",
        read_text(&data_dir.join("rules").join("ai.yaml")).as_deref() == Some("user-edited"),
    );
    cleanup(&root);
}

fn process_detection(c: &mut Check) {
    c.check(
        "T-p1: not running",
        !is_inner_app_running(
            &std::env::temp_dir()
                .join("definitely")
                .join("ClashEdge.exe"),
        ),
    );

    let dir = std::env::temp_dir().join(format!("clashedge-launcher-test-p2-{}", transaction_id()));
    fs::create_dir_all(&dir).unwrap();
    let fake = dir.join("ClashEdge.exe");
    let system_cmd = std::env::var("SystemRoot")
        .map(|root| PathBuf::from(root).join("System32").join("cmd.exe"))
        .unwrap_or_else(|_| PathBuf::from(r"C:\Windows\System32\cmd.exe"));
    fs::copy(&system_cmd, &fake).unwrap();
    let mut child = std::process::Command::new(&fake)
        .args(["/c", "ping", "-n", "6", "127.0.0.1"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut running = false;
    for _ in 0..20 {
        running = is_inner_app_running(&fake);
        if running {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    c.check("T-p2: running detected", running);
    let _ = child.kill();
    let _ = child.wait();
    cleanup(&dir);
}

fn launcher_gate(c: &mut Check) {
    let root =
        std::env::temp_dir().join(format!("clashedge-launcher-test-g1-{}", transaction_id()));
    fs::create_dir_all(&root).unwrap();
    {
        let first = acquire_launcher_gate(&root, 2000);
        let handle = std::thread::spawn({
            let root = root.clone();
            move || {
                let second = acquire_launcher_gate(&root, 300);
                second.held()
            }
        });
        let second_held = handle.join().unwrap();
        c.check("T-g1: first holds", first.held());
        c.check("T-g1: second blocked", !second_held);
    }
    let again = acquire_launcher_gate(&root, 2000).held();
    c.check("T-g1: reacquired after release", again);
    cleanup(&root);
}

pub(crate) fn run_all() -> i32 {
    let mut check = Check::new();
    pending(&mut check);
    verified(&mut check);
    swapping_valid(&mut check);
    swapping_invalid(&mut check);
    swapping_nobackup(&mut check);
    committed(&mut check);
    no_journal(&mut check);
    launcher_stage(&mut check);
    launcher_swap_old_no_new(&mut check);
    launcher_swap_old_both(&mut check);
    launcher_truncated_new(&mut check);
    launcher_swap_new_done(&mut check);
    launcher_commit(&mut check);
    launcher_combined(&mut check);
    launcher_corrupt_new(&mut check);
    junction_roundtrip(&mut check);
    journal_roundtrip(&mut check);
    rebase_prefix(&mut check);
    default_data_sync(&mut check);
    process_detection(&mut check);
    launcher_gate(&mut check);

    let _ = writeln!(
        std::io::stdout(),
        "\n{} assertions checked; failures: {}.",
        check.total,
        check.failures
    );
    if check.failures == 0 {
        0
    } else {
        1
    }
}

#[test]
fn recovery_scenarios() {
    assert_eq!(run_all(), 0);
}
