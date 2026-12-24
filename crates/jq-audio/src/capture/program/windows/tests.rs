use super::*;

#[test]
fn packets_that_do_not_come_are_made_up_for() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut gap = Gap::new(start, 48_000);
    assert_eq!((gap.due(at(40)), gap.patience()), (0, Gap::BEGIN));
    gap.came(at(50));
    assert_eq!(gap.due(at(149)), 0, "late only");
    assert_eq!((gap.due(at(150)), gap.patience()), (480, Gap::STEP));
    // As much as has passed, whenever the thread wakes.
    assert_eq!(gap.due(at(166)), 768);
    assert_eq!(gap.due(at(170)), 192);
    // Not all of a long halt.
    assert_eq!(gap.due(at(9_000)), 480);
    gap.came(at(9_005));
    assert_eq!((gap.due(at(9_010)), gap.patience()), (0, Gap::BEGIN));
}

#[test]
fn silence_of_any_length_is_pushed() {
    let (mut feed, lines) = crate::capture::feed::feed();
    let beats = || lines.pulse.pulse.beats.load(Ordering::Relaxed);
    push_silence(&mut feed, &[0.0; 8], 0);
    assert_eq!(beats(), 0);
    push_silence(&mut feed, &[0.0; 8], 10);
    assert_eq!(beats(), 3);
    assert!(!lines.pulse.take_sound());
}

/// Reads only: this test's own process, and the version of a file of the system.
#[test]
fn a_process_is_known_by_its_file() {
    let own = std::process::id();
    let file = std::env::current_exe().unwrap().file_name().unwrap().to_string_lossy().into_owned();
    let listed = running().unwrap();
    assert!(listed.iter().any(|process| process.pid == own && process.name == file));
    assert!(started(own).is_some());
    let held = Windows.hold(own, &file.to_uppercase()).expect("it runs");
    assert!(!Windows.has_ended(&held));
    assert!(Windows.hold(own, "player.exe").is_none());
    assert!(matches!(processes().unwrap().find(&file), Err(AudioError::ProgramOwn)));
    assert_eq!(Windows.title(&held), None, "it says nothing about itself");
    let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32").join("cmd.exe");
    assert!(title(&system).is_some_and(|title| !title.is_empty()));
    assert!(build().is_some_and(|build| build > 10_000));
}

#[test]
fn the_end_of_a_process_is_noticed() {
    let mut child = std::process::Command::new("cmd.exe")
        .args(["/d", "/c", "set /p x="])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let held = Windows.hold(child.id(), "cmd.exe").expect("it runs");
    assert!(!Windows.has_ended(&held));
    drop(child.stdin.take());
    child.wait().unwrap();
    assert!(Windows.has_ended(&held));
}

mod real;
