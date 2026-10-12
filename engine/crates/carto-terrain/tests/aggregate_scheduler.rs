//! Aggregate preparation/window/conversion jobs share one preview generation.
use carto_terrain::{
    TerrainMemoryReservation, TerrainReadError,
    executor::{
        Backend,
        scheduler::{PreviewChannel, TerrainScheduler},
    },
};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
    mpsc,
};

fn scheduler() -> TerrainScheduler {
    TerrainScheduler::new(Backend::Cpu, 2 * 1024 * 1024, 64 * 1024 * 1024, 4, 0).unwrap()
}
struct Output {
    completed: usize,
    _memory: TerrainMemoryReservation,
    dropped: Arc<AtomicUsize>,
}
impl Drop for Output {
    fn drop(&mut self) {
        self.dropped.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn one_generation_retains_all_windows_and_conversion_until_publication() {
    let scheduler = scheduler();
    let drops = Arc::new(AtomicUsize::new(0));
    let counter = drops.clone();
    let job = scheduler
        .submit_preview_task(PreviewChannel(1), 1, move |_, control| {
            let memory = control.reserve_bytes(4096)?;
            let mut completed = 0;
            for _ in 0..3 {
                control.check_cancelled()?;
                completed += 1;
            }
            // Conversion is part of this same task, not an unguarded completion.
            control.check_cancelled()?;
            Ok(Output {
                completed,
                _memory: memory,
                dropped: counter,
            })
        })
        .unwrap();
    let delivery = job.wait().unwrap();
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    let result = delivery.publish(|value| value).unwrap();
    assert_eq!(result.completed, 3);
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    drop(result);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    // Notification can now cancel/invalidate without reentering a held mutex.
    scheduler.invalidate(PreviewChannel(1)).unwrap();
}

#[test]
fn superseding_during_last_conversion_drops_the_entire_old_result() {
    let scheduler = scheduler();
    let drops = Arc::new(AtomicUsize::new(0));
    let counter = drops.clone();
    let (started_tx, started) = mpsc::channel();
    let (release, blocked) = mpsc::channel();
    let old = scheduler
        .submit_preview_task(PreviewChannel(2), 1, move |_, control| {
            let result = Output {
                completed: 3,
                _memory: control.reserve_bytes(4096)?,
                dropped: counter,
            };
            started_tx.send(()).unwrap();
            blocked.recv().unwrap();
            // Even a task that omits its final check cannot publish stale output:
            // scheduler delivery and publication both recheck the generation.
            Ok(result)
        })
        .unwrap();
    started.recv().unwrap();
    let new = scheduler
        .submit_preview_task(PreviewChannel(2), 2, |_, _| Ok(7u32))
        .unwrap();
    release.send(()).unwrap();
    assert!(matches!(old.wait(), Err(TerrainReadError::Cancelled)));
    assert_eq!(new.wait().unwrap().publish(|v| **v).unwrap(), 7);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[test]
fn delivered_aggregate_becomes_unpublishable_on_invalidation_or_shutdown() {
    for close in [false, true] {
        let scheduler = scheduler();
        let drops = Arc::new(AtomicUsize::new(0));
        let counter = drops.clone();
        let result = scheduler
            .submit_preview_task(PreviewChannel(3), 1, move |_, control| {
                Ok(Output {
                    completed: 1,
                    _memory: control.reserve_bytes(4096)?,
                    dropped: counter,
                })
            })
            .unwrap()
            .wait()
            .unwrap();
        if close {
            drop(scheduler);
        } else {
            scheduler.invalidate(PreviewChannel(3)).unwrap();
        }
        assert!(matches!(
            result.publish(|_| panic!("stale publication")),
            Err(TerrainReadError::Cancelled)
        ));
        assert_eq!(drops.load(Ordering::SeqCst), 1);
    }
}

#[test]
fn task_panic_releases_work_and_does_not_kill_the_worker() {
    let scheduler = scheduler();
    let drops = Arc::new(AtomicUsize::new(0));
    let counter = drops.clone();
    let failed = scheduler
        .submit_export_task::<(), _>(move |_, control| {
            let _result = Output {
                completed: 0,
                _memory: control.reserve_bytes(4096)?,
                dropped: counter,
            };
            panic!("injected aggregate task failure");
        })
        .unwrap();
    assert!(failed.wait().is_err());
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    let recovered = scheduler
        .submit_export_task(|_, _| Ok(String::from("ready")))
        .unwrap();
    assert_eq!(
        recovered
            .wait()
            .unwrap()
            .publish(|v| (**v).clone())
            .unwrap(),
        "ready"
    );
}

struct ReenterOnDrop {
    scheduler: std::sync::Weak<TerrainScheduler>,
    done: mpsc::Sender<()>,
}
impl Drop for ReenterOnDrop {
    fn drop(&mut self) {
        if let Some(scheduler) = self.scheduler.upgrade() {
            scheduler.invalidate(PreviewChannel(999)).unwrap();
        }
        self.done.send(()).unwrap();
    }
}

#[test]
fn supersession_and_invalidation_release_reentrant_captures_after_unlock() {
    bounded(|| {
        use std::time::Duration;
        for supersede in [false, true] {
            let scheduler = Arc::new(scheduler());
            let (started_tx, started) = mpsc::channel();
            let (release, blocked) = mpsc::channel();
            let blocker = scheduler
                .submit_export_task(move |_, _| {
                    started_tx.send(()).unwrap();
                    blocked.recv().unwrap();
                    Ok(())
                })
                .unwrap();
            started.recv_timeout(Duration::from_secs(3)).unwrap();
            let (done_tx, done) = mpsc::channel();
            let capture = ReenterOnDrop {
                scheduler: Arc::downgrade(&scheduler),
                done: done_tx,
            };
            let queued = scheduler
                .submit_preview_task(PreviewChannel(8), 1, move |_, _| {
                    drop(capture);
                    Ok(())
                })
                .unwrap();
            let mutate = scheduler.clone();
            let (finished_tx, finished) = mpsc::channel();
            std::thread::spawn(move || {
                if supersede {
                    let replacement = mutate
                        .submit_preview_task(PreviewChannel(8), 2, |_, _| Ok(()))
                        .unwrap();
                    drop(replacement);
                } else {
                    mutate.invalidate(PreviewChannel(8)).unwrap();
                }
                finished_tx.send(()).unwrap();
            });
            done.recv_timeout(Duration::from_secs(3)).unwrap();
            finished.recv_timeout(Duration::from_secs(3)).unwrap();
            release.send(()).unwrap();
            blocker.wait().unwrap().publish(|_| ()).unwrap();
            assert!(matches!(queued.wait(), Err(TerrainReadError::Cancelled)));
        }
    });
}

#[test]
fn shutdown_releases_a_capture_owning_another_pending_handle_without_deadlock() {
    bounded(|| {
        use std::time::Duration;
        let scheduler = scheduler();
        let (started_tx, started) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        let blocker = scheduler
            .submit_export_task(move |_, _| {
                started_tx.send(()).unwrap();
                blocked.recv().unwrap();
                Ok(())
            })
            .unwrap();
        started.recv_timeout(Duration::from_secs(3)).unwrap();
        let nested = scheduler.submit_export_task(|_, _| Ok(())).unwrap();
        let queued = scheduler
            .submit_export_task(move |_, _| {
                drop(nested);
                Ok(())
            })
            .unwrap();
        let (done_tx, done) = mpsc::channel();
        std::thread::spawn(move || {
            drop(scheduler);
            done_tx.send(()).unwrap();
        });
        done.recv_timeout(Duration::from_secs(3)).unwrap();
        release.send(()).unwrap();
        assert!(matches!(blocker.wait(), Err(TerrainReadError::Cancelled)));
        assert!(matches!(queued.wait(), Err(TerrainReadError::Cancelled)));
    });
}

#[test]
fn full_queue_rejection_does_not_cancel_active_generation() {
    use std::time::Duration;
    let scheduler = TerrainScheduler::new(Backend::Cpu, 2 << 20, 64 << 20, 1, 0).unwrap();
    let (started_tx, started) = mpsc::channel();
    let (release, blocked) = mpsc::channel();
    let active = scheduler
        .submit_preview_task(PreviewChannel(21), 1, move |_, control| {
            started_tx.send(()).unwrap();
            blocked.recv().unwrap();
            control.check_cancelled()?;
            Ok(41)
        })
        .unwrap();
    started.recv_timeout(Duration::from_secs(3)).unwrap();
    let queued = scheduler.submit_export_task(|_, _| Ok(())).unwrap();
    assert!(
        scheduler
            .submit_preview_task(PreviewChannel(21), 2, |_, _| Ok(42))
            .is_err()
    );
    release.send(()).unwrap();
    assert_eq!(active.wait().unwrap().publish(|value| **value).unwrap(), 41);
    queued.wait().unwrap().publish(|_| ()).unwrap();
    let retry = scheduler
        .submit_preview_task(PreviewChannel(21), 2, |_, _| Ok(42))
        .unwrap();
    assert_eq!(retry.wait().unwrap().publish(|value| **value).unwrap(), 42);
}

fn bounded(work: impl FnOnce() + Send + 'static) {
    let (done_tx, done) = mpsc::channel();
    std::thread::spawn(move || {
        work();
        done_tx.send(()).unwrap();
    });
    // The test thread owns no scheduler or task handle whose Drop could wait
    // on the very mutex this regression is testing.
    done.recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
}

#[test]
fn ignoring_a_published_reentrant_result_releases_it_after_unlock() {
    bounded(|| {
        let scheduler = Arc::new(scheduler());
        let (done_tx, done) = mpsc::channel();
        let result = ReenterOnDrop {
            scheduler: Arc::downgrade(&scheduler),
            done: done_tx,
        };
        scheduler
            .submit_export_task(move |_, _| Ok(result))
            .unwrap()
            .wait()
            .unwrap()
            .publish(|_| ())
            .unwrap();
        done.recv_timeout(std::time::Duration::from_secs(3))
            .unwrap();
    });
}

#[test]
fn released_document_channels_do_not_cancel_others_or_revalidate_old_deliveries() {
    bounded(|| {
        let scheduler = scheduler();
        let a = PreviewChannel::unique().unwrap();
        let b = PreviewChannel::unique().unwrap();
        assert_ne!(a, b);
        let baseline = scheduler.budget().used_bytes();
        let old = scheduler
            .submit_preview_task(a, 1, |_, control| control.reserve_bytes(100_000))
            .unwrap()
            .wait()
            .unwrap();
        let other = scheduler
            .submit_preview_task(b, 1, |_, control| control.reserve_bytes(100_000))
            .unwrap()
            .wait()
            .unwrap();
        assert!(
            scheduler.budget().used_bytes() >= baseline + 200_000,
            "both documents charge the same aggregate ledger"
        );
        scheduler.release_channel(a).unwrap();
        // Even misuse of an explicit released ID cannot make the old delivery
        // current: its distinct serial remains invalid under the replacement.
        let replacement = scheduler.submit_preview_task(a, 1, |_, _| Ok(31)).unwrap();
        assert!(matches!(
            old.publish(|_| ()),
            Err(TerrainReadError::Cancelled)
        ));
        let retained = other.publish(|value| value).unwrap();
        assert!(scheduler.budget().used_bytes() >= baseline + 100_000);
        assert_eq!(
            replacement
                .wait()
                .unwrap()
                .publish(|value| **value)
                .unwrap(),
            31
        );
        drop(retained);
        assert_eq!(scheduler.budget().used_bytes(), baseline);
        scheduler.release_channel(a).unwrap();
        scheduler.release_channel(b).unwrap();
    });
}

#[test]
fn released_channels_do_not_accumulate_lifetime_registry_entries() {
    let scheduler = scheduler();
    for _ in 0..1030 {
        let channel = PreviewChannel::unique().unwrap();
        let result = scheduler
            .submit_preview_task(channel, 1, |_, _| Ok(()))
            .unwrap();
        result.wait().unwrap().publish(|_| ()).unwrap();
        scheduler.release_channel(channel).unwrap();
    }
}
