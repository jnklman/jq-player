//! With the real system, so only on request: `cargo test -p jq-audio real_ -- --ignored --nocapture --test-threads 1`.
//! What is captured is a copy of this test program, under another name, which plays a tone at -120 dBFS: far below what an
//! output can reproduce.
#![allow(clippy::print_stdout, reason = "that is what it is for")]

use std::process::{Child, Command};

use windows::Win32::Media::Audio::{IAudioRenderClient, eConsole};

use super::*;
use crate::capture::{Capture, CaptureSource, CaptureSpec, CaptureState, CaptureStatus, Channels};

const LEVEL: f32 = 1e-6;
/// Tells the copy what to do: "play", "wait", or "start" another that plays for some seconds.
const ROLE: &str = "JQ_TEST_PLAYER";

/// Not a test of its own: what the copy does.
#[test]
#[ignore = "only for the other tests here"]
fn real_player() {
    let Ok(role) = std::env::var(ROLE) else { return };
    // (Should the test not come back to end it.)
    let end = Instant::now() + Duration::from_secs(60);
    match role.as_str() {
        "play" => play(end).unwrap(),
        "briefly" => return play(Instant::now() + Duration::from_secs(4)).unwrap(),
        "start" => {
            command(&std::env::current_exe().unwrap(), "briefly").status().unwrap();
            return;
        }
        _ => {}
    }
    while Instant::now() < end {
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn play(end: Instant) -> windows::core::Result<()> {
    let _apartment = Apartment::enter()?;
    let format = WAVEFORMATEX {
        wFormatTag: 3,
        nChannels: 2,
        nSamplesPerSec: 48_000,
        nAvgBytesPerSec: 384_000,
        nBlockAlign: 8,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    // SAFETY: a test's own stream; a buffer is written only as far as it was asked for.
    unsafe {
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let client: IAudioClient =
            enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate(CLSCTX_ALL, None)?;
        let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 1_000_000, 0, &format, None)?;
        let size = client.GetBufferSize()?;
        let render: IAudioRenderClient = client.GetService()?;
        client.Start()?;
        let mut at = 0u32;
        while Instant::now() < end {
            let free = size - client.GetCurrentPadding()?;
            if free > 0 {
                let data =
                    std::slice::from_raw_parts_mut(render.GetBuffer(free)?.cast::<f32>(), free as usize * 2);
                for frame in data.as_chunks_mut::<2>().0 {
                    frame.fill((at as f32 * std::f32::consts::TAU / 100.0).sin() * LEVEL);
                    at = (at + 1) % 100;
                }
                render.ReleaseBuffer(free, 0)?;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    Ok(())
}

fn command(file: &std::path::Path, role: &str) -> Command {
    let mut command = Command::new(file);
    command
        .args(["--ignored", "--exact", "capture::program::windows::tests::real::real_player"])
        .env(ROLE, role)
        .stdout(std::process::Stdio::null());
    command
}

/// The copy of this program, gone with this.
struct Player {
    file: PathBuf,
    child: Option<Child>,
}

impl Player {
    fn new(name: &str) -> Self {
        let file = std::env::temp_dir().join(format!("{name}-{}.exe", std::process::id()));
        std::fs::copy(std::env::current_exe().unwrap(), &file).unwrap();
        Self { file, child: None }
    }

    fn name(&self) -> String {
        self.file.file_name().unwrap().to_string_lossy().into_owned()
    }

    fn start(&mut self, role: &str) {
        self.child = Some(command(&self.file, role).spawn().unwrap());
    }

    fn end(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.end();
        std::thread::sleep(Duration::from_millis(200));
        let _ = std::fs::remove_file(&self.file);
    }
}

#[track_caller]
fn until(capture: &Capture, what: &str, done: impl Fn(&CaptureState) -> bool) -> Duration {
    let start = Instant::now();
    loop {
        let state = capture.state();
        if done(&state) {
            println!("{what}: after {:?}: {state:?}", start.elapsed());
            return start.elapsed();
        }
        assert!(start.elapsed() < Duration::from_secs(8), "{what}: {state:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn runs(state: &CaptureState) -> bool {
    state.status == CaptureStatus::Running
}

#[test]
#[ignore = "with the real system"]
fn real_program_is_captured_over_its_restarts() {
    let mut player = Player::new("jq-test-player");
    for sample_rate in [48_000, 44_100, 96_000] {
        let source = CaptureSource::Program { name: player.name().to_uppercase(), take_over: false };
        let capture = Capture::open(CaptureSpec { source, sample_rate }, [(0, Channels::STEREO)]);
        until(&capture, "not running", |s| matches!(s.status, CaptureStatus::NotFound(_)));
        player.start("play");
        until(&capture, "running", |s| runs(s) && !s.silent);
        // Longer than it takes to count as silent.
        std::thread::sleep(Duration::from_millis(4_500));
        let state = capture.state();
        assert!(runs(&state) && !state.silent, "{state:?}");
        assert_eq!(state.xruns, 0);
        assert_eq!(state.info.map(|i| (i.sample_rate, i.packet)), Some((sample_rate, sample_rate / 100)));
        player.end();
        until(&capture, "ended", |s| matches!(s.status, CaptureStatus::NotFound(_)));
        player.start("play");
        until(&capture, "back", |s| runs(s) && !s.silent);
        let start = Instant::now();
        drop(capture);
        println!("closed after {:?}", start.elapsed());
        player.end();
    }
}

#[test]
#[ignore = "with the real system"]
fn real_program_without_sound_is_silent() {
    let mut player = Player::new("jq-test-idle");
    player.start("wait");
    let source = CaptureSource::Program { name: player.name(), take_over: false };
    let capture = Capture::open(CaptureSpec { source, sample_rate: 48_000 }, [(0, Channels::STEREO)]);
    until(&capture, "running", runs);
    until(&capture, "silent", |s| runs(s) && s.silent);
    println!("{:?}", capture.state().info);
}

/// As with a browser: the topmost process is silent, one that it has started plays.
#[test]
#[ignore = "with the real system"]
fn real_program_is_captured_with_what_it_has_started() {
    let mut player = Player::new("jq-test-tree");
    player.start("start");
    let source = CaptureSource::Program { name: player.name(), take_over: false };
    let capture = Capture::open(CaptureSpec { source, sample_rate: 48_000 }, [(0, Channels::STEREO)]);
    std::thread::sleep(Duration::from_millis(3_600));
    let state = capture.state();
    println!("{state:?}");
    assert!(runs(&state) && !state.silent);
    player.child.take().unwrap().wait().unwrap();
    until(&capture, "ended", |s| matches!(s.status, CaptureStatus::NotFound(_)));
}

/// Lists the programs that have a stream, and only says of the copy how it is listed.
#[test]
#[ignore = "with the real system"]
fn real_program_is_listed_while_it_plays() {
    let mut player = Player::new("jq-test-listed");
    player.start("play");
    std::thread::sleep(Duration::from_millis(1_500));
    let start = Instant::now();
    let listed = list().unwrap().expect("it is supported");
    println!("listed in {:?}", start.elapsed());
    let own = listed.iter().find(|program| program.name == player.name());
    assert!(own.is_some_and(|program| program.playing), "{own:?}");
}

/// The copy plays on the default output, which is told by the id and the name it has among this program's outputs.
/// Whether it is heard there is up to the system's settings, which are only read.
#[test]
#[ignore = "with the real system"]
fn real_program_is_heard_on_the_output_it_plays_on() {
    let mut player = Player::new("jq-test-direct");
    player.start("play");
    std::thread::sleep(Duration::from_millis(1_500));
    com::ready();
    let _apartment = Apartment::enter().unwrap();
    let (sessions, devices) = sessions().unwrap();
    println!("{} sessions on {} outputs", sessions.len(), devices.len());
    let pid = player.child.as_ref().unwrap().id();
    let streams = processes().unwrap().streams_of(pid, &sessions);
    assert!(streams.len() == 1 && streams[0].playing, "{streams:?}");
    let (on, silent) = output(&devices[streams[0].output.unwrap()]).unwrap();
    println!("muted: {}, output muted: {silent}", streams[0].silent);
    let listed = crate::list_devices(Some("WASAPI")).unwrap();
    assert!(listed.iter().any(|device| device.id == on.id && device.name == on.name), "as in the settings");
    let start = Instant::now();
    let rounds = 20;
    let sounds: Vec<DirectSound> = (0..rounds).map(|_| look(pid).unwrap()).collect();
    println!("looked up in {:?}", start.elapsed() / rounds);
    let expected: Vec<ProgramOutput> = (!silent && !streams[0].silent).then_some(on).into_iter().collect();
    assert!(sounds.iter().all(|s| s.outputs == expected && s.muted == streams[0].silent));
    // The same by way of a capture.
    let source = CaptureSource::Program { name: player.name(), take_over: false };
    let capture = Capture::open(CaptureSpec { source, sample_rate: 48_000 }, [(0, Channels::STEREO)]);
    until(&capture, "found", |s| runs(s) && s.direct == sounds[0]);
    player.end();
    until(&capture, "ended", |s| s.direct == DirectSound::default());
}

/// Everything is given back: as many handles and threads after many captures as after a few.
#[test]
#[ignore = "with the real system"]
fn real_captures_leave_nothing_behind() {
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};
    let mut player = Player::new("jq-test-handles");
    player.start("play");
    std::thread::sleep(Duration::from_millis(500));
    let handles = || {
        let mut count = 0;
        // SAFETY: the pseudo handle of this process, and a variable that lives during the call.
        unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut count) }.unwrap();
        count
    };
    let mut counts = Vec::new();
    for round in 0..30 {
        let source = CaptureSource::Program { name: player.name(), take_over: false };
        let capture = Capture::open(CaptureSpec { source, sample_rate: 48_000 }, [(0, Channels::STEREO)]);
        let start = Instant::now();
        while !runs(&capture.state()) {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(2));
        }
        drop(capture);
        if round % 5 == 4 {
            counts.push(handles());
        }
    }
    println!("handles: {counts:?}");
    assert!(counts.last() <= counts.get(1).map(|early| early + 5).as_ref());
}
