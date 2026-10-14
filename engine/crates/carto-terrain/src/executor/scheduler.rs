//! Bounded coalescing worker; publication is checked again at the commit boundary.
use super::*;
use crate::TerrainMemoryBudget;
use std::{
    any::Any,
    collections::BTreeMap,
    marker::PhantomData,
    sync::{
        Condvar, Mutex, Weak,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
};
pub type ProviderFactory =
    Arc<dyn Fn(&TerrainReadControl) -> Result<Box<dyn ElevationProvider>> + Send + Sync>;
pub type MaskProviderFactory = Arc<
    dyn Fn(&TerrainReadControl) -> Result<Box<dyn crate::masks::VectorMaskProvider>> + Send + Sync,
>;
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct PreviewChannel(pub u128);
#[derive(Clone, Copy, PartialEq, Eq)]
struct Ticket {
    channel: Option<PreviewChannel>,
    generation: u64,
    serial: u64,
}
static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
fn unique_id() -> Result<u64> {
    NEXT_ID
        .fetch_update(
            std::sync::atomic::Ordering::Relaxed,
            std::sync::atomic::Ordering::Relaxed,
            |id| id.checked_add(1),
        )
        .map_err(|_| invalid("terrain scheduler identity exhausted"))
}
impl PreviewChannel {
    /// Process-unique identity, never reused after release. The high half is
    /// reserved for allocated channels, apart from older explicit test IDs.
    pub fn unique() -> Result<Self> {
        Ok(Self((1u128 << 127) | u128::from(unique_id()?)))
    }
}
type TaskValue = Box<dyn Any + Send>;
type Task = Box<dyn FnOnce(&mut TerrainExecutor, &TerrainReadControl) -> Result<TaskValue> + Send>;
struct Job {
    execute: Task,
    control: TerrainReadControl,
    ticket: Ticket,
    sender: mpsc::SyncSender<Result<TaskValue>>,
    notify: Option<Arc<dyn Fn() + Send + Sync>>,
    _metadata: crate::TerrainMemoryReservation,
}
struct State {
    queue: VecDeque<Job>,
    generations: BTreeMap<PreviewChannel, Ticket>,
    capacity_waiters: BTreeMap<PreviewChannel, Arc<dyn Fn() + Send + Sync>>,
    active: Option<(Ticket, TerrainReadControl)>,
    shutdown: bool,
}
struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    capacity_epoch: AtomicU64,
    _metadata: crate::TerrainMemoryReservation,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerrainSchedulerState {
    pub queued: usize,
    pub active: bool,
    pub preview_channels: usize,
    pub capacity_waiters: usize,
    pub used_bytes: u64,
    pub limit_bytes: u64,
}
pub struct TerrainScheduler {
    shared: Arc<Shared>,
    budget: TerrainMemoryBudget,
    max_pending: usize,
}
pub struct TerrainTaskHandle<T> {
    receiver: mpsc::Receiver<Result<TaskValue>>,
    control: TerrainReadControl,
    shared: Weak<Shared>,
    ticket: Ticket,
    cancel_on_drop: bool,
    _result: PhantomData<fn() -> T>,
}
/// A task's inline result allocation remains charged while a published clone
/// exists. Any allocations reachable from T must additionally carry their own
/// leases; Deref provides no way to detach T from this ownership wrapper.
pub struct TerrainTaskOutput<T> {
    value: T,
    _metadata: crate::TerrainMemoryReservation,
}
impl<T> std::ops::Deref for TerrainTaskOutput<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.value
    }
}
pub struct TerrainTaskDelivery<T> {
    value: TerrainTaskOutput<T>,
    control: TerrainReadControl,
    shared: Weak<Shared>,
    ticket: Ticket,
}
pub type JobHandle = TerrainTaskHandle<TerrainExecution>;
pub type TerrainDelivery = TerrainTaskDelivery<TerrainExecution>;

