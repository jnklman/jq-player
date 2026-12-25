//! Windows: process loopback, which copies what a process and those it has started play before it reaches the outputs.
//! The program's own volume and mute are in the copy, those of the outputs are not. The system converts to the rate and
//! format asked for and delivers 10 ms at a time, as a rule also while nothing plays; where it does not, [`Gap`] makes up
//! for it.
//!
//! The documentation asks for a newer version than is needed: Windows 10 from 2004 on has it. So it is tried, and the
//! version only tells what to say if that fails.
//!
//! Where else the program is heard is looked up on a thread beside the capture ([`Lookout`]), as walking all outputs and
//! their sessions takes a while.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{ERROR_TIMEOUT, FILETIME, HANDLE, WAIT_TIMEOUT};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AUDIOCLIENT_ACTIVATION_PARAMS, AUDIOCLIENT_ACTIVATION_PARAMS_0,
    AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS,
    ActivateAudioInterfaceAsync, AudioSessionStateActive, AudioSessionStateExpired, DEVICE_STATE_ACTIVE,
    Endpoints::IAudioEndpointVolume, IActivateAudioInterfaceAsyncOperation,
    IActivateAudioInterfaceCompletionHandler, IActivateAudioInterfaceCompletionHandler_Impl,
    IAudioCaptureClient, IAudioClient, IAudioSessionControl2, IAudioSessionManager2, IMMDevice,
    IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator,
    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVEFORMATEX,
    eRender,
};
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
};
use windows::Win32::System::Com::{
    BLOB, CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    STGM_READ,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::Win32::System::Threading::{
    CreateEventW, GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, SetEvent, WaitForSingleObject,
};
use windows::Win32::System::Variant::VT_BLOB;
use windows::core::{HRESULT, HSTRING, IUnknown, Interface, PWSTR, Ref, implement};

use super::direct::{DirectSound, Found, ProgramOutput, direct_sound};
use super::processes::{Process, Processes, Session};
use super::{Feed, ProgramInfo, System, is_same_program};
use crate::{AudioError, com, realtime};

/// The first Windows that captures single programs (10, version 2004).
const FIRST_BUILD: u32 = 19_041;
/// Longest that opening may take.
const OPEN_TIMEOUT: Duration = Duration::from_secs(3);
/// What the system keeps for a late capture thread, in units of 100 ns. It costs no delay.
const KEPT: i64 = 1_000_000;
const CHANNELS: usize = 2;

/// How often it is looked up where else a program is heard.
const LOOK: Duration = Duration::from_millis(1_500);
/// A volume (0 to 1) from which on down nothing is heard, below -80 dB.
const INAUDIBLE: f32 = 0.000_1;

/// The mark of a stream that the system has ended, see [`failure_code`](crate::watch::failure_code).
const INVALIDATED: u8 = 2;

fn refused(e: windows::core::Error) -> AudioError {
    AudioError::ProgramCapture(e.message())
}

/// COM on the calling thread for as long as this lives.
struct Apartment;

impl Apartment {
    fn enter() -> windows::core::Result<Self> {
        // SAFETY: no reserved pointer; only what succeeds is undone, on the same thread (it is not `Send`: it never
        // leaves the functions here).
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok().map(|()| Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: made by a successful `CoInitializeEx` on this thread.
        unsafe { CoUninitialize() }
    }
}

/// The handle for a call; it is not closed by that.
fn raw(handle: &OwnedHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

fn owned(handle: HANDLE) -> OwnedHandle {
    // SAFETY: only called with handles just made for us, which nobody else closes.
    unsafe { OwnedHandle::from_raw_handle(handle.0) }
}

/// A NUL-terminated text, or all of it without one.
fn text(wide: &[u16]) -> String {
    String::from_utf16_lossy(wide.split(|&c| c == 0).next().unwrap_or_default())
}

// ---- Processes ----

fn running() -> windows::core::Result<Vec<Process>> {
    let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    let mut processes = Vec::new();
    // SAFETY: the snapshot is open during the calls, and `entry` tells its own size.
    unsafe {
        let snapshot = owned(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?);
        Process32FirstW(raw(&snapshot), &mut entry)?;
        loop {
            processes.push(Process {
                pid: entry.th32ProcessID,
                parent: entry.th32ParentProcessID,
                name: text(&entry.szExeFile),
            });
            if Process32NextW(raw(&snapshot), &mut entry).is_err() {
                return Ok(processes);
            }
        }
    }
}

fn open_process(pid: u32) -> Option<OwnedHandle> {
    // SAFETY: plain values; the handle is ours.
    unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, false, pid) }
        .ok()
        .map(owned)
}

/// When a process started, in units of 100 ns.
fn started(pid: u32) -> Option<u64> {
    let process = open_process(pid)?;
    let [mut created, mut ended, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: the handle is open, and the pointers are to values that live during the call.
    unsafe { GetProcessTimes(raw(&process), &mut created, &mut ended, &mut kernel, &mut user) }.ok()?;
    Some(u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime))
}

/// The process's executable.
fn path(process: &OwnedHandle) -> Option<PathBuf> {
    // As long as a path can be.
    let mut buffer = vec![0u16; 32_768];
    let mut length = buffer.len() as u32;
    // SAFETY: the handle is open; the buffer has the length told.
    unsafe {
        QueryFullProcessImageNameW(raw(process), PROCESS_NAME_WIN32, PWSTR(buffer.as_mut_ptr()), &mut length)
    }
    .ok()?;
    Some(PathBuf::from(text(buffer.get(..length as usize)?)))
}

/// What an executable says about itself (its file description).
fn title(path: &std::path::Path) -> Option<String> {
    let path = HSTRING::from(path);
    // SAFETY: the texts live during the calls and `block` has the size asked for. What `VerQueryValueW` points to is
    // within `block`, which outlives its use, and `length` counts it: bytes of the table, characters of the text.
    unsafe {
        let size = GetFileVersionInfoSizeW(&path, None);
        if size == 0 {
            return None;
        }
        // (As words, for the alignment.)
        let mut block = vec![0u32; (size as usize).div_ceil(4)];
        GetFileVersionInfoW(&path, None, size, block.as_mut_ptr().cast()).ok()?;
        let query = |of: &str| {
            let (mut value, mut length) = (std::ptr::null_mut(), 0u32);
            let found = VerQueryValueW(block.as_ptr().cast(), &HSTRING::from(of), &mut value, &mut length);
            (found.as_bool() && !value.is_null() && length > 0)
                .then_some((value.cast::<u16>(), length as usize))
        };
        // The languages it is told in: pairs of language and code page.
        let (table, bytes) = query(r"\VarFileInfo\Translation")?;
        let table = std::slice::from_raw_parts(table, bytes / 2);
        table.as_chunks::<2>().0.iter().find_map(|&[language, code_page]| {
            let of = format!(r"\StringFileInfo\{language:04x}{code_page:04x}\FileDescription");
            let (value, length) = query(&of)?;
            let title = text(std::slice::from_raw_parts(value, length)).trim().to_owned();
            (!title.is_empty()).then_some(title)
        })
    }
}

fn processes() -> Result<Processes, AudioError> {
    Ok(Processes::new(running().map_err(refused)?, started, std::process::id()))
}

// ---- What can be captured ----

/// Whether programs can be captured at all. This opens nothing: it only asks for the way to it.
fn is_supported() -> bool {
    static SUPPORTED: AtomicBool = AtomicBool::new(false);
    if !SUPPORTED.load(Ordering::Relaxed) && activate(std::process::id()).is_ok() {
        SUPPORTED.store(true, Ordering::Relaxed);
    }
    SUPPORTED.load(Ordering::Relaxed)
}

pub(super) fn list() -> Result<Option<Vec<ProgramInfo>>, AudioError> {
    com::ready();
    let _apartment = Apartment::enter().map_err(refused)?;
    if !is_supported() {
        return Ok(None);
    }
    let (sessions, _) = sessions().map_err(refused)?;
    let title = |pid| title(&path(&open_process(pid)?)?);
    Ok(Some(processes()?.programs(&sessions, title)))
}

/// The audio streams of all processes, and the outputs they are on.
fn sessions() -> windows::core::Result<(Vec<Session>, Vec<IMMDevice>)> {
    let (mut found, mut devices) = (Vec::new(), Vec::new());
    // SAFETY: COM is initialized on this thread, as the callers see to; the indices are below the counts.
    unsafe {
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let outputs = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for index in 0..outputs.GetCount()? {
            // (An output may go away meanwhile, and a session.)
            if let Ok(output) = outputs.Item(index) {
                let _ = sessions_on(&output, devices.len(), &mut found);
                devices.push(output);
            }
        }
    }
    Ok((found, devices))
}

/// `index`: what the sessions name the output by.
fn sessions_on(output: &IMMDevice, index: usize, found: &mut Vec<Session>) -> windows::core::Result<()> {
    // SAFETY: as in `sessions`, which calls this.
    unsafe {
        let manager: IAudioSessionManager2 = output.Activate(CLSCTX_ALL, None)?;
        let sessions = manager.GetSessionEnumerator()?;
        for at in 0..sessions.GetCount()? {
            let Ok(session) = sessions.GetSession(at) else { continue };
            let Ok(session) = session.cast::<IAudioSessionControl2>() else { continue };
            if let (Ok(pid), Ok(state)) = (session.GetProcessId(), session.GetState())
                && state != AudioSessionStateExpired
            {
                let playing = state == AudioSessionStateActive;
                // (What does not tell its volume counts as heard.)
                let silent = session.cast::<ISimpleAudioVolume>().is_ok_and(|volume| {
                    is_silent(volume.GetMute().map(|mute| mute.as_bool()), volume.GetMasterVolume())
                });
                found.push(Session { pid, playing, silent, output: index });
            }
        }
    }
    Ok(())
}

/// Whether nothing is heard at a mute and a volume, as far as they are told.
fn is_silent(mute: windows::core::Result<bool>, volume: windows::core::Result<f32>) -> bool {
    mute.unwrap_or(false) || volume.is_ok_and(|volume| volume <= INAUDIBLE)
}

// ---- Where else a program is heard ----

/// An output with whether it is muted or at 0. Only reads.
fn output(device: &IMMDevice) -> windows::core::Result<(ProgramOutput, bool)> {
    // SAFETY: COM is initialized on this thread, as for `sessions`, which the device is from; the id is a text of COM's,
    // read before it is freed, once.
    unsafe {
        let id = device.GetId()?;
        let text = id.to_string();
        CoTaskMemFree(Some(id.0.cast_const().cast()));
        // As cpal names it, with its host.
        let id = format!("wasapi:{}", text.unwrap_or_default());
        let name = device.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?.to_string();
        let silent = device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).is_ok_and(|volume| {
            is_silent(volume.GetMute().map(|mute| mute.as_bool()), volume.GetMasterVolumeLevelScalar())
        });
        Ok((ProgramOutput { name, id, is_default: false }, silent))
    }
}

