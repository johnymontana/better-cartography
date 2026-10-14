# #630 Rounds 8–9 close-out

Shared status is reconciled at the verified merge checkpoint0c50f64a. Exact full
SHA receipts and ordered GitHub merge commits are in630-rounds-8-9-receipts.json;
docs/m3-status.md contains the dated append-only close-out. The full-train scene
gap in round8 was resolved with an exclusive supplemental gate before merging;
round9 uses the reviewed original-main base correction. All four scene checks
pass in both rounds. Current manifest counts are derived from the committed
JSON, not estimates. Hardware/native/owner gates and partly delivered parents
remain open; actual16GB remains explicitly UNMET. New reviewed PRs625/626/627
are indexed as pending exact merge gate rather than claimed landed.

Validation: JSON parses; counts agree with committed capabilities; main trees
agree with local CI receipts and GitHub merge commits. Documentation only; no
build is needed before the exact merge train.
