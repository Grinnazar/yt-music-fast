//! Single-instance desktop application guard and foreground-activation IPC for Resona.
//!
//! Ensures only one interactive GUI instance of Resona runs per user session:
//! - **Windows**: Per-session Win32 Named Mutex (`Local\ResonaSingleInstanceMutex`) paired with
//!   a per-user Win32 Named Pipe (`\\.\pipe\ResonaSingleInstancePipe-<user>`) on a lightweight
//!   background listener thread. A secondary launch calls `AllowSetForegroundWindow(ASFW_ANY)`
//!   before signaling `"ACTIVATE\n"` and waits for `"OK\n"` so Windows reliably transfers
//!   foreground activation rights to an existing hidden tray window.
//! - **Linux**: Per-user Unix domain socket (`$XDG_RUNTIME_DIR/resona-single-instance.sock`,
//!   falling back to `/tmp/resona-<uid>.sock`) with automatic stale-socket recovery after a
//!   crash and `0600` owner-only permissions.
//!
//! Supports deferred activation replay (if a secondary instance connects before the UI creates
//! its `WindowWakeTarget` / `TrayController`) and idempotent synchronous `release()` so the
//! in-app self-updater can release the lock immediately before spawning the updated binary.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::tray::{TrayController, WindowWakeTarget};

const CMD_ACTIVATE: &str = "ACTIVATE";
const CMD_SHUTDOWN: &str = "SHUTDOWN";
#[cfg(any(target_os = "linux", target_os = "windows"))]
const REPLY_OK: &[u8] = b"OK\n";
#[cfg(target_os = "linux")]
const REPLY_EXITING: &[u8] = b"EXITING\n";
#[cfg(any(target_os = "linux", target_os = "windows"))]
const MAX_ACQUIRE_ATTEMPTS: usize = 30;
#[cfg(any(target_os = "linux", target_os = "windows"))]
const ACQUIRE_RETRY_DELAY: Duration = Duration::from_millis(50);

/// Result of attempting to acquire the single-instance lock at process startup.
pub enum AcquireOutcome {
    /// This process is the primary instance and owns the lock + IPC listener.
    Primary(SingleInstanceGuard),
    /// Another live instance was already running and has been signaled to show & focus.
    SecondaryNotified,
}

type ActivationCallback = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct ActivationState {
    handler: Option<ActivationCallback>,
    pending_activate: bool,
}

/// Thread-safe activation dispatcher that invokes the attached wake handler immediately,
/// or buffers a pending activation until the UI attaches its `TrayController` / `WindowWakeTarget`.
#[derive(Clone, Default)]
struct ActivationDispatcher {
    state: Arc<Mutex<ActivationState>>,
}

impl ActivationDispatcher {
    fn trigger_activate(&self) {
        let handler = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(ref h) = guard.handler {
                Some(h.clone())
            } else {
                guard.pending_activate = true;
                None
            }
        };
        if let Some(h) = handler {
            h();
        }
    }

    fn attach_handler(&self, handler: ActivationCallback) {
        let replay = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.handler = Some(handler.clone());
            std::mem::take(&mut guard.pending_activate)
        };
        if replay {
            tracing::info!("replaying deferred single-instance activation signal");
            handler();
        }
    }
}

trait ReleaseBackend: Send + Sync {
    fn release(&self);
}

struct NoopBackend;
impl ReleaseBackend for NoopBackend {
    fn release(&self) {}
}

struct SingleInstanceInner {
    dispatcher: ActivationDispatcher,
    released: AtomicBool,
    backend: Box<dyn ReleaseBackend>,
}

impl SingleInstanceInner {
    fn release(&self) {
        if self.released.swap(true, Ordering::SeqCst) {
            return;
        }
        self.backend.release();
    }
}

/// Cloneable handle to an active `SingleInstanceGuard` for attaching wake targets or
/// proactively releasing the lock before an in-app updater relaunch.
#[derive(Clone)]
pub struct SingleInstanceHandle {
    inner: Arc<SingleInstanceInner>,
}

impl SingleInstanceHandle {
    /// Releases the underlying OS lock, listener thread, and socket/pipe synchronously.
    /// Safe to call multiple times from any thread.
    pub fn release(&self) {
        self.inner.release();
    }
}

