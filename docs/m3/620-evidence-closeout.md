# #620 M3 historical evidence reconciliation

Audited main `8cc37c1`, GitHub PR receipts and the final train trees listed in
`620-rounds-5-7-receipts.json`. This documentation change records owner rulings and
explicitly unmet qualification without adding implementation or acceptance ticks.

Validation: parsed the receipt JSON; `git rev-parse` of merged #580, #581, #593 and
#587 matched each recorded final tree. The generated main manifest contains 207
rows: 30 implemented, 148 pending-adapter, 22 host-only and 7 unavailable.

Native checkpoint provenance and limits are in `docs/m3-status.md`. The next
exact-current-main local-CI train gates this documentation PR.
