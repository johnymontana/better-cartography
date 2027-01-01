//! Transport and authority regressions. These are source drafts until the
//! coordinated runtime run; no same-process check qualifies #683's two-process
//! acceptance. The CLI integration suite owns that actual-process receipt.
use super::*;
use crate::{JobJournal, JobRequest, JobSpec, JobTicket, JournalHeader, NativeJobHooks};
use std::io::Write;

fn handle(session: &Session) -> crate::JobHandle {
    match session
        .register_job(JobSpec::export("export.raster.run", JobRequest::default()))
        .unwrap()
    {
        JobTicket::New(handle) => {
            handle.start().unwrap();
            handle
        }
        JobTicket::Existing(_) => panic!("unkeyed job must be new"),
    }
}

fn address(root: &Path, document: DocumentId) -> JobCancelAddress {
    let file = std::fs::read_dir(root.join(document.to_string()))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
        .unwrap();
    let text = std::fs::read_to_string(file).unwrap();
    serde_json::from_str::<JournalHeader>(text.lines().next().unwrap())
        .unwrap()
        .cancel
        .unwrap()
}

fn target(address: &JobCancelAddress, id: &JobId) -> JobCancelTarget {
    match exchange(
        address,
        Action::InspectTarget {
            address: address.clone(),
            job_id: id.clone(),
        },
    )
    .unwrap()
    {
        ResponseOutcome::Target { target } => target,
        _ => panic!("actual owner must supply an exact target"),
    }
}

fn refused(outcome: ResponseOutcome) {
    assert!(matches!(outcome, ResponseOutcome::Refused { .. }));
}

fn address_for_incarnation(
    root: &Path,
    document: DocumentId,
    incarnation: uuid::Uuid,
) -> JobCancelAddress {
    std::fs::read_dir(root.join(document.to_string()))
        .unwrap()
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            if path
                .extension()
                .is_none_or(|extension| extension != "jsonl")
            {
                return None;
            }
            let text = std::fs::read_to_string(path).ok()?;
            serde_json::from_str::<JournalHeader>(text.lines().next()?)
                .ok()?
                .cancel
        })
        .find(|address| address.incarnation_id == incarnation)
        .unwrap()
}

#[test]
fn same_uuid_json_reload_rotates_journal_epoch_but_preserves_original_running_job() {
    let root = tempfile::tempdir().unwrap();
    let mut session = Session::new("JSON reload owner");
    session.set_job_journal_directory(Some(root.path().into()));
    let document = session.document_id();
    let project = session.project_json().unwrap();
    let old_epoch = session.agent_document_control().incarnation_id();
    let old_work = handle(&session);
    let old_address = address_for_incarnation(root.path(), document, old_epoch);
    session.load_project_json(&project).unwrap();
    let new_epoch = session.agent_document_control().incarnation_id();
    assert_ne!(new_epoch, old_epoch);
    let new_work = handle(&session);
    let new_address = address_for_incarnation(root.path(), document, new_epoch);
    assert_eq!(
        old_address.registry_id, new_address.registry_id,
        "actual JSON reload keeps the registry"
    );
    assert_eq!(
        old_address.endpoint, new_address.endpoint,
        "one listener per registry"
    );
    assert_ne!(old_address.owner_nonce, new_address.owner_nonce);
    assert_eq!(
        target(&new_address, new_work.id()).incarnation_id,
        new_epoch
    );
    refused(
        exchange(
            &old_address,
            Action::InspectTarget {
                address: old_address.clone(),
                job_id: new_work.id().clone(),
            },
        )
        .unwrap(),
    );
    let mut wrong = target(&new_address, new_work.id());
    wrong.incarnation_id = old_epoch;
    wrong.owner_nonce = old_address.owner_nonce;
    refused(exchange(&new_address, Action::Cancel { target: wrong }).unwrap());
    assert!(
        cancel_remote(old_address, old_work.id().clone())
            .unwrap()
            .acknowledged
    );
    assert_eq!(
        session.job_record(new_work.id().as_str()).unwrap().state,
        JobState::Running
    );
    old_work
        .finish::<()>(Err(SessionError::Cancelled), Vec::new(), None)
        .unwrap_err();
    assert!(
        cancel_remote(new_address, new_work.id().clone())
            .unwrap()
            .acknowledged
    );
    new_work
        .finish::<()>(Err(SessionError::Cancelled), Vec::new(), None)
        .unwrap_err();
}