/// Where the process `pid` and those it has started are heard. COM has to be initialized.
fn look(pid: u32) -> Result<DirectSound, AudioError> {
    let (sessions, devices) = sessions().map_err(refused)?;
    let streams = processes()?.streams_of(pid, &sessions);
    Ok(direct_sound(&streams, |index| output(devices.get(index)?).ok()))
}

/// Looks every [`LOOK`] where a program is heard, on a thread of its own. Dropping it ends that without waiting: a
/// system that is slow to answer delays neither the capture nor its end.
pub(super) struct Lookout {
    _end: mpsc::Sender<()>,
}

impl Lookout {
    fn new(pid: u32, found: Found) -> Self {
        let (end, ended) = mpsc::channel::<()>();
        // (Without the thread nothing is known, which warns of nothing.)
        let _ = std::thread::Builder::new().name("jq-program-outputs".into()).spawn(move || {
            let Ok(_apartment) = Apartment::enter() else { return };
            loop {
                if let Ok(sound) = look(pid) {
                    found.set(sound);
                }
                if ended.recv_timeout(LOOK) != Err(mpsc::RecvTimeoutError::Timeout) {
                    return;
                }
            }
        });
        Self { _end: end }
    }
}

// ---- Capture ----

/// Called by the system once it has decided.
#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Decided(mpsc::Sender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Decided_Impl {
    fn ActivateCompleted(
        &self,
        _operation: Ref<IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        // (Nobody waits any more after the timeout.)
        let _ = self.0.send(());
        Ok(())
    }
}