/// RAII guard owning the single-instance lock and background activation listener.
///
/// Dropping the guard (or calling [`SingleInstanceGuard::release`]) cleanly shuts down the
/// listener thread and releases the OS lock/socket/pipe.
pub struct SingleInstanceGuard {
    inner: Arc<SingleInstanceInner>,
}

impl SingleInstanceGuard {
    /// Creates an inert no-op guard for ephemeral/CLI modes (e.g. `--screenshot`, `--demo-view`).
    pub fn disabled() -> Self {
        Self {
            inner: Arc::new(SingleInstanceInner {
                dispatcher: ActivationDispatcher::default(),
                released: AtomicBool::new(true),
                backend: Box::new(NoopBackend),
            }),
        }
    }

    fn from_backend(dispatcher: ActivationDispatcher, backend: Box<dyn ReleaseBackend>) -> Self {
        Self {
            inner: Arc::new(SingleInstanceInner {
                dispatcher,
                released: AtomicBool::new(false),
                backend,
            }),
        }
    }

    /// Returns a cloneable handle that can release the single-instance lock early
    /// (for example right before the self-updater spawns the new binary).
    pub fn handle(&self) -> SingleInstanceHandle {
        SingleInstanceHandle {
            inner: self.inner.clone(),
        }
    }

    /// Attaches the application's `TrayController` so incoming activation signals clear
    /// `window_hidden`/`window_minimized`, update the tray menu label, and call
    /// `WindowWakeTarget::show_and_focus()` immediately from any thread.
    pub fn attach_tray(&self, tray: TrayController) {
        self.attach_handler(Arc::new(move || {
            tray.show_and_focus_window();
        }));
    }

    /// Attaches a `WindowWakeTarget` directly so incoming activation signals call
    /// `show_and_focus()`.
    #[allow(dead_code)]
    pub fn attach_wake_target(&self, wake: WindowWakeTarget) {
        self.attach_handler(Arc::new(move || {
            wake.show_and_focus();
        }));
    }

    /// Attaches an arbitrary activation callback, replaying any early activation that arrived
    /// before attachment.
    pub fn attach_handler(&self, handler: Arc<dyn Fn() + Send + Sync>) {
        self.inner.dispatcher.attach_handler(handler);
    }

    /// Explicitly releases the single-instance lock and IPC endpoint (idempotent).
    pub fn release(&self) {
        self.inner.release();
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        self.release();
    }
}

/// Attempts to acquire the per-user single-instance lock for Resona.
///
/// - If no other instance is active, binds the IPC listener and returns `AcquireOutcome::Primary`.
/// - If another instance is running, signals it to restore & focus its window and returns
///   `AcquireOutcome::SecondaryNotified`.
/// - On unexpected OS errors (e.g. restricted sandbox), logs a warning and fails open with an
///   inert guard so the user is never locked out of launching Resona.
pub fn acquire() -> AcquireOutcome {
    #[cfg(target_os = "linux")]
    {
        linux::acquire_default()
    }
    #[cfg(target_os = "windows")]
    {
        windows::acquire_default()
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        AcquireOutcome::Primary(SingleInstanceGuard::disabled())
    }
}

/// Pure helper that decides whether CLI options represent an interactive GUI session that
/// should enforce single-instance locking (bypassed for `--screenshot` and `--demo-view`).
pub fn should_enforce_for_cli(has_screenshot: bool, has_demo_view: bool) -> bool {
    !has_screenshot && !has_demo_view
}