struct ThrowOnceOnCancelling(AtomicBool);

impl crate::JobObserver for ThrowOnceOnCancelling {
    fn job_event(&self, event: &crate::JobEvent) {
        if event.job.state == JobState::Cancelling && self.0.swap(false, Ordering::AcqRel) {
            panic!("deliberate cancelling-observer failure");
        }
    }
}

fn work_with_hook(session: &Session, hook: impl Fn() + Send + Sync + 'static) -> crate::JobHandle {
    match session
        .register_job(JobSpec::export("export.raster.run", JobRequest::default()).on_cancel(hook))
        .unwrap()
    {
        JobTicket::New(work) => {
            work.start().unwrap();
            work
        }
        JobTicket::Existing(_) => panic!("unkeyed job is new"),
    }
}

#[test]
fn throwing_observer_cannot_skip_hook_or_kill_the_listener() {
    let root = tempfile::tempdir().unwrap();
    let mut session = Session::new("Throwing observer owner");
    session.set_job_journal_directory(Some(root.path().into()));
    session.set_job_observer(Some(Arc::new(ThrowOnceOnCancelling(AtomicBool::new(true)))));
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let first = work_with_hook(&session, move || {
        counted.fetch_add(1, Ordering::AcqRel);
    });
    let address = address(root.path(), session.document_id());
    let error = cancel_remote(address.clone(), first.id().clone())
        .unwrap_err()
        .to_string();
    assert!(error.contains("acknowledgement is unknown"));
    assert!(error.contains("owner_memory_snapshot") && error.contains("pending"));
    assert!(
        !error.contains("\"acknowledged\""),
        "unknown observation must not claim confirmed acknowledgement"
    );
    assert_eq!(
        calls.load(Ordering::Acquire),
        1,
        "observer failure must not skip the actual hook"
    );
    assert_eq!(
        session.job_record(first.id().as_str()).unwrap().state,
        JobState::Cancelling
    );
    let recorded = JobJournal::read_all(root.path(), session.document_id());
    assert_eq!(
        recorded
            .iter()
            .find(|record| record.id == *first.id())
            .unwrap()
            .state,
        JobState::Cancelling,
        "remaining journal event is delivered after observer unwind; this readback is not an fsync guarantee"
    );
    assert!(
        cancel_remote(address.clone(), first.id().clone())
            .unwrap()
            .acknowledged
    );
    assert_eq!(
        calls.load(Ordering::Acquire),
        1,
        "no automatic or duplicate hook retry"
    );
    let second_calls = Arc::new(AtomicUsize::new(0));
    let counted = second_calls.clone();
    let second = work_with_hook(&session, move || {
        counted.fetch_add(1, Ordering::AcqRel);
    });
    let receipt = cancel_remote(address, second.id().clone()).unwrap();
    assert!(receipt.acknowledged);
    assert_eq!(receipt.physical_completion, JobPhysicalCompletion::Pending);
    assert_eq!(
        second_calls.load(Ordering::Acquire),
        1,
        "same listener handles independent cancellation after unwind"
    );
    first
        .finish::<()>(Err(SessionError::Cancelled), Vec::new(), None)
        .unwrap_err();
    second
        .finish::<()>(Err(SessionError::Cancelled), Vec::new(), None)
        .unwrap_err();
}

