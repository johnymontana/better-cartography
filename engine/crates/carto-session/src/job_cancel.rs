//! Narrow OS-account-authenticated job cancellation for an explicit CLI host
//! command (#683) and explicitly authorized typed native adapter (#629).
//! Journal metadata addresses an owner; it confers no agent authority. Ordinary
//! controlled invocation and registry/FFI cancellation do not call this client.

use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use carto_core::DocumentId;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::jobs::{JobId, JobState, Shared};
use crate::{Session, SessionError};

pub(crate) const PROTOCOL: u32 = 1;
const FRAME_BYTES: usize = 4096;
const MAX_ENDPOINTS: usize = 64;
const BACKLOG: i32 = 8;
const DEADLINE: Duration = Duration::from_secs(2);
const IDLE_POLL: Duration = Duration::from_millis(100);
static ENDPOINTS: AtomicUsize = AtomicUsize::new(0);
const ENDPOINT_DIRECTORY_PREFIX: &str = "carto-job-";
const ENDPOINT_SOCKET: &str = "cancel.sock";

/// Parent of every owned endpoint directory. Owner and client must agree on
/// it, because the client refuses any other location.
///
/// macOS and Linux keep the short shared `/tmp`, which the CLI host and the
/// app both reach. An iOS process (device or simulator) may only write inside
/// its own container, so there the root is the process temporary directory.
fn endpoint_root() -> PathBuf {
    #[cfg(all(target_vendor = "apple", not(target_os = "macos")))]
    {
        // SPIKE(ios): a container temporary directory is usually longer than a
        // Unix socket address allows (see `endpoint_path_fits`), so on a real
        // device the endpoint reports itself unavailable and only in-process
        // cancellation works. An iOS app is one process, so production should
        // either not start this endpoint on iOS at all or, if an app extension
        // ever needs it, place it in a short app-group container path.
        std::env::temp_dir()
    }
    #[cfg(not(all(target_vendor = "apple", not(target_os = "macos"))))]
    {
        PathBuf::from("/tmp")
    }
}

/// Whether `<root>/carto-job-XXXXXX/cancel.sock` fits a `sockaddr_un`, NUL
/// included. Checked before anything is created so that a root that is too
/// long leaves no directory behind.
fn endpoint_path_fits(root: &Path) -> bool {
    // tempfile appends six random characters to the prefix.
    let length = root.as_os_str().len()
        + 1
        + ENDPOINT_DIRECTORY_PREFIX.len()
        + 6
        + 1
        + ENDPOINT_SOCKET.len();
    // SAFETY: sockaddr_un is a plain C record; all-zero is a valid value.
    let address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    length < address.sun_path.len()
}

/// Addressing facts in a journal header. These are not bearer credentials.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobCancelAddress {
    pub protocol: u32,
    pub endpoint: PathBuf,
    pub document_id: DocumentId,
    pub incarnation_id: uuid::Uuid,
    pub registry_id: String,
    pub owner_nonce: uuid::Uuid,
}

/// Exact immutable identity supplied by the actual owner, never inferred from a
/// PID or an arbitrary journal event. A replaced entry gets another nonce.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobCancelTarget {
    pub document_id: DocumentId,
    pub incarnation_id: uuid::Uuid,
    pub registry_id: String,
    pub owner_nonce: uuid::Uuid,
    pub registration_id: Option<uuid::Uuid>,
    pub entry_nonce: uuid::Uuid,
    pub job_id: JobId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobPhysicalCompletion {
    /// The exact owner still holds its physical job lease.
    Pending,
    /// The exact owner's physical lease is absent. Logical terminal state alone
    /// is never used to produce this value.
    Settled,
    /// No authenticated live-owner receipt is available.
    Unknown,
}

/// Acknowledgement and actual physical ownership are separate facts. This says
/// nothing about reversing a published file. Output truth stays in the journal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct JobCancellationReceipt {
    pub job_id: JobId,
    /// Authenticated original target when available; absent for a legacy
    /// terminal journal or a nonjournaled local job. These facts grant no power.
    pub target: Option<JobCancelTarget>,
    pub acknowledged: bool,
    pub state: JobState,
    pub physical_completion: JobPhysicalCompletion,
}

/// A callback unwind cannot promise acknowledgement. These are only facts
/// captured under the exact owner's lock when cancellation was requested.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct JobCancellationObservation {
    provenance: ObservationProvenance,
    sequence: u64,
    job_id: JobId,
    target: Option<JobCancelTarget>,
    state: JobState,
    physical_completion: JobPhysicalCompletion,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ObservationProvenance {
    OwnerMemorySnapshot,
}