/// The way to what the process `pid` and those it has started play. Nothing is captured yet.
fn activate(pid: u32) -> windows::core::Result<IAudioClient> {
    let asked = Box::new(AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            },
        },
    });
    let asked = Box::into_raw(asked);
    let blob = BLOB { cbSize: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32, pBlobData: asked.cast() };
    let inner = PROPVARIANT_0_0 { vt: VT_BLOB, Anonymous: PROPVARIANT_0_0_0 { blob }, ..Default::default() };
    // Never dropped as what it is: that would free the blob, which is not from COM's memory.
    let variant = Box::into_raw(Box::new(std::mem::ManuallyDrop::new(PROPVARIANT {
        Anonymous: PROPVARIANT_0 { Anonymous: std::mem::ManuallyDrop::new(inner) },
    })));
    let (decided, decision) = mpsc::channel();
    let handler: IActivateAudioInterfaceCompletionHandler = Decided(decided).into();
    // SAFETY: the parameters are valid and stay so until the system has decided; if it does not in time, they are left
    // to it for good. The result is written to variables that live during the call.
    unsafe {
        let operation = ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(variant.cast_const().cast()),
            &handler,
        );
        if operation.is_ok() && decision.recv_timeout(OPEN_TIMEOUT).is_err() {
            return Err(ERROR_TIMEOUT.to_hresult().into());
        }
        drop(Box::from_raw(variant));
        drop(Box::from_raw(asked));
        let (mut result, mut client) = (HRESULT(0), None::<IUnknown>);
        operation?.GetActivateResult(&mut result, &mut client)?;
        result.ok()?;
        client.ok_or_else(windows::core::Error::empty)?.cast()
    }
}

