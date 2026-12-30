use super::*;

#[test]
fn what_a_present_says_is_counted() {
    let shown = |pictures, answer| Shown { pictures, answer, on: 1 };
    assert_eq!([0, 1, 2, 4].map(|n| between(0, &shown(n, 0))), [Ok(0), Ok(0), Ok(1), Ok(3)]);
    assert!(between(-3, &shown(2, 0)).is_err() && between(0, &shown(2, -4)).is_err());
    // (Above nought it only warns.)
    assert_eq!(between(1, &shown(2, 2)), Ok(1));
    assert_eq!([(0, 0, true), (0, 0, false), (-1, 0, true)].map(|(code, answer, on)| made_or_none(code, &shown(2, answer), on)), [1, 0, 0]);
}

#[test]
fn the_engines_frames_are_of_the_kind_the_swap_chain_is_made_for() {
    let said = generate::tests::SAID_LARGE;
    assert_eq!(flags(&generate::Said { inverted: true, vectors_jittered: false, vectors_size: said.render, ..said }), DEPTH_INVERTED);
    assert_eq!(flags(&generate::Said { inverted: false, vectors_jittered: true, vectors_size: [1, 1], ..said }), VECTORS_JITTERED | VECTORS_AT_OUTPUT);
}

/// The menu has `darner.exe` fetch the files: how that went is known, and it is not waited for without end.
#[test]
fn whoever_fetches_the_files_is_heard() {
    let at = std::env::temp_dir().join(format!("darner xess fetch {}", std::process::id()));
    std::fs::create_dir_all(&at).unwrap();
    let does = |name: &str, text: &str| {
        let file = at.join(name);
        std::fs::write(&file, text).unwrap();
        file
    };
    let long = std::time::Duration::from_secs(60);
    assert!(fetched_by(&at.join("nobody.exe"), "get-xess", long).unwrap_err().contains("starting"));
    assert!(fetched_by(&does("fails.cmd", "@exit /b 1\r\n"), "get-xess", long).unwrap_err().contains("get-xess"));
    assert!(fetched_by(&does("slow.cmd", "@ping -n 20 127.0.0.1 >nul\r\n"), "get-xess", std::time::Duration::from_millis(300)).unwrap_err().contains("within"));
    fetched_by(&does("asked.cmd", "@if \"%1\"==\"get-xess\" exit /b 0\r\n@exit /b 2\r\n"), "get-xess", long).unwrap();
    let _ = std::fs::remove_dir_all(&at);
}

/// Only the outer program named by the handoff fetches the files; the folder above this program is not the install folder.
#[test]
fn only_the_outer_program_named_by_the_handoff_fetches() {
    let at = std::env::temp_dir().join(format!("darner xess fetcher {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&at);
    std::fs::create_dir_all(&at).unwrap();
    let exe = at.join("Indica.exe");
    std::fs::write(&exe, b"x").unwrap();
    let handoff = format!("{}|D:\\dump\\game.exe|build", exe.display());
    assert_eq!(fetcher_of(Some(&handoff)), Some(exe));
    assert_eq!(fetcher_of(None), None);
    assert_eq!(fetcher_of(Some("")), None);
    assert_eq!(fetcher_of(Some(r"C:\no such folder\Indica.exe|g|b")), None);
    assert_eq!(fetcher_of(Some(r"relative\Indica.exe|g|b")), None);
    let _ = std::fs::remove_dir_all(&at);
}