impl<T> TerrainTaskDelivery<T> {
    /// The short callback runs under the generation lock. Do not submit another job
    /// or block on I/O here. Do not acquire Session or notify an observer from
    /// this callback; notify only after it returns and the generation lock drops.
    pub fn publish<R>(self, mut accept: impl FnMut(Arc<TerrainTaskOutput<T>>) -> R) -> Result<R> {
        // Keep a reference and the borrowed callback alive outside the lock.
        // An ignored callback argument (or its captures) can otherwise destroy
        // a reentrant owner implicitly, even when the callback does no work.
        let value = Arc::new(self.value);
        self.control.check_cancelled()?;
        let shared = self.shared.upgrade().ok_or(TerrainReadError::Cancelled)?;
        let state = shared
            .state
            .lock()
            .map_err(|_| invalid("scheduler poisoned"))?;
        if state.shutdown || !current(&state, self.ticket) {
            return Err(TerrainReadError::Cancelled);
        }
        self.control.check_cancelled()?;
        let published = accept(value.clone());
        drop(state);
        drop(value);
        Ok(published)
    }
}
impl<T: Send + 'static> TerrainTaskHandle<T> {
    pub fn cancel(&self) {
        // Serialize with the publication boundary, not just its atomic check.
        if let Some(shared) = self.shared.upgrade() {
            let _state = shared.state.lock();
            self.control.cancel();
        } else {
            self.control.cancel();
        }
    }
    pub fn wait(mut self) -> Result<TerrainTaskDelivery<T>> {
        let value = self
            .receiver
            .recv()
            .map_err(|_| TerrainReadError::Cancelled)??;
        self.control.check_cancelled()?;
        self.cancel_on_drop = false;
        Ok(TerrainTaskDelivery {
            value: decode(value)?,
            control: self.control.clone(),
            shared: self.shared.clone(),
            ticket: self.ticket,
        })
    }
    pub fn try_take(&mut self) -> Result<Option<TerrainTaskDelivery<T>>> {
        match self.receiver.try_recv() {
            Ok(result) => {
                self.cancel_on_drop = false;
                Ok(Some(TerrainTaskDelivery {
                    value: decode(result?)?,
                    control: self.control.clone(),
                    shared: self.shared.clone(),
                    ticket: self.ticket,
                }))
            }
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => Err(TerrainReadError::Cancelled),
        }
    }
}
fn decode<T: Send + 'static>(value: TaskValue) -> Result<TerrainTaskOutput<T>> {
    value
        .downcast::<TerrainTaskOutput<T>>()
        .map(|value| *value)
        .map_err(|_| invalid("terrain task result type mismatch"))
}
fn current(state: &State, t: Ticket) -> bool {
    t.channel
        .is_none_or(|c| state.generations.get(&c) == Some(&t))
}
impl TerrainScheduler {
    pub fn new(
        backend: Backend,
        requested_bytes: u64,
        physical_ram: u64,
        max_pending: usize,
        cache_bytes: u64,
    ) -> Result<Self> {
        Self::with_budget(
            backend,
            TerrainMemoryBudget::new(requested_bytes, physical_ram)?,
            max_pending,
            cache_bytes,
        )
    }