/// Wakes the capture thread: a packet is there, or it is to end.
struct Signal {
    event: OwnedHandle,
    stop: AtomicBool,
}

impl Signal {
    fn new() -> windows::core::Result<Self> {
        // SAFETY: no pointers; the handle is ours.
        let event = owned(unsafe { CreateEventW(None, false, false, None) }?);
        Ok(Self { event, stop: AtomicBool::new(false) })
    }

    fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        // SAFETY: the event is open. (Without it the thread would look by itself soon.)
        let _ = unsafe { SetEvent(raw(&self.event)) };
    }

    fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    /// Waits for it; false if it did not come for `patience`.
    fn wait(&self, patience: Duration) -> bool {
        // SAFETY: the event is open.
        unsafe { WaitForSingleObject(raw(&self.event), patience.as_millis() as u32) != WAIT_TIMEOUT }
    }
}

/// A capture that runs on a thread of its own, on which all of it is made and released.
pub(super) struct Stream {
    signal: Arc<Signal>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.signal.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Stream {
    fn open(pid: u32, sample_rate: u32, feed: Feed) -> Result<Self, AudioError> {
        let signal = Arc::new(Signal::new().map_err(refused)?);
        let (opened, answer) = mpsc::channel();
        let of_thread = signal.clone();
        let thread = std::thread::Builder::new()
            .name("jq-program-input".into())
            .spawn(move || {
                let entered = Apartment::enter();
                match entered
                    .and_then(|apartment| Ok((Client::start(pid, sample_rate, &of_thread)?, apartment)))
                {
                    // (The client goes before COM does.)
                    Ok((client, _apartment)) => {
                        let _ = opened.send(Ok(()));
                        let _client = client.run(feed, sample_rate, &of_thread);
                    }
                    Err(e) => {
                        let _ = opened.send(Err(e));
                    }
                }
            })
            .map_err(|_| AudioError::Stopped)?;
        let mut stream = Self { signal, thread: Some(thread) };
        match answer.recv_timeout(OPEN_TIMEOUT + Duration::from_secs(1)) {
            Ok(Ok(())) => Ok(stream),
            Ok(Err(e)) if build().is_some_and(|build| build < FIRST_BUILD) => {
                drop(e);
                Err(AudioError::ProgramCaptureTooOld)
            }
            Ok(Err(e)) => Err(refused(e)),
            Err(_) => {
                // It hangs in the system: it ends when it comes back.
                stream.thread = None;
                Err(refused(ERROR_TIMEOUT.to_hresult().into()))
            }
        }
    }
}

/// The number of this Windows.
fn build() -> Option<u32> {
    let mut version =
        OSVERSIONINFOW { dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32, ..Default::default() };
    // SAFETY: it tells its own size.
    unsafe { RtlGetVersion(&mut version) }.is_ok().then_some(version.dwBuildNumber)
}

struct Client {
    client: IAudioClient,
    packets: IAudioCaptureClient,
}

impl Drop for Client {
    fn drop(&mut self) {
        // SAFETY: the client is ours. (What it was waiting for is of no interest.)
        let _ = unsafe { self.client.Stop() };
    }
}

impl Client {
    fn start(pid: u32, sample_rate: u32, signal: &Signal) -> windows::core::Result<Self> {
        const FRAME: u16 = (CHANNELS * size_of::<f32>()) as u16;
        const FLOAT: u16 = 3;
        let format = WAVEFORMATEX {
            wFormatTag: FLOAT,
            nChannels: CHANNELS as u16,
            nSamplesPerSec: sample_rate,
            nAvgBytesPerSec: sample_rate * u32::from(FRAME),
            nBlockAlign: FRAME,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let flags = AUDCLNT_STREAMFLAGS_LOOPBACK
            | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        let client = activate(pid)?;
        // SAFETY: the format lives during the call; the event stays open for as long as the client runs, as the thread
        // that has both keeps the signal.
        unsafe {
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, KEPT, 0, &format, None)?;
            client.SetEventHandle(raw(&signal.event))?;
            let packets = client.GetService()?;
            client.Start()?;
            Ok(Self { client, packets })
        }
    }

