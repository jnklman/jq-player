//! One running program per user: a second start (a show or library file opened from the file manager while the program
//! runs) hands its command line to the running one and ends; the running one comes to the front, shows the library file
//! to be installed and opens the show file.
//!
//! The first start listens on a local endpoint of the user's: a named pipe on Windows (created as the first instance of
//! its name, so a second start can tell; remote clients refused; the default security lets only the same user write to
//! it), a Unix socket in the runtime folder elsewhere (a stale one, left by a crashed run, is taken over). Each start
//! writes its working folder and arguments as JSON and closes. The listener is a thread of its own and passes what it
//! reads on through a channel; it never touches the UI.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// What a second start hands over: its working folder and its arguments (without the program).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Forwarded {
    pub cwd: PathBuf,
    pub args: Vec<String>,
}

impl Forwarded {
    /// This start's working folder and arguments. JSON holds only Unicode: in a path that is not, the odd bytes are
    /// replaced, and the running program says it cannot find that file.
    pub fn this_start() -> Self {
        Self::new(&std::env::current_dir().unwrap_or_default(), std::env::args_os().skip(1))
    }

    fn new(cwd: &Path, args: impl Iterator<Item = OsString>) -> Self {
        Self {
            cwd: cwd.to_string_lossy().into_owned().into(),
            args: args.map(|arg| arg.to_string_lossy().into_owned()).collect(),
        }
    }

    /// A cue library file among the arguments.
    pub fn library(&self) -> Option<PathBuf> {
        jq_backend::startup::library_arg(self.args.iter().cloned(), &self.cwd)
    }

    /// A show file among the arguments.
    pub fn show(&self) -> Option<PathBuf> {
        jq_backend::startup::show_arg(self.args.iter().cloned(), &self.cwd)
    }
}

/// How long a second start keeps trying to reach a running program that is busy with another start.
const FORWARD_TIMEOUT: Duration = Duration::from_secs(3);
/// A hand-over larger than this is not read on (a command line is far smaller).
const MAX_MESSAGE: u64 = 1 << 20;

/// The outcome of starting.
pub enum Claim {
    /// This is the only start: what later starts hand over arrives here.
    First(async_channel::Receiver<Forwarded>),
    /// Another start runs and took this one's command line: this one ends.
    Forwarded,
    /// Another start runs but could not be reached (it hangs, or the endpoint is not ours): this one ends too, so two
    /// programs never drive the same outputs.
    Unreachable(std::io::Error),
    /// The endpoint could not be made: this start runs on its own.
    Alone(std::io::Error),
}

/// Claims the user's endpoint, or hands `this` over to the program that holds it.
pub fn claim(this: &Forwarded) -> Claim {
    claim_at(&endpoint(), this)
}

fn claim_at(endpoint: &Endpoint, this: &Forwarded) -> Claim {
    match platform::listen(endpoint) {
        Ok(Some(listener)) => {
            let (tx, rx) = async_channel::unbounded();
            let spawned = std::thread::Builder::new().name("single-instance".into()).spawn(move || {
                platform::serve(listener, |message| {
                    if let Some(forwarded) = parse(message) {
                        let _ = tx.send_blocking(forwarded);
                    }
                    !tx.is_closed()
                })
            });
            match spawned {
                Ok(_) => Claim::First(rx),
                Err(error) => Claim::Alone(error),
            }
        }
        Ok(None) => match forward(endpoint, this) {
            Ok(()) => Claim::Forwarded,
            Err(error) => Claim::Unreachable(error),
        },
        Err(error) => Claim::Alone(error),
    }
}

/// Writes `this` to the running program, retrying while it is busy with another start.
fn forward(endpoint: &Endpoint, this: &Forwarded) -> std::io::Result<()> {
    let message = serde_json::to_vec(this).map_err(std::io::Error::other)?;
    let deadline = Instant::now() + FORWARD_TIMEOUT;
    loop {
        match platform::connect(endpoint) {
            Ok(mut stream) => {
                platform::allow_foreground();
                return stream.write_all(&message).and_then(|()| stream.flush());
            }
            Err(error) if Instant::now() < deadline && platform::retry(&error) => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(error) => return Err(error),
        }
    }
}

/// Reads one hand-over from `reader` (up to [`MAX_MESSAGE`]).
fn read_message(reader: impl Read) -> Option<Vec<u8>> {
    let mut message = Vec::new();
    reader.take(MAX_MESSAGE).read_to_end(&mut message).ok()?;
    Some(message)
}

fn parse(message: &[u8]) -> Option<Forwarded> {
    serde_json::from_slice(message).ok()
}

