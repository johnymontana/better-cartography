# Releasing the Mac app

`.github/workflows/release.yml` builds, signs and notarizes the app on a GitHub-hosted Mac and
leaves a **draft** prerelease. Nobody can download it until you publish the draft.

| | Internal | Production |
|---|---|---|
| Signing | ad hoc | Developer ID, hardened runtime, secure timestamps |
| Notarization | none | the app and the DMG, both stapled |
| Needs credentials | no | yes |
| Branch | any | `main` only |
| Result | workflow artifact | workflow artifact and a draft prerelease |

## One-time setup

You need a paid Apple Developer Program membership. Only the Account Holder can create a
Developer ID certificate.

### 1. Developer ID certificate

1. In Xcode, open **Settings → Accounts**, choose your team, then **Manage Certificates…**.
   Click **+** and choose **Developer ID Application**.
2. In Keychain Access, select **My Certificates**. Right-click the *Developer ID Application*
   entry, choose **Export**, and save it as a `.p12` file with a strong password. The entry must
   have a private key under it.

### 2. Notarization key

1. In [App Store Connect](https://appstoreconnect.apple.com/access/integrations/api), open
   **Users and Access → Integrations → App Store Connect API → Team Keys**.
2. Create a key with the **Developer** role. Download the `.p8` file, which Apple offers once.
   Note the Key ID and the Issuer ID.

### 3. GitHub environment and secrets

A production run reads the secrets from an environment named `release`. Create it and limit it to
`main` **before** you add a secret. The workflow file's own branch check is no protection, because
a branch can edit the file; the environment's rule is.

```sh
R=johnymontana/better-cartography
gh api -X PUT repos/$R/environments/release --input - \
  <<< '{"deployment_branch_policy":{"protected_branches":false,"custom_branch_policies":true}}'
gh api -X POST repos/$R/environments/release/deployment-branch-policies -f name=main
```

To approve each production run yourself, add a required reviewer in **Settings → Environments →
release**.

Each `gh secret set` reads the value from a file or asks for it, so nothing sensitive reaches
your shell history.

```sh
base64 -i DeveloperID.p12 | gh secret set MACOS_CERTIFICATE_P12 --env release --repo $R
gh secret set MACOS_CERTIFICATE_PASSWORD --env release --repo $R
gh secret set APPLE_TEAM_ID --env release --repo $R
gh secret set APP_STORE_CONNECT_KEY_P8 --env release --repo $R < AuthKey_XXXXXXXXXX.p8
gh secret set APP_STORE_CONNECT_KEY_ID --env release --repo $R
gh secret set APP_STORE_CONNECT_ISSUER_ID --env release --repo $R
```

| Secret | Value |
|---|---|
| `MACOS_CERTIFICATE_P12` | the exported certificate and key, base64 encoded |
| `MACOS_CERTIFICATE_PASSWORD` | the password you gave the `.p12` |
| `APPLE_TEAM_ID` | the ten-character Team ID, from [Membership details](https://developer.apple.com/account#MembershipDetailsCard) |
| `APP_STORE_CONNECT_KEY_P8` | the contents of the `.p8` file |
| `APP_STORE_CONNECT_KEY_ID` | the Key ID |
| `APP_STORE_CONNECT_ISSUER_ID` | the Issuer ID |

Delete the `.p12` and `.p8` files afterwards, or keep them in a password manager.

## Cutting a release

1. Set `CFBundleShortVersionString` and raise `CFBundleVersion` in `app/project.yml`. Every
   published build needs a higher build number.
2. Write `docs/releases/<version>.md`. It becomes the release text and the guide inside the
   download.
3. Fold `changelog.d/` into `CHANGELOG.md` and merge to `main`.
4. Rehearse without credentials:
   `gh workflow run release.yml --ref main -f version=<version> -f mode=internal`.
5. Build the real one: `gh workflow run release.yml --ref main -f version=<version>`.
6. Download the DMG from the draft on a Mac that has never run the app. Drag it to Applications
   and open it with no Gatekeeper override. Open the sample, save, reopen and export a PNG.
7. Publish the draft. This creates the tag `v<version>` on the commit that was built.

To replace a bad draft, delete it and run the workflow again. Never replace the assets of a
published release. Raise the version instead.

## What the workflow builds

- GDAL, PROJ, GEOS and their codecs, as shared libraries from the sources pinned in
  `deps/native/manifest.json` ([deps](../deps/README.md)).
- DuckDB with `core_functions`, `json`, `parquet` and `spatial` compiled in
  (`deps/duckdb/build-macos.sh`). DuckDB's official extension files cannot be used here. Each
  ends in DuckDB's own signature, which Apple's code validation rejects, and signing the file
  again breaks DuckDB's check.
- The engine, the Swift bindings and the Release app (`scripts/build-preview.sh`).

`scripts/package-beta.py` then signs the nested code first and the app last, notarizes, staples
and checks the results. It opens the finished ZIP and DMG again and compares their contents with
the staged app. The app has an empty entitlement set, so no hardened-runtime protection is turned
off. Credentials reach only the signing step, in a temporary keychain that the next step deletes.

## Building on your own Mac

The tree must be committed and clean.

```sh
deps/native/build.sh macosx
deps/duckdb/build-macos.sh
python3 scripts/prepare-beta-sample.py --fetch-inputs
scripts/build-preview.sh
python3 scripts/package-beta.py --mode internal --version <version> --output dist/<version>
```

For a local production build, pass `--mode production --identity 'Developer ID Application: …'
--team-id <team> --keychain-profile <profile>`. Create the profile with
`xcrun notarytool store-credentials`.
