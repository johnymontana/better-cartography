# Document-close job accounting retirement

This is the Swift bridge portion of #579. The engine's registration-owner and
physical runner evidence are implemented in the external-staging branch.

`EngineJobBridge.detach()` removes document UI subscriptions, refuses new admissions
and retires its exact hook receipt without calling an Engine session setter. Registry
reads and cleanup run on background GCD workers. The receipt freezes every registry
previously owned by this attachment and seals later registration; an empty replacement
registry cannot prove that an older export or native save has ended.

Admission counts survive logical terminal or `unknown_effect` records until the actual
worker/callback handle is gone. Pending grants remain until their exact abort callback
or settled sealed-registry evidence proves they never issued. The bridge retains itself
and its receipt while checking physical ownership, including suppressed close callbacks.
Only successful identity-scoped `clearHooks()` ends accounting and removes the actor's
bridge entry. Close never starts held jobs or fabricates completion records.

The bridge subscribes through removable observer IDs, preserving the production runner
subscription API. A newer same-registry hook owner survives old cleanup. Displaced UI
callback owners are released outside the bridge mutex.

## Verification

Five regression tests cover a gated physical snapshot and immediate MainActor close
acknowledgement; unknown logical outcome with live physical ownership; exact provisional
abort during retirement; old cleanup with newer same-registry hooks and reservations;
and a replaced empty registry with an older live worker. Existing critical-pressure
detach coverage now waits for actual retirement and verifies closed admission refusal.

`physicalSettlementSnapshot()` provides compact value-only evidence to the shared
headless harness before final artifact capture, without retiring or clearing hooks.
It uses the exact same receipt across every original registry, requires settled
provisional delivery and no physical handles, and never reports pre-attachment empty
state as successful quiescence. A sixth regression covers that readiness gate,
older physical ownership, side-effect-free reads and the sealed final retirement proof.
An unknown logical job outcome remains unknown even after physical quiescence.

These are static test drafts. No Swift build/test or native receipt is claimed yet:
the CI13 retry build hold is active and the actual generated registration APIs are being
implemented. Required focused and full Swift/Xcode checks follow integration with the
real generated bindings; engine tests separately exercise actual worker ownership,
registration retirement and owner-scoped cleanup.