/// Where the user's program listens.
#[derive(Clone, Debug)]
struct Endpoint(#[cfg(windows)] Vec<u16>, #[cfg(not(windows))] PathBuf);

/// The named pipe `jq-player-native-<user>`.
#[cfg(windows)]
fn endpoint() -> Endpoint {
    let user = std::env::var("USERNAME").unwrap_or_default();
    endpoint_named(&format!("jq-player-native-{}", sanitize(&user)))
}

#[cfg(windows)]
fn endpoint_named(name: &str) -> Endpoint {
    Endpoint(format!(r"\\.\pipe\{name}").encode_utf16().chain([0]).collect())
}

/// `jq-player-native.sock` in the user's runtime folder (else the temporary folder, named after the user).
#[cfg(not(windows))]
fn endpoint() -> Endpoint {
    match dirs::runtime_dir() {
        Some(dir) => Endpoint(dir.join("jq-player-native.sock")),
        None => {
            let user = std::env::var("USER").unwrap_or_default();
            Endpoint(std::env::temp_dir().join(format!("jq-player-native-{}.sock", sanitize(&user))))
        }
    }
}

/// `name` with only letters, digits, `-` and `_`.
fn sanitize(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

#[cfg(windows)]
mod platform {
    use std::fs::{File, OpenOptions};
    use std::os::windows::io::FromRawHandle;

    use windows_sys::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GetLastError, HANDLE,
        INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND};
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
        PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};

    use super::{Endpoint, read_message};

    /// The pipe's waiting instance.
    pub struct Listener {
        name: Vec<u16>,
        pipe: HANDLE,
    }

    // SAFETY: a pipe handle may be used from any thread; only the listener's thread uses it.
    unsafe impl Send for Listener {}

    fn create(name: &[u16], first: bool) -> std::io::Result<HANDLE> {
        let open = PIPE_ACCESS_INBOUND | if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { 0 };
        let mode = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
        // SAFETY: `name` is NUL-terminated; no security attributes (the default: only the same user may write).
        let pipe = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                open,
                mode,
                PIPE_UNLIMITED_INSTANCES,
                0,
                4096,
                0,
                std::ptr::null(),
            )
        };
        if pipe == INVALID_HANDLE_VALUE { Err(std::io::Error::last_os_error()) } else { Ok(pipe) }
    }

    /// The listener, or `None` if another program holds the name.
    pub fn listen(endpoint: &Endpoint) -> std::io::Result<Option<Listener>> {
        match create(&endpoint.0, true) {
            Ok(pipe) => Ok(Some(Listener { name: endpoint.0.clone(), pipe })),
            Err(error) if error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Takes one start after the other; `handle` says whether to go on.
    pub fn serve(listener: Listener, mut handle: impl FnMut(&[u8]) -> bool) {
        let Listener { name, mut pipe } = listener;
        loop {
            // SAFETY: `pipe` is a valid pipe instance; no overlapped I/O.
            // A start may connect before this waits for it (`ERROR_PIPE_CONNECTED`), and may even have written and
            // gone (`ERROR_NO_DATA`): what it wrote is still there to read.
            let connected = unsafe { ConnectNamedPipe(pipe, std::ptr::null_mut()) } != 0
                || matches!(unsafe { GetLastError() }, ERROR_PIPE_CONNECTED | ERROR_NO_DATA);
            // The next instance is there before this one goes, so the name is never free for a later start to
            // take as the first.
            let next = create(&name, false);
            // SAFETY: `pipe` is owned here and handed to the file, which closes it.
            let file = unsafe { File::from_raw_handle(pipe as _) };
            if connected
                && let Some(message) = read_message(file)
                && !handle(&message)
            {
                return;
            }
            match next {
                Ok(next) => pipe = next,
                Err(_) => return,
            }
        }
    }

    pub fn connect(endpoint: &Endpoint) -> std::io::Result<File> {
        let name = String::from_utf16_lossy(&endpoint.0[..endpoint.0.len() - 1]);
        OpenOptions::new().write(true).open(name)
    }

    /// All instances are busy with other starts.
    pub fn retry(error: &std::io::Error) -> bool {
        error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32)
    }

    /// Lets the running program bring its window to the front (Windows only lets the foreground process do that).
    pub fn allow_foreground() {
        // SAFETY: no pointers; failing only leaves the window where it is.
        unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    }
}

#[cfg(not(windows))]
mod platform {
    use std::fs::File;
    use std::io::ErrorKind;
    use std::os::unix::net::{UnixListener, UnixStream};

    use super::{Endpoint, read_message};

    pub type Listener = UnixListener;