/// Deterministic 64-bit FNV-1a hex digest for scoping Windows pipe names per user without
/// introducing invalid object-name characters.
#[cfg(any(target_os = "windows", test))]
fn fnv1a_hex(input: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in input.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Builds the per-user Windows Named Pipe path from an optional username.
#[cfg(any(target_os = "windows", test))]
fn format_windows_pipe_name(username: Option<&str>) -> String {
    match username.map(str::trim).filter(|s| !s.is_empty()) {
        Some(user) => {
            let normalized = user.to_ascii_lowercase();
            format!(r"\\.\pipe\ResonaSingleInstancePipe-{}", fnv1a_hex(&normalized))
        }
        None => r"\\.\pipe\ResonaSingleInstancePipe".to_owned(),
    }
}

// ============================================================================
// Linux Backend: Per-user Unix Domain Socket
// ============================================================================

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::ffi::OsStr;
    use std::fs;
    use std::io::{BufRead, BufReader, ErrorKind, Write};
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::thread::JoinHandle;

    const SOCKET_FILENAME: &str = "resona-single-instance.sock";
    /// Linux `sockaddr_un.sun_path` holds 108 bytes including NUL; leave safe headroom.
    const MAX_SUN_PATH_BYTES: usize = 100;

    struct LinuxBackend {
        socket_path: PathBuf,
        shutdown: Arc<AtomicBool>,
        listener_thread: Mutex<Option<JoinHandle<()>>>,
    }

    impl ReleaseBackend for LinuxBackend {
        fn release(&self) {
            self.shutdown.store(true, Ordering::SeqCst);

            // Wake the blocking `UnixListener::accept()` loop immediately.
            if let Ok(mut stream) = UnixStream::connect(&self.socket_path) {
                let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));
                let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
                let _ = stream.write_all(format!("{CMD_SHUTDOWN}\n").as_bytes());
                let _ = stream.flush();
            }

            if let Some(handle) = self
                .listener_thread
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
            {
                let _ = handle.join();
            }

            let _ = fs::remove_file(&self.socket_path);
        }
    }

    pub(super) fn acquire_default() -> AcquireOutcome {
        let xdg = std::env::var_os("XDG_RUNTIME_DIR");
        let uid = current_uid();
        let socket_path = resolve_socket_path(xdg.as_deref(), uid);
        acquire_at_path(socket_path)
    }

    pub(super) fn current_uid() -> u32 {
        fs::metadata("/proc/self").map(|m| m.uid()).unwrap_or(0)
    }

    pub(super) fn resolve_socket_path(xdg_runtime_dir: Option<&OsStr>, uid: u32) -> PathBuf {
        if let Some(dir) = xdg_runtime_dir {
            if !dir.is_empty() {
                let dir_path = Path::new(dir);
                if dir_path.is_dir() {
                    let candidate = dir_path.join(SOCKET_FILENAME);
                    if candidate.as_os_str().len() < MAX_SUN_PATH_BYTES {
                        return candidate;
                    }
                }
            }
        }
        PathBuf::from(format!("/tmp/resona-{uid}.sock"))
    }

    enum NotifyOutcome {
        Activated,
        PrimaryExiting,
        StaleOrMissing,
        Retryable,
    }

    fn notify_existing(socket_path: &Path) -> NotifyOutcome {
        let mut stream = match UnixStream::connect(socket_path) {
            Ok(s) => s,
            Err(err) => {
                return match err.kind() {
                    ErrorKind::ConnectionRefused | ErrorKind::NotFound => {
                        NotifyOutcome::StaleOrMissing
                    }
                    ErrorKind::Interrupted | ErrorKind::WouldBlock | ErrorKind::TimedOut => {
                        NotifyOutcome::Retryable
                    }
                    _ => {
                        tracing::debug!(
                            path = %socket_path.display(),
                            error = %err,
                            "unexpected error connecting to existing single-instance socket"
                        );
                        NotifyOutcome::Retryable
                    }
                };
            }
        };

        let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
        let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));

        if let Err(err) = stream.write_all(format!("{CMD_ACTIVATE}\n").as_bytes()) {
            tracing::debug!(error = %err, "failed writing ACTIVATE to primary socket");
            return NotifyOutcome::Retryable;
        }
        let _ = stream.flush();

        let mut reader = BufReader::new(stream);
        let mut reply = String::new();
        match reader.read_line(&mut reply) {
            Ok(_) if reply.trim().starts_with("EXITING") => NotifyOutcome::PrimaryExiting,
            Ok(_) => NotifyOutcome::Activated,
            Err(err) if err.kind() == ErrorKind::ConnectionReset => NotifyOutcome::Retryable,
            Err(_) => {
                // Write succeeded; treat read timeout/EOF conservatively as activated.
                NotifyOutcome::Activated
            }
        }
    }

    pub(super) fn acquire_at_path(socket_path: PathBuf) -> AcquireOutcome {
        for _ in 0..MAX_ACQUIRE_ATTEMPTS {
            match UnixListener::bind(&socket_path) {
                Ok(listener) => {
                    let _ = fs::set_permissions(&socket_path, fs::Permissions::from_mode(0o600));
                    return spawn_primary_listener(socket_path, listener);
                }
                Err(err) if err.kind() == ErrorKind::AddrInUse => {
                    match notify_existing(&socket_path) {
                        NotifyOutcome::Activated => {
                            tracing::info!(
                                path = %socket_path.display(),
                                "signaled existing Resona instance to restore and focus"
                            );
                            return AcquireOutcome::SecondaryNotified;
                        }
                        NotifyOutcome::PrimaryExiting => {
                            std::thread::sleep(ACQUIRE_RETRY_DELAY);
                        }
                        NotifyOutcome::StaleOrMissing => {
                            // Confirm socket is genuinely stale (not mid-bind) before removing.
                            if socket_path.exists() {
                                tracing::info!(
                                    path = %socket_path.display(),
                                    "removing stale Resona single-instance socket"
                                );
                                let _ = fs::remove_file(&socket_path);
                            }
                        }
                        NotifyOutcome::Retryable => {
                            std::thread::sleep(ACQUIRE_RETRY_DELAY);
                        }
                    }
                }
                Err(err) => {
                    tracing::warn!(
                        path = %socket_path.display(),
                        error = %err,
                        "could not bind single-instance socket; continuing without single-instance lock"
                    );
                    return AcquireOutcome::Primary(SingleInstanceGuard::disabled());
                }
            }
        }

        tracing::warn!(
            path = %socket_path.display(),
            "single-instance socket remained busy after retries; continuing without lock"
        );
        AcquireOutcome::Primary(SingleInstanceGuard::disabled())
    }

    fn spawn_primary_listener(socket_path: PathBuf, listener: UnixListener) -> AcquireOutcome {
        let dispatcher = ActivationDispatcher::default();
        let shutdown = Arc::new(AtomicBool::new(false));

        let thread_dispatcher = dispatcher.clone();
        let thread_shutdown = shutdown.clone();
        let thread_path = socket_path.clone();

        let join_handle = std::thread::Builder::new()
            .name("resona-single-inst".to_owned())
            .spawn(move || {
                for incoming in listener.incoming() {
                    let mut stream = match incoming {
                        Ok(s) => s,
                        Err(err) => {
                            if thread_shutdown.load(Ordering::SeqCst) {
                                break;
                            }
                            tracing::debug!(
                                path = %thread_path.display(),
                                error = %err,
                                "single-instance listener accept error"
                            );
                            std::thread::sleep(Duration::from_millis(25));
                            continue;
                        }
                    };

                    if thread_shutdown.load(Ordering::SeqCst) {
                        let _ = stream.write_all(REPLY_EXITING);
                        let _ = stream.flush();
                        break;
                    }

                    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));

                    let mut line = String::new();
                    let read_res = {
                        let mut reader = BufReader::new(&stream);
                        reader.read_line(&mut line)
                    };

                    if read_res.is_err() {
                        continue;
                    }
                    let cmd = line.trim();
                    if cmd == CMD_SHUTDOWN {
                        if thread_shutdown.load(Ordering::SeqCst) {
                            let _ = stream.write_all(REPLY_EXITING);
                            let _ = stream.flush();
                            break;
                        }
                    } else if cmd == CMD_ACTIVATE {
                        tracing::info!("received single-instance activation request");
                        thread_dispatcher.trigger_activate();
                        let _ = stream.write_all(REPLY_OK);
                        let _ = stream.flush();
                    }
                }
            });

        match join_handle {
            Ok(handle) => {
                tracing::debug!(
                    path = %socket_path.display(),
                    "acquired Resona single-instance Unix socket"
                );
                let backend = LinuxBackend {
                    socket_path,
                    shutdown,
                    listener_thread: Mutex::new(Some(handle)),
                };
                AcquireOutcome::Primary(SingleInstanceGuard::from_backend(
                    dispatcher,
                    Box::new(backend),
                ))
            }
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "failed to spawn single-instance listener thread; continuing without lock"
                );
                let _ = fs::remove_file(&socket_path);
                AcquireOutcome::Primary(SingleInstanceGuard::disabled())
            }
        }
    }
}

