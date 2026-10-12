//! Bounded coalescing worker; publication is checked again at the commit boundary.
use super::*;
use crate::TerrainMemoryBudget;
use std::{
    collections::BTreeMap,
    sync::{Condvar, Mutex, Weak, mpsc},
    thread,
};
pub type ProviderFactory =
    Arc<dyn Fn(&TerrainReadControl) -> Result<Box<dyn ElevationProvider>> + Send + Sync>;
pub type MaskProviderFactory = Arc<
    dyn Fn(&TerrainReadControl) -> Result<Box<dyn crate::masks::VectorMaskProvider>> + Send + Sync,
>;
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct PreviewChannel(pub u128);
#[derive(Clone, Copy)]
struct Ticket {
    channel: Option<PreviewChannel>,
    generation: u64,
}
struct Job {
    plan: Arc<CompiledTerrainPlan>,
    factory: ProviderFactory,
    masks: Option<MaskProviderFactory>,
    window: GridWindow,
    control: TerrainReadControl,
    ticket: Ticket,
    sender: mpsc::SyncSender<Result<TerrainExecution>>,
}
struct State {
    queue: VecDeque<Job>,
    generations: BTreeMap<PreviewChannel, u64>,
    active: Option<(Ticket, TerrainReadControl)>,
    shutdown: bool,
}
struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    _metadata: crate::TerrainMemoryReservation,
}
pub struct TerrainScheduler {
    shared: Arc<Shared>,
    budget: TerrainMemoryBudget,
    max_pending: usize,
}
pub struct JobHandle {
    receiver: mpsc::Receiver<Result<TerrainExecution>>,
    control: TerrainReadControl,
    shared: Weak<Shared>,
    ticket: Ticket,
    cancel_on_drop: bool,
}
pub struct TerrainDelivery {
    execution: TerrainExecution,
    control: TerrainReadControl,
    shared: Weak<Shared>,
    ticket: Ticket,
}
impl TerrainDelivery {
    /// The short callback runs under the generation lock. Do not submit another job
    /// or block on I/O here; native adapters call this on the owning UI actor.
    pub fn publish<T>(self, accept: impl FnOnce(TerrainExecution) -> T) -> Result<T> {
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
        Ok(accept(self.execution))
    }
}
impl JobHandle {
    pub fn cancel(&self) {
        // Serialize with the publication boundary, not just its atomic check.
        if let Some(shared) = self.shared.upgrade() {
            let _state = shared.state.lock();
            self.control.cancel();
        } else {
            self.control.cancel();
        }
    }
    pub fn wait(mut self) -> Result<TerrainDelivery> {
        let execution = self
            .receiver
            .recv()
            .map_err(|_| TerrainReadError::Cancelled)??;
        self.control.check_cancelled()?;
        self.cancel_on_drop = false;
        Ok(TerrainDelivery {
            execution,
            control: self.control.clone(),
            shared: self.shared.clone(),
            ticket: self.ticket,
        })
    }
    pub fn try_take(&mut self) -> Result<Option<TerrainDelivery>> {
        match self.receiver.try_recv() {
            Ok(result) => {
                self.cancel_on_drop = false;
                Ok(Some(TerrainDelivery {
                    execution: result?,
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
fn current(state: &State, t: Ticket) -> bool {
    t.channel
        .is_none_or(|c| state.generations.get(&c) == Some(&t.generation))
}
impl TerrainScheduler {
    pub fn new(
        backend: Backend,
        requested_bytes: u64,
        physical_ram: u64,
        max_pending: usize,
        cache_bytes: u64,
    ) -> Result<Self> {
        if max_pending == 0 || max_pending > 1024 {
            return Err(invalid("pending queue must be 1..1024"));
        }
        let budget = TerrainMemoryBudget::new(requested_bytes, physical_ram)?;
        let metadata = budget
            .control()
            .reserve_bytes(1024 * 256 + max_pending as u64 * 1024)?;
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                queue: VecDeque::new(),
                generations: BTreeMap::new(),
                active: None,
                shutdown: false,
            }),
            wake: Condvar::new(),
            _metadata: metadata,
        });
        let worker = Arc::clone(&shared);
        let cache_bytes = cache_bytes.min(budget.limit() / 4);
        thread::Builder::new()
            .name("carto-terrain".into())
            .spawn(move || {
                let mut executor = TerrainExecutor::new(backend, cache_bytes);
                loop {
                    let job = {
                        let mut s = worker.state.lock().expect("scheduler state");
                        while s.queue.is_empty() && !s.shutdown {
                            s = worker.wake.wait(s).expect("scheduler wake");
                        }
                        if s.shutdown {
                            break;
                        }
                        let job = s.queue.pop_front().expect("queued job");
                        s.active = Some((job.ticket, job.control.clone()));
                        job
                    };
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        job.control.check_cancelled()?;
                        let mut provider = (job.factory)(&job.control)?;
                        let mut masks: Box<dyn crate::masks::VectorMaskProvider> = match job.masks {
                            Some(factory) => factory(&job.control)?,
                            None => Box::new(crate::masks::NoVectorMasks),
                        };
                        executor.execute_window_with_masks(
                            &job.plan,
                            provider.as_mut(),
                            masks.as_mut(),
                            job.window,
                            &job.control,
                        )
                    }))
                    .unwrap_or_else(|_| Err(invalid("terrain worker panicked")));
                    let mut s = worker.state.lock().expect("scheduler state");
                    s.active = None;
                    if !s.shutdown
                        && current(&s, job.ticket)
                        && job.control.check_cancelled().is_ok()
                    {
                        let _ = job.sender.try_send(result);
                    } else {
                        let _ = job.sender.try_send(Err(TerrainReadError::Cancelled));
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
    pub fn budget(&self) -> &TerrainMemoryBudget {
        &self.budget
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
        let mut s = self
            .shared
            .state
            .lock()
            .map_err(|_| invalid("scheduler poisoned"))?;
        if s.shutdown {
            return Err(TerrainReadError::Cancelled);
        }
        if let Some(channel) = ticket.channel {
            if !s.generations.contains_key(&channel) && s.generations.len() >= 1024 {
                return Err(invalid(
                    "terrain scheduler supports at most 1024 preview channels",
                ));
            }
            if s.generations
                .get(&channel)
                .is_some_and(|g| *g >= ticket.generation)
            {
                return Err(invalid("preview generation must increase"));
            }
            s.queue.retain(|j| {
                if j.ticket.channel == Some(channel) {
                    j.control.cancel();
                    false
                } else {
                    true
                }
            });
            if let Some((active, control)) = &s.active
                && active.channel == Some(channel)
            {
                control.cancel();
            }
            s.generations.insert(channel, ticket.generation);
        }
        if s.queue.len() >= self.max_pending {
            return Err(invalid("terrain queue is full"));
        }
        let control = self.budget.control();
        let (sender, receiver) = mpsc::sync_channel(1);
        let job = Job {
            plan,
            factory,
            masks,
            window,
            control: control.clone(),
            ticket,
            sender,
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
        Ok(JobHandle {
            receiver,
            control,
            shared: Arc::downgrade(&self.shared),
            ticket,
            cancel_on_drop: true,
        })
    }
    pub fn invalidate(&self, channel: PreviewChannel) -> Result<()> {
        let mut s = self
            .shared
            .state
            .lock()
            .map_err(|_| invalid("scheduler poisoned"))?;
        // Unknown channels have no work or delivered tickets to invalidate.
        if !s.generations.contains_key(&channel) {
            return Ok(());
        }
        let generation = s
            .generations
            .get(&channel)
            .copied()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or_else(|| invalid("generation overflow"))?;
        s.generations.insert(channel, generation);
        s.queue.retain(|j| {
            if j.ticket.channel == Some(channel) {
                j.control.cancel();
                false
            } else {
                true
            }
        });
        if let Some((ticket, control)) = &s.active
            && ticket.channel == Some(channel)
        {
            control.cancel();
        }
        Ok(())
    }
}
impl Drop for TerrainScheduler {
    fn drop(&mut self) {
        if let Ok(mut s) = self.shared.state.lock() {
            s.shutdown = true;
            for j in s.queue.drain(..) {
                j.control.cancel();
            }
            if let Some((_, c)) = &s.active {
                c.cancel();
            }
            self.shared.wake.notify_all();
        }
    }
}

impl Drop for JobHandle {
    fn drop(&mut self) {
        if self.cancel_on_drop {
            self.cancel();
        }
    }
}