    /// Production shares a process ledger with native drawing and export;
    /// `new` remains an explicitly isolated budget for tests/standalone users.
    pub fn with_budget(
        backend: Backend,
        budget: TerrainMemoryBudget,
        max_pending: usize,
        cache_bytes: u64,
    ) -> Result<Self> {
        if max_pending == 0 || max_pending > 1024 {
            return Err(invalid("pending queue must be 1..1024"));
        }
        let metadata = budget
            .control()
            .reserve_bytes(1024 * 256 + max_pending as u64 * 1024)?;
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                queue: VecDeque::new(),
                generations: BTreeMap::new(),
                capacity_waiters: BTreeMap::new(),
                active: None,
                shutdown: false,
            }),
            wake: Condvar::new(),
            capacity_epoch: AtomicU64::new(1),
            _metadata: metadata,
        });
        let worker = Arc::clone(&shared);
        let cache_bytes = cache_bytes.min(budget.limit() / 4);
        thread::Builder::new()
            .name("carto-terrain".into())
            .spawn(move || {
                let mut executor = TerrainExecutor::new(backend, cache_bytes);
                loop {
                    let (job, waiters) = {
                        let mut s = worker.state.lock().expect("scheduler state");
                        while s.queue.is_empty() && s.capacity_waiters.is_empty() && !s.shutdown {
                            s = worker.wake.wait(s).expect("scheduler wake");
                        }
                        if s.shutdown {
                            break;
                        }
                        let job = s.queue.pop_front();
                        if let Some(job) = &job {
                            s.active = Some((job.ticket, job.control.clone()));
                        }
                        let waiters = capacity_changed(&worker, &mut s);
                        (job, waiters)
                    };
                    notify_waiters(waiters);
                    let Some(job) = job else { continue };
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        job.control.check_cancelled()?;
                        (job.execute)(&mut executor, &job.control)
                    }))
                    .unwrap_or_else(|_| Err(invalid("terrain worker panicked")));
                    let deliver = {
                        let mut s = worker.state.lock().expect("scheduler state");
                        s.active = None;
                        !s.shutdown
                            && current(&s, job.ticket)
                            && job.control.check_cancelled().is_ok()
                    };
                    // The consumed task closure no longer exists. Release its
                    // metadata before publishing an error/notification, so a
                    // capacity-refused consumer stamps its retry epoch after
                    // temporary task guards unwind rather than spinning on its
                    // own later metadata release.
                    drop(job._metadata);
                    // Sending can drop an arbitrary result when the receiver
                    // disappeared. Its destructor may reenter this scheduler.
                    // Publication still checks the generation after delivery.
                    if deliver {
                        let _ = job.sender.try_send(result);
                    } else {
                        let _ = job.sender.try_send(Err(TerrainReadError::Cancelled));
                    }
                    if let Some(notify) = job.notify {
                        // Observer code is never under the scheduler lock. A
                        // broken observer must not terminate the shared worker.
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| notify()));
                    }
                }
            })
            .map_err(|e| TerrainReadError::Io(e.to_string()))?;
        Ok(Self {
            shared,
            budget,
            max_pending,
        })
    }
    pub fn capacity_epoch(&self) -> u64 {
        self.shared.capacity_epoch.load(Ordering::Acquire)
    }
    pub fn state(&self) -> Result<TerrainSchedulerState> {
        let state = self
            .shared
            .state
            .lock()
            .map_err(|_| invalid("scheduler poisoned"))?;
        Ok(TerrainSchedulerState {
            queued: state.queue.len(),
            active: state.active.is_some(),
            preview_channels: state.generations.len(),
            capacity_waiters: state.capacity_waiters.len(),
            used_bytes: self.budget.used_bytes(),
            limit_bytes: self.budget.limit(),
        })
    }
    pub fn budget(&self) -> &TerrainMemoryBudget {
        &self.budget
    }
    /// One generation owns preparation, all bounded windows, conversion and
    /// final publication. Large captured resources/results must retain leases
    /// from this scheduler's shared budget; this method charges inline closure
    /// metadata, not arbitrary allocations hidden behind captured pointers.
    pub fn submit_preview_task<T, F>(
        &self,
        channel: PreviewChannel,
        generation: u64,
        execute: F,
    ) -> Result<TerrainTaskHandle<T>>
    where
        T: Send + 'static,
        F: FnOnce(&mut TerrainExecutor, &TerrainReadControl) -> Result<T> + Send + 'static,
    {
        self.submit_task(
            Ticket {
                channel: Some(channel),
                generation,
                serial: 0,
            },
            execute,
        )
    }

    /// As above, with a readiness notification after delivery and outside all
    /// scheduler locks. The notifier must be short; it may collect the handle.
    pub fn submit_preview_task_with_notify<T, F>(
        &self,
        channel: PreviewChannel,
        generation: u64,
        execute: F,
        notify: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<TerrainTaskHandle<T>>
    where
        T: Send + 'static,
        F: FnOnce(&mut TerrainExecutor, &TerrainReadControl) -> Result<T> + Send + 'static,
    {
        self.submit_preview_task_with_context(
            channel,
            generation,
            crate::NativeResourceContext::default(),
            execute,
            notify,
        )
    }

    pub fn submit_preview_task_with_context<T, F>(
        &self,
        channel: PreviewChannel,
        generation: u64,
        context: crate::NativeResourceContext,
        execute: F,
        notify: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<TerrainTaskHandle<T>>
    where
        T: Send + 'static,
        F: FnOnce(&mut TerrainExecutor, &TerrainReadControl) -> Result<T> + Send + 'static,
    {
        self.submit_task_notifying(
            Ticket {
                channel: Some(channel),
                generation,
                serial: 0,
            },
            execute,
            Some(notify),
            context,
        )
    }

    /// Independently cancellable immutable work, behind pending previews.
    pub fn submit_export_task<T, F>(&self, execute: F) -> Result<TerrainTaskHandle<T>>
    where
        T: Send + 'static,
        F: FnOnce(&mut TerrainExecutor, &TerrainReadControl) -> Result<T> + Send + 'static,
    {
        self.submit_task(
            Ticket {
                channel: None,
                generation: 0,
                serial: 0,
            },
            execute,
        )
    }
    pub fn submit_preview(
        &self,
        channel: PreviewChannel,
        generation: u64,
        plan: Arc<CompiledTerrainPlan>,
        factory: ProviderFactory,
        window: GridWindow,
    ) -> Result<JobHandle> {
        self.submit(
            Ticket {
                channel: Some(channel),
                generation,
                serial: 0,
            },
            plan,
            factory,
            None,
            window,
        )
    }
    pub fn submit_export(
        &self,
        plan: Arc<CompiledTerrainPlan>,
        factory: ProviderFactory,
        window: GridWindow,
    ) -> Result<JobHandle> {
        self.submit(
            Ticket {
                channel: None,
                generation: 0,
                serial: 0,
            },
            plan,
            factory,
            None,
            window,
        )
    }
    /// Mask acquisition is performed by the worker under the same cancellation
    /// and memory ledger as DEM acquisition. Factories must return pinned inputs.
    pub fn submit_preview_with_masks(
        &self,
        channel: PreviewChannel,
        generation: u64,
        plan: Arc<CompiledTerrainPlan>,
        factory: ProviderFactory,
        masks: MaskProviderFactory,
        window: GridWindow,
    ) -> Result<JobHandle> {
        self.submit(
            Ticket {
                channel: Some(channel),
                generation,
                serial: 0,
            },
            plan,
            factory,
            Some(masks),
            window,
        )
    }
    pub fn submit_export_with_masks(
        &self,
        plan: Arc<CompiledTerrainPlan>,
        factory: ProviderFactory,
        masks: MaskProviderFactory,
        window: GridWindow,
    ) -> Result<JobHandle> {
        self.submit(
            Ticket {
                channel: None,
                generation: 0,
                serial: 0,
            },
            plan,
            factory,
            Some(masks),
            window,
        )
    }
    fn submit(
        &self,
        ticket: Ticket,
        plan: Arc<CompiledTerrainPlan>,
        factory: ProviderFactory,
        masks: Option<MaskProviderFactory>,
        window: GridWindow,
    ) -> Result<JobHandle> {
        plan.required_windows(window)?;
        self.submit_task(ticket, move |executor, control| {
            let mut provider = factory(control)?;
            let mut masks: Box<dyn crate::masks::VectorMaskProvider> = match masks {
                Some(factory) => factory(control)?,
                None => Box::new(crate::masks::NoVectorMasks),
            };
            executor.execute_window_with_masks(
                &plan,
                provider.as_mut(),
                masks.as_mut(),
                window,
                control,
            )
        })
    }
    fn submit_task<T, F>(&self, ticket: Ticket, execute: F) -> Result<TerrainTaskHandle<T>>
    where
        T: Send + 'static,
        F: FnOnce(&mut TerrainExecutor, &TerrainReadControl) -> Result<T> + Send + 'static,
    {
        let context = if ticket.channel.is_none() {
            crate::NativeResourceContext::new(
                crate::NativeResourceKind::TerrainRender,
                crate::NativeResourcePriority::UserRequest,
                "terrain export",
            )
        } else {
            crate::NativeResourceContext::preview()
        };
        self.submit_task_notifying(ticket, execute, None, context)
    }
    fn submit_task_notifying<T, F>(
        &self,
        mut ticket: Ticket,
        execute: F,
        notify: Option<Arc<dyn Fn() + Send + Sync>>,
        context: crate::NativeResourceContext,
    ) -> Result<TerrainTaskHandle<T>>
    where
        T: Send + 'static,
        F: FnOnce(&mut TerrainExecutor, &TerrainReadControl) -> Result<T> + Send + 'static,
    {
        let control = self.budget.control().with_resource_context(context);
        let metadata = control.reserve_bytes(std::mem::size_of::<F>() as u64)?;
        let output_bytes = std::mem::size_of::<TerrainTaskOutput<T>>()
            .checked_add(2 * std::mem::size_of::<usize>())
            .ok_or_else(|| invalid("terrain task result metadata overflow"))?;
        let output_metadata = control.reserve_bytes(output_bytes as u64)?;
        // Declare the retired job before the lock so even error returns release
        // its arbitrary captures only after unlocking. Coalescing guarantees
        // at most one queued job per preview channel, without extra allocation.
        let mut retired = None;
        let mut retired_waiter = None;
        let mut s = self
            .shared
            .state
            .lock()
            .map_err(|_| invalid("scheduler poisoned"))?;
        if s.shutdown {
            return Err(TerrainReadError::Cancelled);
        }
        // A rejected admission must not cancel active work or advance its
        // generation. Only a queued replacement can free capacity atomically.
        let replaces_queued = ticket.channel.is_some_and(|channel| {
            s.queue
                .iter()
                .any(|job| job.ticket.channel == Some(channel))
        });
        if s.queue.len() >= self.max_pending && !replaces_queued {
            if let (Some(channel), Some(notify)) = (ticket.channel, notify) {
                if !s.capacity_waiters.contains_key(&channel) && s.capacity_waiters.len() >= 1024 {
                    drop(s);
                    return Err(invalid(
                        "terrain scheduler supports at most 1024 capacity waiters",
                    ));
                }
                // Declare retirement before locking: arbitrary callback captures
                // are never destroyed beneath Shared.state on this early return.
                retired_waiter = s.capacity_waiters.insert(channel, notify);
            }
            let epoch = self.capacity_epoch();
            drop(s);
            drop(retired_waiter);
            return Err(TerrainReadError::SchedulerBusy {
                capacity_epoch: epoch,
            });
        }
        if let Some(channel) = ticket.channel {
            if !s.generations.contains_key(&channel) && s.generations.len() >= 1024 {
                return Err(invalid(
                    "terrain scheduler supports at most 1024 preview channels",
                ));
            }
            if s.generations
                .get(&channel)
                .is_some_and(|g| g.generation >= ticket.generation)
            {
                return Err(invalid("preview generation must increase"));
            }
            ticket.serial = unique_id()?;
            retired_waiter = s.capacity_waiters.remove(&channel);
            retired = retire_channel(&mut s.queue, channel);
            if let Some((active, control)) = &s.active
                && active.channel == Some(channel)
            {
                control.cancel();
            }
            s.generations.insert(channel, ticket);
        }
        let (sender, receiver) = mpsc::sync_channel(1);
        let job = Job {
            execute: Box::new(move |executor, control| {
                execute(executor, control).map(|value| {
                    Box::new(TerrainTaskOutput {
                        value,
                        _metadata: output_metadata,
                    }) as TaskValue
                })
            }),
            control: control.clone(),
            ticket,
            sender,
            notify,
            _metadata: metadata,
        };
        if ticket.channel.is_some() {
            let at = s
                .queue
                .iter()
                .position(|j| j.ticket.channel.is_none())
                .unwrap_or(s.queue.len());
            s.queue.insert(at, job);
        } else {
            s.queue.push_back(job);
        }
        self.shared.wake.notify_one();
        drop(s);
        drop(retired);
        drop(retired_waiter);
        Ok(TerrainTaskHandle {
            receiver,
            control,
            shared: Arc::downgrade(&self.shared),
            ticket,
            cancel_on_drop: true,
            _result: PhantomData,
        })
    }
    /// Cancel only this document/layer channel and release its bounded registry
    /// entry. Already-delivered tickets become invalid. Allocated channel IDs are
    /// never reused; ticket serials also prevent revalidation if an explicit
    /// legacy caller mistakenly resubmits a released channel/generation pair.
    pub fn release_channel(&self, channel: PreviewChannel) -> Result<()> {
        let retired;
        let retired_waiter;
        let mut state = self
            .shared
            .state
            .lock()
            .map_err(|_| invalid("scheduler poisoned"))?;
        retired = retire_channel(&mut state.queue, channel);
        if let Some((ticket, control)) = &state.active
            && ticket.channel == Some(channel)
        {
            control.cancel();
        }
        state.generations.remove(&channel);
        retired_waiter = state.capacity_waiters.remove(&channel);
        if retired.is_some() {
            self.shared.capacity_epoch.fetch_add(1, Ordering::AcqRel);
            self.shared.wake.notify_one();
        }
        drop(state);
        drop(retired);
        drop(retired_waiter);
        Ok(())
    }

    pub fn invalidate(&self, channel: PreviewChannel) -> Result<()> {
        let retired;
        let mut s = self
            .shared
            .state
            .lock()
            .map_err(|_| invalid("scheduler poisoned"))?;
        // Unknown channels have no work or delivered tickets to invalidate.
        if !s.generations.contains_key(&channel) {
            return Ok(());
        }
        let mut ticket = *s.generations.get(&channel).expect("known channel");
        ticket.generation = ticket
            .generation
            .checked_add(1)
            .ok_or_else(|| invalid("generation overflow"))?;
        s.generations.insert(channel, ticket);
        retired = retire_channel(&mut s.queue, channel);
        if let Some((ticket, control)) = &s.active
            && ticket.channel == Some(channel)
        {
            control.cancel();
        }
        if retired.is_some() {
            self.shared.capacity_epoch.fetch_add(1, Ordering::AcqRel);
            self.shared.wake.notify_one();
        }
        drop(s);
        drop(retired);
        Ok(())
    }
}
fn capacity_changed(
    shared: &Shared,
    state: &mut State,
) -> BTreeMap<PreviewChannel, Arc<dyn Fn() + Send + Sync>> {
    shared.capacity_epoch.fetch_add(1, Ordering::AcqRel);
    std::mem::take(&mut state.capacity_waiters)
}
fn notify_waiters(waiters: BTreeMap<PreviewChannel, Arc<dyn Fn() + Send + Sync>>) {
    for notify in waiters.into_values() {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| notify()));
    }
}
// Coalescing admits at most one queued job per channel. Move its captures
// without dropping them under State's mutex and without a retirement allocation.
fn retire_channel(queue: &mut VecDeque<Job>, channel: PreviewChannel) -> Option<Job> {
    let index = queue
        .iter()
        .position(|job| job.ticket.channel == Some(channel))?;
    let job = queue.remove(index).expect("existing queued job");
    job.control.cancel();
    Some(job)
}
impl Drop for TerrainScheduler {
    fn drop(&mut self) {
        let (retired, waiters) = if let Ok(mut s) = self.shared.state.lock() {
            s.shutdown = true;
            for job in &s.queue {
                job.control.cancel();
            }
            if let Some((_, c)) = &s.active {
                c.cancel();
            }
            self.shared.wake.notify_all();
            (
                std::mem::take(&mut s.queue),
                std::mem::take(&mut s.capacity_waiters),
            )
        } else {
            (VecDeque::new(), BTreeMap::new())
        };
        drop(retired);
        drop(waiters);
    }
}