impl From<(JobCancellationReceipt, u64)> for JobCancellationObservation {
    fn from((receipt, sequence): (JobCancellationReceipt, u64)) -> Self {
        Self {
            provenance: ObservationProvenance::OwnerMemorySnapshot,
            sequence,
            job_id: receipt.job_id,
            target: receipt.target,
            state: receipt.state,
            physical_completion: receipt.physical_completion,
        }
    }
}

pub(crate) struct ExactCancellation {
    pub(crate) receipt: JobCancellationReceipt,
    pub(crate) sequence: u64,
    pub(crate) callback_panicked: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    protocol: u32,
    request_id: uuid::Uuid,
    action: Action,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    InspectTarget {
        address: JobCancelAddress,
        job_id: JobId,
    },
    Cancel {
        target: JobCancelTarget,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Response {
    protocol: u32,
    request_id: uuid::Uuid,
    outcome: ResponseOutcome,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case", deny_unknown_fields)]
enum ResponseOutcome {
    Target {
        target: JobCancelTarget,
    },
    Receipt {
        target: JobCancelTarget,
        receipt: JobCancellationReceipt,
    },
    Refused {
        reason: Refusal,
    },
    AcknowledgementUnknown {
        observed: Option<JobCancellationObservation>,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Refusal {
    Protocol,
    MissingOwner,
    StaleTarget,
    Unsupported,
}

pub(crate) struct Endpoint {
    path: PathBuf,
    stop: Arc<AtomicBool>,
    // Drop unlinks the exact owned endpoint synchronously. A short-lived CLI
    // must not exit before a background idle poll gets a chance to clean up.
    _directory: OwnedDirectory,
}

struct OwnedDirectory {
    path: PathBuf,
    directory: (u64, u64),
    socket: (u64, u64),
}

impl Drop for OwnedDirectory {
    fn drop(&mut self) {
        let socket = self.path.join("cancel.sock");
        let same_directory = std::fs::symlink_metadata(&self.path).is_ok_and(|metadata| {
            metadata.is_dir() && (metadata.dev(), metadata.ino()) == self.directory
        });
        if !same_directory {
            return;
        }
        if std::fs::symlink_metadata(&socket).is_ok_and(|metadata| {
            metadata.file_type().is_socket() && (metadata.dev(), metadata.ino()) == self.socket
        }) {
            let _ = std::fs::remove_file(socket);
        }
        // Never recursively delete unexpected/replacement contents. Other OS
        // accounts cannot modify the 0700 directory; same-UID code is trusted.
        let _ = std::fs::remove_dir(&self.path);
    }
}

impl Endpoint {
    pub(crate) fn start(owner: Weak<Shared>) -> io::Result<Arc<Self>> {
        ENDPOINTS
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                (count < MAX_ENDPOINTS).then_some(count + 1)
            })
            .map_err(|_| io::Error::other("local cancellation endpoint limit reached"))?;
        struct Slot;
        impl Drop for Slot {
            fn drop(&mut self) {
                ENDPOINTS.fetch_sub(1, Ordering::AcqRel);
            }
        }
        let slot = Slot;
        // A short, random, owned directory avoids sockaddr_un length limits.
        // tempfile creates it 0700; never create/unlink a journal-supplied path.
        let root = endpoint_root();
        if !endpoint_path_fits(&root) {
            return Err(io::Error::other(
                "the temporary directory path is too long for a local cancellation socket",
            ));
        }
        let directory = tempfile::Builder::new()
            .prefix(ENDPOINT_DIRECTORY_PREFIX)
            .tempdir_in(&root)?;
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))?;
        let path = directory.path().join(ENDPOINT_SOCKET);
        let listener = UnixListener::bind(&path)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        // SAFETY: listener owns this socket descriptor. Re-listening only bounds
        // its kernel pending-connection queue; no application queue is created.
        if unsafe { libc::listen(listener.as_raw_fd(), BACKLOG) } != 0 {
            return Err(io::Error::last_os_error());
        }
        listener.set_nonblocking(true)?;
        let directory_metadata = std::fs::symlink_metadata(directory.path())?;
        let socket_metadata = std::fs::symlink_metadata(&path)?;
        let directory = OwnedDirectory {
            path: directory.keep(),
            directory: (directory_metadata.dev(), directory_metadata.ino()),
            socket: (socket_metadata.dev(), socket_metadata.ino()),
        };
        let endpoint = Arc::new(Self {
            path,
            stop: Arc::new(AtomicBool::new(false)),
            _directory: directory,
        });
        let weak_endpoint = Arc::downgrade(&endpoint);
        let stop = endpoint.stop.clone();
        let _listener = std::thread::Builder::new()
            .name("carto-job-cancel".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                let _slot = slot;
                // One sequential handler per registry. A blocked host callback
                // cannot cause new request threads or a replacement listener.
                while !stop.load(Ordering::Acquire) {
                    if wait(
                        listener.as_raw_fd(),
                        libc::POLLIN,
                        Instant::now() + IDLE_POLL,
                    )
                    .is_err()
                    {
                        continue;
                    }
                    let Ok((mut stream, _)) = listener.accept() else {
                        continue;
                    };
                    let Some(endpoint) = weak_endpoint.upgrade() else {
                        break;
                    };
                    let _retained = endpoint;
                    // No request can unwind the sole listener. If authentication,
                    // parsing or response delivery unexpectedly panics, closing
                    // this connection leaves acknowledgement unknown to its client.
                    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        serve_connection(&mut stream, &owner)
                    }))
                    .is_err()
                    {
                        tracing::warn!(
                            "local job cancellation request panicked; acknowledgement is unknown"
                        );
                    }
                }
            })?;
        Ok(endpoint)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