// ============================================================================
// Windows Backend: Per-session Win32 Named Mutex + Per-user Named Pipe IPC
// ============================================================================

#[cfg(target_os = "windows")]
mod windows {
    use super::*;
    use std::ptr;
    use std::thread::JoinHandle;

    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY,
        ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FlushFileBuffers, ReadFile, WriteFile, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
        OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, WaitNamedPipeW,
        PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES,
        PIPE_WAIT,
    };
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};

    const MUTEX_NAME: &str = r"Local\ResonaSingleInstanceMutex";
    const PIPE_BUF_SIZE: u32 = 256;

    /// Process-global Win32 kernel handle wrapper (mutex / named pipe handles may be closed
    /// safely from any thread in the owning process).
    struct SendHandle(HANDLE);
    unsafe impl Send for SendHandle {}

    impl SendHandle {
        fn raw(self) -> HANDLE {
            self.0
        }
    }

    fn encode_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    struct WindowsBackend {
        mutex_handle: Mutex<Option<SendHandle>>,
        pipe_name_wide: Vec<u16>,
        shutdown: Arc<AtomicBool>,
        listener_thread: Mutex<Option<JoinHandle<()>>>,
    }

    impl ReleaseBackend for WindowsBackend {
        fn release(&self) {
            self.shutdown.store(true, Ordering::SeqCst);

            // Only wake and join the pipe listener if a listener thread was actually spawned;
            // close the mutex LAST so a newly spawned updated binary never races against a
            // still-open pipe server.
            if let Some(handle) = self
                .listener_thread
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
            {
                wake_pipe_for_shutdown(&self.pipe_name_wide);
                let _ = handle.join();
            }

            if let Some(SendHandle(mutex)) = self
                .mutex_handle
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
            {
                unsafe {
                    CloseHandle(mutex);
                }
            }
        }
    }

    pub(super) fn acquire_default() -> AcquireOutcome {
        let username = std::env::var("USERNAME")
            .ok()
            .or_else(|| std::env::var("USERPROFILE").ok());
        let pipe_name = format_windows_pipe_name(username.as_deref());
        acquire_with_names(MUTEX_NAME, &pipe_name)
    }

    enum NotifyOutcome {
        Activated,
        Retryable,
        Fatal(u32),
    }

    fn acquire_with_names(mutex_name: &str, pipe_name: &str) -> AcquireOutcome {
        let mutex_wide = encode_wide(mutex_name);
        let pipe_wide = encode_wide(pipe_name);

        for _ in 0..MAX_ACQUIRE_ATTEMPTS {
            let mutex = unsafe { CreateMutexW(ptr::null(), 0, mutex_wide.as_ptr()) };
            if mutex.is_null() {
                let err = unsafe { GetLastError() };
                tracing::warn!(
                    win32_error = err,
                    "CreateMutexW failed; continuing without single-instance lock"
                );
                return AcquireOutcome::Primary(SingleInstanceGuard::disabled());
            }

            let last_err = unsafe { GetLastError() };
            if last_err != ERROR_ALREADY_EXISTS {
                // We own the per-session mutex; create the activation pipe synchronously before
                // returning so secondary launches immediately find a listening pipe server.
                return start_primary_pipe(mutex, pipe_wide);
            }

            // Another instance currently owns the mutex. Release our duplicate handle immediately
            // so we do not keep the mutex alive if the primary is shutting down for an update.
            unsafe {
                CloseHandle(mutex);
            }

            // Grant foreground activation permission BEFORE signaling the primary instance so
            // its `ShowWindow` + `SetForegroundWindow` succeeds even when hidden in the tray.
            unsafe {
                AllowSetForegroundWindow(ASFW_ANY);
            }

            match notify_existing_pipe(&pipe_wide) {
                NotifyOutcome::Activated => {
                    tracing::info!("signaled existing Resona Windows instance to restore & focus");
                    return AcquireOutcome::SecondaryNotified;
                }
                NotifyOutcome::Retryable => {
                    std::thread::sleep(ACQUIRE_RETRY_DELAY);
                }
                NotifyOutcome::Fatal(code) => {
                    tracing::warn!(
                        win32_error = code,
                        "failed to contact existing Resona activation pipe; exiting secondary instance"
                    );
                    return AcquireOutcome::SecondaryNotified;
                }
            }
        }

        tracing::warn!(
            "existing Resona instance held mutex without responding to activation pipe; exiting secondary instance"
        );
        AcquireOutcome::SecondaryNotified
    }

    fn start_primary_pipe(mutex: HANDLE, pipe_wide: Vec<u16>) -> AcquireOutcome {
        let dispatcher = ActivationDispatcher::default();
        let shutdown = Arc::new(AtomicBool::new(false));

        let pipe = unsafe {
            CreateNamedPipeW(
                pipe_wide.as_ptr(),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                PIPE_BUF_SIZE,
                PIPE_BUF_SIZE,
                0,
                ptr::null(),
            )
        };

        if pipe == INVALID_HANDLE_VALUE {
            let err = unsafe { GetLastError() };
            tracing::warn!(
                win32_error = err,
                "CreateNamedPipeW failed; single-instance mutex remains active without IPC pipe"
            );
            let backend = WindowsBackend {
                mutex_handle: Mutex::new(Some(SendHandle(mutex))),
                pipe_name_wide: pipe_wide,
                shutdown,
                listener_thread: Mutex::new(None),
            };
            return AcquireOutcome::Primary(SingleInstanceGuard::from_backend(
                dispatcher,
                Box::new(backend),
            ));
        }

        let thread_pipe = SendHandle(pipe);
        let thread_dispatcher = dispatcher.clone();
        let thread_shutdown = shutdown.clone();

        let join_handle = std::thread::Builder::new()
            .name("resona-single-inst".to_owned())
            .spawn(move || {
                let pipe_handle = thread_pipe.raw();
                loop {
                    if thread_shutdown.load(Ordering::SeqCst) {
                        break;
                    }

                    let connected = unsafe { ConnectNamedPipe(pipe_handle, ptr::null_mut()) };
                    let ok = connected != 0 || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
                    if !ok {
                        if thread_shutdown.load(Ordering::SeqCst) {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(25));
                        continue;
                    }

                    // On shutdown, disconnect immediately WITHOUT calling FlushFileBuffers so
                    // neither `wake_pipe_for_shutdown()` nor a racing secondary client can block.
                    if thread_shutdown.load(Ordering::SeqCst) {
                        unsafe {
                            DisconnectNamedPipe(pipe_handle);
                        }
                        break;
                    }

                    let cmd = read_pipe_line(pipe_handle);
                    if cmd == CMD_SHUTDOWN {
                        if thread_shutdown.load(Ordering::SeqCst) {
                            unsafe {
                                DisconnectNamedPipe(pipe_handle);
                            }
                            break;
                        }
                    } else if cmd == CMD_ACTIVATE {
                        tracing::info!("received single-instance activation request over pipe");
                        thread_dispatcher.trigger_activate();
                        write_pipe(pipe_handle, REPLY_OK);
                        unsafe {
                            FlushFileBuffers(pipe_handle);
                        }
                    }

                    unsafe {
                        DisconnectNamedPipe(pipe_handle);
                    }
                }

                unsafe {
                    CloseHandle(pipe_handle);
                }
            });

        let listener_thread = match join_handle {
            Ok(h) => Some(h),
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "failed to spawn Windows single-instance pipe listener thread"
                );
                unsafe {
                    CloseHandle(pipe);
                }
                None
            }
        };

        let backend = WindowsBackend {
            mutex_handle: Mutex::new(Some(SendHandle(mutex))),
            pipe_name_wide: pipe_wide,
            shutdown,
            listener_thread: Mutex::new(listener_thread),
        };
        AcquireOutcome::Primary(SingleInstanceGuard::from_backend(
            dispatcher,
            Box::new(backend),
        ))
    }

    fn notify_existing_pipe(pipe_wide: &[u16]) -> NotifyOutcome {
        let handle = unsafe {
            CreateFileW(
                pipe_wide.as_ptr(),
                FILE_GENERIC_READ | FILE_GENERIC_WRITE,
                0,
                ptr::null(),
                OPEN_EXISTING,
                0,
                ptr::null_mut(),
            )
        };

        if handle == INVALID_HANDLE_VALUE {
            let err = unsafe { GetLastError() };
            return match err {
                ERROR_PIPE_BUSY => {
                    unsafe {
                        WaitNamedPipeW(pipe_wide.as_ptr(), 250);
                    }
                    NotifyOutcome::Retryable
                }
                ERROR_FILE_NOT_FOUND => NotifyOutcome::Retryable,
                other => NotifyOutcome::Fatal(other),
            };
        }

        // WriteFile delivers synchronously into the kernel pipe buffer; do NOT call
        // FlushFileBuffers on the client side or it would block if the server is shutting down.
        let wrote = write_pipe(handle, format!("{CMD_ACTIVATE}\n").as_bytes());
        if !wrote {
            unsafe {
                CloseHandle(handle);
            }
            return NotifyOutcome::Retryable;
        }

        let reply = read_pipe_line(handle);
        unsafe {
            CloseHandle(handle);
        }

        if reply.starts_with("OK") {
            NotifyOutcome::Activated
        } else {
            NotifyOutcome::Retryable
        }
    }

    fn wake_pipe_for_shutdown(pipe_wide: &[u16]) {
        for _ in 0..5 {
            let handle = unsafe {
                CreateFileW(
                    pipe_wide.as_ptr(),
                    FILE_GENERIC_READ | FILE_GENERIC_WRITE,
                    0,
                    ptr::null(),
                    OPEN_EXISTING,
                    0,
                    ptr::null_mut(),
                )
            };
            if handle != INVALID_HANDLE_VALUE {
                // Never call FlushFileBuffers here: the server breaks out immediately on
                // `shutdown == true` without draining unread bytes.
                let _ = write_pipe(handle, format!("{CMD_SHUTDOWN}\n").as_bytes());
                unsafe {
                    CloseHandle(handle);
                }
                return;
            }
            let err = unsafe { GetLastError() };
            if err == ERROR_FILE_NOT_FOUND {
                return;
            }
            if err == ERROR_PIPE_BUSY {
                unsafe {
                    WaitNamedPipeW(pipe_wide.as_ptr(), 100);
                }
            } else {
                return;
            }
        }
    }

    fn write_pipe(handle: HANDLE, data: &[u8]) -> bool {
        let mut written: u32 = 0;
        let ok = unsafe {
            WriteFile(
                handle,
                data.as_ptr(),
                data.len() as u32,
                &mut written,
                ptr::null_mut(),
            )
        };
        ok != 0 && (written as usize) == data.len()
    }

    fn read_pipe_line(handle: HANDLE) -> String {
        let mut buf = [0u8; 64];
        let mut read_bytes: u32 = 0;
        let ok = unsafe {
            ReadFile(
                handle,
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut read_bytes,
                ptr::null_mut(),
            )
        };
        if ok == 0 || read_bytes == 0 {
            return String::new();
        }
        let slice = &buf[..(read_bytes as usize).min(buf.len())];
        String::from_utf8_lossy(slice)
            .lines()
            .next()
            .unwrap_or("")
            .trim()
            .to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn cli_bypass_skips_screenshot_and_demo_modes() {
        assert!(should_enforce_for_cli(false, false));
        assert!(!should_enforce_for_cli(true, false));
        assert!(!should_enforce_for_cli(false, true));
        assert!(!should_enforce_for_cli(true, true));
    }

    #[test]
    fn windows_pipe_name_is_per_user_and_case_insensitive() {
        let a = format_windows_pipe_name(Some("Alice"));
        let b = format_windows_pipe_name(Some("alice"));
        let c = format_windows_pipe_name(Some("Bob"));
        let fallback = format_windows_pipe_name(None);

        assert_eq!(a, b);
        assert_ne!(a, c);
        assert!(a.starts_with(r"\\.\pipe\ResonaSingleInstancePipe-"));
        assert_eq!(fallback, r"\\.\pipe\ResonaSingleInstancePipe");
    }

    #[test]
    fn deferred_activation_replays_once_upon_handler_attachment() {
        let dispatcher = ActivationDispatcher::default();
        let hits = Arc::new(AtomicUsize::new(0));

        // Multiple early signals before the window is constructed coalesce into one replay.
        dispatcher.trigger_activate();
        dispatcher.trigger_activate();
        assert_eq!(hits.load(Ordering::SeqCst), 0);

        let hits_clone = hits.clone();
        dispatcher.attach_handler(Arc::new(move || {
            hits_clone.fetch_add(1, Ordering::SeqCst);
        }));
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        // Subsequent signals invoke the attached handler immediately.
        dispatcher.trigger_activate();
        assert_eq!(hits.load(Ordering::SeqCst), 2);
    }

    #[cfg(target_os = "linux")]
    mod linux_tests {
        use super::*;
        use std::ffi::OsStr;
        use std::os::unix::net::UnixListener;
        use std::path::PathBuf;
        use std::sync::mpsc;

        fn unique_temp_dir(label: &str) -> PathBuf {
            let dir = std::env::temp_dir().join(format!(
                "resona-si-test-{label}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            std::fs::create_dir_all(&dir).expect("create temp dir");
            dir
        }

        #[test]
        fn linux_socket_path_prefers_xdg_runtime_dir_and_falls_back_to_tmp() {
            let dir = unique_temp_dir("xdg");
            let preferred = linux::resolve_socket_path(Some(dir.as_os_str()), 1000);
            assert_eq!(preferred, dir.join("resona-single-instance.sock"));

            let missing = dir.join("does-not-exist");
            let fallback_missing = linux::resolve_socket_path(Some(missing.as_os_str()), 1042);
            assert_eq!(fallback_missing, PathBuf::from("/tmp/resona-1042.sock"));

            let fallback_none = linux::resolve_socket_path(None, 2024);
            assert_eq!(fallback_none, PathBuf::from("/tmp/resona-2024.sock"));

            let fallback_empty = linux::resolve_socket_path(Some(OsStr::new("")), 2025);
            assert_eq!(fallback_empty, PathBuf::from("/tmp/resona-2025.sock"));

            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn unix_socket_primary_acquisition_secondary_notification_and_release() {
            let dir = unique_temp_dir("roundtrip");
            let sock = dir.join("resona.sock");

            // 1. Primary instance acquires the socket.
            let primary = match linux::acquire_at_path(sock.clone()) {
                AcquireOutcome::Primary(guard) => guard,
                AcquireOutcome::SecondaryNotified => panic!("expected primary acquisition"),
            };
            assert!(sock.exists());

            let (tx, rx) = mpsc::channel::<()>();
            primary.attach_handler(Arc::new(move || {
                let _ = tx.send(());
            }));

            // 2. Secondary launch detects the primary and delivers an activation signal.
            assert!(matches!(
                linux::acquire_at_path(sock.clone()),
                AcquireOutcome::SecondaryNotified
            ));
            rx.recv_timeout(Duration::from_secs(2))
                .expect("primary should receive activation callback from secondary");

            // 3. Releasing the primary cleans up the socket so an updated relaunch acquires cleanly.
            let handle = primary.handle();
            handle.release();
            // Idempotent second release must be safe.
            primary.release();
            assert!(!sock.exists());

            let next_primary = match linux::acquire_at_path(sock.clone()) {
                AcquireOutcome::Primary(guard) => guard,
                AcquireOutcome::SecondaryNotified => {
                    panic!("relaunched instance should become primary after release")
                }
            };
            drop(next_primary);
            assert!(!sock.exists());

            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn stale_unix_socket_from_crashed_instance_is_cleaned_up_and_rebound() {
            let dir = unique_temp_dir("stale");
            let sock = dir.join("resona.sock");

            // Simulate a crashed process that bound a socket and terminated without unlinking it.
            {
                let _listener = UnixListener::bind(&sock).expect("bind stale socket");
            }
            assert!(sock.exists());

            let primary = match linux::acquire_at_path(sock.clone()) {
                AcquireOutcome::Primary(guard) => guard,
                AcquireOutcome::SecondaryNotified => {
                    panic!("stale socket must be removed and rebound as primary")
                }
            };

            let (tx, rx) = mpsc::channel::<()>();
            primary.attach_handler(Arc::new(move || {
                let _ = tx.send(());
            }));

            assert!(matches!(
                linux::acquire_at_path(sock.clone()),
                AcquireOutcome::SecondaryNotified
            ));
            rx.recv_timeout(Duration::from_secs(2))
                .expect("rebound primary should handle secondary activation");

            drop(primary);
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn early_socket_activation_before_target_attachment_is_replayed() {
            let dir = unique_temp_dir("deferred");
            let sock = dir.join("resona.sock");

            let primary = match linux::acquire_at_path(sock.clone()) {
                AcquireOutcome::Primary(guard) => guard,
                AcquireOutcome::SecondaryNotified => panic!("expected primary acquisition"),
            };

            // Secondary activates BEFORE any WindowWakeTarget / TrayController is attached.
            assert!(matches!(
                linux::acquire_at_path(sock.clone()),
                AcquireOutcome::SecondaryNotified
            ));

            let hits = Arc::new(AtomicUsize::new(0));
            let hits_clone = hits.clone();
            primary.attach_handler(Arc::new(move || {
                hits_clone.fetch_add(1, Ordering::SeqCst);
            }));

            assert_eq!(
                hits.load(Ordering::SeqCst),
                1,
                "buffered early activation should replay immediately on attach"
            );

            drop(primary);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
