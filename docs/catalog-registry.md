# Catalog source health

The app and CLI read cached evidence for one bundled dataset at a time.
A metadata check, a sample read and a successful export are independent.
An absent observation means unknown. A local snapshot remains usable even if
the publisher retires the upstream edition.

## Reviewing a bulletin

In Catalog select the dataset, open Source Health and choose Check for
Updates. Select the signed JSON file from the publisher. Review both
versions and either keep the current one or apply the update. Roll Back
restores the previous verified bulletin, then the bundled information.
Other products, user connections and map documents are untouched.

The CLI prints the same JSON. Use the review ID from the preview to apply
that file. To roll back use the separate review ID from the health command.

```sh
carto catalog health overture.buildings
carto catalog registry overture.buildings --file bulletin.json
carto catalog registry overture.buildings --file bulletin.json --apply REVIEW_ID
carto catalog registry overture.buildings --rollback HEALTH_REVIEW_ID
```

## Publisher setup

Install the trusted publisher's public key independently as
`catalog-registry/publisher.pub` under the same config directory as
`catalog-credentials.json` (normally `~/.config/better-cartography`).
Use standard base64 of the raw 32-byte Ed25519 public key. Verify the key
with the publisher before installation. Never import a key from a bulletin.
Without a verified key, the user can inspect bundled records only.

Each file is at most 64 KiB. Its only fields are `payload`, a JSON string
whose UTF-8 bytes are signed exactly, and `signature`, the standard base64
of the detached Ed25519 signature. The payload is a `Record` in
`schemas/catalog.schema.json`. Use schema version 1, an increasing positive
version per product, and the identity from the health command. Its digests
bind the pinned distribution, asset list and usage terms. Each observation
has a UTC Unix timestamp in seconds and a state. Record only measured
checks. An optional replacement edition is informational. Switching the
underlying distribution or accepting new terms requires a separate provider
review and compatible build. An update never grants access or removes a
built-in licence restriction.

No probe runs automatically. The opt-in provider tests (for example
`CARTO_LIVE_PROVIDERS=1 cargo test -p carto-session usgs_live_smoke_tetons -- --ignored`
from `engine/`) contact external services. Run only with permission, and
report which asset and export path were actually checked.