fn serve_connection(stream: &mut UnixStream, owner: &Weak<Shared>) -> io::Result<()> {
    authenticate(stream)?;
    configure_stream(stream)?;
    let deadline = Instant::now() + DEADLINE;
    let request: Request = read_frame(stream, deadline)?;
    let request_id = request.request_id;
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if request.protocol != PROTOCOL {
            ResponseOutcome::Refused {
                reason: Refusal::Protocol,
            }
        } else if let Some(owner) = owner.upgrade() {
            match request.action {
                Action::InspectTarget { address, job_id } => owner
                    .inspect_cancel_target(&address, job_id.as_str())
                    .map(|target| ResponseOutcome::Target { target })
                    .unwrap_or_else(|reason| ResponseOutcome::Refused { reason }),
                Action::Cancel { target } => owner
                    .cancel_exact(&target)
                    .map(|result| {
                        if result.callback_panicked {
                            ResponseOutcome::AcknowledgementUnknown {
                                observed: Some((result.receipt, result.sequence).into()),
                            }
                        } else {
                            ResponseOutcome::Receipt {
                                target,
                                receipt: result.receipt,
                            }
                        }
                    })
                    .unwrap_or_else(|reason| ResponseOutcome::Refused { reason }),
            }
        } else {
            ResponseOutcome::Refused {
                reason: Refusal::MissingOwner,
            }
        }
    }))
    .unwrap_or(ResponseOutcome::AcknowledgementUnknown { observed: None });
    write_frame(
        stream,
        &Response {
            protocol: PROTOCOL,
            request_id,
            outcome,
        },
        deadline,
    )
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        // No join or callback wait. Field Drop removes only the exact owned
        // endpoint; the listener exits at its next bounded poll. Entered handlers
        // and physical job leases retain this endpoint until actual settlement.
        self.stop.store(true, Ordering::Release);
    }
}

fn uid() -> libc::uid_t {
    // SAFETY: geteuid has no arguments or memory preconditions.
    unsafe { libc::geteuid() }
}

fn authenticate(stream: &UnixStream) -> io::Result<()> {
    // getpeereid(3) is available on every Apple platform, iOS included.
    #[cfg(target_vendor = "apple")]
    let peer = {
        let mut user = 0;
        let mut group = 0;
        // SAFETY: the stream owns fd; both outputs point to initialized uid/gid.
        if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut user, &mut group) } != 0 {
            return Err(io::Error::last_os_error());
        }
        user
    };
    #[cfg(target_os = "linux")]
    let peer = {
        // SAFETY: ucred is a plain C record and all-zero is valid initialization.
        let mut credentials: libc::ucred = unsafe { std::mem::zeroed() };
        let mut size = std::mem::size_of_val(&credentials) as libc::socklen_t;
        // SAFETY: correctly sized writable ucred buffer and live socket fd.
        if unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut credentials as *mut libc::ucred).cast(),
                &mut size,
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
        if size as usize != std::mem::size_of_val(&credentials) {
            return Err(io::Error::other("invalid peer credential length"));
        }
        credentials.uid
    };
    #[cfg(not(any(target_vendor = "apple", target_os = "linux")))]
    {
        let _ = stream;
        Err(io::Error::other("local peer authentication is unavailable"))
    }
    #[cfg(any(target_vendor = "apple", target_os = "linux"))]
    {
        if peer != uid() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "different local account",
            ));
        }
        Ok(())
    }
}