#[test]
fn throwing_hook_is_not_retried_and_later_independent_request_still_works() {
    let root = tempfile::tempdir().unwrap();
    let mut session = Session::new("Throwing hook owner");
    session.set_job_journal_directory(Some(root.path().into()));
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let first = work_with_hook(&session, move || {
        counted.fetch_add(1, Ordering::AcqRel);
        panic!("deliberate cancel-hook failure");
    });
    let address = address(root.path(), session.document_id());
    let error = cancel_remote(address.clone(), first.id().clone())
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("acknowledgement is unknown") && error.contains("owner_memory_snapshot")
    );
    assert!(error.contains("pending") && !error.contains("\"acknowledged\""));
    assert_eq!(calls.load(Ordering::Acquire), 1);
    assert!(
        cancel_remote(address.clone(), first.id().clone())
            .unwrap()
            .acknowledged
    );
    assert_eq!(
        calls.load(Ordering::Acquire),
        1,
        "a possibly executed hook cannot be automatically retried"
    );
    let second_calls = Arc::new(AtomicUsize::new(0));
    let counted = second_calls.clone();
    let second = work_with_hook(&session, move || {
        counted.fetch_add(1, Ordering::AcqRel);
    });
    assert!(
        cancel_remote(address, second.id().clone())
            .unwrap()
            .acknowledged
    );
    assert_eq!(second_calls.load(Ordering::Acquire), 1);
    assert_eq!(
        session
            .jobs()
            .retirement_snapshot()
            .physical_live_job_ids
            .len(),
        2,
        "callback unwind cannot fabricate physical teardown"
    );
    first
        .finish::<()>(Err(SessionError::Cancelled), Vec::new(), None)
        .unwrap_err();
    second
        .finish::<()>(Err(SessionError::Cancelled), Vec::new(), None)
        .unwrap_err();
}

#[test]
fn explicit_host_cancel_keeps_model_refusal_and_physical_receipt_distinct() {
    let root = tempfile::tempdir().unwrap();
    let mut owner = Session::new("Owner");
    owner.set_job_journal_directory(Some(root.path().into()));
    let mut reader = Session::new("Reader");
    reader
        .load_project_json(&owner.project_json().unwrap())
        .unwrap();
    reader.set_job_journal_directory(Some(root.path().into()));
    let work = handle(&owner);
    let id = work.id().clone();
    assert_eq!(
        reader
            .invoke(crate::InvokeRequest::new(
                "job.owner.cancel",
                serde_json::json!({"job_id":id})
            ))
            .name(),
        "unavailable",
        "ordinary invocation cannot borrow typed native or CLI authority"
    );
    assert!(
        reader.cancel_job(id.as_str()).is_err(),
        "journal visibility confers no ordinary cancellation authority"
    );
    let first = cancel_job_from_local_host(&mut reader, id.as_str()).unwrap();
    assert!(first.acknowledged);
    assert_eq!(first.state, JobState::Cancelling);
    assert_eq!(first.physical_completion, JobPhysicalCompletion::Pending);
    let duplicate = cancel_job_from_local_host(&mut reader, id.as_str()).unwrap();
    assert_eq!(duplicate, first);
    work.finish::<()>(Err(SessionError::Cancelled), Vec::new(), None)
        .unwrap_err();
    let final_receipt = cancel_job_from_local_host(&mut reader, id.as_str()).unwrap();
    assert!(!final_receipt.acknowledged);
    assert_eq!(final_receipt.state, JobState::Cancelled);
    assert_eq!(
        final_receipt.physical_completion,
        JobPhysicalCompletion::Settled
    );
}