impl<T> Drop for TerrainTaskHandle<T> {
    fn drop(&mut self) {
        if self.cancel_on_drop {
            if let Some(shared) = self.shared.upgrade() {
                let _state = shared.state.lock();
                self.control.cancel();
            } else {
                self.control.cancel();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    struct ReenterResult {
        scheduler: Weak<TerrainScheduler>,
        released: mpsc::Sender<()>,
    }
    impl Drop for ReenterResult {
        fn drop(&mut self) {
            if let Some(scheduler) = self.scheduler.upgrade() {
                scheduler.invalidate(PreviewChannel(19)).unwrap();
            }
            self.released.send(()).unwrap();
        }
    }

    #[test]
    fn disconnected_result_is_destroyed_outside_generation_lock() {
        let (done_tx, done) = mpsc::channel();
        std::thread::spawn(move || {
            let scheduler =
                Arc::new(TerrainScheduler::new(Backend::Cpu, 2 << 20, 64 << 20, 4, 0).unwrap());
            let (started_tx, started) = mpsc::channel();
            let (finish_tx, finish) = mpsc::channel();
            let (released_tx, released) = mpsc::channel();
            let result = ReenterResult {
                scheduler: Arc::downgrade(&scheduler),
                released: released_tx,
            };
            let mut handle = scheduler
                .submit_preview_task(PreviewChannel(19), 1, move |_, _| {
                    started_tx.send(()).unwrap();
                    finish.recv().unwrap();
                    Ok(result)
                })
                .unwrap();
            started.recv_timeout(Duration::from_secs(3)).unwrap();
            // Isolate the send-failure race: ordinarily Handle::drop also cancels,
            // but a receiver can disappear immediately after the worker's check.
            handle.cancel_on_drop = false;
            drop(handle);
            finish_tx.send(()).unwrap();
            released.recv_timeout(Duration::from_secs(3)).unwrap();
            let next = scheduler.submit_export_task(|_, _| Ok(23)).unwrap();
            assert_eq!(next.wait().unwrap().publish(|value| **value).unwrap(), 23);

            done_tx.send(()).unwrap();
        });
        done.recv_timeout(Duration::from_secs(5)).unwrap();
    }
}