    /// Hands on what comes until it is to stop or fails. From here on the rules of the audio thread hold.
    fn run(self, mut feed: Feed, sample_rate: u32, signal: &Signal) -> Self {
        realtime::join_pro_audio();
        let silence = vec![0.0f32; sample_rate as usize / 5 * CHANNELS];
        let pulse = feed.pulse();
        let mut gap = Gap::new(Instant::now(), sample_rate);
        // The first packet is always marked as one after a gap.
        let mut begun = false;
        while !signal.is_stopped() {
            signal.wait(gap.patience());
            let came = self.take(|samples, frames, discontinuous| {
                if discontinuous && begun {
                    pulse.xruns.fetch_add(1, Ordering::Relaxed);
                }
                begun = true;
                match samples {
                    Some(samples) => feed.push(samples, CHANNELS),
                    None => push_silence(&mut feed, &silence, frames),
                }
            });
            match came {
                Ok(true) => gap.came(Instant::now()),
                Ok(false) => push_silence(&mut feed, &silence, gap.due(Instant::now())),
                Err(_) => {
                    pulse.pulse.failure.store(INVALIDATED, Ordering::Relaxed);
                    break;
                }
            }
        }
        self
    }

    /// Gives `each` the packets that are there: the samples, `None` where they are silence, the count of frames, and
    /// whether something is missing before them. Whether there were any.
    fn take(&self, mut each: impl FnMut(Option<&[f32]>, usize, bool)) -> windows::core::Result<bool> {
        let mut any = false;
        // SAFETY: the pointers are to variables that live during the calls. A packet is `frames` of the format that was
        // asked for, and is only used until it is given back.
        unsafe {
            while self.packets.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0u32, 0u32);
                self.packets.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                if frames == 0 {
                    break;
                }
                let has = |flag: i32| flags & flag as u32 != 0;
                let count = frames as usize;
                let samples = (!has(AUDCLNT_BUFFERFLAGS_SILENT.0) && !data.is_null())
                    .then(|| std::slice::from_raw_parts(data.cast::<f32>().cast_const(), count * CHANNELS));
                each(samples, count, has(AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0));
                self.packets.ReleaseBuffer(frames)?;
                any = true;
            }
        }
        Ok(any)
    }
}