#[test]
fn old_owner_registry_incarnation_registration_and_entry_nonces_are_refused() {
    let root = tempfile::tempdir().unwrap();
    let mut session = Session::new("Exact target");
    session.set_job_journal_directory(Some(root.path().into()));
    let owner = Arc::new(crate::JobHookRegistration::default());
    session.jobs().set_host_hooks(NativeJobHooks {
        registration: Some(owner),
        observer: None,
        admission: None,
    });
    let work = handle(&session);
    let address = address(root.path(), session.document_id());
    let exact = target(&address, work.id());
    let mut wrong_address = address.clone();
    wrong_address.owner_nonce = uuid::Uuid::new_v4();
    refused(
        exchange(
            &address,
            Action::InspectTarget {
                address: wrong_address,
                job_id: work.id().clone(),
            },
        )
        .unwrap(),
    );
    let mut wrong = exact.clone();
    wrong.registry_id = uuid::Uuid::new_v4().to_string();
    refused(exchange(&address, Action::Cancel { target: wrong }).unwrap());
    let mut wrong = exact.clone();
    wrong.incarnation_id = uuid::Uuid::new_v4();
    refused(exchange(&address, Action::Cancel { target: wrong }).unwrap());
    let mut wrong = exact.clone();
    wrong.registration_id = Some(uuid::Uuid::new_v4());
    refused(exchange(&address, Action::Cancel { target: wrong }).unwrap());
    let mut wrong = exact.clone();
    wrong.entry_nonce = uuid::Uuid::new_v4();
    refused(exchange(&address, Action::Cancel { target: wrong }).unwrap());
    let mut wrong = exact.clone();
    wrong.owner_nonce = uuid::Uuid::new_v4();
    refused(exchange(&address, Action::Cancel { target: wrong }).unwrap());
    let mut wrong = exact.clone();
    wrong.document_id = DocumentId::new();
    refused(exchange(&address, Action::Cancel { target: wrong }).unwrap());
    assert_eq!(
        session.job_record(work.id().as_str()).unwrap().state,
        JobState::Running
    );
    work.finish(Ok(()), Vec::new(), None).unwrap();
}

#[test]
fn save_as_reuses_one_endpoint_but_keeps_original_owner_nonce_and_document() {
    let root = tempfile::tempdir().unwrap();
    let mut session = Session::new("Save As");
    session.set_job_journal_directory(Some(root.path().into()));
    let original = session.document_id();
    let old_work = handle(&session);
    let old_address = address(root.path(), original);
    session.fork_document_identity();
    let new_work = handle(&session);
    let new_address = address(root.path(), session.document_id());
    assert_eq!(
        old_address.endpoint, new_address.endpoint,
        "Save As must not create another listener"
    );
    assert_ne!(old_address.owner_nonce, new_address.owner_nonce);
    let mut wrong = target(&old_address, old_work.id());
    wrong.document_id = new_address.document_id;
    refused(exchange(&new_address, Action::Cancel { target: wrong }).unwrap());
    let receipt = cancel_remote(old_address, old_work.id().clone()).unwrap();
    assert!(receipt.acknowledged);
    assert_eq!(
        session.job_record(new_work.id().as_str()).unwrap().state,
        JobState::Running
    );
    old_work
        .finish::<()>(Err(SessionError::Cancelled), Vec::new(), None)
        .unwrap_err();
    new_work.finish(Ok(()), Vec::new(), None).unwrap();
}

#[test]
fn close_and_drop_keep_original_endpoint_until_actual_issued_callback_settles() {
    let root = tempfile::tempdir().unwrap();
    let mut session = Session::new("Issued close");
    session.set_job_journal_directory(Some(root.path().into()));
    let document = session.document_id();
    let work = handle(&session);
    work.mark_external_issued();
    let id = work.id().clone();
    let address = address(root.path(), document);
    let journal_file = std::fs::read_dir(root.path().join(document.to_string()))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.extension()
                .is_some_and(|extension| extension == "jsonl")
        })
        .unwrap();
    drop(session);
    let journal_file = std::fs::File::open(journal_file).unwrap();
    // SAFETY: journal_file owns fd. The real retained writer lock, not merely
    // an Arc count or logical closed flag, must survive physical ownership.
    assert_ne!(
        unsafe { libc::flock(journal_file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) },
        0
    );
    let receipt = cancel_remote(address.clone(), id.clone()).unwrap();
    assert!(!receipt.acknowledged);
    assert_eq!(receipt.state, JobState::UnknownEffect);
    assert_eq!(receipt.physical_completion, JobPhysicalCompletion::Pending);
    work.finish(
        Ok(()),
        Vec::new(),
        Some(serde_json::json!({"actual_callback":true})),
    )
    .unwrap();
    // SAFETY: the actual handle is settled; no writer should retain this lock.
    assert_eq!(
        unsafe { libc::flock(journal_file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) },
        0
    );
    let actual = JobJournal::read_all(root.path(), document);
    assert_eq!(actual[0].state, JobState::Completed);
    // Even if the listener is still in its bounded idle-retirement interval,
    // its Weak registry cannot borrow a replacement owner.
    assert!(cancel_remote(address, id).is_err());
}

