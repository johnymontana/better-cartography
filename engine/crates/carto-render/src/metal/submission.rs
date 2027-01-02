//! Terrain frame admission. These are app-owned reservations, not a measurement
//! of Skia/driver RSS. Cached resources have a separate soft Skia allowance.
use crate::RenderError;
use carto_core::display_list::{BlendMode, DisplayList, Group, Item};
use skia_safe::{gpu::FlushInfo, wrapper::NativeTransmutableWrapper};
use std::{
    ffi::c_void,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerrainSubmissionStats {
    pub used_bytes: u64,
    pub peak_bytes: u64,
    pub limit_bytes: u64,
}
struct Budget {
    limit: u64,
    used: AtomicU64,
    peak: AtomicU64,
}
impl Budget {
    fn new(limit: u64) -> Arc<Self> {
        Arc::new(Self {
            limit,
            used: AtomicU64::new(0),
            peak: AtomicU64::new(0),
        })
    }
    fn reserve(self: &Arc<Self>, bytes: u64) -> Result<SubmissionLease, RenderError> {
        let used = self.used.fetch_update(Ordering::AcqRel, Ordering::Acquire, |used|
            used.checked_add(bytes).filter(|&total| total <= self.limit))
            .map_err(|used| RenderError::Gpu(format!("terrain canvas submission allowance exhausted: {bytes} bytes requested, {} available", self.limit.saturating_sub(used))))?;
        self.peak.fetch_max(used + bytes, Ordering::AcqRel);
        Ok(SubmissionLease {
            bytes,
            budget: Some(self.clone()),
            _process: None,
            _host: None,
        })
    }
    fn stats(&self) -> TerrainSubmissionStats {
        TerrainSubmissionStats {
            used_bytes: self.used.load(Ordering::Acquire),
            peak_bytes: self.peak.load(Ordering::Acquire),
            limit_bytes: self.limit,
        }
    }
}
fn budget() -> &'static Arc<Budget> {
    static BUDGET: OnceLock<Arc<Budget>> = OnceLock::new();
    BUDGET.get_or_init(|| Budget::new(carto_terrain::process_resources().terrain_submission_bytes))
}
pub(super) fn stats() -> TerrainSubmissionStats {
    budget().stats()
}
pub(super) struct SubmissionLease {
    bytes: u64,
    budget: Option<Arc<Budget>>,
    _process: Option<carto_terrain::TerrainMemoryReservation>,
    _host: Option<Arc<dyn carto_terrain::NativeResourceGrant>>,
}
impl Drop for SubmissionLease {
    fn drop(&mut self) {
        if let Some(budget) = &self.budget {
            budget.used.fetch_sub(self.bytes, Ordering::AcqRel);
        }
    }
}
fn overflow() -> RenderError {
    RenderError::Gpu("terrain canvas allowance size overflow".into())
}
pub(super) fn resource_error(error: carto_terrain::TerrainReadError) -> RenderError {
    match error {
        carto_terrain::TerrainReadError::ResourceRefused {
            reason,
            scope_id,
            capacity_epoch,
        } => RenderError::NativeResourceRefused {
            reason,
            scope_id,
            capacity_epoch,
        },
        other => RenderError::Gpu(other.to_string()),
    }
}
fn plus(a: u64, b: u64) -> Result<u64, RenderError> {
    a.checked_add(b).ok_or_else(overflow)
}
fn times(a: u64, b: u64) -> Result<u64, RenderError> {
    a.checked_mul(b).ok_or_else(overflow)
}
/// Charges repeated image occurrences, not just unique host allocations: native
/// picture/image clones may each require an upload. Two aligned RGBA copies per
/// image admit staging + texture. Surface policy charges BGRA8 main MSAA/resolve,
/// plus four times that per isolated group (approximate-fit surface slack).
/// These are explicit workload admission coefficients, not opaque-driver bounds.
fn estimate(
    dl: &DisplayList,
    width: u32,
    height: u32,
    owned_only: bool,
    max_samples: usize,
) -> Result<(u64, bool, usize), RenderError> {
    fn walk(group: &Group, images: &mut u64, isolated: &mut u64) -> Result<(), RenderError> {
        // Knockouts and effects also draw through a layer, but there is one group
        // per feature and each is released before the next. Summing them would
        // refuse an ordinary map with a knockout symbol, so they are not charged.
        let compositing = group.opacity < 1.
            || group.blend != BlendMode::Normal
            || group.clip.is_some()
            || group.mask.is_some();
        if compositing && crate::raster::needs_layer(group) {
            *isolated = plus(*isolated, 1)?;
        }
        // A mask (#882) is a second layer, and its items draw too.
        if group.mask.is_some() {
            *isolated = plus(*isolated, 1)?;
        }
        let masks = group.mask.iter().flat_map(|m| m.items.iter());
        for item in group.items.iter().chain(masks) {
            match item {
                Item::Group(group) => walk(group, images, isolated)?,
                Item::Image(image) if image.rgba.has_owner() => {
                    let row = plus(times(image.width.into(), 4)?, 255)? & !255;
                    *images = plus(*images, times(times(row, image.height.into())?, 2)?)?;
                }
                _ => (),
            }
        }
        Ok(())
    }
    let (mut images, mut isolated) = (0, 0);
    walk(&dl.root, &mut images, &mut isolated)?;
    if images == 0 && owned_only {
        return Ok((0, false, max_samples));
    }
    let rgba = times(times(width.into(), height.into())?, 4)?;
    // A single-sample target needs no separate MSAA texture or resolve.
    // Keep every isolation layer and the same pixel grid. Prefer 4x when
    // the submission leaves half the shared budget for live terrain,
    // renderer caches and in-flight commands. The ledger still admits or
    // refuses the complete request before creating any Skia surfaces.
    let surface = times(rgba, plus(1, times(isolated, 4)?)?)?;
    let base = plus(images, 4096)?;
    let preferred = if max_samples > 1 {
        plus(1, max_samples as u64)?
    } else {
        1
    };
    let full = plus(base, times(surface, preferred)?)?;
    if images > 0 && max_samples > 1 && full > budget().limit / 2 {
        Ok((plus(base, surface)?, true, 1))
    } else {
        Ok((full, images != 0, max_samples))
    }
}
#[cfg(test)]
fn bytes(dl: &DisplayList, width: u32, height: u32) -> Result<Option<u64>, RenderError> {
    let (bytes, owned_images, _) = estimate(dl, width, height, true, super::MSAA)?;
    Ok(owned_images.then_some(bytes))
}
pub(super) fn reserve(
    dl: &DisplayList,
    width: u32,
    height: u32,
    max_samples: usize,
) -> Result<(Option<SubmissionLease>, usize), RenderError> {
    let (bytes, owned, samples) = estimate(
        dl,
        width,
        height,
        !carto_terrain::native_resources_installed(),
        max_samples,
    )?;
    let terrain = owned.then_some(bytes);
    if terrain.is_none() && carto_terrain::native_resources_installed() {
        let host = carto_terrain::process_terrain_budget()
            .and_then(|budget| {
                budget
                    .control()
                    .with_resource_context(carto_terrain::NativeResourceContext::preview())
                    .reserve_host_bytes(bytes)
            })
            .map_err(resource_error)?;
        return Ok((
            host.map(|host| SubmissionLease {
                bytes: 0,
                budget: None,
                _process: None,
                _host: Some(host),
            }),
            samples,
        ));
    }
    terrain
        .map(|bytes| {
            let process = carto_terrain::process_terrain_budget()
                .and_then(|budget| {
                    budget
                        .control()
                        .with_resource_context(carto_terrain::NativeResourceContext::preview())
                        .reserve_bytes(bytes)
                })
                .map_err(resource_error)?;
            let mut lease = budget().reserve(bytes)?;
            lease._process = Some(process);
            Ok(lease)
        })
        .transpose()
        .map(|lease| (lease, samples))
}

