//! Private policy injection avoids contaminating the process-global engine owner.
use crate::*;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
    mpsc,
};

#[derive(Default)]
struct Host {
    used: Arc<AtomicU64>,
    requests: Mutex<Vec<NativeResourceRequest>>,
    refuse: Mutex<bool>,
    gate: Mutex<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>>,
}
#[derive(Debug)]
struct Grant {
    used: Arc<AtomicU64>,
    bytes: u64,
}
impl NativeResourceGrant for Grant {}
impl Drop for Grant {
    fn drop(&mut self) {
        self.used.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}
impl NativeResourceAdmission for Host {
    fn reserve(
        &self,
        request: NativeResourceRequest,
    ) -> Result<Arc<dyn NativeResourceGrant>, TerrainReadError> {
        self.requests.lock().unwrap().push(request);
        if *self.refuse.lock().unwrap() {
            return Err(TerrainReadError::ResourceRefused {
                reason: "test weights occupy budget".into(),
                scope_id: request.context.scope_id(),
                capacity_epoch: 7,
            });
        }
        self.used.fetch_add(request.bytes, Ordering::AcqRel);
        let grant = Arc::new(Grant {
            used: self.used.clone(),
            bytes: request.bytes,
        });
        if let Some((entered, release)) = self.gate.lock().unwrap().take() {
            entered.send(()).unwrap();
            release.recv().unwrap();
        }
        Ok(grant)
    }
    fn capacity_epoch(&self, _: u64) -> u64 {
        7
    }
}
fn budget(host: &Arc<Host>) -> TerrainMemoryBudget {
    let budget = TerrainMemoryBudget::new(100, 400).unwrap();
    budget.install_resources(host.clone()).unwrap();
    budget
}

#[test]
fn host_accounting_tracks_retained_native_output_after_logical_cancel() {
    let host = Arc::new(Host::default());
    let budget = budget(&host);
    let control = budget.control();
    let retained = Arc::new(control.reserve_bytes(60).unwrap());
    let last_owner = retained.clone();
    control.cancel();
    drop(retained);
    drop(control);
    assert_eq!(host.used.load(Ordering::Acquire), 60);
    assert_eq!(budget.used_bytes(), 60);
    drop(last_owner);
    assert_eq!(host.used.load(Ordering::Acquire), 0);
    assert_eq!(budget.used_bytes(), 0);
    assert!(budget.install_resources(Arc::new(Host::default())).is_err());
}

#[test]
fn refusal_rolls_back_native_bytes_without_changing_context_or_native_bound() {
    let host = Arc::new(Host::default());
    let budget = budget(&host);
    let context = NativeResourceContext::preview();
    assert_ne!(context.scope_id(), 0);
    assert_ne!(
        context.scope_id(),
        NativeResourceContext::preview().scope_id()
    );
    let control = budget.control().with_resource_context(context);
    *host.refuse.lock().unwrap() = true;
    assert!(
        matches!(control.reserve_bytes(60), Err(TerrainReadError::ResourceRefused { scope_id, capacity_epoch: 7, .. }) if scope_id == context.scope_id())
    );
    assert_eq!(budget.used_bytes(), 0);
    assert_eq!(budget.peak_bytes(), 0);
    assert_eq!(host.requests.lock().unwrap()[0].context, context);
    *host.refuse.lock().unwrap() = false;
    let retained = control.reserve_bytes(60).unwrap();
    assert!(matches!(
        control.reserve_bytes(41),
        Err(TerrainReadError::BudgetExceeded { .. })
    ));
    assert_eq!(
        host.requests.lock().unwrap().len(),
        2,
        "native hard bound rejects before calling host"
    );
    drop(retained);
}

#[test]
fn cancellation_while_host_grants_rolls_back_both_cpu_and_gpu_leases() {
    for gpu_only in [false, true] {
        let host = Arc::new(Host::default());
        let budget = budget(&host);
        let control = budget.control();
        let worker_control = control.clone();
        let (entered, entry) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        *host.gate.lock().unwrap() = Some((entered, gate));
        let worker = std::thread::spawn(move || {
            if gpu_only {
                worker_control.reserve_host_bytes(60).map(|_| ())
            } else {
                worker_control.reserve_bytes(60).map(|_| ())
            }
        });
        entry
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert_eq!(host.used.load(Ordering::Acquire), 60);
        control.cancel();
        assert_eq!(
            host.used.load(Ordering::Acquire),
            60,
            "cancel cannot free an in-progress host callback"
        );
        release.send(()).unwrap();
        assert_eq!(worker.join().unwrap(), Err(TerrainReadError::Cancelled));
        assert_eq!(host.used.load(Ordering::Acquire), 0);
        assert_eq!(budget.used_bytes(), 0);
    }
}

#[test]
fn late_private_hook_cannot_adopt_live_unaccounted_bytes() {
    let budget = TerrainMemoryBudget::new(100, 400).unwrap();
    let guard = budget.control().reserve_bytes(20).unwrap();
    assert!(budget.install_resources(Arc::new(Host::default())).is_err());
    drop(guard);
    budget.install_resources(Arc::new(Host::default())).unwrap();
}

#[test]
fn notifier_uses_weak_bounded_listeners_and_calls_outside_native_mutex() {
    struct Listener {
        budget: TerrainMemoryBudget,
        calls: AtomicU64,
    }
    impl NativeResourceCapacityListener for Listener {
        fn capacity_changed(&self) {
            // Reentering accounting here would deadlock if the notifier held its lock.
            let lease = self.budget.control().reserve_bytes(1).unwrap();
            self.calls.fetch_add(1, Ordering::AcqRel);
            drop(lease);
        }
    }
    let host = Arc::new(Host::default());
    let budget = budget(&host);
    let listener = Arc::new(Listener {
        budget: budget.clone(),
        calls: AtomicU64::new(0),
    });
    let erased: Arc<dyn NativeResourceCapacityListener> = listener.clone();
    let notifier = budget.capacity_notifier();
    budget
        .add_capacity_listener(Arc::downgrade(&erased))
        .unwrap();
    notifier.notify();
    assert_eq!(listener.calls.load(Ordering::Acquire), 1);
    drop(erased);
    drop(listener);
    notifier.notify();
    assert_eq!(host.used.load(Ordering::Acquire), 0);
}

#[test]
fn source_window_sampling_reuses_physical_scratch_without_per_cell_host_wakes() {
    use crate::sampling::{FootprintCubicSampler, MappedFootprint, footprint_cubic_v1};
    use carto_core::terrain::FootprintCubicV1;
    let host = Arc::new(Host::default());
    let budget = budget(&host);
    let control = budget.control();
    let policy = FootprintCubicV1 {
        max_axis_samples: 256,
        max_contributors: 65_536,
        max_stencil_residual_px: 0.01,
    };
    let footprint = MappedFootprint {
        center: [8.5, 9.5],
        corners: [[8., 9.], [9., 9.], [9., 10.], [8., 10.]],
        edge_midpoints: [[8.5, 9.], [9., 9.5], [8.5, 10.], [8., 9.5]],
    };
    let sample = |x: i64, y: i64| Ok(Some(x as f64 + 2. * y as f64));
    let expected = footprint_cubic_v1(&footprint, &policy, &control, sample).unwrap();
    assert_eq!(budget.used_bytes(), 0);
    host.requests.lock().unwrap().clear();
    let mut sampler = FootprintCubicSampler::default();
    for _ in 0..128 * 128 {
        assert_eq!(
            sampler
                .sample(&footprint, &policy, &control, sample)
                .unwrap(),
            expected
        );
    }
    assert_eq!(
        host.requests.lock().unwrap().len(),
        1,
        "one guarded allocation, not 16,384 callback pairs"
    );
    assert_eq!(budget.used_bytes(), 48);
    assert_eq!(host.used.load(Ordering::Acquire), 48);
    control.cancel();
    assert_eq!(
        sampler.sample(&footprint, &policy, &control, sample),
        Err(TerrainReadError::Cancelled)
    );
    assert_eq!(
        host.used.load(Ordering::Acquire),
        48,
        "logical cancellation cannot drop live scratch accounting"
    );
    drop(sampler);
    assert_eq!(budget.used_bytes(), 0);
    assert_eq!(host.used.load(Ordering::Acquire), 0);
}

#[test]
fn larger_sampling_support_retains_limits_and_releases_dead_scratch_before_admission() {
    use crate::sampling::{FootprintCubicSampler, MappedFootprint};
    use carto_core::terrain::FootprintCubicV1;
    let host = Arc::new(Host::default());
    let budget = budget(&host);
    let control = budget.control();
    let mut sampler = FootprintCubicSampler::default();
    let policy = FootprintCubicV1 {
        max_axis_samples: 256,
        max_contributors: 65_536,
        max_stencil_residual_px: 0.01,
    };
    let mut footprint = MappedFootprint {
        center: [8.5, 9.5],
        corners: [[8., 9.], [9., 9.], [9., 10.], [8., 10.]],
        edge_midpoints: [[8.5, 9.], [9., 9.5], [8.5, 10.], [8., 9.5]],
    };
    sampler
        .sample(&footprint, &policy, &control, |_, _| Ok(Some(3.)))
        .unwrap();
    footprint.corners = [[7.5, 8.5], [9.5, 8.5], [9.5, 10.5], [7.5, 10.5]];
    footprint.edge_midpoints = [[8.5, 8.5], [9.5, 9.5], [8.5, 10.5], [7.5, 9.5]];
    assert!(matches!(
        sampler.sample(&footprint, &policy, &control, |_, _| Ok(Some(3.))),
        Err(TerrainReadError::BudgetExceeded {
            requested: 112,
            available: 100
        })
    ));
    assert_eq!(budget.used_bytes(), 0);
    assert_eq!(host.used.load(Ordering::Acquire), 0);
    assert_eq!(
        host.requests.lock().unwrap().len(),
        1,
        "the native bound still rejects before host allocation"
    );
}

#[test]
fn reusable_sampling_scratch_cannot_borrow_a_previous_job_or_native_scope() {
    use crate::sampling::{FootprintCubicSampler, MappedFootprint};
    use carto_core::terrain::FootprintCubicV1;
    let host = Arc::new(Host::default());
    let budget = budget(&host);
    let control = budget.control();
    let same_job_new_scope = control.with_resource_context(NativeResourceContext::preview());
    let other_job = budget.control();
    let footprint = MappedFootprint {
        center: [8.5, 9.5],
        corners: [[8., 9.], [9., 9.], [9., 10.], [8., 10.]],
        edge_midpoints: [[8.5, 9.], [9., 9.5], [8.5, 10.], [8., 9.5]],
    };
    let mut sampler = FootprintCubicSampler::default();
    for control in [&control, &same_job_new_scope, &other_job] {
        assert_eq!(
            sampler
                .sample(
                    &footprint,
                    &FootprintCubicV1 {
                        max_axis_samples: 256,
                        max_contributors: 65_536,
                        max_stencil_residual_px: 0.01
                    },
                    control,
                    |_, _| Ok(Some(3.))
                )
                .unwrap(),
            Some(3.)
        );
        assert_eq!(
            budget.used_bytes(),
            48,
            "replace the dead previous owner's guard before admission"
        );
    }
    let requests = host.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    assert_ne!(
        requests[0].context.scope_id(),
        requests[1].context.scope_id()
    );
    assert_ne!(
        requests[1].context.scope_id(),
        requests[2].context.scope_id()
    );
    drop(requests);
    drop(sampler);
    assert_eq!(budget.used_bytes(), 0);
    assert_eq!(host.used.load(Ordering::Acquire), 0);
}