#[test]
fn malformed_oversized_protocol_and_unknown_authority_fields_do_not_cancel() {
    let root = tempfile::tempdir().unwrap();
    let mut session = Session::new("Bounded wire");
    session.set_job_journal_directory(Some(root.path().into()));
    let work = handle(&session);
    let address = address(root.path(), session.document_id());
    let exact = target(&address, work.id());
    let mut stream = connect(&address.endpoint, Instant::now() + DEADLINE).unwrap();
    write_frame(
        &mut stream,
        &serde_json::json!({"protocol":1,"request_id":uuid::Uuid::new_v4(),"uid":0,
        "action":{"action":"cancel","target":exact.clone()}}),
        Instant::now() + DEADLINE,
    )
    .unwrap();
    assert!(read_frame::<Response>(&mut stream, Instant::now() + DEADLINE).is_err());
    let mut stream = connect(&address.endpoint, Instant::now() + DEADLINE).unwrap();
    let too_large = vec![b'x'; FRAME_BYTES + 1];
    stream.write_all(&too_large).unwrap();
    assert!(read_frame::<Response>(&mut stream, Instant::now() + DEADLINE).is_err());
    let mut stream = connect(&address.endpoint, Instant::now() + DEADLINE).unwrap();
    let request = Request {
        protocol: 2,
        request_id: uuid::Uuid::new_v4(),
        action: Action::Cancel { target: exact },
    };
    write_frame(&mut stream, &request, Instant::now() + DEADLINE).unwrap();
    refused(
        read_frame::<Response>(&mut stream, Instant::now() + DEADLINE)
            .unwrap()
            .outcome,
    );
    assert_eq!(
        session.job_record(work.id().as_str()).unwrap().state,
        JobState::Running
    );
    let mut stream = connect(&address.endpoint, Instant::now() + DEADLINE).unwrap();
    stream.write_all(b"{\"protocol\":1").unwrap();
    stream.shutdown(std::net::Shutdown::Write).unwrap();
    assert!(read_frame::<Response>(&mut stream, Instant::now() + DEADLINE).is_err());
    assert_eq!(
        target(&address, work.id()).job_id,
        *work.id(),
        "truncation must not destroy the owner listener"
    );
    work.finish(Ok(()), Vec::new(), None).unwrap();
}

#[test]
fn local_socket_credentials_cloexec_and_sigpipe_are_configured_from_kernel() {
    let (left, right) = UnixStream::pair().unwrap();
    configure_stream(&left).unwrap();
    configure_stream(&right).unwrap();
    authenticate(&left).unwrap();
    authenticate(&right).unwrap();
    // SAFETY: left owns fd; F_GETFD reads its descriptor flags only.
    assert_ne!(
        unsafe { libc::fcntl(left.as_raw_fd(), libc::F_GETFD) } & libc::FD_CLOEXEC,
        0
    );
    drop(right);
    let mut left = left;
    assert!(
        write_frame(
            &mut left,
            &serde_json::json!({"closed":true}),
            Instant::now() + DEADLINE
        )
        .is_err(),
        "disconnection is an error, not process-terminating SIGPIPE"
    );
    // This same-UID check is not evidence of actual different-UID refusal. That
    // requires a separately privileged test user and remains an explicit gate.
}

