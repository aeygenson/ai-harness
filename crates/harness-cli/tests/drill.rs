//! The real `harness drill`: every brake must stop the pretend agent, and
//! the process drills start this very program as that agent.

use std::process::Command;

use harness_agents::drill::Drill;

#[test]
fn every_brake_works_with_the_real_program() {
    // A home folder of the test's own: the drill must not need the real one.
    let home = tempfile::tempdir().unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_harness"))
        .arg("drill")
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .output()
        .unwrap();

    let printed = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{printed}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    for drill in Drill::ALL {
        assert!(
            printed.contains(&format!("✓ {drill}")),
            "{drill:?}: {printed}"
        );
    }
    assert!(printed.contains("All 8 brakes work."), "{printed}");
}