pub(super) fn uses_terrain(dl: &DisplayList) -> bool {
    fn walk(group: &Group) -> bool {
        group.items.iter().any(|item| match item {
            Item::Group(group) => walk(group),
            Item::Image(image) => image.rgba.has_owner(),
            _ => false,
        })
    }
    walk(&dl.root)
}
unsafe extern "C" fn finished(context: *mut c_void) {
    // The pinned GrFlushInfo contract calls once after all preceding GPU work,
    // immediately if flush fails; context teardown drains outstanding procs.
    // Only atomic accounting is touched, never renderer/session/UI locks.
    unsafe { drop(Box::from_raw(context.cast::<SubmissionLease>())) };
}
impl SubmissionLease {
    /// Consumed immediately by DirectContext::flush. Surface/image flush overloads
    /// may return before adopting callbacks, so they must not receive this. After transfer there
    /// is no manual release, including submit=false: native completion owns it.
    pub(super) fn transfer_to_flush(self) -> FlushInfo {
        let mut info = FlushInfo::default();
        info.inner_mut().fFinishedProc = Some(finished);
        info.inner_mut().fFinishedContext = Box::into_raw(Box::new(self)).cast();
        info
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::display_list::{ImageItem, ImagePixels};
    fn fixture() -> DisplayList {
        let mut dl = DisplayList::default();
        dl.root.push(Item::Image(ImageItem {
            width: 2,
            height: 2,
            rgba: ImagePixels::with_owner(vec![255; 16], Arc::new(())),
            dest: [0., 0., 2., 2.],
        }));
        dl
    }
    #[test]
    fn only_owned_terrain_is_charged_and_repeated_images_are_admitted_separately() {
        assert_eq!(bytes(&DisplayList::default(), 2, 2).unwrap(), None);
        let mut dl = fixture();
        let first = bytes(&dl, 2, 2).unwrap().unwrap();
        dl.root.items.push(dl.root.items[0].clone());
        assert_eq!(bytes(&dl, 2, 2).unwrap().unwrap() - first, 1024);
        dl.root.opacity = 0.5;
        assert_eq!(bytes(&dl, 2, 2).unwrap().unwrap() - first - 1024, 320);
    }
    #[test]
    fn retina_frame_clips_keep_uploads_without_extra_canvas_layers() {
        let mut dl = fixture();
        let single = bytes(&dl, 2640, 1708).unwrap().unwrap();
        dl.root.clip = Some(Default::default());
        assert_eq!(bytes(&dl, 2640, 1708).unwrap(), Some(single));
        let mut page = DisplayList::default();
        page.root.items = vec![Item::Group(dl.root.clone()); 2];
        assert_eq!(bytes(&page, 2640, 1708).unwrap(), Some(single + 1024));
        dl.root.knockout = true;
        assert!(crate::raster::needs_layer(&dl.root));
        dl.root.knockout = false;
        dl.root.items.push(dl.root.items[0].clone());
        assert!(crate::raster::needs_layer(&dl.root));
    }

    /// A knockout symbol erases one group per feature, side by side. A road
    /// layer of them must cost no more than the same map without the knockout.
    #[test]
    fn sibling_knockouts_and_effects_do_not_multiply_the_canvas_charge() {
        use carto_core::display_list::Effect;
        for owned_image in [false, true] {
            let mut dl = if owned_image {
                fixture()
            } else {
                DisplayList::default()
            };
            let before = estimate(&dl, 2640, 1708, false, 4).unwrap();
            for index in 0..200 {
                let mut erase = Group {
                    knockout: true,
                    ..Group::default()
                };
                if index % 2 == 0 {
                    erase.effects.push(Effect::Blur { sigma: 1. });
                }
                assert!(crate::raster::needs_layer(&erase));
                dl.root.push(Item::Group(erase));
            }
            assert_eq!(estimate(&dl, 2640, 1708, false, 4).unwrap(), before);
        }
    }

    #[test]
    fn retina_overlays_keep_an_isolated_full_resolution_clip() {
        let mut dl = fixture();
        dl.root.clip = Some(Default::default());
        dl.root.items.push(dl.root.items[0].clone());
        assert!(crate::raster::needs_layer(&dl.root));
        let (size, owned, samples) = estimate(&dl, 2640, 1708, true, 4).unwrap();
        assert!(owned);
        assert_eq!(samples, 1);
        assert_eq!(size, 2640 * 1708 * 4 * 5 + 2048 + 4096);
        assert_eq!(estimate(&dl, 1000, 800, true, 4).unwrap().2, 4);
        assert_eq!(estimate(&dl, 1000, 800, true, 1).unwrap().2, 1);
        assert_eq!(
            estimate(&DisplayList::default(), 4096, 4096, false, 4)
                .unwrap()
                .2,
            4
        );
    }

    #[test]
    fn admission_and_preflush_failures_release_and_callback_owns_success_lifetime() {
        let budget = Budget::new(4096);
        let lease = budget.reserve(4096).unwrap();
        assert!(budget.reserve(1).is_err());
        drop(lease); // an error before native flush
        assert_eq!(budget.stats().used_bytes, 0);
        // Models the exact native finishedProc invocation (including immediate
        // flush failure). Leaving FlushInfo's scope does not release its owner.
        let (proc, context) = {
            let info = budget.reserve(1024).unwrap().transfer_to_flush();
            assert_eq!(budget.stats().used_bytes, 1024);
            (
                info.inner().fFinishedProc.unwrap(),
                info.inner().fFinishedContext,
            )
        };
        unsafe { proc(context) };
        assert_eq!(budget.stats().used_bytes, 0);
        assert_eq!(budget.stats().peak_bytes, 4096);
    }
    #[test]
    fn host_grant_remains_owned_by_the_native_completion_callback() {
        #[derive(Debug)]
        struct HostGrant(Arc<AtomicU64>);
        impl carto_terrain::NativeResourceGrant for HostGrant {}
        impl Drop for HostGrant {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::AcqRel);
            }
        }
        let live = Arc::new(AtomicU64::new(1));
        let lease = SubmissionLease {
            bytes: 0,
            budget: None,
            _process: None,
            _host: Some(Arc::new(HostGrant(live.clone()))),
        };
        let (proc, context) = {
            let info = lease.transfer_to_flush();
            (
                info.inner().fFinishedProc.unwrap(),
                info.inner().fFinishedContext,
            )
        };
        assert_eq!(
            live.load(Ordering::Acquire),
            1,
            "logical frame completion cannot release physical GPU accounting"
        );
        unsafe { proc(context) };
        assert_eq!(live.load(Ordering::Acquire), 0);
    }
    #[test]
    fn idle_canvas_can_retire_completed_work_without_another_frame() {
        use crate::metal::{MetalRenderer, offscreen::Offscreen};
        use crate::scene::ViewTransform;
        let Some(gpu) = Offscreen::for_test("idle_canvas_can_retire_completed_work") else {
            return;
        };
        let texture = gpu.texture(2, 2);
        let target = gpu.target(&texture);
        // SAFETY: the offscreen device, queue and texture live through readback.
        let mut renderer = unsafe { MetalRenderer::new(target.device, target.queue) }.unwrap();
        let budget = Budget::new(4096);
        let mut context = renderer.take_context().unwrap();
        unsafe {
            super::super::draw_into(
                &mut context,
                &target,
                &fixture(),
                None,
                None,
                ViewTransform::IDENTITY,
            )
        }
        .unwrap();
        let info = budget.reserve(1024).unwrap().transfer_to_flush();
        context.flush(&info);
        assert!(context.submit(skia_safe::gpu::SyncCpu::No));
        renderer.put_context(context);
        // Wait behind the submission on the same queue, as the smoke host does.
        assert_eq!(gpu.read_rgba(&texture), vec![255; 16]);
        renderer.poll_completed_work();
        assert_eq!(budget.stats().used_bytes, 0);
        assert_eq!(renderer.contexts_created(), 1);
        assert!(renderer.context.is_some());
    }
    #[test]
    fn native_context_completion_and_abandonment_release_transferred_allowance() {
        use crate::metal::{MetalRenderer, offscreen::Offscreen};
        use crate::scene::ViewTransform;
        let Some(gpu) = Offscreen::for_test("native_terrain_submission_lifetime") else {
            return;
        };
        let texture = gpu.texture(2, 2);
        let target = gpu.target(&texture);
        let mut renderer = unsafe { MetalRenderer::new(target.device, target.queue) }.unwrap();
        let budget = Budget::new(4096);
        let mut context = renderer.take_context().unwrap();
        // Submit real drawing before the tracking flush: its callback must also
        // cover previous outstanding buffers, not merely its own empty flush.
        unsafe {
            super::super::draw_into(
                &mut context,
                &target,
                &fixture(),
                None,
                None,
                ViewTransform::IDENTITY,
            )
        }
        .unwrap();
        let info = budget.reserve(1024).unwrap().transfer_to_flush();
        context.flush(&info);
        let _submitted = context.submit(skia_safe::gpu::SyncCpu::No);
        // Native teardown drains current/previous buffers and completion procs.
        drop(context);
        assert_eq!(budget.stats().used_bytes, 0);
        assert_eq!(gpu.read_rgba(&texture), vec![255; 16]);
        let mut context = renderer.take_context().unwrap();
        context.abandon();
        let info = budget.reserve(2048).unwrap().transfer_to_flush();
        context.flush(&info); // abandoned context must invoke immediately
        assert_eq!(budget.stats().used_bytes, 0);
        drop(context);
        assert_eq!(budget.stats().used_bytes, 0);
    }
}