#[test]
fn journal_address_cannot_redirect_the_current_document_to_another_document() {
    let root = tempfile::tempdir().unwrap();
    let mut first = Session::new("Expected document");
    let mut second = Session::new("Foreign document");
    first.set_job_journal_directory(Some(root.path().into()));
    second.set_job_journal_directory(Some(root.path().into()));
    let first_work = handle(&first);
    let second_work = handle(&second);
    let foreign_address = address(root.path(), second.document_id());
    let file = std::fs::read_dir(root.path().join(first.document_id().to_string()))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let original = std::fs::read_to_string(&file).unwrap();
    let mut lines = original.lines();
    let mut header: JournalHeader = serde_json::from_str(lines.next().unwrap()).unwrap();
    header.cancel = Some(foreign_address);
    let forged = format!(
        "{}\n{}\n",
        serde_json::to_string(&header).unwrap(),
        lines.collect::<Vec<_>>().join("\n")
    );
    std::fs::write(&file, forged).unwrap();
    let mut reader = Session::new("Reader");
    reader
        .load_project_json(&first.project_json().unwrap())
        .unwrap();
    reader.set_job_journal_directory(Some(root.path().into()));
    let error = cancel_job_from_local_host(&mut reader, first_work.id().as_str()).unwrap_err();
    assert!(error.to_string().contains("address names another document"));
    assert_eq!(
        first.job_record(first_work.id().as_str()).unwrap().state,
        JobState::Running
    );
    assert_eq!(
        second.job_record(second_work.id().as_str()).unwrap().state,
        JobState::Running
    );
    std::fs::write(file, original).unwrap();
    first_work.finish(Ok(()), Vec::new(), None).unwrap();
    second_work.finish(Ok(()), Vec::new(), None).unwrap();
}

#[test]
fn symlink_and_rebound_directory_are_not_followed_or_recursively_removed() {
    let root = tempfile::Builder::new()
        .prefix("carto-job-")
        .tempdir_in(endpoint_root())
        .unwrap();
    let path = root.path().join("cancel.sock");
    let listener = UnixListener::bind(&path).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let directory_metadata = std::fs::symlink_metadata(root.path()).unwrap();
    let socket_metadata = std::fs::symlink_metadata(&path).unwrap();
    let cleanup = OwnedDirectory {
        path: root.path().into(),
        directory: (directory_metadata.dev(), directory_metadata.ino()),
        socket: (socket_metadata.dev(), socket_metadata.ino()),
    };
    let displaced = root.path().with_extension("displaced");
    std::fs::rename(root.path(), &displaced).unwrap();
    std::fs::create_dir(root.path()).unwrap();
    let marker = root.path().join("replacement.txt");
    std::fs::write(&marker, b"preserve replacement").unwrap();
    drop(cleanup);
    assert!(
        marker.exists(),
        "cleanup must not remove a replaced directory"
    );
    let link = root.path().join("cancel.sock");
    std::os::unix::fs::symlink(displaced.join("cancel.sock"), &link).unwrap();
    assert!(connect(&link, Instant::now() + DEADLINE).is_err());
    drop(listener);
    std::fs::remove_dir_all(displaced).unwrap();
}

#[test]
fn endpoint_root_is_the_shared_tmp_except_inside_an_ios_container() {
    // macOS and Linux: the CLI host and the app must agree on one short root.
    #[cfg(not(all(target_vendor = "apple", not(target_os = "macos"))))]
    {
        assert_eq!(endpoint_root(), Path::new("/tmp"));
        assert!(endpoint_path_fits(&endpoint_root()));
    }
    // iOS: only the process temporary directory is writable.
    #[cfg(all(target_vendor = "apple", not(target_os = "macos")))]
    assert_eq!(endpoint_root(), std::env::temp_dir());
}

#[test]
fn a_root_too_long_for_a_socket_address_is_refused_before_anything_is_created() {
    // SAFETY: sockaddr_un is a plain C record; all-zero is a valid value.
    let capacity = unsafe { std::mem::zeroed::<libc::sockaddr_un>() }
        .sun_path
        .len();
    // "/carto-job-XXXXXX/cancel.sock" after the root.
    let suffix = 1 + ENDPOINT_DIRECTORY_PREFIX.len() + 6 + 1 + ENDPOINT_SOCKET.len();
    let longest = format!("/{}", "r".repeat(capacity - suffix - 2));
    assert_eq!(longest.len() + suffix, capacity - 1);
    assert!(endpoint_path_fits(Path::new(&longest)));
    assert!(!endpoint_path_fits(Path::new(&format!("{longest}r"))));
    // The shape of an iOS application container's temporary directory.
    assert!(!endpoint_path_fits(Path::new(
        "/private/var/mobile/Containers/Data/Application/\
         01234567-89AB-CDEF-0123-456789ABCDEF/tmp"
    )));
}

mod process;
