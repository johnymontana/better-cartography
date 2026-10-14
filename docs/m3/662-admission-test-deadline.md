# #662 authoritative admission fixture observation deadline

The full #659 Swift run failed only
`ResourceCoordinatorRaceTests.aStaleHoldDoesNotWedgeLaterOnes` at its final
release assertion. The fixture waits for the production five-second pending
reconciliation timer, but gave the asynchronous snapshot/GCD/actor delivery the
same five-second observation deadline. Original failure is retained at
`/private/tmp/carto-659-swift-full.log`; it is not rewritten as a successful run.

The fixture now gives an explicit ten-second observation bound. Production
reconciliation delay, reservation/admission policy, registry identities and
mutation-epoch checks remain unchanged. Its comment states the actual proof:
absence in the same open registry. Session replacement or closure cannot supply
that proof. Existing delayed-live-registration, closed/mismatched-registry,
stale-snapshot, failed-release and oldest-held safety tests remain intact.

## Verification

Focused Xcode verification passes **27 tests in three actual suites**:
`ResourceCoordinatorRaceTests`, `AdmissionOrderTests`, and
`ResourceCoordinatorAdmissionTests`. The full Xcode run passes **163 native tests
and 343 CartoAgent tests**. Logs are `/private/tmp/carto-662-focused-2.log` and
`/private/tmp/carto-662-swift-full.log`. The first focused selection omitted the
ordering suite due a mistyped optional selector; the corrected run actually
includes all three and is the receipt claimed here. Local-only, deployment and
diff guards pass. No Rust build is required for this test-only change.

This Swift-only branch
starts at accepted main `27ba40f95ebae7c96a48b34328b3604ad00afb17`. Its generated
package is cloned from the completed immutable #659 artifact
`/private/tmp/bcarto-659-native-qa/CartoEngine`, source
`7aa1aba12a67d6aa75f69ed73d9c11c03105323a`, tree
`f751d5f356d40ce38b5fc8a661518e9016d7cfc8`. Its public ABI is unchanged from
accepted main; the internal reusable sampler is irrelevant to this fake-engine
fixture. No live build directory or shared Cargo target is used.

Exact current-main merge CI is still required. No running-app change is made by
this test-only correction; #659 owns the separate native terrain check.