fn configure_stream(stream: &UnixStream) -> io::Result<()> {
    let fd = stream.as_raw_fd();
    // SAFETY: fcntl operates only on the live descriptor owned by stream.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SO_NOSIGPIPE is Darwin's per-socket option on every Apple platform.
    #[cfg(target_vendor = "apple")]
    {
        let enabled = 1i32;
        // SAFETY: correct int option buffer and live socket. Raw-FD wrapping
        // does not promise std's socket construction setup, so set this here.
        if unsafe {
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_NOSIGPIPE,
                (&enabled as *const i32).cast(),
                std::mem::size_of_val(&enabled) as libc::socklen_t,
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    stream.set_nonblocking(true)
}

fn wait(fd: libc::c_int, events: libc::c_short, deadline: Instant) -> io::Result<()> {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "local cancellation deadline",
            ));
        }
        let mut poll = libc::pollfd {
            fd,
            events,
            revents: 0,
        };
        let timeout = left.as_millis().max(1).min(i32::MAX as u128) as i32;
        // SAFETY: poll points to one live pollfd and timeout is bounded.
        let result = unsafe { libc::poll(&mut poll, 1, timeout) };
        if result > 0 {
            return Ok(());
        }
        if result == 0 {
            continue;
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

fn read_frame<T: for<'de> Deserialize<'de>>(
    stream: &mut UnixStream,
    deadline: Instant,
) -> io::Result<T> {
    let mut bytes = Vec::with_capacity(FRAME_BYTES);
    let mut chunk = [0; 512];
    loop {
        wait(stream.as_raw_fd(), libc::POLLIN, deadline)?;
        match stream.read(&mut chunk) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "incomplete cancellation frame",
                ));
            }
            Ok(count) => {
                let end = chunk[..count].iter().position(|byte| *byte == b'\n');
                let slice = &chunk[..end.unwrap_or(count)];
                if bytes.len() + slice.len() > FRAME_BYTES {
                    return Err(io::Error::other("cancellation frame too large"));
                }
                bytes.extend_from_slice(slice);
                if end.is_some() {
                    return serde_json::from_slice(&bytes).map_err(io::Error::other);
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(error) => return Err(error),
        }
    }
}

