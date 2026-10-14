Add opaque host-owned agent run controls bound to a document and its replacement
epoch. The controlled engine entry rejects uncommitted work after Stop, compensates
applied commands and Undo/Redo without losing history, and preserves actual effects
when compensation fails. Prepared database pointer publication can share History's
final commit section. Native runner wiring, native undo mirroring and staged external
effect adapters remain separate M3 integration work.

Prepare change-set ledger growth and retained retry keys before commit admission.
Apply the 128-character operation-ID limit to the entire retained value, including
surrounding whitespace, so final publication has bounded hash work.