/// `silence`: interleaved, any length.
fn push_silence(feed: &mut Feed, silence: &[f32], frames: usize) {
    let mut left = frames * CHANNELS;
    while left > 0 && !silence.is_empty() {
        let now = left.min(silence.len());
        feed.push(&silence[..now], CHANNELS);
        left -= now;
    }
}

/// Makes up for packets that do not come, as from a system that delivers none while nothing plays: to the supervisor
/// that would look like a loss, and to the engine like a dropout.
struct Gap {
    sample_rate: u32,
    /// Up to when there is something, delivered or made up.
    until: Instant,
    filling: bool,
}

impl Gap {
    /// How long none come before it is one.
    const BEGIN: Duration = Duration::from_millis(100);
    /// What is made up at once, about.
    const STEP: Duration = Duration::from_millis(10);

    fn new(now: Instant, sample_rate: u32) -> Self {
        Self { sample_rate, until: now, filling: false }
    }

    /// How long to wait for a packet.
    fn patience(&self) -> Duration {
        if self.filling { Self::STEP } else { Self::BEGIN }
    }

    fn came(&mut self, now: Instant) {
        (self.until, self.filling) = (now, false);
    }

    /// Frames of silence to put in, now that no packet has come.
    fn due(&mut self, now: Instant) -> usize {
        let passed = now.saturating_duration_since(self.until);
        if !self.filling && passed < Self::BEGIN {
            return 0;
        }
        // What has passed is over; after a long halt as well.
        let passed = if self.filling && passed < Self::BEGIN { passed } else { Self::STEP };
        (self.until, self.filling) = (now, true);
        (passed.as_secs_f64() * f64::from(self.sample_rate)) as usize
    }
}

// ---- The system ----

pub(super) struct Windows;

/// A process that is held.
pub(super) struct Held {
    handle: OwnedHandle,
    path: Option<PathBuf>,
}

impl System for Windows {
    type Process = Held;
    type Stream = Stream;
    type Lookout = Lookout;

    fn processes(&self) -> Result<Processes, AudioError> {
        processes()
    }

    fn hold(&self, pid: u32, name: &str) -> Option<Held> {
        let handle = open_process(pid)?;
        let path = path(&handle);
        let is_other = path
            .as_deref()
            .and_then(|path| path.file_name())
            .is_some_and(|file| !is_same_program(&file.to_string_lossy(), name));
        let held = Held { handle, path };
        (!is_other && !self.has_ended(&held)).then_some(held)
    }

    fn has_ended(&self, process: &Held) -> bool {
        // SAFETY: the handle is open and may be waited for.
        unsafe { WaitForSingleObject(raw(&process.handle), 0) != WAIT_TIMEOUT }
    }

    fn title(&self, process: &Held) -> Option<String> {
        title(process.path.as_deref()?)
    }

    fn capture(&self, pid: u32, sample_rate: u32, feed: Feed) -> Result<Stream, AudioError> {
        com::ready();
        Stream::open(pid, sample_rate, feed)
    }

    fn look_out(&self, pid: u32, found: Found) -> Lookout {
        Lookout::new(pid, found)
    }
}

#[cfg(test)]
mod tests;