fn write_frame(
    stream: &mut UnixStream,
    value: &impl Serialize,
    deadline: Instant,
) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
    if bytes.len() > FRAME_BYTES {
        return Err(io::Error::other("cancellation frame too large"));
    }
    bytes.push(b'\n');
    let mut written = 0;
    while written < bytes.len() {
        wait(stream.as_raw_fd(), libc::POLLOUT, deadline)?;
        #[cfg(target_os = "linux")]
        let flags = libc::MSG_NOSIGNAL;
        #[cfg(not(target_os = "linux"))]
        let flags = 0;
        // SAFETY: bytes is a live readable buffer and stream owns fd. Linux
        // suppresses SIGPIPE per-send; macOS configure_stream set SO_NOSIGPIPE.
        let count = unsafe {
            libc::send(
                stream.as_raw_fd(),
                bytes[written..].as_ptr().cast(),
                bytes.len() - written,
                flags,
            )
        };
        let result = if count < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(count as usize)
        };
        match result {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "cancellation connection closed",
                ));
            }
            Ok(count) => written += count,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn connect(path: &Path, deadline: Instant) -> io::Result<UnixStream> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("missing endpoint directory"))?;
    if path.file_name().is_none_or(|name| name != ENDPOINT_SOCKET)
        || parent.parent() != Some(endpoint_root().as_path())
        || parent.file_name().is_none_or(|name| {
            !name
                .as_bytes()
                .starts_with(ENDPOINT_DIRECTORY_PREFIX.as_bytes())
        })
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "not an owned cancellation endpoint path",
        ));
    }
    let directory = std::fs::symlink_metadata(parent)?;
    let socket = std::fs::symlink_metadata(path)?;
    if !directory.is_dir()
        || directory.uid() != uid()
        || directory.mode() & 0o077 != 0
        || !socket.file_type().is_socket()
        || socket.uid() != uid()
        || socket.mode() & 0o077 != 0
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "endpoint is not private to this account",
        ));
    }
    let path_bytes = path.as_os_str().as_bytes();
    // SAFETY: sockaddr_un is a plain C record initialized before use.
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if path_bytes.len() >= address.sun_path.len() {
        return Err(io::Error::other("endpoint path too long"));
    }
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (to, from) in address.sun_path.iter_mut().zip(path_bytes) {
        *to = *from as libc::c_char;
    }
    #[cfg(target_vendor = "apple")]
    {
        address.sun_len = std::mem::size_of_val(&address) as u8;
    }
    // SAFETY: socket has no memory preconditions; OwnedFd takes its sole owner.
    let raw = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: raw is freshly allocated and owned once.
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    let stream = UnixStream::from(fd);
    configure_stream(&stream)?;
    // SAFETY: address has a valid initialized Unix socket address and live fd.
    let result = unsafe {
        libc::connect(
            stream.as_raw_fd(),
            (&address as *const libc::sockaddr_un).cast(),
            std::mem::size_of_val(&address) as libc::socklen_t,
        )
    };
    if result != 0 {
        let error = io::Error::last_os_error();
        if !matches!(
            error.raw_os_error(),
            Some(libc::EINPROGRESS) | Some(libc::EAGAIN)
        ) {
            return Err(error);
        }
        wait(stream.as_raw_fd(), libc::POLLOUT, deadline)?;
        let mut error = 0i32;
        let mut size = std::mem::size_of_val(&error) as libc::socklen_t;
        // SAFETY: correctly sized writable int and live socket fd.
        if unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_ERROR,
                (&mut error as *mut i32).cast(),
                &mut size,
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
        if error != 0 {
            return Err(io::Error::from_raw_os_error(error));
        }
    }
    authenticate(&stream)?;
    let after_directory = std::fs::symlink_metadata(parent)?;
    let after_socket = std::fs::symlink_metadata(path)?;
    if (directory.dev(), directory.ino()) != (after_directory.dev(), after_directory.ino())
        || (socket.dev(), socket.ino()) != (after_socket.dev(), after_socket.ino())
    {
        return Err(io::Error::other("endpoint changed during connection"));
    }
    Ok(stream)
}

fn exchange(address: &JobCancelAddress, action: Action) -> Result<ResponseOutcome, SessionError> {
    let deadline = Instant::now() + DEADLINE;
    let mut stream = connect(&address.endpoint, deadline).map_err(transport_error)?;
    let request_id = uuid::Uuid::new_v4();
    write_frame(
        &mut stream,
        &Request {
            protocol: PROTOCOL,
            request_id,
            action,
        },
        deadline,
    )
    .map_err(transport_error)?;
    let response: Response = read_frame(&mut stream, deadline).map_err(transport_error)?;
    if response.protocol != PROTOCOL || response.request_id != request_id {
        return Err(transport_error(io::Error::other(
            "mismatched cancellation response",
        )));
    }
    Ok(response.outcome)
}

fn transport_error(error: io::Error) -> SessionError {
    SessionError::Other(format!(
        "cancellation acknowledgement is unknown: {error}; inspect the original job; no effect was retried"
    ))
}

fn unknown_acknowledgement(observed: Option<JobCancellationObservation>) -> SessionError {
    let observation = observed.and_then(|value| serde_json::to_string(&value).ok());
    let detail = observation.map_or(String::new(), |value| {
        format!("; proven owner-memory snapshot (not journal durability): {value}")
    });
    SessionError::Other(format!(
        "cancellation acknowledgement is unknown after owner callback failure{detail}; inspect the original job; no hook or effect was automatically retried"
    ))
}

#[cfg(test)]
pub(crate) fn cancel_remote(
    address: JobCancelAddress,
    job_id: JobId,
) -> Result<JobCancellationReceipt, SessionError> {
    prepare_remote(address, job_id)?.cancel()
}

/// An authenticated owner/entry snapshot. Execution never resolves a newer
/// journal owner after consent, replacement, or an unknown transport outcome.
#[derive(Debug)]
pub(crate) struct PreparedRemoteCancellation {
    address: JobCancelAddress,
    target: JobCancelTarget,
}

/// Trusted host preparation, never serialized or accepted as model input.
pub(crate) enum PreparedOwnerCancellation {
    Local {
        owner: Arc<Shared>,
        target: JobCancelTarget,
    },
    Remote {
        remote: Box<PreparedRemoteCancellation>,
        terminal_fallback: Option<JobCancellationReceipt>,
    },
    Terminal(JobCancellationReceipt),
}