    /// The listener, or `None` if another program answers on the socket; a stale socket is replaced.
    pub fn listen(endpoint: &Endpoint) -> std::io::Result<Option<Listener>> {
        if let Some(dir) = endpoint.0.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // One start at a time: of two that find a stale socket, the second would otherwise remove the first one's new
        // one, and both would run. Released at the end of this function, or with a start that ends.
        let lock = File::create(endpoint.0.with_extension("lock"))?;
        lock.lock()?;
        match UnixListener::bind(&endpoint.0) {
            Ok(listener) => Ok(Some(listener)),
            Err(error) if error.kind() == ErrorKind::AddrInUse => {
                if UnixStream::connect(&endpoint.0).is_ok() {
                    return Ok(None);
                }
                std::fs::remove_file(&endpoint.0)?;
                UnixListener::bind(&endpoint.0).map(Some)
            }
            Err(error) => Err(error),
        }
    }

    pub fn serve(listener: Listener, mut handle: impl FnMut(&[u8]) -> bool) {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            if let Some(message) = read_message(stream)
                && !handle(&message)
            {
                return;
            }
        }
    }

    pub fn connect(endpoint: &Endpoint) -> std::io::Result<UnixStream> {
        UnixStream::connect(&endpoint.0)
    }

    pub fn retry(error: &std::io::Error) -> bool {
        matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted)
    }

    pub fn allow_foreground() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_endpoint(name: &str) -> Endpoint {
        let name = format!("jq-player-native-test-{name}-{}", std::process::id());
        #[cfg(windows)]
        {
            endpoint_named(&name)
        }
        #[cfg(not(windows))]
        {
            // (Not in a folder of its own: the path of a socket may be about 100 characters long.)
            let path = std::env::temp_dir().join(format!("{name}.sock"));
            jq_testdir::removed_later(&path);
            jq_testdir::removed_later(&path.with_extension("lock"));
            Endpoint(path)
        }
    }

    /// The first start listens; later ones hand over their command line, one after the other, and end.
    #[test]
    fn a_second_start_hands_over_to_the_first() {
        let endpoint = test_endpoint("hand-over");
        let first = Forwarded { cwd: "/first".into(), args: vec![] };
        let Claim::First(received) = claim_at(&endpoint, &first) else { panic!("the first start listens") };
        for i in 0..3 {
            let second = Forwarded { cwd: "/home/op".into(), args: vec![format!("show{i}.jqshow")] };
            assert!(matches!(claim_at(&endpoint, &second), Claim::Forwarded), "start {i}");
            assert_eq!(received.recv_blocking().unwrap(), second);
        }
    }

    /// A file name of the system's that is not Unicode (a lone surrogate on Windows, a stray byte elsewhere).
    fn not_unicode() -> OsString {
        #[cfg(windows)]
        {
            std::os::windows::ffi::OsStringExt::from_wide(&[0x41, 0xd800])
        }
        #[cfg(not(windows))]
        {
            std::os::unix::ffi::OsStringExt::from_vec(vec![0x41, 0xff])
        }
    }

    /// A crashed run leaves its socket behind; of several starts at once, one takes it over.
    #[cfg(not(windows))]
    #[test]
    fn one_of_several_starts_takes_over_a_stale_socket() {
        let endpoint = test_endpoint("stale");
        drop(std::os::unix::net::UnixListener::bind(&endpoint.0).unwrap());
        let this = Forwarded { cwd: "/home/op".into(), args: vec![] };
        let claims: Vec<Claim> = std::thread::scope(|scope| {
            let starts: Vec<_> = (0..8).map(|_| scope.spawn(|| claim_at(&endpoint, &this))).collect();
            starts.into_iter().map(|start| start.join().unwrap()).collect()
        });
        assert_eq!(claims.iter().filter(|claim| matches!(claim, Claim::First(_))).count(), 1);
        assert_eq!(claims.iter().filter(|claim| matches!(claim, Claim::Forwarded)).count(), 7);
    }

    #[test]
    fn a_start_with_a_path_that_is_not_unicode_hands_over() {
        let endpoint = test_endpoint("not-unicode");
        let first = Forwarded { cwd: "/first".into(), args: vec![] };
        let Claim::First(received) = claim_at(&endpoint, &first) else { panic!("the first start listens") };
        let cwd = Path::new("/home").join(not_unicode());
        let args = [not_unicode(), "/shows/a.jqshow".into()];
        let second = Forwarded::new(&cwd, args.into_iter());
        assert!(matches!(claim_at(&endpoint, &second), Claim::Forwarded));
        assert_eq!(received.recv_blocking().unwrap().show(), Some(PathBuf::from("/shows/a.jqshow")));
    }

    #[test]
    fn finds_the_show_and_the_library_file() {
        let forwarded = Forwarded { cwd: "/home/op".into(), args: vec!["--x".into(), "a.jqlibrary".into()] };
        assert_eq!(forwarded.library(), Some(PathBuf::from("/home/op/a.jqlibrary")));
        assert_eq!(forwarded.show(), None);
    }

    #[test]
    fn names_are_safe() {
        assert_eq!(sanitize(r"DOMAIN\op name"), "DOMAIN_op_name");
    }
}