impl PreparedOwnerCancellation {
    pub(crate) fn cancel(self) -> Result<JobCancellationReceipt, SessionError> {
        match self {
            Self::Local { owner, target } => {
                let actual = owner.cancel_exact(&target).map_err(|reason| {
                    SessionError::Other(format!(
                        "cancellation owner refused exact target: {reason:?}"
                    ))
                })?;
                if actual.callback_panicked {
                    return Err(unknown_acknowledgement(Some(
                        (actual.receipt, actual.sequence).into(),
                    )));
                }
                Ok(actual.receipt)
            }
            Self::Remote {
                remote,
                terminal_fallback,
            } => match (*remote).cancel() {
                Ok(receipt) => Ok(receipt),
                Err(error) => terminal_fallback.ok_or(error),
            },
            Self::Terminal(receipt) => Ok(receipt),
        }
    }
}

pub(crate) fn prepare_remote(
    address: JobCancelAddress,
    job_id: JobId,
) -> Result<PreparedRemoteCancellation, SessionError> {
    if address.protocol != PROTOCOL
        || address.registry_id.len() != 36
        || uuid::Uuid::parse_str(&address.registry_id).is_err()
    {
        return Err(SessionError::Other(
            "owner cancellation protocol or registry identity is unsupported".into(),
        ));
    }
    let target = match exchange(
        &address,
        Action::InspectTarget {
            address: address.clone(),
            job_id: job_id.clone(),
        },
    )? {
        ResponseOutcome::Target { target } => target,
        ResponseOutcome::Refused { reason } => {
            return Err(SessionError::Other(format!(
                "cancellation owner refused target: {reason:?}"
            )));
        }
        ResponseOutcome::AcknowledgementUnknown { .. } => {
            return Err(unknown_acknowledgement(None));
        }
        _ => {
            return Err(SessionError::Other(
                "unexpected cancellation target response".into(),
            ));
        }
    };
    if target.document_id != address.document_id
        || target.incarnation_id != address.incarnation_id
        || target.registry_id != address.registry_id
        || target.owner_nonce != address.owner_nonce
        || target.job_id != job_id
    {
        return Err(SessionError::Other(
            "owner supplied a different cancellation target; request refused".into(),
        ));
    }
    Ok(PreparedRemoteCancellation { address, target })
}

impl PreparedRemoteCancellation {
    pub(crate) fn cancel(self) -> Result<JobCancellationReceipt, SessionError> {
        let Self { address, target } = self;
        match exchange(
            &address,
            Action::Cancel {
                target: target.clone(),
            },
        )? {
            ResponseOutcome::Receipt {
                target: actual,
                receipt,
            } if actual == target
                && receipt.job_id == target.job_id
                && receipt.target.as_ref() == Some(&target) =>
            {
                Ok(receipt)
            }
            ResponseOutcome::Refused { reason } => Err(SessionError::Other(format!(
                "cancellation owner refused exact target: {reason:?}"
            ))),
            ResponseOutcome::AcknowledgementUnknown { observed } => {
                let observed = observed.filter(|observed| {
                    observed.job_id == target.job_id && observed.target.as_ref() == Some(&target)
                });
                Err(unknown_acknowledgement(observed))
            }
            _ => Err(SessionError::Other(
                "mismatched cancellation receipt; acknowledgement is unknown".into(),
            )),
        }
    }
}

/// Explicit trusted local CLI host command only. This is not a capability
/// adapter or a flag on invoke: model/FFI dispatch keeps existing policy and
/// foreign-owner refusal. The local OS account is the authentication boundary.
pub fn cancel_job_from_local_host(
    session: &mut Session,
    job_id: &str,
) -> Result<JobCancellationReceipt, SessionError> {
    if session.active_agent_run().is_some() {
        return Err(SessionError::JobRefused {
            reason: "cross-process cancellation needs an explicit local host command".into(),
        });
    }
    let parsed: JobId = job_id.parse()?;
    let job_id = parsed.as_str();
    let jobs = session.jobs();
    if let Some(before) = jobs.own_cancellation_receipt(job_id) {
        let acknowledged = session.cancel_job(job_id)?;
        let mut receipt = jobs.own_cancellation_receipt(job_id).unwrap_or(before);
        receipt.acknowledged = acknowledged;
        return Ok(receipt);
    }
    let journal = jobs
        .journal()
        .ok_or_else(|| SessionError::JobNotFound(job_id.into()))?;
    journal.cancel_from_local_host(job_id)
}

#[cfg(test)]
mod tests;
