//! `carto catalog search|describe|plan|transfer|add|connect|connections|disconnect|refresh|compare|propose`
//! (#51, #336, #338, ADR 0014): the data
//! catalog over the descriptors bundled with the engine. Search, describe
//! and plan are offline inspections: nothing is sent, nothing is saved, and
//! `plan` exits 0 whether or not the plan can be acquired. `add` runs a plan
//! as the acquisition job (`Session::run_acquisition`), prints its stages and
//! saves the package only when the layer was added. `--json` prints the
//! engine's JSON exactly, as `Engine.catalog_*` and the `catalog.*`
//! capability rows return it (CAT-07).
//!
//! Keyed providers (#338): `connect` stores a provider's API key in the
//! CLI's credential file (`FileCredentialStore::default_path()`, mode 0600,
//! refused when anyone else can read it), read from `CARTO_CATALOG_SECRET`
//! or one line of standard input, never from an argument. `plan` and `add`
//! load the file when it exists, so a plan names the connected profile
//! ("key hidden") and the job sends the key to the dataset's host only.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, bail};
use carto_session::{
    AcquisitionOptions, AcquisitionPlan, AreaKind, Bbox, CatalogSearchPage, CatalogSearchRequest,
    ConnectionProfile, CredentialRef, DatasetDescriptor, FileCredentialStore, JobEvent,
    JobObserver, JobRequest, Licence, PlanRequest, Release, Secret, Session, SessionError, Started,
};

/// Where `carto catalog connect` reads the key from when `--stdin` is not
/// given. Never an argument: argv is visible to every process.
pub(crate) const SECRET_ENV: &str = "CARTO_CATALOG_SECRET";
use clap::{Subcommand, ValueEnum};

#[derive(Subcommand, Debug)]
pub(crate) enum CatalogAction {
    /// Replay the fixed offline search corpus with synthetic WMS listings.
    /// Outputs JSON observations. Use scripts/catalog/replay.py for scoring.
    Replay {
        #[arg(long, default_value_t = 1000)]
        rows: u32,
        #[arg(long, default_value_t = 3)]
        repetitions: u32,
    },
    /// Inspect a regional pilot and its permitted distribution offline.
    Region { terms: String },
    /// Review swissALTI3D. With no area, use the offline Matterhorn seam.
    /// Save the JSON plan and review it before catalog add PACKAGE --plan FILE.
    Swiss {
        /// EPSG:4326 west,south,east,north.
        #[arg(long, value_parser = crate::parse_extent, allow_hyphen_values = true)]
        bounds: Option<Bbox>,
        #[arg(long, default_value_t = 2024)]
        year: u16,
        #[arg(long, default_value="0.5", value_parser=["0.5","2"])]
        spacing: String,
        /// Fill only missing tiles from this earlier edition at the same spacing.
        #[arg(long)]
        fallback: Option<u16>,
        /// Authorize a bounded STAC search at data.geo.admin.ch, sending the area and halo.
        #[arg(long)]
        find_surveys: bool,
        /// Reuse a saved terrain layer's exact year, spacing and bounds in a new edition.
        #[arg(long, requires="package", conflicts_with_all=["year","spacing","fallback","bounds"])]
        refresh: Option<String>,
        #[arg(long, requires = "refresh")]
        package: Option<PathBuf>,
    },
    /// Search public distribution metadata. The JSON query contains terms,
    /// portals and optional WGS84 bounds. Offline unless --online is given.
    /// For "ogc_records" or "dcat", omit bounds. These fixed feeds filter
    /// locally. Use the returned --offset for the next reviewed page.
    Directory {
        query: String,
        #[arg(long, conflicts_with = "saved")]
        online: bool,
        #[arg(long)]
        saved: bool,
        #[arg(long, default_value_t = 0)]
        offset: u32,
    },
    /// Pin or remove one returned distribution ID in the local public directory.
    DirectorySave {
        id: String,
        #[arg(long)]
        remove: bool,
    },
    /// Read the native GEBCO source categories for a layer, offline, as JSON.
    GebcoEvidence { package: PathBuf, layer: String },
    /// Export the native GEBCO numeric raster to a new GeoTIFF, without resampling or overwrite.
    ExportGebco {
        package: PathBuf,
        layer: String,
        path: PathBuf,
    },
    /// Compare global terrain within a byte budget, offline. Returns JSON.
    Terrain {
        package: PathBuf,
        /// Optional west,south,east,north. A local date-line crossing returns two review areas.
        #[arg(long,value_parser=parse_lonlat_bounds,allow_hyphen_values=true)]
        bounds: Option<carto_session::GeographicBounds>,
        #[arg(long)]
        max_download_bytes: Option<u64>,
        #[arg(long)]
        zoom: Option<u8>,
        #[arg(long)]
        bare_earth: bool,
        #[arg(long)]
        require_known_datum: bool,
    },
    /// Inspect cached registry metadata, sample and export evidence as JSON.
    Health { dataset: String },
    /// Preview a signed local update. Repeat with --apply REVIEW_ID after review.
    /// For rollback, supply --rollback with the review_id from health instead.
    Registry {
        dataset: String,
        #[arg(
            long,
            required_unless_present = "rollback",
            conflicts_with = "rollback"
        )]
        file: Option<PathBuf>,
        #[arg(long, requires = "file")]
        apply: Option<String>,
        #[arg(long, conflicts_with = "apply")]
        rollback: Option<String>,
    },
    /// Inspect a plan's local transfer limits, progress and delivery as JSON.
    Transfer { package: PathBuf, plan_id: String },
    /// Inspect a FIRMS window or a saved layer's freshness without sending a request.
    Firms {
        dataset: String,
        #[arg(long, requires = "layer")]
        package: Option<PathBuf>,
        #[arg(long, requires = "package")]
        layer: Option<String>,
    },
    /// Review cached Geofabrik hierarchy, footprint and whole PBF cost. No network.
    Osm {
        /// OsmRequest JSON. Omit for root regions.
        #[arg(long, default_value = "{}")]
        request: String,
    },
    /// Inspect ACS 2020–2024 variables offline. With --layer, preview a join.
    Acs {
        #[arg(long, default_value = "census.county-2024-20m")]
        boundary: String,
        #[arg(long, default_value = "B01003_001E")]
        estimate: String,
        /// B01001_001E for a share of the total, with B01001_002E or B01001_026E.
        #[arg(long)]
        denominator: Option<String>,
        #[arg(long)]
        comparison_end_year: Option<u16>,
        #[arg(long)]
        package: Option<PathBuf>,
        #[arg(long, requires = "package")]
        layer: Option<String>,
        /// Send one national Census API request using a connected census-acs profile.
        #[arg(long, requires = "layer", conflicts_with = "example")]
        authorize: bool,
        /// Simulated rows only. Never request real data.
        #[arg(long, requires = "layer")]
        example: bool,
        /// Repeat the same options with the exact preview id. Live data will be requested again and must match.
        #[arg(long, requires = "layer")]
        apply: Option<String>,
    },
    /// Compare national Census editions offline. Optionally preflight table metadata as JSON.
    Census {
        /// Geography level, county or state.
        #[arg(long)]
        level: String,
        /// Published annual vintage.
        #[arg(long)]
        year: u16,
        /// Detailed tiger or generalized 500k, 5m, 20m.
        #[arg(long)]
        product: String,
        /// JSON object with level, vintage, geoid_text_width and has_measure. No data rows.
        #[arg(long)]
        table: Option<String>,
    },
    /// Report statewide candidates, source fields, diagnostics and all retained unknowns. Reads no network.
    Lookouts {
        #[arg(long, requires = "layer")]
        package: Option<PathBuf>,
        #[arg(long, requires = "package")]
        layer: Option<String>,
    },
    /// Inspect offline place names, ten at a time. Omit text for version and source summaries.
    Places {
        #[arg(default_value = "")]
        text: String,
        #[arg(long, default_value_t = 0)]
        offset: usize,
        #[arg(long)]
        source_id: Option<String>,
        #[arg(long)]
        feature_class: Option<String>,
        #[arg(long)]
        jurisdiction: Option<String>,
        #[arg(long)]
        edition: Option<String>,
    },
    /// Replace this account's offline selection with reviewed local files.
    PlacesPrepare {
        /// From catalog places. Existing labels survive for matching publisher IDs.
        #[arg(long)]
        version: String,
        /// JSON array of {path,format,edition}. Use gnis, geonames or geonames_aliases and YYYY-MM-DD.
        #[arg(long)]
        extracts: String,
    },
    /// Save a label for a reviewed place. Omit --label to restore the source name.
    PlacesLabel {
        source_id: String,
        #[arg(long)]
        version: String,
        #[arg(long)]
        label: Option<String>,
    },
    /// Query saved references in this project or the current user library. Always offline.
    Library {
        package: PathBuf,
        #[arg(long, default_value = "project")]
        scope: String,
        #[arg(long, default_value = "")]
        text: String,
        #[arg(long, default_value_t = 0)]
        offset: u32,
        #[arg(long)]
        include_disabled: bool,
    },
    /// Apply an explicit LibraryEdit using the version returned by library.
    LibraryEdit {
        package: PathBuf,
        #[arg(long, default_value = "project")]
        scope: String,
        #[arg(long)]
        version: String,
        #[arg(long)]
        edit: String,
    },
    /// Search the bundled descriptors, offline. One hit per line:
    /// `<dataset_id>  <title>  <provider>  <geometry>  licence <status[: name]>
    /// features <n|unknown[: reason]>  matched <field:term,...>`, then
    /// `  unavailable: <reason>` under a dataset this build cannot add, and
    /// `descriptors cached <date>`. No words lists every dataset.
    Search {
        words: Vec<String>,
        /// Deny networking for the whole command (#835): any request the
        /// engine tried to send would fail instead. A search sends none.
        #[arg(long)]
        offline: bool,
        /// A package whose map extent estimates are for (with --area).
        #[arg(long)]
        package: Option<PathBuf>,
        /// The area estimates are for; needs --package. Without it every
        /// estimate is unknown ("no area").
        #[arg(long, value_enum, requires = "package")]
        area: Option<SearchArea>,
        /// Hits to print, 1 to 50.
        #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u32).range(1..=50))]
        limit: u32,
        /// Resume the same search with the previous page's next_cursor.
        #[arg(long)]
        cursor: Option<String>,
        /// Offline filters as a SearchFilters JSON object, e.g. '{"role":"elevation"}'.
        #[arg(long, value_parser = parse_search_filters)]
        filters: Option<Box<carto_session::SearchFilters>>,
        #[arg(long)]
        json: bool,
    },
    /// Review verified paired NAIP metadata without any data or billing request.
    Aerial {
        dataset_id: String,
        /// Review the display preview instead of the analytic product.
        #[arg(long)]
        rendered: bool,
        /// Require near infrared. A display preview cannot supply it.
        #[arg(long)]
        nir: bool,
    },
    /// Add one local, single-band land cover or water cutout after choosing
    /// its edition. The supplied edition is a user declaration.
    ImportCover {
        package: std::path::PathBuf,
        dataset_id: String,
        file: std::path::PathBuf,
        /// Confirm you verified this file's edition and permission to print
        /// with attribution. Only for WorldCover 2020 and 2021,
        /// Annual NLCD 2023 and CORINE 2018.
        #[arg(long)]
        confirm_print_terms: bool,
    },
    /// Inspect a versioned land cover or water legend offline.
    Legend {
        dataset_id: String,
        #[arg(long)]
        compare_with: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// One bundled descriptor: provider, release, licence, columns, sample
    /// rows, elevation facts and what acquiring it would send where.
    Describe {
        dataset_id: String,
        #[arg(long)]
        json: bool,
    },
    /// The acquisition plan for a dataset and the package's map extent or a
    /// view snapshot, without acquiring: source, release, area (lon/lat and
    /// the map CRS), destination, what is sent, credentials, estimates,
    /// licence, attribution, stages and whether it can be acquired. Saves
    /// nothing; exits 0 either way.
    Plan {
        package: PathBuf,
        /// Local OSM v0.6 snapshot. Repeat for up to four overlapping extracts.
        #[arg(long, requires = "confirm_odbl", conflicts_with = "service")]
        pbf: Vec<PathBuf>,
        /// Confirm the selected local snapshots are OpenStreetMap data under ODbL.
        #[arg(long, requires = "pbf")]
        confirm_odbl: bool,
        dataset_id: String,
        #[arg(long, value_enum, default_value_t = PlanArea::MapExtent)]
        area: PlanArea,
        /// The current view's extent in map CRS units, for
        /// --area current-view.
        #[arg(long, value_parser = crate::parse_extent, allow_hyphen_values = true)]
        view_extent: Option<Bbox>,
        /// The place's name, for --area place (recorded in the plan; the
        /// CLI never looks it up).
        #[arg(long)]
        place_name: Option<String>,
        /// The place's bounds in lon/lat degrees (EPSG:4326),
        /// west,south,east,north, for --area place.
        #[arg(long, value_parser = crate::parse_extent, allow_hyphen_values = true)]
        place_bounds: Option<Bbox>,
        #[command(flatten)]
        choice: Box<AreaChoiceArgs>,
        /// Keep the whole delivered data instead of clipping to the area.
        #[arg(long)]
        no_clip: bool,
        /// The new layer's name; default the dataset's title.
        #[arg(long)]
        name: Option<String>,
        /// The connection profile to use for a dataset that needs a key;
        /// default the one `carto catalog connect` stored for its provider.
        #[arg(long)]
        profile: Option<String>,
        #[arg(long)]
        json: bool,
        /// Plan from the loopback fixture pack served at this URL as well;
        /// for testing acquisition.
        #[arg(long, hide = true)]
        fixture_base_url: Option<String>,
        /// The tile zoom of a tiled dataset (aws.terrain-tiles: 0–15,
        /// default 13); refused for other datasets.
        #[arg(long)]
        zoom: Option<u8>,
        /// Hard response-body ceiling for Copernicus and Terrarium.
        #[arg(long)]
        max_download_bytes: Option<u64>,
        /// Describe this public ArcGIS REST layer or OGC service first, in
        /// this process (the CLI keeps no service between runs), so its
        /// datasets can be planned (#349).
        #[arg(long)]
        service: Option<String>,
        #[command(flatten)]
        licence: Box<ServiceLicenceArgs>,
        /// USGS observations in JSON. Supply station_ids (one to eight
        /// confirmed IDs), parameter_code (00060 or 00065), start and end
        /// (inclusive YYYY-MM-DD UTC). Review --json and add with --plan.
        #[arg(long, value_name = "JSON")]
        water: Option<String>,
        #[command(flatten)]
        stac: Box<StacArgs>,
        #[command(flatten)]
        imagery: Box<ImageryArgs>,
    },
    /// Add to Map: run an acquisition plan as a cancellable network job and
    /// save the package once the layer is added. With <DATASET_ID> the plan
    /// is made first (its lines are printed); with --plan the given plan
    /// JSON is run exactly (`carto catalog plan --json`'s, the app's or the
    /// assistant's). Prints `job <id>`, one `stage <name>` line per stage
    /// (`download` with `<done>/<total> bytes`) and `added <layer_id>`. A
    /// blocked plan prints its blockers and exits 1 without a job; a failed
    /// or cancelled job exits 1 with its diagnostic and saves nothing.
    Add {
        package: PathBuf,
        /// Charge the named AWS profile for this Requester Pays Add.
        /// Up to 4,096 S3 requests and 256 MiB of payload. AWS rates
        /// apply even if cancelled. A plan alone never authorizes charges.
        #[arg(long, value_name = "PROFILE", conflicts_with_all = ["resume", "restart", "service", "pbf"])]
        approve_aws_payer: Option<String>,
        /// Local OSM v0.6 snapshot. Repeat for up to four overlapping extracts.
        #[arg(long, requires = "confirm_odbl", conflicts_with = "service")]
        pbf: Vec<PathBuf>,
        /// Confirm the selected local snapshots are OpenStreetMap data under ODbL.
        #[arg(long, requires = "pbf")]
        confirm_odbl: bool,
        #[arg(required_unless_present = "plan", conflicts_with = "plan")]
        dataset_id: Option<String>,
        /// Recheck and resume the exact paused job after reviewing the same plan.
        #[arg(long, requires = "plan", conflicts_with = "dataset_id")]
        resume: Option<String>,
        /// Discard the exact paused job's ranges and download again. Check the
        /// job ID and provider cooldown with `catalog transfer` before retrying.
        #[arg(
            long,
            requires = "plan",
            conflicts_with_all = ["resume", "dataset_id"],
            value_name = "JOB_ID"
        )]
        restart: Option<String>,
        /// A plan JSON file, or `-` for standard input.
        // Explicit defaults are overrides too. AreaChoiceArgs::given()
        // cannot distinguish them from values supplied by the parser.
        #[arg(long, conflicts_with_all = ["distance", "area_rule"])]
        plan: Option<String>,
        #[arg(long, value_enum, default_value_t = PlanArea::MapExtent, conflicts_with = "plan")]
        area: PlanArea,
        /// The current view's extent in map CRS units, for
        /// --area current-view.
        #[arg(long, value_parser = crate::parse_extent, allow_hyphen_values = true, conflicts_with = "plan")]
        view_extent: Option<Bbox>,
        /// The place's name, for --area place (recorded in the plan; the
        /// CLI never looks it up).
        #[arg(long, conflicts_with = "plan")]
        place_name: Option<String>,
        /// The place's bounds in lon/lat degrees (EPSG:4326),
        /// west,south,east,north, for --area place.
        #[arg(long, value_parser = crate::parse_extent, allow_hyphen_values = true, conflicts_with = "plan")]
        place_bounds: Option<Bbox>,
        #[command(flatten)]
        choice: Box<AreaChoiceArgs>,
        /// Keep the whole delivered data instead of clipping to the area.
        #[arg(long, conflicts_with = "plan")]
        no_clip: bool,
        /// The new layer's name; default the dataset's title.
        #[arg(long, conflicts_with = "plan")]
        name: Option<String>,
        /// The connection profile to use for a dataset that needs a key;
        /// default the one `carto catalog connect` stored for its provider.
        #[arg(long, conflicts_with = "plan")]
        profile: Option<String>,
        /// Print `{"job": <JobRecord>, "outcome": <AcquisitionOutcome>}`
        /// instead of the lines.
        #[arg(long)]
        json: bool,
        /// Plan from the loopback fixture pack served at this URL as well
        /// (`fixture.places`); for testing acquisition.
        #[arg(long, hide = true)]
        fixture_base_url: Option<Box<str>>,
        /// Read Natural Earth's pinned files from this URL
        /// (`<url>/<product>.geojson`) instead of raw.githubusercontent.com;
        /// for testing acquisition on loopback. Replaces
        /// --fixture-base-url's catalog when both are given.
        #[arg(long, hide = true)]
        natural_earth_base_url: Option<Box<str>>,
        /// Explicit loopback transport for Census fixtures.
        #[arg(long, hide = true)]
        census_base_url: Option<Box<str>>,
        /// Read Copernicus GLO-30's tiles from this URL
        /// (`<url>/<name>/<name>.tif`) instead of
        /// copernicus-dem-30m.s3.amazonaws.com; for testing acquisition on
        /// loopback. The last of the --*-base-url catalogs wins.
        #[arg(long, hide = true)]
        copernicus_base_url: Option<Box<str>>,
        /// The tile zoom of a tiled dataset (aws.terrain-tiles: 0–15,
        /// default 13); refused for other datasets.
        #[arg(long, conflicts_with = "plan")]
        zoom: Option<u8>,
        /// Hard response-body ceiling for Copernicus and Terrarium.
        #[arg(long, conflicts_with = "plan")]
        max_download_bytes: Option<u64>,
        /// Read AWS Terrain Tiles from this URL (`<url>/<z>/<x>/<y>.png`)
        /// instead of S3; for testing acquisition on loopback. Like the
        /// other base URLs, the last one applied wins.
        #[arg(long, hide = true)]
        terrain_tiles_base_url: Option<Box<str>>,
        /// Read Overture from this URL instead of S3: Places from the
        /// fixture pack's two GeoParquet parts at
        /// `<url>/release/<release>/theme=places/type=place/part-{0,1}.parquet`;
        /// for testing acquisition on loopback. The last of the base-URL
        /// flags applied wins (fixture, Natural Earth, then Overture).
        #[arg(long, hide = true)]
        overture_base_url: Option<Box<str>>,
        /// Describe this public ArcGIS REST layer or OGC service first, in
        /// this process, so its datasets can be added (#349). A service
        /// dataset's licence is `check` until you record the licence you
        /// read with --licence-name and --licence-attribution.
        #[arg(long)]
        service: Option<String>,
        #[command(flatten)]
        licence: Box<ServiceLicenceArgs>,
        #[command(flatten)]
        stac: Box<StacArgs>,
        #[command(flatten)]
        imagery: Box<ImageryArgs>,
    },
    /// The source record of a layer added from the catalog (#57): `layer`,
    /// `provider`, `dataset`, `release`, `plan`, `requested area`,
    /// `delivered area`, `requested detail`, `delivered detail`,
    /// `delivered <n> features`, `completeness`, `transformations`,
    /// `licence`, `attribution` (the exact text to credit), `retrieved` and
    /// one `asset <location> <bytes> sha256 <hex>` line per file read.
    /// Exits 1 for an unknown layer or one without a catalog source.
    Source {
        package: PathBuf,
        layer: String,
        #[arg(long)]
        json: bool,
    },
    /// Every layer added from the catalog, one per line:
    /// `<layer_id>  <name>  <dataset_id>  release <id>  retrieved <date>
    /// attribution <text|none>`, then one `credit <text>` line per distinct
    /// credit, in layer order.
    Sources {
        package: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Connect a provider that needs an API key: store the key as a
    /// connection profile in this user's credential file (mode 0600, in
    /// `$CARTO_CONFIG_DIR`, `$XDG_CONFIG_HOME/better-cartography` or
    /// `~/.config/better-cartography`). The key is read from
    /// CARTO_CATALOG_SECRET, or from one line of standard input with
    /// --stdin; it is never an argument and is never printed. Prints
    /// `connected <profile> (<provider profile>) · key hidden`.
    Connect {
        /// The provider profile a dataset's plan asks for
        /// (`credential_missing: a <provider profile> connection profile`).
        provider_profile: String,
        /// The profile's id; default the provider profile's name.
        #[arg(long)]
        profile: Option<String>,
        /// Read the key from one line of standard input instead of
        /// CARTO_CATALOG_SECRET.
        #[arg(long)]
        stdin: bool,
    },
    /// The connected profiles, names only: `<profile>  <provider profile>`
    /// per line, then `store <path>`. --json prints the CatalogConnections
    /// JSON `catalog.connection.list` returns.
    Connections {
        /// Test only this account against the named local fixture, without map data.
        #[arg(long, requires = "fixture_base_url", conflicts_with = "json")]
        test: Option<String>,
        #[arg(long, requires = "test")]
        fixture_base_url: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Forget a connection profile's key. Layers already added are kept.
    Disconnect {
        #[arg(long)]
        profile: String,
    },
    /// Offline readiness (#359), sending nothing: one line per layer,
    /// `<layer_id>  <name>  <offline | needs network: <reason> (<owner>) |
    /// unknown: <reason>>  covers <w,s,e,n|unknown>  sources <pinned n
    /// files, b bytes | not pinned: n pinnable | partial … | n/a>`, then one
    /// `  gap <code> <location> <reason>` and `  linked <path>` line each,
    /// then `ready yes|no`.
    Offline {
        package: PathBuf,
        /// One layer (a group: its layers); default every layer.
        #[arg(long)]
        layer: Option<String>,
        #[arg(long)]
        json: bool,
        /// Classify against the loopback fixture pack served at this URL;
        /// for testing.
        #[arg(long, hide = true)]
        fixture_base_url: Option<String>,
        /// Classify against Natural Earth served at this URL; for testing.
        #[arg(long, hide = true)]
        natural_earth_base_url: Option<String>,
    },
    /// Prepare Offline (#359): pin a catalog layer's source files into the
    /// package as a cancellable network job, then save the package once.
    /// Prints `job <id>`, `pinned <path> <bytes> bytes` per file,
    /// `already pinned <n>`, `gap <code> <location> <reason>` per file that
    /// cannot be pinned and `covers <w,s,e,n>`. A failed or cancelled job,
    /// or a layer without a catalog source, exits 1 and saves nothing.
    PrepareOffline {
        package: PathBuf,
        layer: String,
        /// Print the OfflineOutcome JSON instead of the lines.
        #[arg(long)]
        json: bool,
        /// Read the loopback fixture pack from this URL; for testing.
        #[arg(long, hide = true)]
        fixture_base_url: Option<String>,
        /// Read Natural Earth's files from this URL; for testing.
        #[arg(long, hide = true)]
        natural_earth_base_url: Option<String>,
        /// Read Copernicus GLO-30's tiles from this URL; for testing.
        #[arg(long, hide = true)]
        copernicus_base_url: Option<String>,
        /// Read AWS Terrain Tiles from this URL; for testing.
        #[arg(long, hide = true)]
        terrain_tiles_base_url: Option<String>,
    },
    /// Preview refreshing a layer added from the catalog (#360): fetch the
    /// current snapshot of the same request and compare it with the layer
    /// by its feature key. Prints `job <id>`, the stages, then
    /// `release <from> -> <to> (same|new)`, `added <n>`, `removed <n>`,
    /// `changed <n> (attributes <n>, geometry <n>)`, `unchanged <n>`,
    /// `ambiguous <n>`, `unkeyed live <n> candidate <n>`, one `column …`
    /// line per schema change, `edits unknown: <reason>`, one `edited <key>`
    /// line per changed feature, one `reference <column> in <where>` line
    /// per style or label expression a dropped column breaks, the label
    /// overrides kept and lost, for a layer with feature overrides
    /// `feature overrides kept <n>` and one `orphaned <scope> <key>` or
    /// `ambiguous <scope> <key>` line per override the refresh holds back
    /// (#883; `carto feature override conflicts|resolve` then lists and
    /// resolves them), and any `blocker <code>: <reason>`. Saves
    /// nothing unless --apply, which applies it as one Undo step, prints
    /// `refreshed <layer_id> table <table>` and saves once; a preview that
    /// cannot be applied exits 1 with its blockers.
    Refresh {
        package: PathBuf,
        layer: String,
        #[arg(long)]
        apply: bool,
        /// Inspect the saved source, prior receipt and staged diff as JSON without network access.
        #[arg(long, conflicts_with_all = ["apply","map","keep_my_edits","take_theirs"])]
        inspect: bool,
        /// Confirm the comparison digest printed by the preview.
        #[arg(long, requires = "apply", value_name = "ID")]
        review: Option<String>,
        /// One choice per conflicting field as a JSON array of {key,column,choice} objects.
        #[arg(long, requires = "review", value_name = "JSON")]
        decisions: Option<String>,
        /// Legacy layers without a baseline only. Keep changed rows (the default).
        #[arg(long, conflicts_with = "take_theirs")]
        keep_my_edits: bool,
        /// Legacy layers only. Take the new release's values for changed rows.
        #[arg(long)]
        take_theirs: bool,
        /// Legacy layers only. Read layer column FROM from the new release's
        /// column TO of the same type. Repeat to override more mappings.
        #[arg(long = "map", value_name = "FROM=TO")]
        map: Vec<String>,
        /// Print `{"preview": <RefreshPreview>}`, with --apply also
        /// `"outcome": <RefreshOutcome>`, instead of the lines.
        #[arg(long)]
        json: bool,
        /// Plan from the loopback fixture pack served at this URL as well;
        /// for testing.
        #[arg(long, hide = true)]
        fixture_base_url: Option<String>,
    },
    /// Basemap recipes (#361): `list` and `preview` offline, `add` as one
    /// job and one Undo step adding a layer group.
    Recipe {
        #[command(subcommand)]
        action: crate::catalog_recipe::RecipeAction,
    },
    /// Compare USFS, BLM and PAD-US offline. --inspect SOURCE contacts
    /// ArcGIS Online and that publisher's verified host (usfs, blm, pad_us).
    Outdoors {
        #[arg(long)]
        inspect: Option<String>,
    },
    /// Inspect ArcGIS, WFS, OGC API Features, WMS and WMTS services.
    Service {
        #[command(subcommand)]
        action: ServiceAction,
    },
    /// USGS 3DEP elevation through The National Map (#354): `query` finds
    /// the products for the area, `add` adds the selection.
    #[command(name = "3dep")]
    ThreeDep {
        #[command(subcommand)]
        action: crate::catalog_3dep::ThreeDepAction,
    },
    /// STAC imagery scenes (#347).
    Stac {
        #[command(subcommand)]
        action: StacAction,
    },
    /// Compare Natural Earth source scales for a given print size, offline.
    NaturalEarth {
        #[command(flatten)]
        args: crate::catalog_natural_earth::Args,
    },
    /// Two or three datasets side by side for the package's map extent (or
    /// a view snapshot, a typed place, or #778's typed bounds, route
    /// corridor or selected polygon), offline (#779): one line per
    /// field (`title`, `provider`, `native resolution`, `requested`,
    /// `delivered`, `observed`, `release`, `licence`, `credentials`,
    /// `in area`, `download`, `project disk`, `requests`, `blockers`), the
    /// values joined by ` | `, then `area …, frozen at revision <n>` and
    /// `nothing was sent`. Sends nothing and saves nothing.
    Compare {
        #[command(flatten)]
        args: crate::catalog_compare::CompareArgs,
    },
    /// The catalog plan proposal the assistant offers for a request in
    /// words ("Get trails and huts for this valley"), offline (#362): the
    /// request's content words, those no dataset matched, up to three
    /// datasets that cover the most words, each planned for the package's
    /// map extent (or the --area given) frozen at its revision, and the
    /// proposal's id. Sends nothing, starts no job and saves nothing;
    /// `--json` prints the engine's `CatalogProposal`.
    Propose {
        #[command(flatten)]
        args: crate::catalog_propose::ProposeArgs,
    },
}

/// `carto catalog stac …`.
#[derive(Subcommand, Debug)]
pub(crate) enum StacAction {
    /// Search a STAC imagery dataset's scenes over the package's map extent
    /// (or a view snapshot): `search <dataset_id> bbox <w,s,e,n> datetime
    /// <x|any> matched <n|unknown>`, then one `scene <item_id> <datetime>
    /// cloud <pct|unknown> covers <yes|no> epsg <code|unknown>` per
    /// candidate (with `  problem <why>` when it cannot be composited) and
    /// `truncated: <why>` when the search stopped early. Sends requests to
    /// the STAC API; saves nothing. --service describes the API first, in
    /// this process (the CLI keeps no service between runs).
    Search {
        package: PathBuf,
        dataset_id: String,
        #[arg(long, value_enum, default_value_t = PlanArea::MapExtent)]
        area: PlanArea,
        /// The current view's extent in map CRS units, for
        /// --area current-view.
        #[arg(long, value_parser = crate::parse_extent, allow_hyphen_values = true)]
        view_extent: Option<Bbox>,
        /// The place's name, for --area place.
        #[arg(long)]
        place_name: Option<String>,
        /// The place's bounds in lon/lat degrees, for --area place.
        #[arg(long, value_parser = crate::parse_extent, allow_hyphen_values = true)]
        place_bounds: Option<Bbox>,
        /// An RFC 3339 date-time or interval (`2026-07-01T00:00:00Z/..`).
        #[arg(long)]
        datetime: Option<String>,
        /// Most eo:cloud_cover, percent.
        #[arg(long)]
        max_cloud: Option<f64>,
        /// Authorize one Collection 1 pixel read after repeating the
        /// reviewed metadata search. Pass the exact returned search ID,
        /// area, scene ID and purpose as JSON. Maximum 64 MiB.
        #[arg(long)]
        read_scene: Option<String>,
        /// Items per search page, 1 to 100.
        #[arg(long)]
        limit: Option<u32>,
        /// Describe this STAC API or catalog first, in this process.
        #[arg(long)]
        service: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

/// The imagery a plan asks of a STAC dataset (#347), on `catalog plan`
/// and `catalog add`.
#[derive(clap::Args, Debug, Clone, Default)]
pub(crate) struct StacArgs {
    /// Comma-separated Overture columns. The id and geometry are always kept.
    #[arg(long, value_delimiter = ',')]
    overture_fields: Vec<String>,
    /// Split the selected row groups into bounded local batches.
    #[arg(long, requires = "overture_fields")]
    split_row_groups: bool,
    /// Item ids to mosaic, in order (`carto catalog stac search` lists
    /// them); without, the job searches with the filters below.
    #[arg(long, value_delimiter = ',')]
    scenes: Vec<String>,
    /// Which searched scene comes first.
    #[arg(long, value_enum)]
    priority: Option<StacPriority>,
    /// Most eo:cloud_cover, percent, of a searched scene.
    #[arg(long)]
    max_cloud: Option<f64>,
    /// An RFC 3339 date-time or interval the searched scenes lie in.
    #[arg(long)]
    datetime: Option<String>,
    /// Most searched scenes mosaicked, 1 to 8 (default 1).
    #[arg(long)]
    max_scenes: Option<u32>,
    /// The display stretch (default percentile 2–98).
    #[arg(long, value_enum)]
    stretch: Option<StacStretch>,
    /// The stretch's range, `lo,hi`: percentiles, or physical values with
    /// --stretch fixed.
    #[arg(long, value_delimiter = ',', num_args = 1, allow_hyphen_values = true)]
    stretch_range: Vec<f64>,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StacPriority {
    LeastCloud,
    Newest,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StacStretch {
    Percentile,
    Fixed,
}

impl StacArgs {
    /// The plan's service options; `None` when no flag is given.
    fn service_options(&self) -> Result<Option<carto_session::ServiceOptions>> {
        let given = !self.scenes.is_empty()
            || self.priority.is_some()
            || self.max_cloud.is_some()
            || self.datetime.is_some()
            || self.max_scenes.is_some()
            || self.stretch.is_some()
            || !self.stretch_range.is_empty();
        if !self.overture_fields.is_empty() {
            if given {
                bail!("Overture fields cannot be combined with STAC imagery options");
            }
            return Ok(Some(carto_session::ServiceOptions {
                water: None,
                survey: None,
                imagery: None,
                overture: Some(carto_session::OvertureOptions {
                    fields: self.overture_fields.clone(),
                    split: self.split_row_groups,
                }),
            }));
        }
        if !given {
            return Ok(None);
        }
        let range = match self.stretch_range.as_slice() {
            [] => None,
            [lo, hi] => Some((*lo, *hi)),
            _ => bail!("--stretch-range takes lo,hi"),
        };
        let stretch = match (self.stretch, range) {
            (Some(StacStretch::Fixed), Some((min, max))) => {
                carto_session::DisplayStretch::Fixed { min, max }
            }
            (Some(StacStretch::Fixed), None) => {
                bail!("--stretch fixed needs --stretch-range lo,hi")
            }
            (_, Some((low, high))) => carto_session::DisplayStretch::Percentile { low, high },
            (_, None) => carto_session::DisplayStretch::default(),
        };
        Ok(Some(carto_session::ServiceOptions {
            water: None,
            survey: None,
            overture: None,
            imagery: Some(carto_session::ImageryRequest {
                scenes: self.scenes.clone(),
                priority: match self.priority {
                    Some(StacPriority::Newest) => carto_session::ScenePriority::Newest,
                    _ => carto_session::ScenePriority::LeastCloud,
                },
                max_cloud: self.max_cloud,
                datetime: self.datetime.clone(),
                max_scenes: self.max_scenes,
                stretch,
                selection: None,
            }),
        }))
    }
}

/// `carto catalog stac search`'s lines.
fn scene_lines(search: &carto_session::SceneSearch) -> Vec<String> {
    let b = search.request.bbox;
    let mut out = vec![format!(
        "search {} bbox {},{},{},{} datetime {} matched {}",
        search.dataset_id,
        b.west,
        b.south,
        b.east,
        b.north,
        search.request.datetime.as_deref().unwrap_or("any"),
        search
            .matched
            .map_or_else(|| "unknown".to_string(), |n| n.to_string())
    )];
    if search.dataset_id == carto_session::LANDSAT_DATASET {
        out.push(format!(
            "Public metadata only. Add uses {} · AWS Requester Pays · account and approval required.",
            carto_session::LANDSAT_HOST
        ));
    }
    for c in &search.candidates {
        out.push(format!(
            "scene {} {} cloud {} covers {} epsg {}",
            c.item_id,
            c.datetime.as_deref().unwrap_or("unknown"),
            c.cloud_cover
                .map_or_else(|| "unknown".to_string(), |v| format!("{v}")),
            if c.covers_area { "yes" } else { "no" },
            c.epsg
                .map_or_else(|| "unknown".to_string(), |e| e.to_string())
        ));
        if let Some(record) = &c.landsat {
            out.push(format!(
                "  {} · {} · QA_PIXEL · 30 m",
                record.platform, record.product_id
            ));
        }
        if let Some(problem) = &c.problem {
            out.push(format!("  problem {problem}"));
        }
    }
    if let Some(why) = &search.truncated {
        out.push(format!("truncated: {why}"));
    }
    out
}

/// `carto catalog service …`.
#[derive(Subcommand, Debug)]
pub(crate) enum ServiceAction {
    /// Contact ArcGIS Online and the confirmed host. Supply the selected
    /// item as ArcgisItemRequest JSON. Reads metadata and empty query probes.
    Arcgis { item: String },
    /// List collections without registering any. Add --collection to inspect
    /// one. This explicitly contacts the named service, never a credential.
    Inspect {
        url: String,
        #[arg(long)]
        collection: Option<String>,
    },
    /// Describe a public ArcGIS REST layer or a supported OGC service:
    /// `service <kind> <version> <url>  <title>`, `retrieved <date>`, one
    /// line per dataset (`<dataset_id>  <title>  <geometry>  licence
    /// <status>  features <n|unknown>  <collection>`) and one `unsupported
    /// <name>: <reason>` per collection it cannot add. Sends requests to
    /// the service; saves nothing. Each dataset is blocked by licence
    /// `check` until you record the licence you read (`--licence-name` and
    /// `--licence-attribution` on `catalog plan` and `catalog add`).
    Describe {
        url: String,
        #[arg(long)]
        json: bool,
    },
    /// Record the licence you read for one service dataset and print the
    /// dataset with it (`licence known: <name> · checked <date>`). The CLI
    /// keeps no service between runs, so this describes the service again
    /// and saves nothing in the package; `catalog add --service <url>
    /// --licence-name … --licence-attribution …` records it for the add.
    Licence {
        package: PathBuf,
        #[arg(long)]
        service: String,
        #[arg(long)]
        dataset: String,
        #[arg(long)]
        name: String,
        #[arg(long)]
        attribution: String,
        #[arg(long)]
        url: Option<String>,
        /// The terms permit storing copies of a WMS/WMTS layer's images
        /// (#348).
        #[arg(long)]
        permits_storage: bool,
        #[command(flatten)]
        publication: PublicationArgs,
    },
}

/// A service edition's host-reviewed publication decisions. An omitted
/// use remains unknown even after access and storage have been reviewed.
#[derive(clap::Args, Debug, Clone, Default)]
pub(crate) struct PublicationArgs {
    /// Release ID displayed by catalog service describe.
    #[arg(long)]
    licence_release: Option<String>,
    #[arg(long, requires = "licence_release", action = clap::ArgAction::Set)]
    licence_printing: Option<bool>,
    #[arg(long, requires = "licence_release", action = clap::ArgAction::Set)]
    licence_embedding: Option<bool>,
    #[arg(long, requires = "licence_release", action = clap::ArgAction::Set)]
    licence_redistribution: Option<bool>,
}

impl PublicationArgs {
    fn review(&self) -> Option<carto_session::PublicationReview> {
        self.licence_release
            .as_ref()
            .map(|id| carto_session::PublicationReview {
                release_id: id.clone(),
                printing: self.licence_printing,
                embedding: self.licence_embedding,
                redistribution: self.licence_redistribution,
            })
    }
}

/// The licence the user read for a service dataset, entered with
/// `--service` (#349).
#[derive(clap::Args, Debug, Clone, Default)]
pub(crate) struct ServiceLicenceArgs {
    /// The licence's name, as the service's terms give it.
    #[arg(long, requires_all = ["service", "licence_attribution"])]
    licence_name: Option<String>,
    /// The credit a map must show.
    #[arg(long, requires_all = ["service", "licence_name"])]
    licence_attribution: Option<String>,
    /// Where the terms are published.
    #[arg(long, requires = "licence_name")]
    licence_url: Option<String>,
    /// The terms permit stored WMS/WMTS copies or local STAC range
    /// checkpoints. Record this only after reviewing the licence.
    #[arg(long, requires = "licence_name")]
    licence_permits_storage: bool,
    #[command(flatten)]
    publication: PublicationArgs,
}

/// WMS/WMTS options of `catalog plan` and `catalog add` (#348): they build
/// the plan request's `ogc_imagery` and are refused for other datasets. One
/// dataset is one layer: there is no `--layers` (multi-layer GetMap is out
/// of scope).
#[derive(clap::Args, Debug, Clone, Default)]
pub(crate) struct ImageryArgs {
    /// A style the layer lists ("" for the service's default).
    #[arg(long)]
    style: Option<String>,
    /// A CRS the layer offers (`EPSG:2056`, `CRS:84`).
    #[arg(long)]
    crs: Option<String>,
    /// `image/png` or `image/jpeg`, as the layer lists it.
    #[arg(long)]
    format: Option<String>,
    /// The time dimension's value (default: the layer's default).
    #[arg(long)]
    time: Option<String>,
    /// The elevation dimension's value (default: the layer's default).
    #[arg(long)]
    elevation: Option<String>,
    /// CRS units per pixel (default: 2048 pixels on the area's long side).
    #[arg(long)]
    resolution: Option<f64>,
    /// A WMTS tile matrix set the layer links to.
    #[arg(long)]
    tile_matrix_set: Option<String>,
    /// Use a specific matrix in the selected WMTS set instead of auto-selecting by resolution.
    #[arg(long, conflicts_with = "resolution")]
    tile_matrix: Option<String>,
    /// Ask for an opaque image (TRANSPARENT=FALSE).
    #[arg(long)]
    opaque: bool,
    /// Store the image (`materialize`) or link to the service (`live`);
    /// default what the terms allow.
    #[arg(long, value_enum)]
    storage: Option<StorageArg>,
    /// Publish a result with missing tiles, naming them, instead of failing.
    #[arg(long)]
    keep_partial: bool,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StorageArg {
    Materialize,
    Live,
}

impl ImageryArgs {
    /// The plan request's `ogc_imagery`; `None` when no flag is given.
    fn request(&self) -> Option<carto_session::OgcImageryRequest> {
        let any = self.style.is_some()
            || self.crs.is_some()
            || self.format.is_some()
            || self.time.is_some()
            || self.elevation.is_some()
            || self.resolution.is_some()
            || self.tile_matrix_set.is_some()
            || self.tile_matrix.is_some()
            || self.opaque
            || self.storage.is_some()
            || self.keep_partial;
        any.then(|| carto_session::OgcImageryRequest {
            style: self.style.clone(),
            crs: self.crs.clone(),
            format: self.format.clone(),
            time: self.time.clone(),
            elevation: self.elevation.clone(),
            resolution: self.resolution,
            tile_matrix_set: self.tile_matrix_set.clone(),
            tile_matrix: self.tile_matrix.clone(),
            transparent: self.opaque.then_some(false),
            storage: self.storage.map(|s| match s {
                StorageArg::Materialize => carto_session::OgcImageryStorageMode::Materialize,
                StorageArg::Live => carto_session::OgcImageryStorageMode::Live,
            }),
            keep_partial: self.keep_partial,
        })
    }
}

/// Describe `service` into `session`'s catalog and, when the licence is
/// given, record it for `dataset_id`. Returns the description.
fn describe_into(
    session: &mut Session,
    service: Option<&str>,
    dataset_id: Option<&str>,
    licence: &ServiceLicenceArgs,
) -> Result<Option<carto_session::ServiceDescription>> {
    if licence.publication.licence_release.is_some() && licence.licence_name.is_none() {
        bail!("--licence-release requires --licence-name and --licence-attribution");
    }
    let Some(url) = service else {
        return Ok(None);
    };
    if dataset_id.is_some_and(|id| carto_catalog::regional::source(id).is_some()) {
        bail!("Regional pilots use only the reviewed distribution. Omit --service.");
    }
    if dataset_id.is_some_and(|id| id.starts_with("firms.")) {
        bail!("FIRMS uses the reviewed NASA host. Omit --service.");
    }
    if dataset_id.is_some_and(|id| carto_catalog::naip::IDS.contains(&id)) {
        bail!("NAIP uses a reviewed survey and delivery host. Omit --service.");
    }
    if dataset_id.is_some_and(carto_session::is_water_product) {
        bail!("Water Data uses its bundled descriptor. Omit --service.");
    }
    if dataset_id.is_some_and(|id| id.starts_with("osm.") || id.starts_with("osm-local.")) {
        bail!("OSM snapshot plans read cached facts only. Omit --service.");
    }
    if dataset_id == Some(carto_session::opentopography::DATASET) {
        bail!("OpenTopography eligibility is offline. Remove --service.");
    }
    let description = session
        .catalog_describe_service(url)
        .context("describing the requested service")?;
    if let (Some(name), Some(attribution)) = (&licence.licence_name, &licence.licence_attribution) {
        let Some(dataset_id) = dataset_id else {
            bail!("--licence-name needs a dataset id");
        };
        session
            .set_service_licence(
                dataset_id,
                carto_session::ServiceLicence {
                    publication: licence.publication.review(),
                    name: name.clone(),
                    attribution: attribution.clone(),
                    url: licence.licence_url.clone(),
                    note: None,
                    permits_storage: licence.licence_permits_storage,
                },
            )
            .context("recording the licence")?;
    }
    Ok(Some(description))
}

/// `carto catalog service describe`'s lines.
fn service_lines(d: &carto_session::ServiceDescription) -> Vec<String> {
    let mut out = vec![
        format!(
            "service {} {} {}  {}",
            d.kind.title(),
            d.version,
            d.service_url,
            d.title.as_deref().unwrap_or("untitled")
        ),
        format!("retrieved {}", d.retrieved_on),
    ];
    if let Some(text) = &d.licence_text {
        out.push(format!("terms {text}"));
    }
    for x in &d.datasets {
        let features = x
            .service
            .as_ref()
            .and_then(|s| s.number_matched)
            .map_or_else(|| "unknown".to_string(), |n| n.to_string());
        out.push(format!(
            "{}  {}  {}  licence {}  features {features}  {}",
            x.id,
            x.title,
            x.geometry.word(),
            licence_text(x.licence.status, x.licence.name.as_deref()),
            x.service.as_ref().map_or("", |s| s.collection.as_str()),
        ));
    }
    for u in &d.unsupported {
        out.push(format!("unsupported {}: {}", u.name, u.reason));
    }
    out
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SearchArea {
    MapExtent,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PlanArea {
    MapExtent,
    CurrentView,
    /// A named place with --place-name and --place-bounds (#56), recorded
    /// with the provider `manual`.
    Place,
    /// Lon/lat bounds typed with --bounds (#778); `catalog plan`,
    /// `catalog add` and `catalog compare` only.
    TypedBounds,
    /// The buffer of --line or of a line --feature by --distance metres
    /// (#778); `catalog plan`, `catalog add` and `catalog compare` only.
    RouteCorridor,
    /// A polygon --feature, bound to its layer's revision (#778);
    /// `catalog plan`, `catalog add` and `catalog compare` only.
    SelectedPolygon,
}

/// The area choices of `catalog plan` and `catalog add` (#778): typed
/// bounds, a route corridor and a selected polygon, and the area rule.
#[derive(clap::Args, Debug, Clone)]
pub(crate) struct AreaChoiceArgs {
    /// Lon/lat degrees (EPSG:4326), west,south,east,north, for --area
    /// typed-bounds; west greater than east crosses 180° (blocked, with the
    /// remedy).
    #[arg(long, value_parser = parse_lonlat_bounds, allow_hyphen_values = true)]
    bounds: Option<carto_session::GeographicBounds>,
    /// A line in lon/lat degrees, `lon,lat;lon,lat;…`, for --area
    /// route-corridor (or give --feature).
    #[arg(long, value_parser = parse_line, allow_hyphen_values = true)]
    line: Option<LonLatLine>,
    /// `<layer_id>:<rowid>`: a line of a layer for --area route-corridor,
    /// a polygon for --area selected-polygon.
    #[arg(long, value_parser = parse_feature)]
    feature: Option<carto_session::FeatureBinding>,
    /// The corridor's distance in metres, 1 to 100000.
    #[arg(long, default_value_t = 500.0)]
    distance: f64,
    /// With clip: keep intersecting features whole, or cut them to the
    /// area (vector datasets only).
    #[arg(long, value_enum, default_value_t = CliAreaRule::Intersect)]
    area_rule: CliAreaRule,
}

impl AreaChoiceArgs {
    /// Whether any area-choice argument but the defaults was given.
    fn given(&self) -> bool {
        self.bounds.is_some()
            || self.line.is_some()
            || self.feature.is_some()
            || self.distance != 500.0
            || self.area_rule != CliAreaRule::Intersect
    }

    pub(crate) fn rule(&self) -> carto_session::AreaRule {
        match self.area_rule {
            CliAreaRule::Intersect => carto_session::AreaRule::Intersect,
            CliAreaRule::Clip => carto_session::AreaRule::Clip,
        }
    }
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CliAreaRule {
    Intersect,
    Clip,
}

/// `w,s,e,n` in lon/lat degrees; unlike `parse_extent`, west may exceed
/// east (an area across 180°, which the plan blocks with the remedy).
fn parse_lonlat_bounds(s: &str) -> Result<carto_session::GeographicBounds, String> {
    let numbers = s
        .split(',')
        .map(|v| v.trim().parse::<f64>())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("expected west,south,east,north: {e}"))?;
    let [west, south, east, north] = numbers[..] else {
        return Err(format!(
            "expected four numbers, west,south,east,north, got {}",
            numbers.len()
        ));
    };
    if numbers.iter().any(|v| !v.is_finite()) {
        return Err("the bounds must be finite".into());
    }
    Ok(carto_session::GeographicBounds {
        west,
        south,
        east,
        north,
    })
}

/// A line's lon/lat vertices, as `--line` reads them (one value, not a
/// list of them).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LonLatLine(Vec<[f64; 2]>);

/// `lon,lat;lon,lat;…`: a line's vertices in lon/lat degrees.
fn parse_line(s: &str) -> Result<LonLatLine, String> {
    s.split(';')
        .filter(|v| !v.trim().is_empty())
        .map(|vertex| {
            let xy = vertex
                .split(',')
                .map(|v| v.trim().parse::<f64>())
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| format!("expected lon,lat;lon,lat: {e}"))?;
            match xy[..] {
                [lon, lat] if lon.is_finite() && lat.is_finite() => Ok([lon, lat]),
                _ => Err(format!("expected lon,lat, got {vertex:?}")),
            }
        })
        .collect::<Result<Vec<_>, String>>()
        .map(LonLatLine)
}

/// `<layer_id>:<rowid>`.
fn parse_feature(s: &str) -> Result<carto_session::FeatureBinding, String> {
    let (layer, rowid) = s
        .rsplit_once(':')
        .ok_or_else(|| "expected <layer_id>:<rowid>".to_string())?;
    let feature_id = rowid
        .trim()
        .parse::<i64>()
        .map_err(|e| format!("the rowid {rowid:?}: {e}"))?;
    if layer.trim().is_empty() {
        return Err("expected <layer_id>:<rowid>".into());
    }
    Ok(carto_session::FeatureBinding {
        layer_id: layer.trim().to_string(),
        feature_id,
        layer_revision: None,
    })
}

/// The area of `catalog plan`, `catalog add` and `catalog compare`:
/// [`plan_area`]'s, or typed bounds, a route corridor or a selected polygon
/// (#778). Each choice argument is refused with an area that does not read
/// it.
pub(crate) fn plan_choice_area(
    area: PlanArea,
    view_extent: Option<Bbox>,
    place: PlaceArgs,
    choice: &AreaChoiceArgs,
) -> Result<AreaKind> {
    let shaped = matches!(
        area,
        PlanArea::TypedBounds | PlanArea::RouteCorridor | PlanArea::SelectedPolygon
    );
    if shaped && (view_extent.is_some() || place.0.is_some() || place.1.is_some()) {
        bail!("--view-extent, --place-name and --place-bounds are not read with --area {area:?}");
    }
    let reads = |flag: &str| match area {
        PlanArea::TypedBounds => flag == "bounds",
        PlanArea::RouteCorridor => ["line", "feature", "distance"].contains(&flag),
        PlanArea::SelectedPolygon => flag == "feature",
        _ => false,
    };
    for (flag, given) in [
        ("bounds", choice.bounds.is_some()),
        ("line", choice.line.is_some()),
        ("feature", choice.feature.is_some()),
        ("distance", choice.distance != 500.0),
    ] {
        if given && !reads(flag) {
            bail!("--{flag} is not read with this --area");
        }
    }
    Ok(match area {
        PlanArea::TypedBounds => AreaKind::TypedBounds {
            bounds: choice
                .bounds
                .ok_or_else(|| anyhow::anyhow!("--area typed-bounds needs --bounds w,s,e,n"))?,
        },
        PlanArea::RouteCorridor => {
            if choice.line.is_none() && choice.feature.is_none() {
                bail!(
                    "--area route-corridor needs --line \"lon,lat;lon,lat\" or --feature <layer_id>:<rowid>"
                );
            }
            AreaKind::RouteCorridor {
                line: choice.line.clone().map(|l| l.0).unwrap_or_default(),
                distance_m: choice.distance,
                feature: choice.feature.clone(),
            }
        }
        PlanArea::SelectedPolygon => AreaKind::SelectedPolygon {
            feature: choice.feature.clone().ok_or_else(|| {
                anyhow::anyhow!("--area selected-polygon needs --feature <layer_id>:<rowid>")
            })?,
        },
        _ => plan_area(area, view_extent, place)?,
    })
}

pub(crate) fn run(action: CatalogAction, events: bool) -> Result<()> {
    if let CatalogAction::Add { .. } = action {
        let print: Sink = Arc::new(|line: String| println!("{line}"));
        return add(action, crate::open_cli_session, events, print);
    }
    if let CatalogAction::Refresh { .. } = action {
        let print: Sink = Arc::new(|line: String| println!("{line}"));
        return refresh(action, crate::open_cli_session, events, print);
    }
    if let CatalogAction::Recipe { action } = action {
        let print: Sink = Arc::new(|line: String| println!("{line}"));
        return crate::catalog_recipe::run(action, crate::open_cli_session, events, print);
    }
    if let CatalogAction::ThreeDep { action } = action {
        let print: Sink = Arc::new(|line: String| println!("{line}"));
        return crate::catalog_3dep::run(action, crate::open_cli_session, events, print);
    }
    for line in lines(action, crate::open_cli_session)? {
        println!("{line}");
    }
    Ok(())
}

/// Where `add` writes its lines as they happen.
type Sink = Arc<dyn Fn(String) + Send + Sync>;

/// What `--area place` reads: `--place-name` and `--place-bounds`.
type PlaceArgs = (Option<String>, Option<Bbox>);

fn mount_pbf(s: &mut Session, id: &str, paths: Vec<PathBuf>, confirmed: bool) -> Result<()> {
    if paths.is_empty() && !id.starts_with("osm-local.") {
        return Ok(());
    }
    let Some(preset) = id.strip_prefix("osm-local.") else {
        bail!("Use --pbf with osm-local.trails, osm-local.streets or osm-local.water.")
    };
    let preset = serde_json::from_value(serde_json::Value::String(preset.into()))?;
    s.select_osm_files(paths, preset, confirmed)?;
    Ok(())
}

/// The area of `--area`, `--view-extent` and, for a place,
/// `--place-name` and `--place-bounds` (lon/lat). A place typed on the
/// command line is `manual`: the CLI never contacts a geocoder.
fn plan_area(area: PlanArea, view_extent: Option<Bbox>, place: PlaceArgs) -> Result<AreaKind> {
    let (place_name, place_bounds) = place;
    if area != PlanArea::Place && (place_name.is_some() || place_bounds.is_some()) {
        bail!("--place-name and --place-bounds are only read with --area place");
    }
    Ok(match (area, view_extent) {
        (PlanArea::Place, Some(_)) => bail!("--view-extent is not read with --area place"),
        (PlanArea::Place, None) => match (place_name, place_bounds) {
            (Some(name), Some(bounds)) => AreaKind::Place {
                name,
                provider: "manual".into(),
                bounds: carto_session::GeographicBounds::from_bbox(bounds),
            },
            _ => bail!("--area place needs --place-name <text> and --place-bounds w,s,e,n"),
        },
        (PlanArea::CurrentView, Some(extent)) => AreaKind::CurrentView { extent },
        (PlanArea::CurrentView, None) => {
            bail!("--area current-view needs --view-extent minx,miny,maxx,maxy")
        }
        (PlanArea::MapExtent, Some(_)) => {
            bail!("--view-extent is only read with --area current-view")
        }
        (PlanArea::MapExtent, None) => AreaKind::MapExtent,
        (PlanArea::TypedBounds | PlanArea::RouteCorridor | PlanArea::SelectedPolygon, _) => {
            bail!("this command takes --area map-extent, current-view or place")
        }
    })
}

/// Prints one line per stage of the acquisition job: when the next stage
/// begins, or the job ends, the stage it was in (`download` with its byte
/// count, and Overture's `read_footers`, #340). Inline jobs report on the calling thread. The first event of
/// this process's acquisition job prints `job <id>`: the registry's list
/// would also hold journaled jobs of earlier runs on the same package.
struct StageLines {
    sink: Sink,
    current: Mutex<Option<(String, u64, Option<u64>)>>,
    job: Mutex<Option<String>>,
}

impl StageLines {
    fn line(stage: &str, done: u64, total: Option<u64>) -> String {
        if stage == "download" || stage == "read_footers" {
            let total = total.map_or_else(|| "unknown".to_string(), |t| t.to_string());
            format!("stage {stage} {done}/{total} bytes")
        } else if stage == "list_tiles" {
            let total = total.map_or_else(|| "unknown".to_string(), |t| t.to_string());
            format!("stage {stage} {done}/{total} tiles")
        } else {
            format!("stage {stage}")
        }
    }

    fn flush(&self) {
        if let Some((stage, done, total)) = self.current.lock().unwrap().take() {
            (self.sink)(Self::line(&stage, done, total));
        }
    }
}

impl JobObserver for StageLines {
    fn job_event(&self, event: &JobEvent) {
        let job = &event.job;
        if ![
            Some(carto_session::ACQUISITION_OPERATION),
            Some(carto_session::REFRESH_PREVIEW_OPERATION),
        ]
        .contains(&job.operation_id.as_deref())
        {
            return;
        }
        {
            let mut announced = self.job.lock().unwrap();
            match announced.as_deref() {
                Some(id) if id != job.id.as_str() => return,
                Some(_) => {}
                None => {
                    *announced = Some(job.id.to_string());
                    (self.sink)(format!("job {}", job.id));
                }
            }
        }
        if let Some(p) = &job.progress {
            let mut current = self.current.lock().unwrap();
            let next = (p.stage.clone(), p.done, p.total);
            let previous = match current.as_ref() {
                Some((stage, ..)) if *stage != p.stage => current.replace(next),
                _ => {
                    *current = Some(next);
                    None
                }
            };
            drop(current);
            if let Some((stage, done, total)) = previous {
                (self.sink)(Self::line(&stage, done, total));
            }
        }
        if job.state.is_terminal() {
            self.flush();
        }
    }
}

/// `carto catalog add`.
pub(crate) fn add(
    action: CatalogAction,
    open: impl Fn(&Path) -> Result<Session>,
    events: bool,
    sink: Sink,
) -> Result<()> {
    let CatalogAction::Add {
        package,
        approve_aws_payer,
        pbf,
        confirm_odbl,
        resume,
        restart,
        dataset_id,
        plan,
        area,
        view_extent,
        place_name,
        place_bounds,
        choice,
        no_clip,
        name,
        profile,
        json,
        fixture_base_url,
        natural_earth_base_url,
        census_base_url,
        copernicus_base_url,
        max_download_bytes,
        zoom,
        terrain_tiles_base_url,
        overture_base_url,
        service,
        licence,
        stac,
        imagery,
    } = action
    else {
        unreachable!("add runs CatalogAction::Add")
    };
    let review = AddReview::for_attempt(resume, restart, approve_aws_payer)?;
    if plan.is_none()
        && (!pbf.is_empty()
            || dataset_id
                .as_deref()
                .is_some_and(|id| id.starts_with("osm.") || id.starts_with("osm-local.")))
    {
        bail!("Review catalog plan --json first and pass the approved PBF plan with --plan.");
    }
    if plan.is_some() && choice.given() {
        bail!("--bounds, --line, --feature, --distance and --area-rule are not read with --plan");
    }
    if plan.is_some() && !stac.overture_fields.is_empty() {
        bail!("Select Overture fields and partitioning when creating the plan");
    }
    if plan.is_some() && (stac.service_options()?.is_some() || imagery.request().is_some()) {
        bail!(
            "--plan uses the reviewed imagery options. Create a new plan to change scenes or image settings."
        );
    }
    let mut session = open(&package)?;
    if let Some(url) = &fixture_base_url {
        session
            .set_catalog_fixture_base_url(Some(url))
            .context("adding the fixture provider")?;
    }
    if let Some(url) = &census_base_url {
        session.set_catalog_census_base_url(Some(url))?;
    }
    if let Some(url) = &natural_earth_base_url {
        session
            .set_catalog_natural_earth_base_url(Some(url))
            .context("rebasing Natural Earth")?;
    }
    if let Some(url) = &copernicus_base_url {
        session
            .set_catalog_copernicus_base_url(Some(url))
            .context("rebasing Copernicus")?;
    }
    if let Some(url) = &terrain_tiles_base_url {
        session
            .set_catalog_terrain_tiles_base_url(Some(url))
            .context("rebasing AWS Terrain Tiles")?;
    }
    if let Some(url) = &overture_base_url {
        session
            .set_catalog_overture_base_url(Some(url))
            .context("rebasing Overture")?;
    }
    load_credentials(&mut session)?;
    let plan: AcquisitionPlan = match (plan, dataset_id) {
        (Some(file), _) => {
            let text = if file == "-" {
                std::io::read_to_string(std::io::stdin()).context("reading the plan")?
            } else {
                std::fs::read_to_string(&file).with_context(|| format!("reading {file}"))?
            };
            let plan: AcquisitionPlan =
                serde_json::from_str(&text).context("the plan is not an AcquisitionPlan")?;
            if service.is_some()
                && (carto_catalog::ServiceKind::of_provider(&plan.provider_id).is_none()
                    || !carto_catalog::is_dataset_id(&plan.dataset_id)
                    || !plan
                        .dataset_id
                        .starts_with(&format!("{}.", plan.provider_id)))
            {
                bail!("--service requires a saved plan for a service dataset");
            }
            mount_pbf(&mut session, &plan.dataset_id, pbf, confirm_odbl)?;
            // The saved plan never supplies a URL or authorizes discovery.
            describe_into(
                &mut session,
                service.as_deref(),
                Some(&plan.dataset_id),
                &licence,
            )?;
            plan
        }
        (None, Some(dataset_id)) => {
            describe_into(
                &mut session,
                service.as_deref(),
                Some(&dataset_id),
                &licence,
            )?;
            let plan = session
                .catalog_plan_with_limit(
                    PlanRequest {
                        dataset_id,
                        area: plan_choice_area(
                            area,
                            view_extent,
                            (place_name, place_bounds),
                            &choice,
                        )?,
                        clip: !no_clip,
                        area_rule: choice.rule(),
                        layer_name: name,
                        credential: credential_ref(profile),
                        zoom,
                        service_options: stac.service_options()?,
                        ogc_imagery: imagery.request(),
                    },
                    max_download_bytes,
                )
                .context("planning an acquisition")?;
            if !json {
                for line in plan_lines(&plan) {
                    sink(line);
                }
            }
            plan
        }
        (None, None) => bail!("give a dataset id or --plan"),
    };
    add_session(session, &package, plan, json, events, sink, review)
}

/// Only a fresh Add can carry a one-time AWS billing decision.
/// Neither the saved plan nor a paused transfer supplies this consent.
pub(crate) enum AddReview {
    Fresh { aws_payer: Option<String> },
    Resume(String),
    Restart(String),
}

impl AddReview {
    pub(crate) fn for_attempt(
        resume: Option<String>,
        restart: Option<String>,
        aws_payer: Option<String>,
    ) -> Result<Self> {
        match (resume, restart, aws_payer) {
            (None, None, aws_payer) => Ok(Self::Fresh { aws_payer }),
            (Some(id), None, None) => Ok(Self::Resume(id)),
            (None, Some(id), None) => Ok(Self::Restart(id)),
            (Some(_), Some(_), _) => bail!("choose either --resume or --restart"),
            _ => bail!("--approve-aws-payer is for a fresh Add only"),
        }
    }
}

fn transfer_failure_context(dataset: &str, id: &str) -> String {
    let (action, review) = match dataset {
        "usgs.3dep-1m" => (
            "adding the survey",
            "review the same project, zone and area before using `catalog 3dep add`",
        ),
        "usgs.3dep-s1m" => (
            "adding the seamless grid",
            "review the same area and layer name before using `catalog 3dep add <PACKAGE> --dataset usgs.3dep-s1m`",
        ),
        _ => ("adding to the map", "review --plan for the paused job"),
    };
    format!(
        "{action} (inspect with `carto catalog transfer <PACKAGE> {id}`, then {review} with --resume <JOB_ID> or --restart <JOB_ID>)"
    )
}

/// Both generic Add and 3DEP invoke the same reviewed transfer entry point.
/// For 3DEP the search has just re-pinned the explicit survey in this session.
pub(crate) fn add_session(
    mut session: Session,
    package: &Path,
    plan: AcquisitionPlan,
    json: bool,
    events: bool,
    sink: Sink,
    review: AddReview,
) -> Result<()> {
    if !plan.acquirable {
        let reasons: Vec<String> = plan.blockers.iter().map(|b| b.reason()).collect();
        bail!("the plan cannot be acquired: {}", reasons.join("; "));
    }
    let stages = Arc::new(StageLines {
        sink: sink.clone(),
        current: Mutex::new(None),
        job: Mutex::new(None),
    });
    if !json {
        session.set_job_observer(Some(stages.clone()));
    }
    let transfer_review = plan
        .transfer
        .as_ref()
        .and_then(|t| t.checkpoint_budget.as_ref())
        .map(|_| (plan.dataset_id.clone(), plan.plan_id.clone()));
    let result = match review {
        AddReview::Resume(prior) => session
            .resume_acquisition(plan, &prior, AcquisitionOptions::default())
            .map(Started::New),
        AddReview::Restart(prior) => session
            .restart_acquisition(plan, &prior, AcquisitionOptions::default())
            .map(Started::New),
        AddReview::Fresh { aws_payer } => session.run_acquisition(
            plan,
            JobRequest::default(),
            AcquisitionOptions {
                aws_payer,
                ..Default::default()
            },
        ),
    };
    session.set_job_observer(None);
    stages.flush();
    let outcome = match result.with_context(|| match transfer_review {
        Some((dataset, id)) => transfer_failure_context(&dataset, &id),
        None => "adding to the map".to_owned(),
    })? {
        Started::New(outcome) => outcome,
        Started::Existing(record) => bail!("job {} already ran", record.id),
    };
    // Serialize before saving so a formatting error cannot follow a successful
    // save. The CLI only delivers the layer once the package has been saved.
    let receipt = if json {
        let record = session
            .job_record(outcome.job_id.as_str())
            .context("the job's record")?;
        serde_json::to_string(&serde_json::json!({"job": record, "outcome": outcome}))?
    } else {
        format!("added {}", outcome.layer.id)
    };
    crate::save_cli_session(&mut session, package, events)?;
    sink(receipt);
    Ok(())
}

/// What `run` prints, with packages opened by `open`.
pub(crate) fn lines(
    action: CatalogAction,
    open: impl Fn(&Path) -> Result<Session>,
) -> Result<Vec<String>> {
    dispatch(action, &open)
}

// Keep one copy of the full dispatcher across callers and test fixtures.
fn dispatch(action: CatalogAction, open: &dyn Fn(&Path) -> Result<Session>) -> Result<Vec<String>> {
    match action {
        CatalogAction::Region { terms } => {
            let source = Session::new("Pilot").catalog_region(&terms)?;
            Ok(vec![serde_json::to_string(source)?])
        }
        CatalogAction::Replay { rows, repetitions } => {
            let run = carto_catalog::replay::measure(rows, repetitions)?;
            Ok(vec![serde_json::to_string(&run)?])
        }
        CatalogAction::Directory {
            query,
            online,
            saved,
            offset,
        } => {
            let query = serde_json::from_str(&query)
                .map_err(|_| anyhow::anyhow!("Invalid public catalog query."))?;
            let page = if online {
                carto_session::catalog_directory::search_online(
                    &query,
                    offset,
                    &std::sync::atomic::AtomicBool::new(false),
                )?
            } else {
                carto_session::catalog_directory::lookup(&query, offset, saved)?
            };
            Ok(vec![serde_json::to_string(&page)?])
        }
        CatalogAction::DirectorySave { id, remove } => {
            carto_session::catalog_directory::save_distribution(&id, !remove)?;
            Ok(vec![serde_json::json!({"saved":!remove}).to_string()])
        }
        CatalogAction::GebcoEvidence { package, layer } => Ok(vec![serde_json::to_string(
            &open(&package)?.gebco_evidence(&layer)?,
        )?]),
        CatalogAction::ExportGebco {
            package,
            layer,
            path,
        } => {
            open(&package)?.export_gebco(&layer, &path)?;
            Ok(vec!["Exported native GEBCO GeoTIFF".into()])
        }
        CatalogAction::Terrain {
            package,
            bounds,
            max_download_bytes,
            zoom,
            bare_earth,
            require_known_datum,
        } => {
            let session = open(&package)?;
            let options =
                session.catalog_terrain_options(carto_session::TerrainOptionsRequest {
                    area: bounds.map_or(AreaKind::MapExtent, |bounds| AreaKind::TypedBounds {
                        bounds,
                    }),
                    max_download_bytes,
                    zoom,
                    bare_earth,
                    require_known_datum,
                })?;
            Ok(vec![serde_json::to_string(&options)?])
        }
        CatalogAction::Health { dataset } => Ok(vec![serde_json::to_string(
            &Session::new("Source health").catalog_registry_status(&dataset)?,
        )?]),
        CatalogAction::Registry {
            dataset,
            file,
            apply,
            rollback,
        } => Ok(vec![serde_json::to_string(
            &Session::new("Registry review").catalog_registry_review(
                &dataset,
                file.as_deref(),
                apply.or(rollback).as_deref(),
            )?,
        )?]),
        CatalogAction::Places {
            text,
            offset,
            source_id,
            feature_class,
            jurisdiction,
            edition,
        } => {
            let query = carto_session::PlaceQuery {
                text,
                offset,
                source_id,
                feature_class,
                jurisdiction,
                edition,
            };
            Ok(vec![serde_json::to_string(
                &Session::new("Find a place")
                    .catalog_place_store()
                    .query(&query)?,
            )?])
        }
        CatalogAction::PlacesPrepare { version, extracts } => {
            let files: Vec<carto_session::PlaceExtract> = serde_json::from_str(&extracts)
                .map_err(|_| anyhow::anyhow!("Expected an array of PlaceExtract objects"))?;
            let page = Session::new("Prepare places")
                .catalog_place_store()
                .prepare(&version, &files)?;
            Ok(vec![serde_json::to_string(&page)?])
        }
        CatalogAction::PlacesLabel {
            version,
            source_id,
            label,
        } => {
            let version = Session::new("Review label")
                .catalog_place_store()
                .label(&version, &source_id, label)?;
            Ok(vec![serde_json::to_string(&version)?])
        }
        CatalogAction::Transfer { package, plan_id } => {
            let status = open(&package)?.catalog_transfer_status(&plan_id)?;
            Ok(vec![serde_json::to_string(&status)?])
        }
        CatalogAction::Acs {
            boundary,
            estimate,
            denominator,
            comparison_end_year,
            package,
            layer,
            authorize,
            example,
            apply,
        } => {
            let mut session = match package.as_ref() {
                Some(path) => open(path)?,
                None => Session::new("ACS"),
            };
            if !example {
                load_credentials(&mut session)?;
            }
            let request = carto_session::acs::AcsRequest {
                boundary_id: boundary,
                estimate,
                denominator,
                comparison_end_year,
            };
            let Some(id) = layer else {
                return Ok(vec![serde_json::to_string(
                    &session.catalog_acs_describe(request)?,
                )?]);
            };
            let source = if example {
                carto_session::acs::Source::Example
            } else {
                carto_session::acs::Source::Api
            };
            let fetch = session.prepare_acs_fetch(request, &id, source, authorize)?;
            let preview = session.preview_acs(fetch.run()?)?;
            if let Some(review) = apply {
                session.apply_acs(&review)?;
                crate::save_cli_session(
                    &mut session,
                    &package.context("Select the reviewed package.")?,
                    false,
                )?;
            }
            Ok(vec![serde_json::to_string(&preview)?])
        }
        CatalogAction::Census {
            level,
            year,
            product,
            table,
        } => {
            let table = table
                .map(|s| {
                    serde_json::from_str(&s).map_err(|_| {
                        anyhow::anyhow!("Expected Census table metadata, without row values.")
                    })
                })
                .transpose()?;
            let review =
                Session::new("Census").catalog_census_review(carto_session::CensusRequest {
                    level,
                    vintage: year,
                    product,
                    table,
                })?;
            Ok(vec![serde_json::to_string(&review)?])
        }
        CatalogAction::Library {
            package,
            scope,
            text,
            offset,
            include_disabled,
        } => {
            let page =
                open(&package)?.catalog_library_query(&scope, &text, offset, include_disabled)?;
            Ok(vec![serde_json::to_string(&page)?])
        }
        CatalogAction::LibraryEdit {
            package,
            scope,
            version,
            edit,
        } => {
            let mut session = open(&package)?;
            let edit = serde_json::from_str(&edit).context("expected a LibraryEdit")?;
            let changed = session.catalog_library_edit(&scope, &version, edit)?;
            if changed && scope == "project" {
                crate::save_cli_session(&mut session, &package, false)?;
            }
            Ok(vec![changed.to_string()])
        }
        CatalogAction::Firms {
            dataset,
            package,
            layer,
        } => {
            let session = match package {
                Some(path) => open(&path)?,
                None => Session::new("FIRMS inspection"),
            };
            Ok(vec![serde_json::to_string(
                &session.catalog_firms(&dataset, layer.as_deref())?,
            )?])
        }
        CatalogAction::Osm { request } => {
            let review = carto_catalog::osm::review(serde_json::from_str(&request)?)?;
            Ok(vec![serde_json::to_string(&review)?])
        }
        CatalogAction::Swiss {
            bounds,
            year,
            spacing,
            fallback,
            find_surveys,
            refresh,
            package,
        } => {
            use carto_session::swiss::{ALPS, Choice, Spacing};
            let session = match package {
                Some(p) => open(&p)?,
                None => Session::new("Swiss Alps"),
            };
            let request = if let Some(layer) = refresh {
                session.swiss_refresh_request(&layer)?
            } else {
                Session::swiss_recipe(
                    AreaKind::Place {
                        name: if bounds.is_some() {
                            "Swiss survey"
                        } else {
                            "Matterhorn"
                        }
                        .into(),
                        provider: "manual".into(),
                        bounds: bounds
                            .map(carto_session::GeographicBounds::from_bbox)
                            .unwrap_or(ALPS),
                    },
                    Choice {
                        year,
                        spacing: if spacing == "2" {
                            Spacing::Two
                        } else {
                            Spacing::Half
                        },
                        fallback,
                    },
                )
            };
            let plan = if find_surveys {
                let search = session.prepare_swiss_search(request)?;
                let request = search.run(&std::sync::atomic::AtomicBool::new(false))?;
                session.finish_swiss_search(search.area(), request)?
            } else {
                session.catalog_plan(request)?
            };
            Ok(vec![serde_json::to_string(&plan)?])
        }
        CatalogAction::Lookouts { package, layer } => {
            let session = match package {
                Some(path) => open(&path)?,
                None => Session::new("GNIS source inspection"),
            };
            Ok(vec![serde_json::to_string_pretty(
                &session.catalog_lookout_inventory(layer.as_deref())?,
            )?])
        }
        CatalogAction::Search {
            words,
            offline,
            package,
            area,
            limit,
            cursor,
            filters,
            json,
        } => {
            if offline {
                carto_data::http::deny_network();
            }
            let session = match &package {
                Some(p) => open(p)?,
                None => Session::new("Catalog"),
            };
            let page = session
                .catalog_search(CatalogSearchRequest {
                    filters: *filters.unwrap_or_default(),
                    cursor,
                    text: words.join(" "),
                    area: area.map(|SearchArea::MapExtent| AreaKind::MapExtent),
                    limit,
                    offset: 0,
                })
                .context("searching the catalog")?;
            if json {
                return Ok(vec![serde_json::to_string(&page)?]);
            }
            Ok(search_lines(&page))
        }
        CatalogAction::Aerial {
            dataset_id,
            rendered,
            nir,
        } => {
            let survey = Session::new("NAIP").catalog_naip(&dataset_id, rendered, nir)?;
            Ok(vec![serde_json::to_string(&survey)?])
        }
        CatalogAction::ImportCover {
            package,
            dataset_id,
            file,
            confirm_print_terms,
        } => {
            let mut session = open(&package)?;
            let path = std::path::absolute(&file)?;
            let chip = carto_session::LocalCover::prepare(
                &path,
                &dataset_id,
                session.revision(),
                Default::default(),
            )?;
            let chip = if confirm_print_terms {
                chip.confirm_print_terms()?
            } else {
                chip
            };
            let added = session.add_local_cover(chip)?;
            crate::save_cli_session(&mut session, &package, false)?;
            Ok(vec![serde_json::to_string(&added)?])
        }
        CatalogAction::Legend {
            dataset_id,
            compare_with,
            json,
        } => {
            let r =
                Session::new("Legend").catalog_land_cover(&dataset_id, compare_with.as_deref())?;
            if json {
                return Ok(vec![serde_json::to_string(&r)?]);
            }
            let mut lines = vec![r.legend.title, r.legend.method];
            if let (Some(other), Some(comparable)) = (r.compare_with, r.comparable) {
                let verdict = if comparable {
                    "comparable by method and legend"
                } else {
                    "not directly comparable"
                };
                lines.push(format!("{} and {other} are {verdict}", r.legend.id));
            }
            for (n, c, label) in r.legend.classes {
                lines.push(format!("{n}  {c}  {label}"));
            }
            lines.extend([r.legend.credit, r.guidance]);
            Ok(lines)
        }
        CatalogAction::Describe { dataset_id, json } => {
            let descriptor = Session::new("Catalog")
                .catalog_describe(&dataset_id)
                .context("describing a catalog dataset")?;
            if json {
                return Ok(vec![serde_json::to_string(&descriptor)?]);
            }
            Ok(describe_lines(&descriptor))
        }
        CatalogAction::Plan {
            package,
            pbf,
            confirm_odbl,
            dataset_id,
            area,
            view_extent,
            place_name,
            place_bounds,
            choice,
            no_clip,
            name,
            profile,
            json,
            fixture_base_url,
            max_download_bytes,
            zoom,
            service,
            licence,
            stac,
            water,
            imagery,
        } => {
            let area = plan_choice_area(area, view_extent, (place_name, place_bounds), &choice)?;
            let ogc_imagery = imagery.request();
            let mut service_options = stac.service_options()?;
            if let Some(text) = water {
                if dataset_id != carto_catalog::water::READINGS {
                    bail!("--water requires USGS continuous observations");
                }
                if service_options.is_some() || ogc_imagery.is_some() {
                    bail!("--water cannot be combined with Overture fields or imagery options");
                }
                service_options.get_or_insert_default().water =
                    Some(serde_json::from_str(&text).map_err(|_| {
                        anyhow::anyhow!(
                            "Invalid --water. Supply station_ids, parameter_code, start and end."
                        )
                    })?);
            }
            let mut session = open(&package)?;
            if let Some(url) = &fixture_base_url {
                session
                    .set_catalog_fixture_base_url(Some(url))
                    .context("adding the fixture provider")?;
            }
            mount_pbf(&mut session, &dataset_id, pbf, confirm_odbl)?;
            load_credentials(&mut session)?;
            describe_into(
                &mut session,
                service.as_deref(),
                Some(&dataset_id),
                &licence,
            )?;
            let plan = session
                .catalog_plan_with_limit(
                    PlanRequest {
                        area_rule: choice.rule(),
                        dataset_id,
                        area,
                        clip: !no_clip,
                        layer_name: name,
                        credential: credential_ref(profile),
                        zoom,
                        service_options,
                        ogc_imagery,
                    },
                    max_download_bytes,
                )
                .context("planning an acquisition")?;
            if json {
                return Ok(vec![serde_json::to_string(&plan)?]);
            }
            Ok(plan_lines(&plan))
        }
        CatalogAction::ThreeDep { action } => crate::catalog_3dep::lines(action, open),
        CatalogAction::Recipe { action } => {
            let collected = Arc::new(Mutex::new(Vec::new()));
            let into = collected.clone();
            crate::catalog_recipe::run(
                action,
                open,
                false,
                Arc::new(move |line| into.lock().unwrap().push(line)),
            )?;
            Ok(std::mem::take(&mut *collected.lock().unwrap()))
        }
        add @ CatalogAction::Add { .. } => {
            let collected = Arc::new(Mutex::new(Vec::new()));
            let into = collected.clone();
            add_into(
                add,
                open,
                Arc::new(move |line| into.lock().unwrap().push(line)),
            )?;
            Ok(std::mem::take(&mut *collected.lock().unwrap()))
        }
        CatalogAction::Source {
            package,
            layer,
            json,
        } => {
            let session = open(&package)?;
            let report = match session.layer_source(&layer) {
                Err(SessionError::LayerNotFound(_)) => bail!("no layer {layer}"),
                other => other.context("reading the layer's source")?,
            };
            let Some(report) = report else {
                bail!("{} has no catalog source", session.layer(&layer)?.name);
            };
            if json {
                return Ok(vec![serde_json::to_string(&report)?]);
            }
            Ok(source_lines(&report))
        }
        CatalogAction::Sources { package, json } => {
            let report = open(&package)?.list_layer_sources();
            if json {
                return Ok(vec![serde_json::to_string(&report)?]);
            }
            Ok(sources_lines(&report))
        }
        CatalogAction::Connect {
            provider_profile,
            profile,
            stdin,
        } => {
            if provider_profile == carto_session::opentopography::PROVIDER {
                bail!(
                    "OpenTopography integration is disabled. A key cannot authorize commercial access."
                );
            }
            let secret = read_secret(stdin, std::env::var_os(SECRET_ENV), || {
                let mut line = String::new();
                std::io::stdin()
                    .read_line(&mut line)
                    .context("reading the key from standard input")?;
                Ok(line)
            })?;
            connect(
                &FileCredentialStore::default_path(),
                provider_profile,
                profile,
                secret,
            )
        }
        CatalogAction::Connections {
            json,
            test,
            fixture_base_url,
        } => {
            if let (Some(id), Some(base)) = (test, fixture_base_url) {
                let mut session = Session::new("Connection test");
                session.set_catalog_fixture_base_url(Some(&base))?;
                load_credentials(&mut session)?;
                let destination = session
                    .catalog_describe("fixture.places_keyed")?
                    .network
                    .destination_host;
                if !session.prepare_connection_check(&id, &destination)?.run()? {
                    bail!(
                        "Access refused. Replace the expired or revoked key with carto catalog connect."
                    );
                }
                return Ok(vec![format!(
                    "Access verified for {id} at {destination}. No charge."
                )]);
            }
            connections_lines(&FileCredentialStore::default_path(), json)
        }
        CatalogAction::Disconnect { profile } => {
            disconnect(&FileCredentialStore::default_path(), &profile)
        }
        CatalogAction::Offline {
            package,
            layer,
            json,
            fixture_base_url,
            natural_earth_base_url,
        } => {
            let mut session = open(&package)?;
            rebase(
                &mut session,
                [fixture_base_url, natural_earth_base_url, None, None],
            )?;
            let report = match session.offline_readiness(layer.as_deref()) {
                Err(SessionError::LayerNotFound(_)) => {
                    bail!("no layer {}", layer.unwrap_or_default())
                }
                other => other.context("reading offline readiness")?,
            };
            if json {
                return Ok(vec![serde_json::to_string(&report)?]);
            }
            Ok(offline_lines(&report))
        }
        CatalogAction::PrepareOffline {
            package,
            layer,
            json,
            fixture_base_url,
            natural_earth_base_url,
            copernicus_base_url,
            terrain_tiles_base_url,
        } => {
            let mut session = open(&package)?;
            rebase(
                &mut session,
                [
                    fixture_base_url,
                    natural_earth_base_url,
                    copernicus_base_url,
                    terrain_tiles_base_url,
                ],
            )?;
            load_credentials(&mut session)?;
            let outcome = match session.run_offline_preparation(
                &layer,
                JobRequest::default(),
                AcquisitionOptions::default(),
            ) {
                Err(SessionError::LayerNotFound(_)) => bail!("no layer {layer}"),
                Err(SessionError::Validation(problems)) => bail!(
                    "{}",
                    problems
                        .iter()
                        .map(|p| p.message.as_str())
                        .collect::<Vec<_>>()
                        .join("; ")
                ),
                other => match other.context("preparing the layer for offline use")? {
                    Started::New(outcome) => outcome,
                    Started::Existing(record) => bail!("job {} already ran", record.id),
                },
            };
            let out = if json {
                vec![serde_json::to_string(&outcome)?]
            } else {
                prepare_offline_lines(&outcome)
            };
            crate::save_cli_session(&mut session, &package, false)?;
            Ok(out)
        }
        CatalogAction::Stac {
            action:
                StacAction::Search {
                    package,
                    dataset_id,
                    area,
                    view_extent,
                    place_name,
                    place_bounds,
                    datetime,
                    max_cloud,
                    limit,
                    read_scene,
                    service,
                    json,
                },
        } => {
            let area = plan_area(area, view_extent, (place_name, place_bounds))?;
            let reviewed = read_scene.map(|text| -> anyhow::Result<carto_session::SceneReadRequest> {
                let request:carto_session::SceneReadRequest=serde_json::from_str(&text).map_err(|_|anyhow::anyhow!("Expected a search ID, area, item ID and read purpose"))?;
                if request.area!=area || dataset_id!=carto_catalog::SENTINEL_C1_DATASET || service.is_some()
                    || request.search_id.len()!=64 || !request.search_id.bytes().all(|b| b.is_ascii_hexdigit()) || request.item_id.is_empty() {
                    anyhow::bail!("Use the same Collection 1 search, item and area for a reviewed pixel read.");
                }
                Ok(request)
            }).transpose()?;
            let mut session = open(&package)?;
            describe_into(
                &mut session,
                service.as_deref(),
                Some(&dataset_id),
                &ServiceLicenceArgs::default(),
            )?;
            let search = session
                .catalog_stac_search(carto_session::SceneSearchRequest {
                    dataset_id,
                    area,
                    datetime,
                    max_cloud,
                    limit,
                })
                .context("searching scenes")?;
            if let Some(request) = reviewed {
                let read = session
                    .prepare_scene_read(request)?
                    .run(Default::default())?;
                return Ok(vec![serde_json::to_string(
                    &session.finish_scene_read(read)?,
                )?]);
            }
            if json {
                return Ok(vec![serde_json::to_string(&search)?]);
            }
            Ok(scene_lines(&search))
        }
        CatalogAction::Outdoors { inspect } => {
            let mut session = Session::new("Trails and public lands");
            if let Some(source) = inspect {
                let review = carto_session::outdoors::inspect(
                    &source,
                    &Default::default(),
                    &std::sync::atomic::AtomicBool::new(false),
                )?;
                session.catalog_record_outdoor(review)?;
            }
            Ok(vec![serde_json::to_string(&session.catalog_outdoors())?])
        }
        CatalogAction::Service {
            action: ServiceAction::Arcgis { item },
        } => {
            let request = serde_json::from_str(&item)
                .map_err(|_| anyhow::anyhow!("Invalid ArcGIS item request."))?;
            let result = carto_session::inspect_arcgis(
                &request,
                &Default::default(),
                &std::sync::atomic::AtomicBool::new(false),
            )?;
            Ok(vec![serde_json::to_string(&result)?])
        }
        CatalogAction::Service {
            action: ServiceAction::Inspect { url, collection },
        } => {
            let report = carto_session::inspect_service(
                &url,
                collection.as_deref(),
                &carto_session::AcquisitionLimits::default(),
                &std::sync::atomic::AtomicBool::new(false),
            )?;
            Ok(vec![serde_json::to_string(&report)?])
        }
        CatalogAction::Service {
            action: ServiceAction::Describe { url, json },
        } => {
            let mut session = Session::new("Catalog");
            let Some(description) = describe_into(
                &mut session,
                Some(&url),
                None,
                &ServiceLicenceArgs::default(),
            )?
            else {
                unreachable!("a URL was given")
            };
            if json {
                return Ok(vec![serde_json::to_string(&description)?]);
            }
            Ok(service_lines(&description))
        }
        CatalogAction::Service {
            action:
                ServiceAction::Licence {
                    package,
                    service,
                    dataset,
                    name,
                    attribution,
                    url,
                    permits_storage,
                    publication,
                },
        } => {
            let mut session = open(&package)?;
            describe_into(
                &mut session,
                Some(&service),
                Some(&dataset),
                &ServiceLicenceArgs {
                    licence_name: Some(name),
                    licence_attribution: Some(attribution),
                    licence_url: url,
                    licence_permits_storage: permits_storage,
                    publication,
                },
            )?;
            let mut out = describe_lines(&session.catalog_describe(&dataset)?);
            out.push(
                "recorded for this process only: the CLI keeps no service between runs; add \
                 with `carto catalog add --service <url> --licence-name … --licence-attribution …`"
                    .into(),
            );
            Ok(out)
        }
        CatalogAction::NaturalEarth { args } => crate::catalog_natural_earth::lines(args),
        CatalogAction::Compare { args } => crate::catalog_compare::lines(args, open),
        CatalogAction::Propose { args } => crate::catalog_propose::lines(args, open),
        refresh_action @ CatalogAction::Refresh { .. } => {
            let collected = Arc::new(Mutex::new(Vec::new()));
            let into = collected.clone();
            refresh(
                refresh_action,
                open,
                false,
                Arc::new(move |line| into.lock().unwrap().push(line)),
            )?;
            Ok(std::mem::take(&mut *collected.lock().unwrap()))
        }
    }
}

/// Apply the hidden test base URLs (fixture, Natural Earth, Copernicus,
/// AWS Terrain Tiles); the last one given wins, as for `add`.
fn rebase(session: &mut Session, urls: [Option<String>; 4]) -> Result<()> {
    let [fixture, natural_earth, copernicus, terrain_tiles] = urls;
    if let Some(url) = &fixture {
        session
            .set_catalog_fixture_base_url(Some(url))
            .context("adding the fixture provider")?;
    }
    if let Some(url) = &natural_earth {
        session
            .set_catalog_natural_earth_base_url(Some(url))
            .context("rebasing Natural Earth")?;
    }
    if let Some(url) = &copernicus {
        session
            .set_catalog_copernicus_base_url(Some(url))
            .context("rebasing Copernicus")?;
    }
    if let Some(url) = &terrain_tiles {
        session
            .set_catalog_terrain_tiles_base_url(Some(url))
            .context("rebasing AWS Terrain Tiles")?;
    }
    Ok(())
}

fn bounds_text(b: &carto_session::GeographicBounds) -> String {
    format!("{:.6},{:.6},{:.6},{:.6}", b.west, b.south, b.east, b.north)
}

fn gap_line(g: &carto_session::OfflineGap) -> String {
    let code = serde_json::to_value(g.code)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    format!(
        "gap {code} {} {}",
        g.location.as_deref().unwrap_or("-"),
        g.reason
    )
}

/// `carto catalog offline`'s lines.
fn offline_lines(r: &carto_session::OfflineReadinessReport) -> Vec<String> {
    use carto_session::{OfflineState, SourcePinning};
    let mut out = Vec::new();
    for l in &r.layers {
        let state = match &l.state {
            OfflineState::Offline => "offline".to_string(),
            OfflineState::NeedsNetwork { reason, owner, .. } => match owner {
                Some(owner) => format!("needs network: {reason} ({owner})"),
                None => format!("needs network: {reason}"),
            },
            OfflineState::Unknown { reason } => format!("unknown: {reason}"),
        };
        let covers = l
            .covered_area
            .as_ref()
            .map_or_else(|| "unknown".to_string(), bounds_text);
        let (sources, gaps) = match &l.source_pinning {
            SourcePinning::NotApplicable => ("n/a".to_string(), &[][..]),
            SourcePinning::Pinned { files, bytes } => {
                (format!("pinned {files} files, {bytes} bytes"), &[][..])
            }
            SourcePinning::Partial { files, bytes, gaps } => (
                format!("partial: pinned {files} files, {bytes} bytes"),
                gaps.as_slice(),
            ),
            SourcePinning::NotPinned {
                pinnable,
                bytes_estimate,
                gaps,
            } => (
                format!(
                    "not pinned: {pinnable} pinnable, {}",
                    estimate(
                        bytes_estimate.value,
                        bytes_estimate.reason.as_deref(),
                        " bytes"
                    )
                ),
                gaps.as_slice(),
            ),
        };
        out.push(format!(
            "{}  {}  {state}  covers {covers}  sources {sources}",
            l.layer_id, l.layer_name
        ));
        if let Some(summary) = &l.map_delivery {
            out.push(format!("  {summary}"));
        }
        out.extend(gaps.iter().map(|g| format!("  {}", gap_line(g))));
        out.extend(l.linked_files.iter().map(|p| format!("  linked {p}")));
    }
    out.push(format!("ready {}", if r.ready { "yes" } else { "no" }));
    out
}

/// `carto catalog prepare-offline`'s lines.
fn prepare_offline_lines(o: &carto_session::OfflineOutcome) -> Vec<String> {
    let mut out = vec![format!("job {}", o.job_id)];
    if let Some(hash) = &o.verified_image_sha256 {
        out.push(format!("verified local display image {hash}"));
    }
    out.extend(
        o.pinned
            .iter()
            .map(|p| format!("pinned {} {} bytes", p.path, p.bytes)),
    );
    if let Some(hash) = &o.verified_subset_sha256 {
        out.push(format!("local subset verified SHA-256 {hash}"));
    }
    out.push(format!("already pinned {}", o.already_pinned));
    out.extend(o.gaps.iter().map(gap_line));
    out.push(format!(
        "covers {}",
        o.covered_area
            .as_ref()
            .map_or_else(|| "unknown".to_string(), bounds_text)
    ));
    out
}

/// `carto catalog refresh`.
pub(crate) fn refresh(
    action: CatalogAction,
    open: impl Fn(&Path) -> Result<Session>,
    events: bool,
    sink: Sink,
) -> Result<()> {
    let CatalogAction::Refresh {
        package,
        layer,
        apply,
        keep_my_edits,
        inspect,
        review,
        decisions,
        take_theirs,
        map,
        json,
        fixture_base_url,
    } = action
    else {
        unreachable!("refresh runs CatalogAction::Refresh")
    };
    let mapping = map
        .iter()
        .map(|pair| match pair.split_once('=') {
            Some((from, to)) if !from.is_empty() && !to.is_empty() => {
                Ok(carto_session::RefreshMappingChoice {
                    from: from.into(),
                    to: to.into(),
                })
            }
            _ => bail!("--map takes FROM=TO, not {pair}"),
        })
        .collect::<Result<Vec<_>>>()?;
    let mut session = open(&package)?;
    if let Some(url) = &fixture_base_url {
        session
            .set_catalog_fixture_base_url(Some(url))
            .context("adding the fixture provider")?;
    }
    if inspect {
        let report = session.refresh_review(&layer)?;
        let history = if report.raster || !report.has_baseline {
            None
        } else {
            session.refresh_history(&layer)?
        };
        sink(serde_json::to_string(
            &serde_json::json!({"review":report,"history":history}),
        )?);
        return Ok(());
    }
    // Maps predating document IDs get a temporary one on each open. A
    // reviewed comparison cannot be carried across CLI runs until saved.
    if review.is_some()
        && session
            .document_info()
            .migrated_from_schema
            .is_some_and(|v| v < 5)
    {
        bail!(
            "Save this legacy map in Better Cartography, then preview the refresh again to bind your review to the saved document."
        );
    }
    if (keep_my_edits || take_theirs || !mapping.is_empty())
        && session.refresh_review(&layer)?.has_baseline
    {
        bail!(
            "This layer has a provider baseline. --keep-my-edits, --take-theirs and --map are only for legacy layers. Preview the comparison and use --review and --decisions for field conflicts."
        );
    }
    let decisions: Vec<carto_session::RefreshResolution> =
        serde_json::from_str(decisions.as_deref().unwrap_or("[]"))
            .context("reading --decisions")?;
    let review = review.map(|review_id| carto_session::RefreshApproval {
        review_id,
        decisions,
    });
    load_credentials(&mut session)?;
    let stages = Arc::new(StageLines {
        sink: sink.clone(),
        current: Mutex::new(None),
        job: Mutex::new(None),
    });
    if !json {
        session.set_job_observer(Some(stages.clone()));
    }
    let result =
        session.run_refresh_preview(&layer, JobRequest::default(), AcquisitionOptions::default());
    session.set_job_observer(None);
    stages.flush();
    let preview = match result {
        Err(SessionError::LayerNotFound(_)) => bail!("no layer {layer}"),
        other => match other.context("previewing the refresh")? {
            Started::New(preview) => preview,
            Started::Existing(record) => bail!("job {} already ran", record.id),
        },
    };
    if !json {
        for line in refresh_lines(&preview) {
            sink(line);
        }
    }
    if !apply {
        if json {
            sink(serde_json::to_string(
                &serde_json::json!({"preview": preview}),
            )?);
        }
        return Ok(());
    }
    if !preview.applicable && mapping.is_empty() {
        let reasons: Vec<&str> = preview.blockers.iter().map(|b| b.reason.as_str()).collect();
        bail!("the refresh cannot be applied: {}", reasons.join("; "));
    }
    let outcome = session
        .apply_refresh(carto_session::RefreshApplyRequest {
            review,
            refresh_id: preview.refresh_id.clone(),
            edits: if take_theirs {
                carto_session::EditPolicy::TakeTheirs
            } else {
                carto_session::EditPolicy::KeepMine
            },
            mapping: (!mapping.is_empty()).then_some(mapping),
        })
        .context("applying the refresh")?;
    let receipt = if json {
        serde_json::to_string(&serde_json::json!({"preview": preview, "outcome": outcome}))?
    } else {
        format!("refreshed {} table {}", outcome.layer_id, outcome.table)
    };
    crate::save_cli_session(&mut session, &package, events)?;
    sink(receipt);
    Ok(())
}

/// A refresh preview's lines; see [`CatalogAction::Refresh`].
fn refresh_lines(p: &carto_session::RefreshPreview) -> Vec<String> {
    let c = &p.counts;
    let mut out = vec![
        format!(
            "release {} -> {} ({})",
            p.from_release.id,
            p.to_release.id,
            if p.same_release { "same" } else { "new" }
        ),
        format!("added {}", c.added),
        format!("removed {}", c.removed),
        format!(
            "changed {} (attributes {}, geometry {})",
            c.changed, c.changed_attributes, c.changed_geometry
        ),
        format!("unchanged {}", c.unchanged),
        format!("ambiguous {}", c.ambiguous),
        format!(
            "unkeyed live {} candidate {}",
            c.unkeyed_live, c.unkeyed_candidate
        ),
    ];
    if p.provider_id == "overture" && !p.same_release {
        out.extend(
            p.removed
                .iter()
                .map(|id| format!("missing in new area or retired {id}")),
        );
    }
    for m in &p.schema.mapping {
        match (m.kind.as_str(), &m.to) {
            ("same", _) => {}
            ("renamed", Some(to)) => out.push(format!(
                "column {} renamed -> {to} ({})",
                m.from,
                if m.evidence.as_deref() == Some("chosen") {
                    "chosen"
                } else {
                    "proposed"
                }
            )),
            ("type_changed", _) => out.push(format!(
                "column {} type {} -> {}",
                m.from,
                m.data_type_from,
                m.data_type_to.as_deref().unwrap_or("?")
            )),
            _ => out.push(format!(
                "column {} dropped (removed under either edits policy; Undo restores it)",
                m.from
            )),
        }
    }
    for a in &p.schema.added {
        out.push(format!("column {} added {}", a.name, a.data_type));
    }
    out.push(format!("review {}", p.analysis.review_id));
    for d in &p.analysis.fields {
        out.push(format!(
            "field {} local {} upstream {} conflicts {}",
            d.column, d.local, d.upstream, d.conflicts
        ));
    }
    for c in &p.analysis.conflicts {
        out.push(format!(
            "conflict {} {} original {} local {} upstream {}",
            c.key, c.column, c.base, c.live, c.candidate
        ));
    }
    for key in &p.analysis.split_keys {
        out.push(format!("possible split {key}"));
    }
    for warning in &p.analysis.warnings {
        out.push(format!("review required {warning}"));
    }
    out.push(format!("edits {}: {}", p.edits.detection, p.edits.reason));
    for change in &p.changed {
        let mut what: Vec<&str> = change
            .attributes
            .iter()
            .map(|a| a.column.as_str())
            .collect();
        if change.geometry_changed {
            what.insert(0, "geometry");
        }
        out.push(format!("edited {} ({})", change.key, what.join(", ")));
    }
    for r in &p.references {
        out.push(format!(
            "reference {} in {}: {}",
            r.column, r.place, r.expression
        ));
    }
    out.push(format!(
        "label overrides kept {} lost {}",
        p.label_overrides.kept,
        p.label_overrides.lost.len()
    ));
    // Feature overrides (#883), for a layer that has any.
    let o = &p.overrides;
    if !(o.kept.is_empty()
        && o.orphaned.is_empty()
        && o.ambiguous.is_empty()
        && o.geometry_changed.is_empty())
    {
        out.push(format!("feature overrides kept {}", o.kept.len()));
        for e in &o.orphaned {
            out.push(format!("orphaned {} {}", e.scope, e.key));
        }
        for e in &o.ambiguous {
            out.push(format!("ambiguous {} {}", e.scope, e.key));
        }
        for e in &o.geometry_changed {
            out.push(format!(
                "geometry_changed {} {}: edited nodes held for re-edit",
                e.scope, e.key
            ));
        }
    }
    for b in &p.blockers {
        out.push(format!("blocker {}: {}", b.code, b.reason));
    }
    out
}

/// `map_extent 10.000000,50.000000,10.100000,50.080000 EPSG:4326 lon_lat,
/// read in EPSG:4326 at revision 2`; a place reads
/// `place “Jackson, WY” (manual) -110.800000,…`, a corridor
/// `route_corridor 500 m (3 vertices) …`, a polygon
/// `selected_polygon <layer>:<rowid> rev <r> …` (#778).
fn area_text(a: &carto_session::Area) -> String {
    let b = &a.bounds;
    let feature = |f: &carto_session::FeatureBinding| {
        let rev = f
            .layer_revision
            .map_or_else(String::new, |r| format!(" rev {r}"));
        format!("{}:{}{rev}", f.layer_id, f.feature_id)
    };
    let kind = match &a.kind {
        AreaKind::Place { name, provider, .. } => format!("place “{name}” ({provider})"),
        AreaKind::RouteCorridor {
            line,
            distance_m,
            feature: bound,
        } => format!(
            "route_corridor {distance_m} m ({} vertices{})",
            line.len(),
            bound
                .as_ref()
                .map_or_else(String::new, |f| format!(", from {}", feature(f)))
        ),
        AreaKind::SelectedPolygon { feature: f } => format!("selected_polygon {}", feature(f)),
        other => other.name().to_string(),
    };
    format!(
        "{} {:.6},{:.6},{:.6},{:.6} {} {}, read in {} at revision {}",
        kind,
        b.west,
        b.south,
        b.east,
        b.north,
        a.crs,
        a.axis_order,
        a.source_crs,
        a.frozen_at_revision
    )
}

fn completeness_text(c: &carto_session::Completeness) -> String {
    match c {
        carto_session::Completeness::Complete => "complete".into(),
        carto_session::Completeness::Partial { missing } => format!("partial: {missing}"),
        carto_session::Completeness::Unknown { reason } => format!("unknown: {reason}"),
    }
}

fn source_lines(r: &carto_session::LayerSourceReport) -> Vec<String> {
    let s = &r.snapshot;
    let delivered_area = s.delivered_area.map_or_else(
        || "unknown".to_string(),
        |b| {
            format!(
                "{:.6},{:.6},{:.6},{:.6} EPSG:4326 lon_lat",
                b.west, b.south, b.east, b.north
            )
        },
    );
    let mut out = vec![
        format!("layer {}  {}", r.layer_id, r.layer_name),
        format!(
            "provider {} ({})",
            r.provider_name.as_deref().unwrap_or(&s.provider_id),
            s.provider_id
        ),
        format!("dataset {}", s.dataset_id),
        format!("release {}", release_text(&s.release)),
        format!("plan {}", s.plan_id),
        format!("requested area {}", area_text(&s.requested_area)),
        format!("delivered area {delivered_area}"),
        format!(
            "requested detail {}",
            s.requested_detail.as_deref().unwrap_or("unknown")
        ),
        format!(
            "delivered detail {}",
            s.delivered_detail.as_deref().unwrap_or("unknown")
        ),
        format!(
            "delivered {} features",
            s.delivered_count
                .map_or_else(|| "an uncounted number of".into(), |n| n.to_string())
        ),
        format!("completeness {}", completeness_text(&s.completeness)),
        format!(
            "transformations {}",
            if s.transformations.is_empty() {
                "none".to_string()
            } else {
                s.transformations.join("; ")
            }
        ),
        format!("licence {}", licence_checked_text(&s.licence)),
        format!(
            "attribution {}",
            r.attribution_text.as_deref().unwrap_or("none given")
        ),
        format!("retrieved {}", s.retrieved_on),
    ];
    if let Some(review) = &r.release_review {
        out.push(format!("edition review  {}", review.message));
    }
    for a in &s.resolved_assets {
        out.push(format!(
            "asset {} {} sha256 {}",
            a.location,
            a.bytes
                .map_or_else(|| "unknown bytes".into(), |n| format!("{n} bytes")),
            a.sha256.as_deref().unwrap_or("unknown")
        ));
    }
    let rights = &r.rights;
    out.push(format!(
        "usage viewing {} · processing {} · caching {} · printing {} · embedding {} · redistribution {}",
        rights.viewing.as_str(), rights.processing.as_str(), rights.caching.as_str(),
        rights.printing.as_str(), rights.embedding.as_str(), rights.redistribution.as_str()
    ));
    if let Some(notice) = &rights.notice {
        out.push(format!("review {notice}"));
    }
    out
}

fn sources_lines(r: &carto_session::LayerSourcesReport) -> Vec<String> {
    let mut out: Vec<String> = r
        .sources
        .iter()
        .map(|e| {
            format!(
                "{}  {}  {}  release {}  retrieved {}  attribution {}",
                e.layer_id,
                e.layer_name,
                e.source.dataset_id,
                e.source.release_id,
                e.source.retrieved_on,
                e.source.attribution.as_deref().unwrap_or("none")
            )
        })
        .collect();
    out.extend(r.unreadable.iter().map(|u| {
        format!(
            "{}  {}  unreadable source: {}",
            u.layer_id, u.layer_name, u.reason
        )
    }));
    if r.sources.is_empty() && r.unreadable.is_empty() {
        out.push("no layers from the catalog".into());
    }
    out.extend(r.credits.iter().map(|c| format!("credit {c}")));
    if !r.unreadable.is_empty() {
        out.push(format!(
            "credits incomplete: {} source record(s) not readable by this build",
            r.unreadable.len()
        ));
    }
    out
}

/// `--profile <id>` as the plan request's credential (none: the connected
/// profile for the dataset's provider, filled in by `catalog_plan`).
fn credential_ref(profile: Option<String>) -> CredentialRef {
    profile.map_or(CredentialRef::None, |profile_id| CredentialRef::Profile {
        profile_id,
    })
}

/// The CLI's credential file for `session`, when it exists. A file other
/// users could read is refused with how to fix it, not used.
pub(crate) fn load_credentials(session: &mut Session) -> Result<()> {
    let path = FileCredentialStore::default_path();
    if !path.exists() {
        return Ok(());
    }
    let store = FileCredentialStore::open(path).context("loading the catalog connections")?;
    session.set_credential_store(Some(Arc::new(store)));
    Ok(())
}

/// The key for `connect`: one line of standard input with `--stdin`
/// (`read_line`), else the environment variable's value. Its line ending
/// is removed; anything else is checked by [`Secret::new`].
fn read_secret(
    stdin: bool,
    env: Option<std::ffi::OsString>,
    read_line: impl FnOnce() -> Result<String>,
) -> Result<Secret> {
    let text = if stdin {
        let mut line = read_line()?;
        while line.ends_with(['\n', '\r']) {
            line.pop();
        }
        line
    } else {
        match env {
            Some(value) => value
                .into_string()
                .map_err(|_| anyhow::anyhow!("{SECRET_ENV} is not UTF-8"))?,
            None => bail!(
                "give the key in {SECRET_ENV} or on standard input with --stdin; it is never \
                 an argument"
            ),
        }
    };
    Ok(Secret::new(text)?)
}

/// `carto catalog connect`, storing into the file at `path`.
fn connect(
    path: &Path,
    provider_profile: String,
    profile: Option<String>,
    secret: Secret,
) -> Result<Vec<String>> {
    let profile_id = profile.unwrap_or_else(|| provider_profile.clone());
    let store = FileCredentialStore::open(path.to_path_buf())?;
    store.set(
        ConnectionProfile {
            profile_id: profile_id.clone(),
            provider_profile: provider_profile.clone(),
        },
        secret,
    )?;
    Ok(vec![
        format!("connected {profile_id} ({provider_profile}) · key hidden"),
        format!("store {}", path.display()),
    ])
}

/// `carto catalog connections`, from the file at `path`: the session's
/// list, as `catalog.connection.list` returns it.
fn connections_lines(path: &Path, json: bool) -> Result<Vec<String>> {
    let mut session = Session::new("Connections");
    if path.exists() {
        let store = FileCredentialStore::open(path.to_path_buf())?;
        session.set_credential_store(Some(Arc::new(store)));
    }
    let listed = session.catalog_connections();
    if json {
        return Ok(vec![serde_json::to_string(&listed)?]);
    }
    let mut out: Vec<String> = listed
        .profiles
        .iter()
        .map(|p| format!("{}  {}", p.profile_id, p.provider_profile))
        .collect();
    if out.is_empty() {
        out.push("no connections".into());
    }
    out.push(format!("store {}", path.display()));
    Ok(out)
}

/// `carto catalog disconnect`, from the file at `path`.
fn disconnect(path: &Path, profile: &str) -> Result<Vec<String>> {
    let store = FileCredentialStore::open(path.to_path_buf())?;
    if !path.exists() || !store.remove(profile)? {
        bail!("no matching connection profile");
    }
    Ok(vec![format!("disconnected {profile}")])
}

/// [`add`] without change-event lines, collecting what it prints.
fn add_into(
    action: CatalogAction,
    open: impl Fn(&Path) -> Result<Session>,
    sink: Sink,
) -> Result<()> {
    add(action, open, false, sink)
}

/// A known estimate (`12`, `4096 bytes`) with its qualifier when it has
/// one (`4096 bytes (the whole pinned file, measured)`), or
/// `unknown: <reason>`.
fn estimate(value: Option<u64>, reason: Option<&str>, unit: &str) -> String {
    match (value, reason) {
        (Some(n), Some(reason)) => format!("{n}{unit} ({reason})"),
        (Some(n), None) => format!("{n}{unit}"),
        (None, reason) => format!("unknown: {}", reason.unwrap_or("not given")),
    }
}

/// `2026-12-16.0 (pinned, verified 2026-12-28)`: whether a live check has
/// confirmed the release; `none fixed (unpinned)` when the data has no
/// fixed release (never an invented date).
fn release_text(r: &Release) -> String {
    if !r.pinned {
        return format!("none fixed ({})", r.id);
    }
    let pinned = "pinned";
    match &r.verified_on {
        Some(day) => format!("{} ({pinned}, verified {day})", r.id),
        None => format!("{} ({pinned}, not verified live)", r.id),
    }
}

/// `known: ODbL-1.0 (not checked live)`: whether the terms were checked
/// against the provider's live text.
fn licence_checked_text(l: &Licence) -> String {
    let text = licence_text(l.status, l.name.as_deref());
    match &l.checked_on {
        Some(day) => format!("{text} (checked {day})"),
        None => format!("{text} (not checked live)"),
    }
}

fn licence_text(status: carto_session::LicenceStatus, name: Option<&str>) -> String {
    match name {
        Some(name) => format!("{}: {name}", status.as_str()),
        None => status.as_str().to_string(),
    }
}

pub(crate) fn parse_search_filters(raw: &str) -> Result<Box<carto_session::SearchFilters>, String> {
    serde_json::from_str(raw).map_err(|e| format!("invalid catalog filters: {e}"))
}

fn search_lines(page: &CatalogSearchPage) -> Vec<String> {
    let mut out: Vec<String> = page
        .hits
        .iter()
        .map(|h| {
            let features = match (h.estimates.features.value, &h.estimates.features.reason) {
                (Some(n), _) => n.to_string(),
                // Until scenes are chosen (#835) says why; "no area" and
                // the rest keep the short form.
                (None, Some(reason)) if reason == carto_session::UNTIL_SCENES_CHOSEN => {
                    format!("unknown: {reason}")
                }
                (None, _) => "unknown".into(),
            };
            let matched: Vec<String> = h
                .matched
                .iter()
                .map(|m| format!("{}:{}", m.field, m.term))
                .collect();
            format!(
                "{}  {}  {}  {}  licence {}  features {}  matched {}",
                h.dataset_id,
                h.title,
                h.provider_name,
                h.geometry.word(),
                licence_text(h.licence_status, h.licence_name.as_deref()),
                features,
                if matched.is_empty() {
                    "-".to_string()
                } else {
                    matched.join(",")
                }
            )
        })
        .collect();
    // A dataset this build cannot add says why under its line (#835).
    let mut out: Vec<String> = page
        .hits
        .iter()
        .zip(std::mem::take(&mut out))
        .flat_map(|(h, line)| {
            let edition = h
                .matched
                .iter()
                .find(|m| m.field == "retired_release")
                .map(|m| {
                    format!(
                        "  {} retired. Review replacement {} before Add.",
                        m.term, h.release_id
                    )
                });
            std::iter::once(line).chain(edition).chain(
                h.unavailable
                    .as_ref()
                    .map(|r| format!("  unavailable: {r}")),
            )
        })
        .collect();
    if page.hits.is_empty() {
        out.push("no matching datasets".into());
    }
    if let Some(cursor) = &page.next_cursor {
        out.push(format!(
            "{} of {} results · next --cursor {cursor}",
            page.offset + page.hits.len() as u32,
            page.total
        ));
    }
    out.push(format!("descriptors cached {}", page.cached_on));
    out
}

fn describe_lines(d: &DatasetDescriptor) -> Vec<String> {
    let mut out = vec![
        format!("{}  {}", d.id, d.title),
        format!("provider {}", d.provider_name),
        format!("summary {}", d.summary),
        format!("geometry {}", d.geometry.word()),
        format!("release {}", release_text(&d.release)),
        format!("detail {}", d.detail.as_deref().unwrap_or("unknown")),
        format!("licence {}", licence_checked_text(&d.licence)),
        format!(
            "attribution {}",
            d.licence.attribution.as_deref().unwrap_or("none given")
        ),
        format!("source {}", d.source_location),
        format!("destination {}", d.network.destination_host),
        format!("sends {}", d.network.sends),
    ];
    if let Some(e) = &d.elevation {
        out.push(format!(
            "elevation {:?} {} {}",
            e.surface, e.vertical_unit, e.vertical_reference
        ));
    }
    for c in &d.columns {
        out.push(format!("column {} {}", c.name, c.data_type));
    }
    if let Some(xyz) = &d.xyz {
        out.push(format!(
            "zoom {}–{} (default {}), {}-px {} tiles",
            xyz.min_zoom, xyz.max_zoom, xyz.default_zoom, xyz.tile_size, xyz.crs
        ));
        let levels: Vec<String> = xyz
            .levels
            .iter()
            .map(|l| format!("z{} {} m", l.zoom, l.metres_per_pixel))
            .collect();
        out.push(format!(
            "resolution per zoom (at the equator) {}",
            levels.join(", ")
        ));
    }
    if let Some(p) = &d.parts {
        out.push(format!(
            "parts {} pinned{}",
            p.count,
            p.bytes.map_or(String::new(), |b| format!(", {b} bytes"))
        ));
    }
    out.push(format!("estimates {}", d.estimate_basis));
    out
}

pub(crate) fn plan_lines(p: &AcquisitionPlan) -> Vec<String> {
    let e = &p.estimates;
    let credentials = match &p.credential {
        carto_session::CredentialRef::None => "none".to_string(),
        carto_session::CredentialRef::Required { provider_profile } => format!(
            "required: a {provider_profile} connection profile (carto catalog connect \
             {provider_profile})"
        ),
        carto_session::CredentialRef::Profile { profile_id } => {
            format!("profile {profile_id} · key hidden")
        }
    };
    let stages: Vec<&str> = p.stages.iter().map(|s| s.as_str()).collect();
    let mut out = vec![
        format!("source {} ({})", p.title, p.dataset_id),
        format!("release {}", release_text(&p.release)),
        format!("area {}", area_text(&p.area)),
    ];
    if let Some(review) = &p.water {
        out.push(format!(
            "water {} collections · {} confirmed stations · previous month {} through {} UTC",
            review.collections.len(),
            review.station_ids.len(),
            review.previous_month_start,
            review.previous_month_end
        ));
        if let Some(selection) = p.service_options.as_ref().and_then(|o| o.water.as_ref()) {
            out.push(selection.label());
        }
        if let Some(saved) = &review.previous_readings {
            out.push(saved.clone());
        }
    }
    if let Some(review) = &p.opentopography {
        out.push(format!(
            "eligibility {} · {} · checked {}",
            review.product, review.catalog_id, review.checked_on
        ));
        out.push(review.summary());
        out.push(format!(
            "formats {} · profile {} · 0 calls",
            review.output_formats.join(", "),
            if review.profile_present == Some(true) {
                "present, unverified"
            } else {
                "absent"
            }
        ));
    }
    if let Some(limit) = p.transfer.as_ref().and_then(|t| t.max_download_bytes) {
        out.push(format!("download limit {limit} bytes"));
    }
    // The requested area's size and rule (#778).
    if let Some(km2) = &e.area_km2 {
        out.push(match (km2.value, km2.reason.as_deref()) {
            (Some(v), _) => format!("area_km2 ≈ {v:.2}"),
            (None, reason) => format!("area_km2 unknown: {}", reason.unwrap_or("not given")),
        });
    }
    if p.area_rule == carto_session::AreaRule::Clip {
        out.push("area_rule clip (features cut to the area)".into());
    }
    if let Some(options) = p.overture_options() {
        out.push(format!(
            "fields {} (split row groups: {})",
            options.fields.join(","),
            options.split
        ));
    }
    // A STAC composite's scenes, filters and stretch (#347).
    if let Some(imagery) = p.service_options.as_ref().and_then(|o| o.imagery.as_ref()) {
        if imagery.scenes.is_empty() {
            out.push(format!(
                "scenes search {} {}, at most {}{}{}",
                imagery.priority.as_str(),
                "first",
                imagery.max_scenes.unwrap_or(1),
                imagery
                    .datetime
                    .as_deref()
                    .map(|d| format!(", datetime {d}"))
                    .unwrap_or_default(),
                imagery
                    .max_cloud
                    .map(|c| format!(", cloud at most {c}%"))
                    .unwrap_or_default()
            ));
        } else {
            out.push(format!("scenes {}", imagery.scenes.join(",")));
        }
        out.push(match imagery.stretch {
            carto_session::DisplayStretch::Percentile { low, high } => {
                format!("stretch percentile {low}–{high}")
            }
            carto_session::DisplayStretch::Fixed { min, max } => {
                format!("stretch fixed {min}–{max}")
            }
        });
        if let Some(detail) = &p.requested_detail {
            out.push(format!("detail {detail}"));
        }
    }
    // A WMS/WMTS plan's request (#348): CRS and axis order, the detail
    // asked for, the image size, the requests and the storage with why.
    if let Some(i) = &p.ogc_imagery {
        out.push(format!(
            "imagery {} {} layer {} style {} format {}{}",
            i.kind.title(),
            i.version,
            i.layer,
            if i.style.is_empty() {
                "(default)"
            } else {
                i.style.as_str()
            },
            i.format,
            if i.transparent {
                " transparent"
            } else {
                " opaque"
            }
        ));
        out.push(format!(
            "crs {} ({}, axis order {})",
            i.crs.identifier,
            i.crs.code,
            match i.crs.axis_order {
                carto_session::ImageryAxisOrder::EastNorth => "east, north",
                carto_session::ImageryAxisOrder::NorthEast => "north, east",
            }
        ));
        if let Some(set) = &i.tile_matrix_set {
            out.push(format!(
                "tile matrix set {set} matrix {}",
                i.tile_matrix.as_deref().unwrap_or("none")
            ));
        }
        for (name, value) in [("time", &i.time), ("elevation", &i.elevation)] {
            if let Some(v) = value {
                out.push(format!("{name} {v}"));
            }
        }
        if let Some(detail) = &p.requested_detail {
            out.push(format!("resolution {detail}"));
        }
        out.push(format!("image {}×{} pixels", i.width, i.height));
        out.push(format!(
            "storage {} ({})",
            match i.storage.mode {
                carto_session::OgcImageryStorageMode::Materialize => "service image copy",
                carto_session::OgcImageryStorageMode::Live => "live service link",
            },
            i.storage.basis
        ));
    }
    // NAIP is a pair of native survey tiles without a zoom or STAC selection.
    let aerial = carto_catalog::naip::IDS.contains(&p.dataset_id.as_str());
    if aerial && let Some(detail) = &p.requested_detail {
        out.push(format!("detail {detail}"));
    }
    // A tiled plan's zoom and what its pixels measure there.
    if let Some(zoom) = p.zoom {
        out.push(format!("zoom {zoom}"));
        if let Some(detail) = &p.requested_detail {
            out.push(format!("detail {detail}"));
        }
    }
    out.extend([
        format!(
            "destination {}{}",
            p.destination.destination_host,
            if p.destination.can_reveal_area {
                " (requests can reveal the area)"
            } else {
                ""
            }
        ),
        format!("sends {}", p.destination.sends),
        format!("credentials {credentials}"),
        format!(
            "features {}",
            estimate(e.features.value, e.features.reason.as_deref(), "")
        ),
        format!(
            "requests {}",
            estimate(e.requests.value, e.requests.reason.as_deref(), "")
        ),
        format!(
            "download {}",
            estimate(
                e.download_bytes.value,
                e.download_bytes.reason.as_deref(),
                " bytes"
            )
        ),
        format!(
            "project disk {}",
            estimate(e.disk_bytes.value, e.disk_bytes.reason.as_deref(), " bytes")
        ),
        format!("licence {}", licence_checked_text(&p.licence)),
        format!(
            "attribution {}",
            p.attribution.as_deref().unwrap_or("none given")
        ),
        format!("stages {}", stages.join(", ")),
    ]);
    // A tiled source's tile count (#353), after the other estimates.
    if let Some(tiles) = &e.tiles {
        let at = out
            .iter()
            .position(|l| l.starts_with("requests "))
            .map_or(out.len(), |i| i + 1);
        out.insert(
            at,
            format!(
                "tiles {}",
                estimate(tiles.value, tiles.reason.as_deref(), "")
            ),
        );
    }
    if aerial || p.dataset_id == carto_session::LANDSAT_DATASET {
        out.push("AWS Requester Pays · use --approve-aws-payer PROFILE for this Add only. AWS charges S3 requests and transfer at account rates, including any completed before cancellation. Limit 4,096 requests and 256 MiB payload.".into());
    }
    if let Some(budget) = p
        .transfer
        .as_ref()
        .and_then(|t| t.checkpoint_budget.as_ref())
    {
        out.push(format!(
            "transfer limits {} requests, {} body bytes, {} metadata bytes, {} bytes per response, {} temporary bytes, {} cents authorized",
            budget.requests, budget.body_bytes, budget.metadata_bytes, budget.buffer_bytes, budget.scratch_bytes, budget.approved_charge_cents
        ));
        if matches!(p.provider_id.as_str(), "ogc-features" | "wfs") {
            out.push(
                "mutable service pages require --restart from the first page after review".into(),
            );
        }
    }
    // No blockers is not an acquisition: `carto catalog add` runs the plan
    // (a provider without a runner in this build refuses it, naming the
    // issue that adds it).
    out.push(if p.acquirable {
        "acquirable yes: no blockers; nothing was sent (carto catalog add runs it)".into()
    } else {
        let reasons: Vec<String> = p.blockers.iter().map(|b| b.reason()).collect();
        format!("acquirable no: {}", reasons.join("; "))
    });
    out
}

#[cfg(test)]
mod tests {
    use clap::Parser;
    use serde_json::json;

    use super::*;
    use crate::{Cli, Command};

    #[test]
    fn seamless_recovery_points_to_the_supported_command() {
        let advice = transfer_failure_context("usgs.3dep-s1m", "plan123");
        assert!(advice.contains("transfer <PACKAGE> plan123"));
        assert!(advice.contains("3dep add <PACKAGE> --dataset usgs.3dep-s1m"));
        assert!(!advice.contains("--plan") && !advice.contains("project"));
        for flag in ["--resume", "--restart"] {
            assert!(advice.contains(flag));
            Cli::try_parse_from([
                "carto",
                "catalog",
                "3dep",
                "add",
                "map.carto",
                "--dataset",
                "usgs.3dep-s1m",
                flag,
                "job123",
            ])
            .unwrap();
        }
        assert!(transfer_failure_context("usgs.3dep-1m", "id").contains("project, zone"));
        assert!(transfer_failure_context("fixture.places", "id").contains("--plan"));
    }

    #[test]
    fn saved_plan_rejects_even_explicit_area_defaults() {
        for option in [
            ["--area-rule", "clip"],
            ["--area-rule", "intersect"],
            ["--distance", "500"],
        ] {
            let mut args = vec![
                "carto",
                "catalog",
                "add",
                "map.bcarto",
                "--plan",
                "plan.json",
            ];
            args.extend(option);
            assert!(Cli::try_parse_from(args).is_err());
        }
    }

    #[test]
    fn saved_plan_rejects_ignored_imagery_overrides_before_opening_a_document() {
        for mode in [None, Some("--resume"), Some("--restart")] {
            for option in [["--scenes", "other"], ["--storage", "live"]] {
                let mut args = vec!["add", "map.bcarto", "--plan", "plan.json"];
                if let Some(flag) = mode {
                    args.extend([flag, "job"]);
                }
                args.extend(option);
                let error = lines(action(&args), |_| unreachable!()).unwrap_err();
                assert!(
                    error.to_string().contains("reviewed imagery options"),
                    "{error}"
                );
            }
        }
    }

    fn action(args: &[&str]) -> CatalogAction {
        let mut command = vec!["carto", "catalog"];
        command.extend_from_slice(args);
        match Cli::try_parse_from(command).unwrap().command {
            Command::Catalog { action } => action,
            _ => panic!("expected carto catalog"),
        }
    }

    include!("../../../../testdata/catalog-directory/check_feed.rs");

    #[test]
    fn catalog_cli_directory_feeds_same_records_and_refusal() {
        check_feed(
            "catalog_cli_directory_feeds_same_records_and_refusal",
            |text| {
                lines(action(&["directory", text]), |_| panic!())
                    .map(|mut lines| lines.remove(0))
                    .map_err(|e| e.to_string())
            },
        );
    }

    #[test]
    fn catalog_cli_acs_refuses_mismatch_and_applies_the_same_offline_preview() {
        use carto_testkit::catalog::server::{FaultServer, Resource};
        let status: serde_json::Value = serde_json::from_str(&run_lines(&["acs"])[0]).unwrap();
        assert_eq!(status["plan"]["variable"]["margin"], "B01003_001M");
        assert!(
            lines(
                action(&["acs", "--boundary", "census.county-2025-20m"]),
                |_| unreachable!()
            )
            .is_err()
        );
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../testdata/downloads/census/cb_2024_us_county_20m.zip");
        if !path.exists() {
            eprintln!("run testdata/fetch.sh --census for ACS integration");
            return;
        }
        let server = FaultServer::start();
        server.set_resource(
            "/cb_2024_us_county_20m.zip",
            Resource::new(std::fs::read(path).unwrap(), r#""2024""#, "application/zip"),
        );

        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("ACS.bcarto");
        let mut s = Session::new("ACS");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(-88.6, 30., -84.7, 35.2))
            .unwrap();
        s.save_package(&package).unwrap();
        drop(s);
        let file = package.to_str().unwrap();
        run_lines(&[
            "add",
            file,
            "census.county-2024-20m",
            "--census-base-url",
            &server.base_url(),
        ]);
        drop(server);
        let id = crate::open_cli_session_in(&package, None)
            .unwrap()
            .list_layers()[0]
            .id
            .clone();
        let mut args = vec!["acs", "--package", file, "--layer", &id, "--example"];
        let preview: serde_json::Value = serde_json::from_str(&run_lines(&args)[0]).unwrap();
        assert_eq!(preview["counts"]["matched"], 9);
        assert_eq!(preview["counts"]["suppressed"], 1);
        args.extend(["--apply", preview["id"].as_str().unwrap()]);
        let done: serde_json::Value = serde_json::from_str(&run_lines(&args)[0]).unwrap();
        assert_eq!(done, preview);
        assert!(
            crate::open_cli_session_in(&package, None)
                .unwrap()
                .thematic_inspect(&id)
                .is_ok()
        );
    }

    #[test]
    fn outdoor_cli_and_refusal() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let expected = Session::new("CLI").catalog_outdoors();
        assert_eq!(
            lines(action(&["outdoors"]), |_| unreachable!()).unwrap(),
            [serde_json::to_string(&expected).unwrap()]
        );
        assert_eq!(expected.listings.len(), 3);
        assert!(expected.access.contains("Access unknown"));
        assert!(expected.listings.iter().all(|listing| {
            listing.status == carto_catalog::outdoors::OutdoorStatus::Unchecked
                && listing.dataset_id.is_none()
                && listing.checked_on.is_none()
        }));
        let trails = &expected.listings[0];
        assert_eq!(trails.publisher, "USFS");
        assert_eq!(trails.server, "MapServer");
        assert_eq!(trails.layer_id, 0);
        assert!(
            trails
                .fields
                .iter()
                .any(|f| f == "hiker_pedestrian_restricted")
        );
        assert!(trails.fields.iter().any(|f| f == "terra_motorized"));
        let bad = lines(
            action(&["outdoors", "--inspect", "https://secret.invalid"]),
            |_| panic!(),
        );
        let error = format!("{:#}", bad.unwrap_err());
        assert!(error.contains("Choose usfs, blm or pad_us") && !error.contains("secret"));
    }

    #[test]
    fn arcgis_cli_review_and_refusal() {
        let server = carto_testkit::catalog::server::FaultServer::start();
        let invoke = |u: &str| lines(action(&["service", "describe", u, "--json"]), |_| panic!());
        for kind in ["FeatureServer", "MapServer"] {
            let url = carto_testkit::catalog::fixtures::arcgis(&server, kind);
            let direct = Session::new("CLI").catalog_describe_service(&url).unwrap();
            let v: serde_json::Value = serde_json::from_str(&invoke(&url).unwrap()[0]).unwrap();
            assert_eq!(v, serde_json::to_value(direct).unwrap());
            let layer = &v["datasets"][0]["service"]["arcgis"];
            assert_eq!(layer["server"], kind);
            assert_eq!(layer["layer_id"], 0);
            assert_eq!(layer["object_id"], "OBJECTID");
        }
        let url = server.url("/trails/MapServer/0");
        let n = server.requests().len();
        assert!(
            !invoke(&format!("{url}?token=secret"))
                .unwrap_err()
                .chain()
                .any(|cause| cause.to_string().contains("secret"))
        );
        assert_eq!(server.requests().len(), n);
        // A MapServer must pass the same checks as a FeatureServer. Do
        // not send count or feature queries after either metadata refusal.
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../testdata/catalog-arcgis/replay.json"
        ))
        .unwrap();
        for (key, value, reason) in [
            ("capabilities", json!("Map"), "Image only"),
            ("requiresCredits", json!(true), "requires credits"),
        ] {
            let mut metadata = fixture["?f=json"].clone();
            metadata[key] = value;
            server.set_resource(
                "/trails/MapServer/0?f=json",
                carto_testkit::catalog::server::Resource::new(
                    serde_json::to_vec(&metadata).unwrap(),
                    "\"changed\"",
                    "application/json",
                ),
            );
            let before = server.requests().len();
            let error = invoke(&url).unwrap_err();
            assert!(format!("{error:#}").contains(reason), "{error:#}");
            assert_eq!(server.requests().len(), before + 1);
        }
        let _offline = carto_data::http::NetworkDenied::enter();
        let item = json!({"item_id":"a".repeat(32), "owner":"USFS", "modified":"1234",
                          "host":"data.example.gov", "token":"secret"});
        let err = lines(
            action(&["service", "arcgis", &item.to_string()]),
            |_| unreachable!(),
        )
        .unwrap_err();
        assert_eq!(format!("{err:#}"), "Invalid ArcGIS item request.");
    }

    #[test]
    fn catalog_cli_directory_offline_and_refusal() {
        let query = json!({"terms":"trails","portals":["arcgis"]});
        let invalid = json!({"terms":"https://secret.invalid/","portals":["arcgis"]});
        let expected = carto_session::catalog_directory::lookup(
            &serde_json::from_value(query.clone()).unwrap(),
            0,
            false,
        )
        .unwrap();
        let invoke =
            |v: serde_json::Value| lines(action(&["directory", &v.to_string()]), |_| panic!());
        let text = invoke(query).unwrap()[0].clone();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&text).unwrap(),
            serde_json::to_value(expected).unwrap()
        );
        assert!(!invoke(invalid).unwrap_err().to_string().contains("secret"));
    }

    #[test]
    fn catalog_cli_census_compares_and_adds_only_the_selected_edition() {
        use carto_testkit::catalog::server::{FaultServer, Resource};
        let args = [
            "census",
            "--level",
            "county",
            "--year",
            "2025",
            "--product",
            "20m",
        ];
        let answer: serde_json::Value = serde_json::from_str(&run_lines(&args)[0]).unwrap();
        assert_eq!(answer["selected_id"], "census.county-2025-20m");
        assert_eq!(answer["choices"].as_array().unwrap().len(), 4);
        let refusal =
            json!({"level":"county","vintage":2024,"geoid_text_width":5,"has_measure":true})
                .to_string();
        let mut bad = args.to_vec();
        bad.extend(["--table", &refusal]);
        assert!(
            lines(action(&bad), |_| unreachable!())
                .unwrap_err()
                .to_string()
                .contains("GEOID")
        );
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../testdata/downloads/census/cb_2025_us_county_20m.zip");
        if !path.exists() {
            eprintln!("run testdata/fetch.sh --census for the Add check");
            return;
        }
        let server = FaultServer::start();
        server.set_resource(
            "/cb_2025_us_county_20m.zip",
            Resource::new(std::fs::read(path).unwrap(), r#""2025""#, "application/zip"),
        );
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("Census.bcarto");
        let mut s = Session::new("Census");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(-86.70, 32.47, -86.65, 32.51))
            .unwrap();
        s.save_package(&package).unwrap();
        let out = run_lines(&[
            "add",
            package.to_str().unwrap(),
            answer["selected_id"].as_str().unwrap(),
            "--census-base-url",
            &server.base_url(),
        ]);
        assert!(out.iter().any(|line| line.starts_with("added ")));
        let s = crate::open_cli_session_in(&package, None).unwrap();
        let snapshot = s
            .layer_source(&s.list_layers()[0].id)
            .unwrap()
            .unwrap()
            .snapshot;
        assert_eq!(snapshot.dataset_id, answer["selected_id"].as_str().unwrap());
        assert_eq!(snapshot.delivered_count, Some(1));
        assert!(snapshot.delivered_detail.unwrap().contains("1:20,000,000"));
    }

    #[test]
    fn saved_plan_rejects_overture_overrides_before_opening_a_document() {
        for mode in [None, Some("--resume"), Some("--restart")] {
            let mut args = vec!["add", "map.bcarto", "--plan", "plan.json"];
            if let Some(flag) = mode {
                args.extend([flag, "job"]);
            }
            args.extend(["--overture-fields", "height", "--split-row-groups"]);
            let error = lines(action(&args), |_| unreachable!()).unwrap_err();
            assert!(
                error.to_string().contains("Select Overture fields"),
                "{error}"
            );
        }
    }

    #[test]
    fn overture_district_cli_matches_the_projected_plan_and_refuses_unknown_columns() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../../../testdata/overture-district.json"))
                .unwrap();
        let mut s = Session::new("Catalog");
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("district.bcarto");
        s.save_package(&package).unwrap();
        let direct = s
            .catalog_plan(serde_json::from_value(fixture["request"].clone()).unwrap())
            .unwrap();
        let plan = |fields| {
            action(&[
                "plan",
                package.to_str().unwrap(),
                "overture.buildings",
                "--area",
                "typed-bounds",
                "--bounds",
                "13.39,52.51,13.40,52.52",
                "--overture-fields",
                fields,
                "--split-row-groups",
                "--json",
            ])
        };
        let actual = lines(plan("height"), |p| crate::open_cli_session_in(p, None)).unwrap();
        assert_eq!(actual, [serde_json::to_string(&direct).unwrap()]);
        let bad = fixture["invalid_field"].as_str().unwrap();
        let err = lines(plan(bad), |p| crate::open_cli_session_in(p, None)).unwrap_err();
        assert!(!err.to_string().contains(bad));
    }

    #[test]
    fn catalog_cli_regional_review() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let s = Session::new("Pilot");
        for name in [
            "hydrographie",
            "Get hydrographie in Québec",
            "Höhenmodell",
            "awa",
            "LINZ layer 50327 version 448226",
            "shorelines",
            "maji",
            "cobertura",
        ] {
            assert_eq!(
                run_lines(&["region", name]),
                [serde_json::to_string(s.catalog_region(name).unwrap()).unwrap()]
            );
        }
        let private = "https://untrusted.invalid?sig=private";
        let mismatch = action(&["region", "LINZ layer 448226"]);
        assert!(lines(mismatch, |_| unreachable!()).is_err());
        let error = lines(action(&["region", private]), |_| unreachable!()).unwrap_err();
        assert!(!format!("{error:#}").contains("private"));
        for pilot in carto_catalog::regional::sources() {
            let error = describe_into(
                &mut Session::new("Regional"),
                Some(private),
                Some(&pilot.dataset_id),
                &ServiceLicenceArgs::default(),
            )
            .unwrap_err();
            assert!(error.to_string().contains("Omit --service"));
            assert!(!format!("{error:#}").contains("private"));
        }
    }

    #[test]
    fn catalog_cli_swiss_matterhorn_recipe_matches_engine_and_refuses_unavailable_spacing() {
        use carto_session::swiss::{ALPS, Choice};
        let request = Session::swiss_recipe(
            AreaKind::Place {
                name: "Matterhorn".into(),
                provider: "manual".into(),
                bounds: ALPS,
            },
            Choice::default(),
        );
        let plan = Session::new("Swiss Alps").catalog_plan(request).unwrap();
        assert!(plan.acquirable);
        assert_eq!(
            run_lines(&["swiss"]),
            [serde_json::to_string(&plan).unwrap()]
        );
        let two: AcquisitionPlan =
            serde_json::from_str(&run_lines(&["swiss", "--spacing", "2"])[0]).unwrap();
        assert_ne!(two.plan_id, plan.plan_id);
        let options = two.service_options.unwrap();
        assert!(options.imagery.is_none() && options.overture.is_none());
        assert_eq!(
            options.survey.unwrap().choice.spacing,
            carto_session::swiss::Spacing::Two
        );
        assert!(Cli::try_parse_from(["carto", "catalog", "swiss", "--spacing", "1"]).is_err());
        assert!(lines(action(&["swiss", "--year", "2018"]), |_| unreachable!()).is_err());
        let outside: serde_json::Value =
            serde_json::from_str(&run_lines(&["swiss", "--bounds", "1,1,2,2"])[0]).unwrap();
        assert_eq!(outside["acquirable"], false);
    }

    #[test]
    fn catalog_cli_swiss_refresh_keeps_saved_survey_and_requires_explicit_discovery() {
        let refresh = ["swiss", "--refresh", "layer", "--package", "alps.bcarto"];
        assert!(matches!(
            action(&refresh),
            CatalogAction::Swiss {
                find_surveys: false,
                ..
            }
        ));
        let mut discover = refresh.to_vec();
        discover.push("--find-surveys");
        assert!(matches!(
            action(&discover),
            CatalogAction::Swiss {
                find_surveys: true,
                ..
            }
        ));
        for option in [
            ["--spacing", "0.5"],
            ["--year", "2024"],
            ["--fallback", "2022"],
            ["--bounds", "1,1,2,2"],
        ] {
            let mut command = vec!["carto", "catalog"];
            command.extend(refresh);
            command.extend(option);
            assert!(Cli::try_parse_from(command).is_err());
        }
        assert!(Cli::try_parse_from(["carto", "catalog", "swiss", "--refresh", "layer"]).is_err());
    }

    #[test]
    fn water_cli_rejects_other_products_and_overrides_before_network_access() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let id = carto_catalog::water::READINGS;
        for option in [
            ["--scenes", "other"],
            ["--storage", "live"],
            ["--overture-fields", "id"],
        ] {
            let mut args = vec!["plan", "map.bcarto", id, "--water", "{}"];
            args.extend(option);
            let error = lines(action(&args), |_| unreachable!()).unwrap_err();
            assert!(
                error.to_string().contains("--water cannot be combined"),
                "{error}"
            );
        }
        for product in [
            carto_catalog::water::STATIONS,
            carto_catalog::water::WBD,
            "osm-local.water",
        ] {
            let error = lines(
                action(&["plan", "map.bcarto", product, "--water", "{}"]),
                |_| unreachable!(),
            )
            .unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("--water requires USGS continuous observations")
            );
        }
        let mut session = Session::new("Water");
        let error = describe_into(
            &mut session,
            Some("https://never.invalid/"),
            Some(id),
            &Default::default(),
        )
        .unwrap_err();
        assert!(error.to_string().contains("Omit --service"));
    }

    #[test]
    fn water_cli_plans_offline_and_adds_only_confirmed_measurements() {
        let server = carto_testkit::catalog::server::FaultServer::start();
        carto_testkit::catalog::fixtures::serve_water(&server);
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("water.bcarto");
        let plan_file = dir.path().join("review.json");
        let mut s = Session::new("Water");
        s.set_crs("EPSG:4326").unwrap();
        s.save_package(&package).unwrap();
        drop(s);
        let path = package.to_str().unwrap();
        let open = |p: &Path| -> Result<Session> {
            let mut s = crate::open_cli_session_in(p, None)?;
            s.set_catalog_water_base_url(Some(&server.base_url()))?;
            Ok(s)
        };
        let plan = |id: &str| -> AcquisitionPlan {
            let mut args = vec![
                "plan",
                path,
                id,
                "--area",
                "typed-bounds",
                "--bounds=-105.18,40.05,-105.17,40.06",
                "--json",
            ];
            if id == "usgs-water.continuous" {
                args.extend(["--water", r#"{"station_ids":["USGS-00000001","USGS-00000002"],"parameter_code":"00060","start":"2024-05-01","end":"2024-05-03"}"#]);
            }
            let answer = lines(action(&args), open).unwrap();
            std::fs::write(&plan_file, &answer[0]).unwrap();
            serde_json::from_str(&answer[0]).unwrap()
        };
        let run = || {
            add(
                action(&["add", path, "--plan", plan_file.to_str().unwrap()]),
                open,
                false,
                Arc::new(|_| {}),
            )
        };
        assert!(!plan("usgs-water.continuous").acquirable);
        assert!(run().is_err());
        let stations = plan("usgs-water.monitoring-locations");
        assert_eq!(
            stations.water.unwrap().collections[20],
            "coordinate-accuracy-codes"
        );
        assert!(server.requests().is_empty());
        run().unwrap();
        let readings = plan("usgs-water.continuous");
        assert!(readings.acquirable);
        assert!(
            plan_lines(&readings)
                .iter()
                .any(|line| line.contains("00060") && line.contains("2024-05-03"))
        );
        run().unwrap();
        let saved = open(&package).unwrap();
        let layers = saved.list_layers();
        assert_eq!(layers.len(), 2);
        assert!(layers.iter().any(|l| {
            saved
                .layer_source(&l.id)
                .unwrap()
                .unwrap()
                .snapshot
                .delivered_count
                == Some(3)
        }));
    }

    #[test]
    fn catalog_replay_cli_uses_the_frozen_rows_and_refuses_arbitrary_sizes() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let output = lines(
            action(&["replay", "--rows", "1000", "--repetitions", "1"]),
            |_| unreachable!(),
        )
        .unwrap();
        let run: serde_json::Value = serde_json::from_str(&output[0]).unwrap();
        assert_eq!(run["network"], "no_network_client");
        assert_eq!(run["model"], "none");
        assert_eq!(run["rows"], 1000);
        assert_eq!(run["warmups"], 1);
        let corpus = carto_catalog::replay::questions().unwrap();
        let samples = run["samples"].as_array().unwrap();
        assert_eq!(samples.len(), corpus.len());
        let index = carto_catalog::replay::index(1000).unwrap();
        for (sample, q) in samples.iter().zip(corpus) {
            let request = serde_json::from_value(json!({"text": q.text})).unwrap();
            let page = index.search(&request, None).unwrap();
            let expected: Vec<_> = page
                .hits
                .iter()
                .take(3)
                .map(|hit| json!({"id":hit.dataset_id,"listing":hit.listing}))
                .collect();
            assert_eq!(sample["id"], q.id);
            assert_eq!(sample["hits"], json!(expected));
            assert_eq!(sample["times_ms"].as_array().unwrap().len(), 1);
        }
        assert!(lines(action(&["replay", "--rows", "1001"]), |_| unreachable!()).is_err());
        for invalid in ["0", "21"] {
            assert!(
                lines(
                    action(&["replay", "--repetitions", invalid]),
                    |_| unreachable!()
                )
                .is_err()
            );
        }
    }

    #[test]
    fn firms_cli_matches_the_typed_inspection() {
        use carto_catalog::firms;
        let _offline = carto_data::http::NetworkDenied::enter();
        for (id, days) in [(firms::TODAY, 1), (firms::THREE_DAYS, 3)] {
            let output = lines(action(&["firms", id]), |_| unreachable!()).unwrap();
            let report: firms::FirmsReport = serde_json::from_str(&output[0]).unwrap();
            assert_eq!(report, firms::report(id, None, report.checked_at).unwrap());
            assert_eq!(report.days, days);
            assert_eq!(report.freshness, firms::Freshness::NotRetrieved);
            assert!(report.count.is_none());
            assert!(report.observation_start.is_none() && report.observation_end.is_none());
            assert!(report.retrieved_at.is_none() && report.expires_at.is_none());
            assert!(report.warning.contains("safe route"));
            assert!(report.request.contains("no automatic retries"));
        }
        assert!(lines(action(&["firms", "world"]), |_| unreachable!()).is_err());
    }

    #[test]
    fn firms_cli_refuses_provider_overrides_and_missing_layers_without_echoing_credentials() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let id = carto_catalog::firms::TODAY;
        let private =
            "https://firms.modaps.eosdis.nasa.gov/api/area/csv/never-echo/VIIRS_NOAA20_NRT/world/1";
        let error = describe_into(
            &mut Session::new("FIRMS"),
            Some(private),
            Some(id),
            &ServiceLicenceArgs::default(),
        )
        .unwrap_err();
        assert!(error.to_string().contains("Omit --service"));
        assert!(!format!("{error:#}").contains("never-echo"));
        let error = lines(
            action(&["firms", id, "--package", "unused", "--layer", private]),
            |_| Ok(Session::new("FIRMS")),
        )
        .unwrap_err();
        assert!(!format!("{error:#}").contains("never-echo"));
    }

    #[test]
    fn catalog_cli_health_matches_the_engine() {
        let id = "overture.buildings";
        assert_eq!(
            run_lines(&["health", id]),
            [
                serde_json::to_string(
                    &Session::new("Catalog").catalog_registry_status(id).unwrap()
                )
                .unwrap()
            ]
        );
        assert!(lines(action(&["health", "unknown.product"]), |_| unreachable!()).is_err());
    }

    #[test]
    fn map_service_cli_finds_a_named_layer_beyond_the_initial_page() {
        use carto_testkit::catalog::server::{FaultServer, Resource};
        let server = FaultServer::start();
        let path = "/routes?SERVICE=WMS&REQUEST=GetCapabilities&VERSION=1.3.0";
        let address = server.url(path);
        server.set_resource(
            path,
            Resource::new(
                include_bytes!("../../../../testdata/map-service-layers.xml").to_vec(),
                "\"v1\"",
                "application/xml",
            ),
        );

        let inspected: carto_session::ServiceInspection = serde_json::from_str(
            &run_lines(&["service", "inspect", &address, "--collection", "route-200"])[0],
        )
        .unwrap();
        assert_eq!(inspected.description.datasets[0].title, "Trails 200");
        let error = lines(
            action(&["service", "inspect", &address, "--collection", "route-999"]),
            |_| unreachable!(),
        )
        .unwrap_err();
        assert!(!error.to_string().contains("route-999"));
        assert_eq!(server.requests().len(), 2);
    }

    fn run_lines(args: &[&str]) -> Vec<String> {
        lines(action(args), |p| crate::open_cli_session_in(p, None)).unwrap()
    }

    #[test]
    fn catalog_cli_osm_add_requires_a_reviewed_plan_and_separate_local_consent() {
        for id in ["osm.liechtenstein-trails", "osm-local.trails"] {
            let err = lines(action(&["add", "map.bcarto", id]), |_| unreachable!()).unwrap_err();
            assert!(err.to_string().contains("approved PBF plan"));
        }
        for mode in [None, Some("--resume"), Some("--restart")] {
            let mut args = vec![
                "carto",
                "catalog",
                "add",
                "map.bcarto",
                "--plan",
                "plan.json",
                "--pbf",
                "local.osm.pbf",
            ];
            if let Some(flag) = mode {
                args.extend([flag, "job"]);
            }
            assert!(Cli::try_parse_from(&args).is_err());
            args.push("--confirm-odbl");
            Cli::try_parse_from(&args).unwrap();
            args.extend(["--service", "https://never.invalid/"]);
            assert!(Cli::try_parse_from(&args).is_err());
        }
    }

    #[test]
    fn catalog_cli_osm_matches_regional_review_and_requires_local_consent() {
        let _denied = carto_data::http::NetworkDenied::enter();
        let req = r#"{"region":"liechtenstein","budget_bytes":10}"#;
        let report: carto_catalog::osm::OsmReview =
            serde_json::from_str(&run_lines(&["osm", "--request", req])[0]).unwrap();
        assert!(report.blocker.is_some());
        assert_eq!(report.whole_file_bytes, Some(carto_catalog::osm::BYTES));
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../testdata/osm/border-v1.osm.pbf");
        let mut s = Session::new("Local");
        for id in ["osm.liechtenstein-trails", "osm-local.trails"] {
            let error = describe_into(
                &mut s,
                Some("https://never.invalid/"),
                Some(id),
                &Default::default(),
            )
            .unwrap_err();
            assert!(error.to_string().contains("Omit --service"));
        }
        assert!(mount_pbf(&mut s, "osm-local.trails", vec![path.clone()], false).is_err());
        mount_pbf(&mut s, "osm-local.trails", vec![path], true).unwrap();
        assert_eq!(
            s.catalog_describe("osm-local.trails")
                .unwrap()
                .pinned_assets
                .len(),
            1
        );
    }

    #[test]
    fn catalog_cli_import_cover_print_terms_are_opt_in_for_each_file() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("map.bcarto");
        Session::new("Grid").save_package(&package).unwrap();
        for (edition, confirm, origin, codes) in [
            (
                "annual-nlcd.conus-2023",
                true,
                [-105., 40.],
                [11, 31, 41, 41],
            ),
            (
                "annual-nlcd.conus-2023",
                false,
                [-105., 40.],
                [11, 31, 41, 95],
            ),
            (
                "worldcover.map-2020-v100",
                true,
                [8., 47.],
                [10, 20, 30, 40],
            ),
            (
                "worldcover.map-2021-v200",
                false,
                [8., 47.],
                [10, 20, 30, 50],
            ),
            (
                "worldcover.map-2021-v200",
                true,
                [8., 47.],
                [10, 20, 30, 60],
            ),
            ("corine.clc-2018", true, [8., 47.], [111, 112, 121, 122]),
        ] {
            let file = dir.path().join(format!("{edition}-{confirm}.tif"));
            carto_data::raster_crop::write_worldcover(&file, origin, [2, 2], codes.to_vec())
                .unwrap();
            let mut args = vec![
                "import-cover",
                package.to_str().unwrap(),
                edition,
                file.to_str().unwrap(),
            ];
            if confirm {
                args.push("--confirm-print-terms");
            }
            let added: serde_json::Value = serde_json::from_str(&run_lines(&args)[0]).unwrap();
            let session = Session::open_package(&package).unwrap();
            let report = session
                .layer_source(added["id"].as_str().unwrap())
                .unwrap()
                .unwrap();
            let legend = carto_catalog::land_cover::legend(edition).unwrap();
            assert_eq!(report.snapshot.dataset_id, edition);
            assert_eq!(report.snapshot.attribution.as_ref(), Some(&legend.credit));
            assert_eq!(
                report.snapshot.class_legend.unwrap().classes,
                legend.classes
            );
            assert_eq!(report.rights.embedding.as_str(), "unknown");
            assert_eq!(report.rights.redistribution.as_str(), "unknown");
            assert_eq!(
                report.rights.printing.as_str(),
                if confirm { "conditional" } else { "unknown" }
            );
        }
    }

    #[test]
    fn catalog_cli_legend_matches_session_offline() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let session = Session::new("Legend");
        for (id, kind, code, label) in [
            ("worldcover.map-2020-v100", "classes", 10, "Tree cover"),
            ("worldcover.map-2021-v200", "classes", 10, "Tree cover"),
            ("annual-nlcd.conus-2023", "classes", 11, "Open Water"),
            ("corine.clc-2018", "classes", 111, "Continuous urban fabric"),
            ("jrc.history-2021", "classes", 0, "Unobserved"),
            ("jrc.occurrence", "percent", 0, "0% · observed, never water"),
            ("jrc.observations", "count", 0, "Unobserved"),
        ] {
            let expected = session.catalog_land_cover(id, None).unwrap();
            let output = lines(action(&["legend", id, "--json"]), |_| unreachable!()).unwrap();
            assert_eq!(output, [serde_json::to_string(&expected).unwrap()]);
            let review: serde_json::Value = serde_json::from_str(&output[0]).unwrap();
            assert_eq!(review["legend"]["kind"], kind, "{id}");
            let first = &review["legend"]["classes"][0];
            assert_eq!(first[0], code, "{id}");
            assert_eq!(first[2], label, "{id}");
            assert!(review["comparable"].is_null());
        }
    }

    #[test]
    fn catalog_cli_legend_compares_methods_and_displays_the_reviewed_editions() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let session = Session::new("Forest");
        let id = "worldcover.map-2021-v200";
        for (other, comparable) in [("worldcover.map-2020-v100", false), (id, true)] {
            let expected = session.catalog_land_cover(id, Some(other)).unwrap();
            assert_eq!(expected.comparable, Some(comparable));
            let args = ["legend", id, "--compare-with", other];
            let mut json_args = args.to_vec();
            json_args.push("--json");
            assert_eq!(
                run_lines(&json_args),
                [serde_json::to_string(&expected).unwrap()]
            );
            let text = run_lines(&args);
            assert!(text.contains(&expected.legend.credit));
            assert!(text.contains(&"10  #006400  Tree cover".to_string()));
            assert!(text.contains(&expected.guidance));
            assert!(
                text.iter()
                    .any(|line| line.contains(id) && line.contains(other))
            );
            if !comparable {
                assert!(
                    text.iter()
                        .any(|line| line.contains("not directly comparable"))
                );
                assert!(expected.guidance.contains("documented crosswalk"));
            }
        }
    }

    #[test]
    fn catalog_cli_legend_refuses_and_redacts_unknown_editions() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let id = "worldcover.map-2021-v200";
        let unlisted = "https://private.invalid/file?token=hidden";
        let expected = Session::new("Legend")
            .catalog_land_cover("unknown", None)
            .unwrap_err();
        for args in [
            vec!["legend", unlisted],
            vec!["legend", id, "--compare-with", unlisted, "--json"],
        ] {
            let error = lines(action(&args), |_| unreachable!()).unwrap_err();
            assert_eq!(error.to_string(), expected.to_string());
            let detail = format!("{error:#}");
            assert!(!detail.contains("private.invalid") && !detail.contains("hidden"));
        }
    }

    #[test]
    fn catalog_gebco_cli_and_export() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("coast.bcarto");
        let mut s = Session::new("Solent");
        let plan=s.catalog_plan(serde_json::from_value(json!({"dataset_id":"gebco.2026-surface-tid","clip":true,"area":{"kind":"typed_bounds","bounds":carto_catalog::gebco::SOLENT.bounds()}})).unwrap()).unwrap();
        let layer = s
            .run_acquisition(plan, JobRequest::default(), AcquisitionOptions::default())
            .unwrap()
            .into_new()
            .unwrap()
            .layer
            .id;
        let expected = s.gebco_evidence(&layer).unwrap();
        assert!(expected.matched);
        s.save_package(&package).unwrap();
        drop(s);
        let p = package.to_str().unwrap();
        let evidence = run_lines(&["gebco-evidence", p, &layer]);
        assert_eq!(
            serde_json::from_str::<carto_catalog::gebco::GebcoEvidence>(&evidence[0]).unwrap(),
            expected
        );
        let path = dir.path().join("coast.tif");
        let args = ["export-gebco", p, &layer, path.to_str().unwrap()];
        run_lines(&args);
        assert!(path.is_file());
        assert!(lines(action(&args), |p| crate::open_cli_session_in(p, None)).is_err());
    }

    #[test]
    fn catalog_terrain_cli_matches_session() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("terrain.bcarto");
        let mut s = Session::new("Terrain");
        s.save_package(&package).unwrap();
        let p = package.to_str().unwrap();
        let mut args = vec![
            "terrain",
            p,
            "--bounds",
            "7.52,46.10,7.62,46.22",
            "--max-download-bytes",
            "33554432",
            "--zoom",
            "11",
            "--require-known-datum",
        ];
        for bare_earth in [false, true] {
            if bare_earth {
                args.push("--bare-earth");
            }
            let request = carto_session::TerrainOptionsRequest {
                area: AreaKind::TypedBounds {
                    bounds: parse_lonlat_bounds("7.52,46.10,7.62,46.22").unwrap(),
                },
                max_download_bytes: Some(33554432),
                zoom: Some(11),
                bare_earth,
                require_known_datum: true,
            };
            let expected = s.catalog_terrain_options(request).unwrap();
            assert_eq!(expected.recommended_dataset_id.is_none(), bare_earth);
            assert_eq!(
                run_lines(&args),
                [serde_json::to_string(&expected).unwrap()]
            );
        }
        let out = run_lines(&[
            "plan",
            p,
            "copernicus.glo-90",
            "--area",
            "typed-bounds",
            "--bounds",
            "7.52,46.10,7.62,46.22",
            "--max-download-bytes",
            "33554432",
            "--json",
        ]);
        let plan: AcquisitionPlan = serde_json::from_str(&out[0]).unwrap();
        assert_eq!(plan.transfer.unwrap().max_download_bytes, Some(33554432));
        assert!(
            lines(
                action(&["terrain", p, "--bounds", "130,65,-179,65.1"]),
                |p| crate::open_cli_session_in(p, None)
            )
            .is_err()
        );
    }

    #[test]
    fn cli_transfer_reuses_only_the_reviewed_attempt_on_reopen() {
        use carto_testkit::catalog::server::{Fault, FaultServer, Resource};
        let server = FaultServer::start();
        let resource = Resource::new(
            carto_testkit::catalog::fixtures::read("vector/places-v1.geojson"),
            "\"v1\"",
            "application/geo+json",
        );
        let route = carto_catalog::FIXTURE_ASSET_PATH;
        server.script(route, vec![Fault::Ok(resource.clone()), Fault::Reset]);
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("map.bcarto");
        let journal = dir.path().join("jobs");
        let mut s = Session::new("Transfer");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(10.0, 50.0, 10.1, 50.08))
            .unwrap();
        s.save_package(&package).unwrap();
        drop(s);
        let open = |p: &Path| crate::open_cli_session_in(p, Some(journal.clone()));
        let p = package.to_str().unwrap();
        let base = server.base_url();
        let mut setup = open(&package).unwrap();
        setup.set_catalog_fixture_base_url(Some(&base)).unwrap();
        let plan = setup
            .catalog_plan(
                serde_json::from_value(serde_json::json!({
                    "dataset_id": "fixture.places", "area": {"kind": "map_extent"}
                }))
                .unwrap(),
            )
            .unwrap();
        drop(setup);
        let path = dir.path().join("plan.json");
        std::fs::write(&path, serde_json::to_vec(&plan).unwrap()).unwrap();
        let mut args = vec![
            "add",
            p,
            "--fixture-base-url",
            &base,
            "--plan",
            path.to_str().unwrap(),
            "--json",
        ];
        assert!(lines(action(&args), open).is_err());
        let inspect = || {
            let json = lines(action(&["transfer", p, &plan.plan_id]), open).unwrap();
            serde_json::from_str::<carto_catalog::TransferStatus>(&json[0]).unwrap()
        };
        let paused = inspect();
        assert!(paused.can_resume);
        let prior = paused.attempt.unwrap();
        assert_eq!(prior.usage.checkpoint_bytes, 512);
        let count = server.requests().len();
        let error = lines(action(&args), open).unwrap_err();
        assert!(error.to_string().contains("--restart"));
        args.extend(["--restart", "other"]);
        assert!(lines(action(&args), open).is_err());
        assert_eq!(server.requests().len(), count);
        assert_eq!(inspect().attempt.unwrap().job_id, prior.job_id);

        // A reviewed restart spends a new budget, even when interrupted.
        server.script(route, vec![Fault::Ok(resource.clone()), Fault::Reset]);
        *args.last_mut().unwrap() = &prior.job_id;
        assert!(lines(action(&args), open).is_err());
        let restarted = inspect().attempt.unwrap();
        assert_ne!(restarted.job_id, prior.job_id);
        assert_eq!(restarted.usage.checkpoint_bytes, 512);
        assert_eq!(restarted.usage.reused_bytes, 0);
        server.set_resource(route, resource);
        let count = server.requests().len();
        args.pop();
        args.pop();
        args.extend(["--resume", &prior.job_id]);
        assert!(lines(action(&args), open).is_err());
        assert_eq!(server.requests().len(), count);
        *args.last_mut().unwrap() = &restarted.job_id;
        let added = lines(action(&args), open).unwrap();
        let out: serde_json::Value = serde_json::from_str(&added[0]).unwrap();
        let done = inspect();
        let usage = done.attempt.unwrap().usage;
        assert_eq!(usage.reused_bytes, 512);
        assert_eq!(usage.observed_body_bytes, 1230);
        assert_eq!(
            out["outcome"]["layer"]["id"],
            done.delivery.unwrap().layer_id
        );
        assert_eq!(open(&package).unwrap().list_layers().len(), 1);
    }

    #[test]
    fn catalog_cli_transfer_is_offline_and_requires_review_for_resume() {
        let _denied = carto_data::http::NetworkDenied::enter();
        for mode in ["--resume", "--restart"] {
            assert!(
                Cli::try_parse_from([
                    "carto",
                    "catalog",
                    "add",
                    "map.bcarto",
                    "--plan",
                    "plan.json",
                    mode,
                    "job",
                    "--service",
                    "https://example.test/catalog",
                    "--licence-name",
                    "Public domain",
                    "--licence-attribution",
                    "Provider",
                    "--licence-permits-storage"
                ])
                .is_ok()
            );
        }
        let id = "a".repeat(64);
        let lines = lines(action(&["transfer", "map.bcarto", &id]), |_| {
            Ok(Session::new("Map"))
        })
        .unwrap();
        let status: serde_json::Value = serde_json::from_str(&lines[0]).unwrap();
        assert_eq!(status["plan_id"], id);
        assert_eq!(status["can_resume"], false);
        assert!(
            Cli::try_parse_from([
                "carto",
                "catalog",
                "add",
                "map.bcarto",
                "fixture.places",
                "--resume",
                "job"
            ])
            .is_err()
        );
        assert!(
            Cli::try_parse_from([
                "carto",
                "catalog",
                "add",
                "map.bcarto",
                "fixture.places",
                "--restart",
                "job"
            ])
            .is_err()
        );
        assert!(
            Cli::try_parse_from([
                "carto",
                "catalog",
                "add",
                "map.bcarto",
                "--plan",
                "plan.json",
                "--resume",
                "job",
                "--restart",
                "job"
            ])
            .is_err()
        );
        assert!(matches!(
            action(&[
                "add",
                "map.bcarto",
                "--plan",
                "plan.json",
                "--resume",
                "job"
            ]),
            CatalogAction::Add {
                resume: Some(_),
                ..
            }
        ));
    }

    #[test]
    fn naip_cli_verifies_analytic_and_refuses_nir_on_rendered() {
        let _denied = carto_data::http::NetworkDenied::enter();
        let id = "naip.co-2023-30cm";
        let got = run_lines(&["aerial", id, "--nir"]);
        assert_eq!(
            got,
            [
                serde_json::to_string(&Session::new("NAIP").catalog_naip(id, false, true).unwrap())
                    .unwrap()
            ]
        );
        assert!(
            lines(
                action(&["aerial", id, "--rendered", "--nir"]),
                |_| unreachable!()
            )
            .is_err()
        );
    }

    #[test]
    fn naip_cli_plan_reports_the_exact_seam_and_one_time_payer() {
        use carto_catalog::naip;
        let _offline = carto_data::http::NetworkDenied::enter();
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("review.bcarto");
        let mut session = Session::new("Boulder");
        session.set_crs("EPSG:4326").unwrap();
        session
            .set_view_extent(Bbox::new(-105.29, 39.9965, -105.2895, 40.0035))
            .unwrap();
        session.save_package(&package).unwrap();
        let p = package.to_str().unwrap();
        let id = naip::IDS[0];
        let raw = run_lines(&["plan", p, id, "--profile", "aerial", "--json"]);
        let plan: AcquisitionPlan = serde_json::from_str(&raw[0]).unwrap();
        assert!(plan.acquirable, "{:?}", plan.blockers);
        let value = serde_json::to_value(&plan).unwrap();
        assert_eq!(value["connection_scope"]["provider_profile"], naip::PROFILE);
        assert_eq!(value["connection_scope"]["destination_host"], naip::HOST);
        assert_eq!(value["connection_scope"]["profile_id"], "aerial");
        assert_eq!(value["connection_scope"]["cost"], "aws_requester_pays");
        assert!(value.get("aws_payer").is_none());
        let output = plan_lines(&plan).join("\n");
        for tile in session.catalog_naip(id, false, true).unwrap().priority {
            assert!(output.contains(&tile.earth_id) && output.contains(&tile.date));
        }
        assert!(
            output.contains("30 cm native RGB + NIR") && output.contains("0 outside footprints")
        );
        assert!(output.contains("--approve-aws-payer PROFILE for this Add only"));
        let error = describe_into(
            &mut session,
            Some("https://never.invalid/?token=secret"),
            Some(id),
            &ServiceLicenceArgs::default(),
        )
        .unwrap_err();
        assert!(
            error.to_string().contains("Omit --service") && !error.to_string().contains("secret")
        );
        let denied = lines(
            action(&["aerial", "naip-plus?sig=secret"]),
            |_| unreachable!(),
        )
        .unwrap_err();
        assert!(!format!("{denied:#}").contains("secret"));
    }

    #[test]
    fn catalog_cli_paging_uses_the_same_filter_contract() {
        let _denied = carto_data::http::NetworkDenied::enter();
        let args = [
            "search",
            "1 m DEM",
            "--filters",
            r#"{"role":"elevation"}"#,
            "--limit",
            "1",
            "--json",
        ];
        let first: CatalogSearchPage = serde_json::from_str(&run_lines(&args)[0]).unwrap();
        assert_eq!(first.hits[0].dataset_id, "usgs.3dep-1m");
        let cursor = first.next_cursor.unwrap();
        let mut next = args.to_vec();
        next.extend(["--cursor", &cursor]);
        let page: CatalogSearchPage = serde_json::from_str(&run_lines(&next)[0]).unwrap();
        assert_eq!(page.offset, 1);
        assert_ne!(page.hits[0].dataset_id, first.hits[0].dataset_id);
        next[1] = "satellite";
        assert!(lines(action(&next), |_| unreachable!()).is_err());
    }

    #[test]
    fn catalog_cli_places_are_offline() {
        use carto_testkit::catalog::gazetteer;
        let dir = tempfile::tempdir().unwrap();
        gazetteer::isolated(dir.path(), || {
            let _offline = carto_data::http::NetworkDenied::enter();
            let files = serde_json::to_string(&gazetteer::extracts()).unwrap();
            let query = |text: &str| {
                serde_json::from_str::<carto_catalog::places::PlacePage>(
                    &run_lines(&["places", text])[0],
                )
                .unwrap()
            };
            let initial = query("").version;
            run_lines(&[
                "places-prepare",
                "--version",
                &initial,
                "--extracts",
                &files,
            ]);
            let page = query("Springfield");
            assert_eq!(page.total, 2);
            assert_eq!(query("Munchen").hits[0].title, "München");
            assert_eq!(
                query("慕尼黑").hits[0].matched.language.as_deref(),
                Some("zh")
            );
            assert_eq!(query("Monachium").hits[0].matched.status, "historical");
            run_lines(&[
                "places-label",
                "gnis:1001",
                "--version",
                &page.version,
                "--label",
                "Home",
            ]);
            assert_eq!(
                query("Springfield").hits[0].manual_label.as_deref(),
                Some("Home")
            );
            assert!(
                lines(
                    action(&[
                        "places-prepare",
                        "--version",
                        &page.version,
                        "--extracts",
                        &files
                    ]),
                    |_| unreachable!()
                )
                .is_err()
            );
            let refused = files.replace("gnis.txt", "refused.txt");
            assert!(
                lines(
                    action(&[
                        "places-prepare",
                        "--version",
                        &query("").version,
                        "--extracts",
                        &refused
                    ]),
                    |_| unreachable!()
                )
                .is_err()
            );
        });
    }

    #[test]
    fn catalog_cli_library_reads_project_references() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("library.bcarto");
        Session::new("Project").save_package(&package).unwrap();
        let path = package.to_str().unwrap();
        let query = || {
            serde_json::from_str::<carto_catalog::library::LibraryPage>(
                &run_lines(&["library", path])[0],
            )
            .unwrap()
        };
        let before = query();
        let edit = json!({"operation":"save","dataset_ids":["overture.places"]}).to_string();
        assert_eq!(
            run_lines(&[
                "library-edit",
                path,
                "--version",
                &before.version,
                "--edit",
                &edit
            ]),
            ["true"]
        );
        let after = query();
        assert_eq!(
            after.items[0].dataset_id.as_deref(),
            Some("overture.places")
        );
        assert_eq!(after.items[0].dependencies, 0);
        assert!(
            lines(action(&["library", path, "--scope", "other"]), |p| {
                crate::open_cli_session_in(p, None)
            })
            .is_err()
        );
    }

    #[test]
    fn catalog_cli_search_identifies_retired_and_replacement_editions() {
        let old = carto_catalog::RETIRED_OVERTURE_RELEASE;
        let text = format!("Show buildings from {old}.");
        let lines = run_lines(&["search", &text]);
        assert!(lines[1].contains(old) && lines[1].contains(carto_catalog::OVERTURE_RELEASE));
        let raw = run_lines(&["search", &text, "--json"]);
        let page: CatalogSearchPage = serde_json::from_str(&raw[0]).unwrap();
        assert_eq!(page.hits[0].listing, carto_catalog::ListingStatus::Review);
    }

    #[test]
    fn catalog_cli_search_ignores_overture_edition_digits() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let text = format!("Show penguins from {}.", carto_catalog::OVERTURE_RELEASE);
        let raw = run_lines(&["search", &text, "--json"]);
        let page: CatalogSearchPage = serde_json::from_str(&raw[0]).unwrap();
        assert_eq!(page.total, 0);
    }

    /// #835 (CAT-07): `carto catalog search sentinel --offline` prints the
    /// bundled Earth Search Sentinel-2 descriptor with its licence and the
    /// estimate unknown until scenes are chosen, and `--json` is exactly the
    /// page the app's `Engine.catalog_search` returns for the same request.
    #[test]
    fn catalog_cli_offline_search_prints_sentinel_2_as_the_app_gets_it() {
        let _denied = carto_data::http::NetworkDenied::enter();
        let CatalogAction::Search { offline, .. } = action(&["search", "sentinel", "--offline"])
        else {
            panic!("a search")
        };
        assert!(offline);
        // Lines are tested on this thread's denial, not the process's: the
        // binary test (tests/catalog_offline.rs) runs --offline itself.
        let out = run_lines(&["search", "sentinel"]);
        assert_eq!(
            out[0],
            "stac.sentinel-2-c1-l2a-a7f9cdcd  Sentinel-2 Collection 1 Level-2A  Earth Search by Element 84 \
             (earth-search.aws.element84.com)  raster  licence known: Copernicus Sentinel data \
             terms  features unknown: unknown until scenes are chosen  matched \
             title:sentinel,product:sentinel,keywords:sentinel"
        );
        assert_eq!(out.len(), 3, "{out:?}");
        assert!(out[1].starts_with("stac.sentinel-2-l2a-01fccd95  Sentinel-2 Level-2A"));
        assert!(out[2].starts_with("descriptors cached "));
        let json = run_lines(&["search", "sentinel", "--json"]);
        let app = Session::new("Catalog")
            .catalog_search(CatalogSearchRequest {
                filters: Default::default(),
                cursor: None,
                text: "sentinel".into(),
                area: None,
                limit: 20,
                offset: 0,
            })
            .unwrap();
        assert_eq!(json, [serde_json::to_string(&app).unwrap()]);
        // Both Sentinel editions precede Landsat. All three need a scene
        // selection before the provider can estimate the transfer.
        let out = run_lines(&["search", "satellite", "imagery"]);
        let at = out
            .iter()
            .position(|l| l.starts_with("stac.landsat-c2-l2-4f81f7d4  "))
            .unwrap();
        assert!(
            out[at].starts_with(
                "stac.landsat-c2-l2-4f81f7d4  Landsat Collection 2 Level-2  Earth Search by Element 84 \
                 (earth-search.aws.element84.com)  raster  licence known: Public domain  \
                 features unknown: unknown until scenes are chosen  matched "
            ),
            "{}",
            out[at]
        );
        assert!(
            out.get(at + 1)
                .is_none_or(|s| !s.starts_with("  unavailable:"))
        );
        assert!(out[0].starts_with("stac.sentinel-2-c1-l2a-a7f9cdcd  "));
        assert!(out[1].starts_with("stac.sentinel-2-l2a-01fccd95  "));
    }

    #[test]
    fn opentopography_cli_explains_quota_and_refuses_the_service_override() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("m.bcarto");
        Session::new("Catalog").save_package(&package).unwrap();
        let path = package.to_str().unwrap();
        let id = carto_session::opentopography::DATASET;
        let lines_out = run_lines(&[
            "plan",
            path,
            id,
            "--area",
            "typed-bounds",
            "--bounds=-105.27,40,-105.26,40.01",
        ]);
        let all = lines_out.join(" ");
        for text in [
            "250 km²",
            "Enterprise",
            "quota",
            "USGS direct",
            "0 calls",
            "acquirable no",
        ] {
            assert!(all.contains(text), "{all}");
        }
        let error = lines(
            action(&["plan", path, id, "--service", "https://example.invalid/wms"]),
            |p| crate::open_cli_session_in(p, None),
        )
        .unwrap_err();
        assert!(error.to_string().contains("offline"));
        let refusal =
            lines(action(&["connect", "opentopography"]), |_| unreachable!()).unwrap_err();
        assert!(refusal.to_string().contains("integration is disabled"));
    }

    #[test]
    fn catalog_cli_parses_and_prints_plan_fields() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("m.bcarto");
        Session::new("Catalog").save_package(&package).unwrap();
        let before = std::fs::read(package.join("project.json")).unwrap();
        let p = package.to_str().unwrap();

        // Search: the Overture Buildings line carries licence and estimate.
        let out = run_lines(&["search", "buildings"]);
        assert!(
            out[0].starts_with("overture.buildings  Buildings  Overture Maps Foundation  polygons  licence known: ODbL-1.0  features unknown  matched "),
            "{out:?}"
        );
        assert!(out[0].contains("title:buildings"));
        assert!(out.last().unwrap().starts_with("descriptors cached "));
        let with_area = run_lines(&[
            "search",
            "countries",
            "--package",
            p,
            "--area",
            "map-extent",
        ]);
        assert!(with_area[0].starts_with("natural-earth."), "{with_area:?}");
        assert!(
            Cli::try_parse_from(["carto", "catalog", "search", "x", "--area", "map-extent"])
                .is_err()
        );

        // Plan: every field, one per line, and the verdict last.
        let out = run_lines(&["plan", p, "overture.buildings"]);
        let keys = [
            "source ",
            "release ",
            "area ",
            "area_km2 ",
            "destination ",
            "sends ",
            "credentials ",
            "features ",
            "requests ",
            "download ",
            "project disk ",
            "licence ",
            "attribution ",
            "stages ",
            "transfer limits ",
            "acquirable ",
        ];
        assert_eq!(out.len(), keys.len(), "{out:?}");
        for (line, key) in out.iter().zip(keys) {
            assert!(line.starts_with(key), "{line:?} is not {key:?}");
        }
        assert!(
            out[2].contains("EPSG:4326 lon_lat, read in EPSG:3857 at revision 0"),
            "{}",
            out[2]
        );
        assert_eq!(out[6], "credentials none");
        assert!(out[7].starts_with("features unknown: Overture publishes no per-area counts"));
        assert!(out[10].starts_with("project disk unknown: "));
        assert!(
            out[1].starts_with("release 2026-12-16.0 (pinned, verified 2026-12-28)"),
            "{}",
            out[1]
        );
        assert_eq!(out[11], "licence known: ODbL-1.0 (checked 2026-12-28)");
        assert!(out[14].contains("4096 requests"));
        assert!(out[14].contains("0 cents authorized"));
        assert_eq!(
            out.last().unwrap(),
            "acquirable yes: no blockers; nothing was sent (carto catalog add runs it)"
        );
        // A place typed by hand (#56): the name and the manual provider on
        // the area line, the bounds as given.
        let place = run_lines(&[
            "plan",
            p,
            "overture.places",
            "--area",
            "place",
            "--place-name",
            "Jackson, WY",
            "--place-bounds",
            "-110.80,43.45,-110.72,43.51",
        ]);
        assert_eq!(
            place[2],
            "area place “Jackson, WY” (manual) -110.800000,43.450000,-110.720000,43.510000 \
             EPSG:4326 lon_lat, read in EPSG:3857 at revision 0"
        );
        for bad in [
            &["plan", p, "overture.places", "--area", "place"][..],
            &[
                "plan",
                p,
                "overture.places",
                "--place-name",
                "Jackson",
                "--place-bounds",
                "-110.80,43.45,-110.72,43.51",
            ],
            &[
                "plan",
                p,
                "overture.places",
                "--area",
                "place",
                "--place-name",
                " ",
                "--place-bounds",
                "-110.80,43.45,-110.72,43.51",
            ],
        ] {
            assert!(
                lines(action(bad), |p| crate::open_cli_session_in(p, None)).is_err(),
                "{bad:?}"
            );
        }
        // Natural Earth quotes the full download only for a cache miss.
        let ne = run_lines(&["plan", p, "natural-earth.ne_110m_admin_0_countries"]);
        assert_eq!(
            ne[9],
            "download 838726 bytes (the full pinned file on a cache miss. \
             A verified local copy needs no transfer)"
        );
        let land = run_lines(&["plan", p, "overture.land_cover"]);
        assert!(
            land.last()
                .unwrap()
                .starts_with("acquirable no: licence to check"),
            "{land:?}"
        );

        // --json is the engine's JSON, byte for byte the invoke result (CAT-07).
        let view = "-1000000,-1000000,1000000,1000000";
        let json_out = run_lines(&[
            "plan",
            p,
            "copernicus.glo-30",
            "--area",
            "current-view",
            "--view-extent",
            view,
            "--no-clip",
            "--name",
            "DEM",
            "--json",
        ]);
        let mut s = crate::open_cli_session_in(&package, None).unwrap();
        let outcome = s.invoke(carto_session::InvokeRequest::new(
            "catalog.acquisition.preview",
            json!({"dataset_id":"copernicus.glo-30","area":"current_view",
                   "view_extent":{"min_x":-1e6,"min_y":-1e6,"max_x":1e6,"max_y":1e6},
                   "clip":false,"layer_name":"DEM"}),
        ));
        let carto_session::Outcome::Success { result, .. } = outcome else {
            panic!("{}", outcome.to_json());
        };
        assert_eq!(json_out, [serde_json::to_string(&result).unwrap()]);
        assert!(
            lines(
                action(&["plan", p, "overture.places", "--area", "current-view"]),
                |p| { crate::open_cli_session_in(p, None) }
            )
            .is_err()
        );
        assert!(
            lines(action(&["plan", p, "nope.none"]), |p| {
                crate::open_cli_session_in(p, None)
            })
            .is_err()
        );

        // Describe.
        let out = run_lines(&["describe", "copernicus.glo-30"]);
        assert!(
            out.iter().any(|l| l == "elevation Dsm metres EGM2008"),
            "{out:?}"
        );
        let json_out = run_lines(&["describe", "copernicus.glo-30", "--json"]);
        let d: DatasetDescriptor = serde_json::from_str(&json_out[0]).unwrap();
        assert_eq!(d.id, "copernicus.glo-30");

        // Nothing was written to the package.
        assert_eq!(std::fs::read(package.join("project.json")).unwrap(), before);
    }

    #[test]
    fn catalog_cli_refresh_prints_the_preview_and_applies_once() {
        use carto_testkit::catalog::server::{FaultServer, Resource};
        let server = FaultServer::start();
        server.set_resource(
            carto_session::FIXTURE_ASSET_PATH,
            Resource::new(
                carto_testkit::catalog::fixtures::read("vector/places-v1.geojson"),
                "\"v1\"",
                "application/geo+json",
            ),
        );
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("m.bcarto");
        let mut s = Session::new("Catalog");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(10.0, 50.0, 10.1, 50.08))
            .unwrap();
        s.save_package(&package).unwrap();
        let p = package.to_str().unwrap();
        let base = server.base_url();
        let open = |p: &Path| crate::open_cli_session_in(p, None);
        let out = lines(
            action(&["add", p, "fixture.places", "--fixture-base-url", &base]),
            open,
        )
        .unwrap();
        let layer = out
            .last()
            .unwrap()
            .strip_prefix("added ")
            .unwrap()
            .to_string();
        // D's name edited by hand, saved.
        let mut s = open(&package).unwrap();
        s.set_column(
            &layer,
            "name",
            "CASE WHEN id = 'D' THEN 'Dunmore Edited' ELSE name END",
        )
        .unwrap();
        s.save_package(&package).unwrap();
        let saved = std::fs::read(package.join("project.json")).unwrap();
        // A field-level comparison cannot honor legacy row or mapping overrides.
        let before = server.requests().len();
        for args in [
            &["--keep-my-edits"][..],
            &["--take-theirs"],
            &["--map", "name=name"],
        ] {
            let mut argv = vec!["refresh", p, &layer, "--apply", "--fixture-base-url", &base];
            argv.extend_from_slice(args);
            let error = lines(action(&argv), open).unwrap_err();
            assert!(
                format!("{error:#}").contains("only for legacy layers"),
                "{error:#}"
            );
        }
        assert_eq!(server.requests().len(), before);
        assert_eq!(std::fs::read(package.join("project.json")).unwrap(), saved);
        // The preview: stages, counts, the edited feature; nothing saved.
        let out = lines(
            action(&["refresh", p, &layer, "--fixture-base-url", &base]),
            open,
        )
        .unwrap();
        assert!(out[0].starts_with("job "), "{out:?}");
        let review = out.iter().find_map(|s| s.strip_prefix("review ")).unwrap();
        assert_eq!(review.len(), 64);
        let edits = "edits three_way: Compare each field with the original provider value. Keep independent local and provider changes. Resolve conflicts individually.";
        assert_eq!(
            out[1..],
            [
                "stage resolve_release",
                "stage download 1230/1230 bytes",
                "stage verify",
                "stage clip_write",
                "stage compare",
                "release v1 -> v1 (same)",
                "added 0",
                "removed 0",
                "changed 1 (attributes 1, geometry 0)",
                "unchanged 3",
                "ambiguous 1",
                "unkeyed live 1 candidate 1",
                &format!("review {review}"),
                "field name local 1 upstream 0 conflicts 0",
                "review required Duplicate and missing IDs cannot be matched. Their incoming rows replace local rows without transferring edits.",
                edits,
                "edited D (name)",
                "label overrides kept 0 lost 0",
            ],
            "{out:?}"
        );
        assert_eq!(std::fs::read(package.join("project.json")).unwrap(), saved);
        // --json prints the engine's preview.
        let json_out = lines(
            action(&["refresh", p, &layer, "--json", "--fixture-base-url", &base]),
            open,
        )
        .unwrap();
        let v: serde_json::Value = serde_json::from_str(&json_out[0]).unwrap();
        assert_eq!(v["preview"]["counts"]["changed"], 1);
        assert!(v.get("outcome").is_none());
        assert_eq!(v["preview"]["analysis"]["review_id"], review);
        let refused = lines(
            action(&["refresh", p, &layer, "--apply", "--fixture-base-url", &base]),
            open,
        );
        assert!(refused.is_err());
        assert_eq!(std::fs::read(package.join("project.json")).unwrap(), saved);
        // --apply keeps the edit, saves once, one Undo step.
        let out = lines(
            action(&[
                "refresh",
                p,
                &layer,
                "--apply",
                "--review",
                review,
                "--fixture-base-url",
                &base,
            ]),
            open,
        )
        .unwrap();
        let last = out.last().unwrap();
        let reopened = open(&package).unwrap();
        let table = reopened.describe_layer(&layer).unwrap().table;
        assert_eq!(last, &format!("refreshed {layer} table {table}"));
        let names = reopened
            .database()
            .unwrap()
            .query_json(&format!("SELECT name FROM \"{table}\" WHERE id = 'D'"))
            .unwrap();
        assert_eq!(names, [r#"{"name":"Dunmore Edited"}"#]);
        let inspected = lines(action(&["refresh", p, &layer, "--inspect"]), open).unwrap();
        let receipt: serde_json::Value = serde_json::from_str(&inspected[0]).unwrap();
        assert_eq!(receipt["history"]["review_id"], review);
        let source = reopened.layer_source(&layer).unwrap().unwrap().snapshot;
        assert!(
            source
                .transformations
                .iter()
                .any(|t| t == "kept your values for 1 feature"),
            "{source:?}"
        );
        // The parser refuses both edit flags; a bad --map and an unknown
        // layer are refused before anything runs.
        assert!(
            Cli::try_parse_from([
                "carto",
                "catalog",
                "refresh",
                p,
                &layer,
                "--take-theirs",
                "--keep-my-edits",
            ])
            .is_err()
        );
        let error = lines(action(&["refresh", p, &layer, "--map", "class"]), open).unwrap_err();
        assert!(
            format!("{error:#}").contains("--map takes FROM=TO"),
            "{error:#}"
        );
        let error = lines(action(&["refresh", p, "nope"]), open).unwrap_err();
        assert!(format!("{error:#}").contains("no layer nope"), "{error:#}");
    }

    /// #883: a refresh of a layer with feature overrides lists what it
    /// keeps and holds back; the apply keeps the five matched overrides;
    /// `feature override conflicts` lists the two held back and `resolve`
    /// keeps, resets and refuses a relink onto a key with an override.
    /// The revised release (C removed, F found twice) is v1 changed in the
    /// test and served by the loopback fault server from an unpinned pack.
    #[test]
    fn catalog_cli_refresh_reports_feature_override_conflicts_and_resolves_them() {
        use carto_catalog::{Catalog, FixtureProvider, ResolvedAsset};
        use carto_testkit::catalog::server::{FaultServer, Resource};
        let server = FaultServer::start();
        let route = carto_session::FIXTURE_ASSET_PATH;
        let v1 = carto_testkit::catalog::fixtures::read("vector/places-v1.geojson");
        server.set_resource(
            route,
            Resource::new(v1.clone(), "\"v1\"", "application/geo+json"),
        );
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("o.bcarto");
        let mut s = Session::new("Overrides");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(10.0, 50.0, 10.15, 50.08))
            .unwrap();
        s.save_package(&package).unwrap();
        let p = package.to_str().unwrap();
        let base = server.base_url();
        let open = |p: &Path| crate::open_cli_session_in(p, None);
        let out = lines(
            action(&["add", p, "fixture.places", "--fixture-base-url", &base]),
            open,
        )
        .unwrap();
        let layer = out
            .last()
            .unwrap()
            .strip_prefix("added ")
            .unwrap()
            .to_string();
        // Seven overrides: layer-wide on A, B, C, D and F, frame 1's on A
        // and frame 2's on B.
        let mut s = open(&package).unwrap();
        let mut frames = Vec::new();
        for _ in 0..2 {
            let page = s
                .add_page(carto_session::PageSpec {
                    name: None,
                    size_pt: carto_session::PageSize::A4.size_pt(false),
                    margins_pt: None,
                    bleed_pt: None,
                    index: None,
                })
                .unwrap()
                .id
                .to_string();
            let spec = serde_json::from_value(json!({"at_pt": [20.0, 20.0],
                "size_pt": [400.0, 300.0], "center": [10.075, 50.04],
                "scale_denominator": 100000.0}))
            .unwrap();
            frames.push(s.add_frame(&page, spec).unwrap().node.id.to_string());
        }
        let red = carto_session::FeatureOverridePatch {
            fill: Some(carto_core::Color::rgb(0xcc, 0, 0)),
            ..Default::default()
        };
        for key in ["A", "B", "C", "D", "F"] {
            s.feature_override_set(&layer, key, None, red.clone())
                .unwrap();
        }
        s.feature_override_set(&layer, "A", Some(&frames[0]), red.clone())
            .unwrap();
        s.feature_override_set(&layer, "B", Some(&frames[1]), red.clone())
            .unwrap();
        s.save_package(&package).unwrap();
        // The revised release, from a pack that pins no digest.
        let mut doc: serde_json::Value = serde_json::from_slice(&v1).unwrap();
        let features = doc["features"].as_array_mut().unwrap();
        features.retain(|f| f["id"] != "C");
        features.push(json!({"type":"Feature","id":"F",
            "geometry":{"type":"Point","coordinates":[10.13,50.035]},
            "properties":{"class":"hamlet","name":"Fenwick Mill","population":40}}));
        server.set_resource(
            route,
            Resource::new(
                serde_json::to_vec(&doc).unwrap(),
                "\"v2\"",
                "application/geo+json",
            ),
        );
        let unpinned = |p: &Path| {
            let mut s = crate::open_cli_session_in(p, None)?;
            let provider = FixtureProvider::new(
                &base,
                vec![ResolvedAsset {
                    location: server.url(route),
                    bytes: None,
                    sha256: None,
                    etag: None,
                    last_modified: None,
                    bbox: None,
                    pinned: None,
                    published_checksum: None,
                    item: None,
                }],
                None,
            );
            s.set_acquisition_catalog(Arc::new(
                Catalog::from_providers(vec![Box::new(provider)], "2026-10-19").unwrap(),
            ));
            Ok(s)
        };
        // The preview: 5 kept, C orphaned, F ambiguous; nothing saved.
        let saved = std::fs::read(package.join("project.json")).unwrap();
        let out = lines(action(&["refresh", p, &layer]), unpinned).unwrap();
        let tail: Vec<&str> = out
            .iter()
            .skip_while(|l| !l.starts_with("label overrides"))
            .map(String::as_str)
            .collect();
        assert_eq!(
            tail,
            [
                "label overrides kept 0 lost 0",
                "feature overrides kept 5",
                "orphaned layer C",
                "ambiguous layer F",
            ],
            "{out:?}"
        );
        assert_eq!(std::fs::read(package.join("project.json")).unwrap(), saved);
        // --apply keeps the five matched ones active.
        let review = out.iter().find_map(|s| s.strip_prefix("review ")).unwrap();
        let out = lines(
            action(&["refresh", p, &layer, "--apply", "--review", review]),
            unpinned,
        )
        .unwrap();
        assert!(out.last().unwrap().starts_with("refreshed "), "{out:?}");
        let reopened = open(&package).unwrap();
        let active = reopened.feature_override_list(&layer).unwrap().overrides;
        assert_eq!(active.len(), 5, "{active:?}");
        // conflicts, then resolve.
        let feature = |args: &[&str]| {
            let mut command = vec!["carto", "feature", "override"];
            command.extend_from_slice(args);
            let Command::Feature { action } = Cli::try_parse_from(command).unwrap().command else {
                panic!("expected carto feature")
            };
            let crate::feature::FeatureAction::Override { action } = action else {
                panic!("expected carto feature override")
            };
            crate::feature::conflict_command_lines(action, false)
        };
        assert_eq!(
            feature(&["conflicts", p, &layer]).unwrap(),
            [
                "layer C orphaned from v1 fill=#cc0000",
                "layer F ambiguous from v1 fill=#cc0000",
            ]
        );
        assert_eq!(
            feature(&["resolve", p, &layer, "--key", "C", "keep"]).unwrap(),
            ["kept C in layer (inactive)"]
        );
        assert_eq!(
            feature(&["resolve", p, &layer, "--key", "F", "reset"]).unwrap(),
            ["reset F in layer"]
        );
        let refused = feature(&["resolve", p, &layer, "--key", "C", "relink", "--to", "D"]);
        assert!(
            format!("{:#}", refused.unwrap_err()).contains("already has an override"),
            "a relink onto a key with an override is refused"
        );
        assert!(feature(&["resolve", p, &layer, "--key", "C", "relink"]).is_err());
        assert_eq!(
            feature(&["conflicts", p, &layer]).unwrap(),
            ["layer C orphaned from v1 fill=#cc0000 kept"]
        );
    }

    #[test]
    fn catalog_cli_add_withholds_delivery_if_package_save_fails() {
        use carto_testkit::catalog::server::{FaultServer, Resource};
        let server = FaultServer::start();
        server.set_resource(
            carto_session::FIXTURE_ASSET_PATH,
            Resource::new(
                carto_testkit::catalog::fixtures::read("vector/places-v1.geojson"),
                "\"v1\"",
                "application/geo+json",
            ),
        );
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original.bcarto");
        let mut session = Session::new("Original");
        session.set_crs("EPSG:4326").unwrap();
        session
            .set_view_extent(Bbox::new(10.0, 50.0, 10.1, 50.08))
            .unwrap();
        session.save_package(&original).unwrap();
        let before = std::fs::read(original.join("project.json")).unwrap();

        // Open a real session but make the destination's parent a regular file.
        // This fails at save even when the test user can override permissions.
        let parent = dir.path().join("unavailable");
        std::fs::write(&parent, b"keep").unwrap();
        let destination = parent.join("map.bcarto");
        let base = server.base_url();
        for json in [false, true] {
            let mut args = vec![
                "add",
                destination.to_str().unwrap(),
                "fixture.places",
                "--fixture-base-url",
                &base,
            ];
            if json {
                args.push("--json");
            }
            let lines = Arc::new(Mutex::new(Vec::new()));
            let output = lines.clone();
            let error = add(
                action(&args),
                |_| crate::open_cli_session_in(&original, None),
                false,
                Arc::new(move |line| output.lock().unwrap().push(line)),
            )
            .unwrap_err();
            assert!(error.to_string().contains("saving package"), "{error:#}");
            let lines = lines.lock().unwrap();
            if json {
                assert!(lines.is_empty(), "{lines:?}");
            } else {
                assert!(lines.iter().any(|l| l == "stage add_layer"), "{lines:?}");
                assert!(!lines.iter().any(|l| l.starts_with("added ")), "{lines:?}");
            }
            assert_eq!(std::fs::read(&parent).unwrap(), b"keep");
            assert_eq!(
                std::fs::read(original.join("project.json")).unwrap(),
                before
            );
        }
    }

    #[test]
    fn catalog_cli_add_preserves_a_concurrently_saved_package() {
        use carto_testkit::catalog::server::{FaultServer, Resource};
        let server = FaultServer::start();
        server.set_resource(
            carto_session::FIXTURE_ASSET_PATH,
            Resource::new(
                carto_testkit::catalog::fixtures::read("vector/places-v1.geojson"),
                "\"v1\"",
                "application/geo+json",
            ),
        );
        let base = server.base_url();
        let dir = tempfile::tempdir().unwrap();
        for json in [false, true] {
            let package = dir.path().join(format!("map-{json}.bcarto"));
            let project = package.join("project.json");
            let mut session = Session::new("Original");
            session.set_crs("EPSG:4326").unwrap();
            session
                .set_view_extent(Bbox::new(10.0, 50.0, 10.1, 50.08))
                .unwrap();
            session.save_package(&package).unwrap();

            // A second command publishes between Add's open and its save.
            let first = crate::open_cli_session_in(&package, None).unwrap();
            let mut other = crate::open_cli_session_in(&package, None).unwrap();
            other.set_crs("EPSG:3857").unwrap();
            crate::save_cli_session(&mut other, &package, false).unwrap();
            let changed = std::fs::read(&project).unwrap();
            let stale = std::cell::RefCell::new(Some(first));
            let mut args = vec![
                "add",
                package.to_str().unwrap(),
                "fixture.places",
                "--fixture-base-url",
                &base,
            ];
            if json {
                args.push("--json");
            }
            let lines = Arc::new(Mutex::new(Vec::new()));
            let output = lines.clone();
            let error = add(
                action(&args),
                |_| Ok(stale.borrow_mut().take().unwrap()),
                false,
                Arc::new(move |line| output.lock().unwrap().push(line)),
            )
            .unwrap_err();
            assert!(
                format!("{error:#}").contains("changed on disk"),
                "{error:#}"
            );
            let lines = lines.lock().unwrap();
            if json {
                assert!(lines.is_empty(), "{lines:?}");
            } else {
                assert!(lines.iter().any(|l| l == "stage add_layer"), "{lines:?}");
                assert!(!lines.iter().any(|l| l.starts_with("added ")), "{lines:?}");
            }
            assert_eq!(std::fs::read(&project).unwrap(), changed);
            let reopened = Session::open_package(&package).unwrap();
            assert!(reopened.project().layers.is_empty());
        }
    }

    #[test]
    fn catalog_cli_add_runs_a_fixture_and_saves_once() {
        use carto_testkit::catalog::server::{FaultServer, Resource};
        let server = FaultServer::start();
        server.set_resource(
            carto_session::FIXTURE_ASSET_PATH,
            Resource::new(
                carto_testkit::catalog::fixtures::read("vector/places-v1.geojson"),
                "\"v1\"",
                "application/geo+json",
            ),
        );
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("m.bcarto");
        let mut s = Session::new("Catalog");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(10.0, 50.0, 10.1, 50.08))
            .unwrap();
        s.save_package(&package).unwrap();
        let before = std::fs::read(package.join("project.json")).unwrap();
        let p = package.to_str().unwrap();
        let base = server.base_url();
        let open = |p: &Path| crate::open_cli_session_in(p, None);

        // Overture on a closed loopback port: a transport failure, exit 1,
        // nothing saved (the real S3 is never contacted by a test).
        let error = lines(
            action(&[
                "add",
                p,
                "overture.places",
                "--overture-base-url",
                "http://127.0.0.1:1",
            ]),
            open,
        )
        .unwrap_err();
        assert!(
            format!("{error:#}").contains("download failed"),
            "{error:#}"
        );
        // A blocked plan: its blockers, no job.
        let error = lines(action(&["add", p, "overture.land_cover"]), open).unwrap_err();
        assert!(
            format!("{error:#}").starts_with("the plan cannot be acquired: licence to check"),
            "{error:#}"
        );
        assert_eq!(std::fs::read(package.join("project.json")).unwrap(), before);
        assert!(open(&package).unwrap().list_layers().is_empty());
        assert!(server.requests().is_empty());

        // The fixture: plan lines, the job, its stages, the layer; saved.
        let out = lines(
            action(&["add", p, "fixture.places", "--fixture-base-url", &base]),
            open,
        )
        .unwrap();
        assert!(
            out[14].starts_with("transfer limits ") && out[14].contains("512 bytes per response")
        );
        let tail: Vec<&str> = out.iter().map(String::as_str).skip(16).collect();
        assert!(
            out[0].starts_with("source Fixture Places (fixture.places)"),
            "{out:?}"
        );
        assert!(tail[0].starts_with("job "), "{out:?}");
        assert_eq!(
            tail[1..6],
            [
                "stage resolve_release",
                "stage download 1230/1230 bytes",
                "stage verify",
                "stage clip_write",
                "stage add_layer",
            ],
            "{out:?}"
        );
        assert!(tail[6].starts_with("added "), "{out:?}");
        assert_eq!(tail.len(), 7, "{out:?}");
        let reopened = crate::open_cli_session_in(&package, None).unwrap();
        assert_eq!(reopened.list_layers()[0].name, "Fixture Places");
        assert_eq!(
            reopened.list_layers()[0].id,
            tail[6].strip_prefix("added ").unwrap()
        );
        let saved = std::fs::read(package.join("project.json")).unwrap();

        // --plan runs the given plan JSON byte for byte: `carto catalog plan
        // --json`'s; one planned before the add above is stale.
        let plan_file = dir.path().join("plan.json");
        let planned = lines(action(&["plan", p, "overture.land_cover", "--json"]), open).unwrap();
        std::fs::write(&plan_file, &planned[0]).unwrap();
        let error = lines(
            action(&["add", p, "--plan", plan_file.to_str().unwrap()]),
            open,
        )
        .unwrap_err();
        assert!(
            format!("{error:#}").contains("licence to check"),
            "{error:#}"
        );
        let places = lines(action(&["plan", p, "overture.places", "--json"]), open).unwrap();
        let mut stale: serde_json::Value = serde_json::from_str(&places[0]).unwrap();
        stale["area"]["frozen_at_revision"] = json!(0);
        stale["plan_id"] = json!(carto_session::plan_id(
            stale["dataset_id"].as_str().unwrap(),
            stale["release"]["id"].as_str().unwrap(),
            &serde_json::from_value(stale["area"].clone()).unwrap(),
            true,
            stale["layer_name"].as_str().unwrap(),
        ));
        std::fs::write(&plan_file, stale.to_string()).unwrap();
        let error = lines(
            action(&["add", p, "--plan", plan_file.to_str().unwrap()]),
            open,
        )
        .unwrap_err();
        assert!(
            format!("{error:#}").contains("stale plan: document changed: plan frozen at 0"),
            "{error:#}"
        );
        assert_eq!(std::fs::read(package.join("project.json")).unwrap(), saved);

        // --json: the job record and the outcome.
        let json_out = lines(
            action(&[
                "add",
                p,
                "fixture.places",
                "--name",
                "Second",
                "--no-clip",
                "--json",
                "--fixture-base-url",
                &base,
            ]),
            open,
        )
        .unwrap();
        assert_eq!(json_out.len(), 1, "{json_out:?}");
        let v: serde_json::Value = serde_json::from_str(&json_out[0]).unwrap();
        assert_eq!(v["job"]["state"], "completed");
        assert_eq!(v["job"]["label"], "Adding Second");
        assert_eq!(v["outcome"]["snapshot"]["delivered_count"], 8);
        assert_eq!(v["outcome"]["duplicate_ids"], json!(["E"]));
        assert_eq!(v["outcome"]["layer"]["name"], "Second");
    }

    #[test]
    fn catalog_cli_hydrosheds_saves_verified_geometry_and_credit_only() {
        use carto_testkit::catalog::server::{FaultServer, Resource};
        let bounds = parse_lonlat_bounds("-110.9,43.6,-110.7,43.8").unwrap();
        for (product, corrupt) in [("rivers-na", false), ("lakes", false), ("rivers-na", true)] {
            let dir = tempfile::tempdir().unwrap();
            let package = dir.path().join("water.bcarto");
            Session::new("Water").save_package(&package).unwrap();
            let project = package.join("project.json");
            let before = std::fs::read(&project).unwrap();
            let mut session = crate::open_cli_session_in(&package, None).unwrap();
            let server = FaultServer::start();
            let mut zip = session.hydro_fixture_for_test(product, &server.base_url());
            if corrupt {
                zip[80] ^= 1;
            }
            let route = format!("/{product}.zip");
            server.set_resource(&route, Resource::new(zip, "\"v1\"", "application/zip"));
            let dataset = format!("hydrosheds.{product}");
            let location = session.catalog_describe(&dataset).unwrap().source_location;
            let request = serde_json::from_value(json!({
                "dataset_id": dataset, "area": {"kind": "typed_bounds", "bounds": bounds},
                "clip": true, "area_rule": "clip"
            }))
            .unwrap();
            let plan = session.catalog_plan(request).unwrap();
            assert!(plan.acquirable && server.requests().is_empty());
            let credit = plan.licence.attribution.clone().unwrap();
            let output = Arc::new(Mutex::new(Vec::new()));
            let into = output.clone();
            let sink: Sink = Arc::new(move |line| into.lock().unwrap().push(line));
            let result = add_session(
                session,
                &package,
                plan,
                true,
                false,
                sink,
                AddReview::Fresh { aws_payer: None },
            );
            let requests = server.requests_for(&route);
            assert!(requests.iter().any(|r| r.method == "GET"));
            drop(server);
            let saved = crate::open_cli_session_in(&package, None).unwrap();
            let output = output.lock().unwrap();
            if corrupt {
                let error = format!("{:#}", result.unwrap_err());
                assert!(error.contains("checksum"), "{error}");
                assert!(output.is_empty());
                assert_eq!(std::fs::read(&project).unwrap(), before);
                assert!(saved.list_layers().is_empty());
                continue;
            }
            result.unwrap();
            assert_eq!(output.len(), 1);
            let added: serde_json::Value = serde_json::from_str(&output[0]).unwrap();
            assert_eq!(added["job"]["state"], "completed");
            let id = added["outcome"]["layer"]["id"].as_str().unwrap();
            assert_eq!(saved.list_layers().len(), 1);
            let schema = saved.describe_layer(id).unwrap();
            assert_eq!(schema.row_count, 1);
            assert_eq!(schema.crs, "EPSG:4326");
            let geometry = schema.geometry_type.as_deref().unwrap();
            if product == "lakes" {
                assert_eq!(geometry, "POINT");
                assert!(credit.contains("Messager"));
            } else {
                assert!(matches!(geometry, "LINESTRING" | "MULTILINESTRING"));
                assert!(credit.contains("Lehner & Grill"));
            }
            let source = run_lines(&["source", package.to_str().unwrap(), id, "--json"]);
            let report: serde_json::Value = serde_json::from_str(&source[0]).unwrap();
            assert_eq!(report["attribution_text"], credit);
            let snapshot = &report["snapshot"];
            assert_eq!(snapshot, &added["outcome"]["snapshot"]);
            assert_eq!(snapshot["dataset_id"], dataset);
            assert_eq!(snapshot["delivered_count"], 1);
            let asset = &snapshot["resolved_assets"][0];
            assert_eq!(asset["location"], location);
            assert_eq!(asset["sha256"].as_str().unwrap().len(), 64);
            let published = asset["published_checksum"].as_str().unwrap();
            assert!(published.starts_with("sha1:"));
        }
    }

    /// Natural Earth on loopback (#339): `--natural-earth-base-url` serves
    /// the committed pinned file; the plan says public domain and no
    /// credentials, the job's stages count the measured bytes, the layer is
    /// saved once. Skipped when `testdata/fetch.sh` has not fetched it.
    #[test]
    fn catalog_cli_add_runs_natural_earth_on_loopback() {
        use carto_testkit::catalog::server::{FaultServer, Resource};
        let file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../testdata/natural-earth/ne_110m_admin_0_countries.geojson");
        let Ok(bytes) = std::fs::read(&file) else {
            eprintln!("skipped: {} is absent", file.display());
            return;
        };
        let server = FaultServer::start();
        server.set_resource(
            "/ne_110m_admin_0_countries.geojson",
            Resource::new(bytes, "\"ne\"", "application/geo+json"),
        );
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("world.bcarto");
        let mut s = Session::new("World");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(-180.0, -90.0, 180.0, 90.0))
            .unwrap();
        s.save_package(&package).unwrap();
        let p = package.to_str().unwrap();
        let base = server.base_url();
        let open = |p: &Path| crate::open_cli_session_in(p, None);
        let out = lines(
            action(&[
                "add",
                p,
                "natural-earth.ne_110m_admin_0_countries",
                "--natural-earth-base-url",
                &base,
            ]),
            open,
        )
        .unwrap();
        let has = |prefix: &str| out.iter().any(|l| l.starts_with(prefix));
        assert!(
            has("source Admin 0 Countries (1:110m) (natural-earth.ne_110m_admin_0_countries)"),
            "{out:?}"
        );
        assert!(has("credentials none"), "{out:?}");
        assert!(has("requests 5"), "{out:?}");
        assert!(
            out.iter()
                .any(|l| l.starts_with("licence") && l.contains("Public domain")),
            "{out:?}"
        );
        let job = out.iter().position(|l| l.starts_with("job ")).unwrap();
        assert_eq!(
            out[job + 1..job + 6],
            [
                "stage resolve_release",
                "stage download 838726/838726 bytes",
                "stage verify",
                "stage clip_write",
                "stage add_layer",
            ],
            "{out:?}"
        );
        assert!(out[job + 6].starts_with("added "), "{out:?}");
        let reopened = crate::open_cli_session_in(&package, None).unwrap();
        let layers = reopened.list_layers();
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0].name, "Admin 0 Countries (1:110m)");
        assert_eq!(reopened.undo_label(), None, "saved, not an open edit");
        let log = server.requests_for("/ne_110m_admin_0_countries.geojson");
        assert_eq!(log.len(), 5, "one HEAD and four 256 KiB ranges");
        // Only loopback was contacted.
        assert_eq!(server.requests().len(), 5);
    }

    /// Copernicus GLO-30 on loopback (#353): `--copernicus-base-url` serves
    /// the committed window of the pinned N46 E007 tile; the plan lists one
    /// tile and no credentials, the job counts tiles then bytes, and one
    /// terrain layer with its source is saved. Skipped when the window is
    /// not fetched.
    #[test]
    fn catalog_cli_add_runs_copernicus_on_loopback() {
        use carto_testkit::catalog::server::{FaultServer, Resource};
        let file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../testdata/downloads/terrain/alps-mattertal.tif");
        let Ok(bytes) = std::fs::read(&file) else {
            eprintln!("skipped: {} is absent", file.display());
            return;
        };
        let size = bytes.len();
        let route = "/Copernicus_DSM_COG_10_N46_00_E007_00_DEM/\
                     Copernicus_DSM_COG_10_N46_00_E007_00_DEM.tif";
        let server = FaultServer::start();
        server.set_resource(route, Resource::new(bytes, "\"glo30\"", "image/tiff"));
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("zermatt.bcarto");
        let mut s = Session::new("Zermatt");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(7.52, 46.10, 7.62, 46.22))
            .unwrap();
        s.save_package(&package).unwrap();
        let p = package.to_str().unwrap();
        let base = server.base_url();
        let open = |p: &Path| crate::open_cli_session_in(p, None);
        let out = lines(
            action(&[
                "add",
                p,
                "copernicus.glo-30",
                "--copernicus-base-url",
                &base,
            ]),
            open,
        )
        .unwrap();
        let has = |prefix: &str| out.iter().any(|l| l.starts_with(prefix));
        assert!(
            has("source Copernicus DEM GLO-30 (copernicus.glo-30)"),
            "{out:?}"
        );
        assert!(has("credentials none"), "{out:?}");
        assert!(
            has("tiles 1 (1° tiles the 2021 release has in the area)"),
            "{out:?}"
        );
        assert!(has("download unknown: "), "{out:?}");
        let job = out.iter().position(|l| l.starts_with("job ")).unwrap();
        assert_eq!(
            out[job + 1..job + 7],
            [
                "stage resolve_release".to_string(),
                "stage list_tiles 1/1 tiles".to_string(),
                format!("stage download {size}/{size} bytes"),
                "stage verify".to_string(),
                "stage clip_write".to_string(),
                "stage add_layer".to_string(),
            ],
            "{out:?}"
        );
        assert!(out[job + 7].starts_with("added "), "{out:?}");
        let reopened = crate::open_cli_session_in(&package, None).unwrap();
        let layers = reopened.list_layers();
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0].name, "Copernicus DEM GLO-30");
        assert_eq!(layers[0].kind, "terrain");
        let source = reopened.layer_source(&layers[0].id).unwrap().unwrap();
        assert!(
            source
                .attribution_text
                .unwrap()
                .starts_with("produced using Copernicus WorldDEM-30")
        );
        // Only loopback was contacted: one HEAD, then 256 KiB ranges.
        let log = server.requests();
        assert_eq!(log[0].method, "HEAD");
        assert_eq!(log.len(), 1 + size.div_ceil(256 * 1024));
    }

    /// AWS Terrain Tiles on loopback (#352): `--zoom` plans and adds the
    /// tiles the area touches, generated 256-pixel Terrarium tiles served
    /// by the fault server; the card says there is no fixed release, the
    /// plan prints the tile count and byte bound, and one terrain layer is
    /// saved with its source.
    #[test]
    fn catalog_cli_add_runs_terrain_tiles_on_loopback() {
        use carto_testkit::catalog::server::{FaultServer, Resource};
        let server = FaultServer::start();
        // 1000 m to the west of the z4 tile seam at 0°, 1250.5 m to the east.
        for (x, height) in [(7u32, 1000.0f64), (8, 1250.5)] {
            let v = ((height + 32768.0) * 256.0) as u32;
            let pixel = [(v >> 16) as u8, (v >> 8) as u8, v as u8];
            for y in [5u32, 6] {
                server.set_resource(
                    &format!("/4/{x}/{y}.png"),
                    Resource::new(
                        carto_testkit::terrain::rgb_png(256, 256, &vec![pixel; 256 * 256]),
                        &format!("\"{x}-{y}\""),
                        "image/png",
                    ),
                );
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("relief.bcarto");
        let mut s = Session::new("Relief");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(-10.0, 30.0, 10.0, 50.0))
            .unwrap();
        s.save_package(&package).unwrap();
        let p = package.to_str().unwrap();
        let open = |p: &Path| crate::open_cli_session_in(p, None);
        let described = run_lines(&["describe", "aws.terrain-tiles"]);
        assert!(
            described.contains(&"release none fixed (unpinned)".to_string()),
            "{described:?}"
        );
        assert!(
            described
                .iter()
                .any(|l| l.starts_with("resolution per zoom") && l.contains("z13 19.11 m")),
            "{described:?}"
        );
        let base = server.base_url();
        let out = lines(
            action(&[
                "add",
                p,
                "aws.terrain-tiles",
                "--zoom",
                "4",
                "--terrain-tiles-base-url",
                &base,
            ]),
            open,
        )
        .unwrap();
        let has = |line: &str| out.iter().any(|l| l == line);
        let starts = |prefix: &str| out.iter().any(|l| l.starts_with(prefix));
        assert!(has("release none fixed (unpinned)"), "{out:?}");
        assert!(has("zoom 4"), "{out:?}");
        assert!(
            starts("detail z4 · 9783.94 m per pixel at the equator"),
            "{out:?}"
        );
        assert!(has("credentials none"), "{out:?}");
        assert!(
            starts("requests 4 (one HTTPS GET per Terrarium tile at z4)"),
            "{out:?}"
        );
        assert!(
            starts("download 1048576 bytes (at most: 4 tiles × 256 KiB"),
            "{out:?}"
        );
        assert!(
            out.iter()
                .any(|l| l.starts_with("licence known: Mixed open sources")),
            "{out:?}"
        );
        let job = out.iter().position(|l| l.starts_with("job ")).unwrap();
        assert_eq!(out[job + 1], "stage resolve_release", "{out:?}");
        // list_tiles prints its tile count (#353), the tiles runner reports 0 of N.
        assert_eq!(out[job + 2], "stage list_tiles 0/4 tiles", "{out:?}");
        assert!(out[job + 3].starts_with("stage download "), "{out:?}");
        assert_eq!(
            out[job + 4..job + 7],
            ["stage verify", "stage clip_write", "stage add_layer"],
            "{out:?}"
        );
        assert!(out[job + 7].starts_with("added "), "{out:?}");
        let mut routes: Vec<String> = server.requests().into_iter().map(|r| r.route).collect();
        routes.sort();
        assert_eq!(
            routes,
            ["/4/7/5.png", "/4/7/6.png", "/4/8/5.png", "/4/8/6.png"]
        );
        let reopened = crate::open_cli_session_in(&package, None).unwrap();
        let layers = reopened.list_layers();
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0].name, "AWS Terrain Tiles");
        let source = reopened.layer_source(&layers[0].id).unwrap().unwrap();
        let json = serde_json::to_value(&source).unwrap();
        assert_eq!(json["snapshot"]["dataset_id"], "aws.terrain-tiles");
        assert_eq!(
            json["snapshot"]["resolved_assets"]
                .as_array()
                .unwrap()
                .len(),
            4
        );
        assert_eq!(reopened.undo_label(), None, "saved, not an open edit");
        // `catalog plan --zoom` refuses a zoom out of range, offline.
        let refused = lines(
            action(&["plan", p, "aws.terrain-tiles", "--zoom", "16"]),
            open,
        );
        assert!(format!("{:#}", refused.unwrap_err()).contains("outside 0–15"));
        assert_eq!(server.requests().len(), 4, "planning sends nothing");
    }

    /// Overture on loopback (#340): `--overture-base-url` serves the fixture
    /// pack's two GeoParquet parts; the plan discloses byte ranges that can
    /// reveal the area and no credentials, the six stages print their byte
    /// counts, only part 0 is read and the layer is saved once. Skipped where
    /// DuckDB's httpfs is unavailable, unless `CARTO_REQUIRE_HTTPFS=1`.
    /// #349 on loopback: `catalog service describe` lists the collection
    /// blocked by licence check; `plan --service` shows the blocker; `add
    /// --service` with the licence entered adds it and saves once.
    /// #347 on loopback: describe a STAC fixture API, search its scenes,
    /// plan a two-scene composite with a fixed stretch and add it; the
    /// package is saved once with the composite in assets/rasters/.
    #[test]
    fn catalog_cli_sentinel_c1_refuses_unreviewed_pixel_request_before_contact() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let args = action(&[
            "stac",
            "search",
            "unused.bcarto",
            carto_catalog::SENTINEL_C1_DATASET,
            "--read-scene",
            r#"{"url":"https://secret.invalid/"}"#,
        ]);
        let error = lines(args, |_| {
            panic!("opened a document before validating the request")
        })
        .unwrap_err()
        .to_string();
        assert!(error.contains("search ID") && !error.contains("secret"));
    }

    #[test]
    fn catalog_cli_landsat_payer_cannot_authorize_another_transfer() {
        let args = [
            "carto",
            "catalog",
            "add",
            "map.bcarto",
            "--plan",
            "plan.json",
            "--approve-aws-payer",
            "survey",
        ];
        Cli::try_parse_from(args).unwrap();
        for other in [
            &["--resume", "job"][..],
            &["--restart", "job"],
            &["--service", "https://never.invalid/"],
            &["--pbf", "local.osm.pbf", "--confirm-odbl"],
        ] {
            assert!(Cli::try_parse_from(args.iter().chain(other)).is_err());
        }
        for (resume, restart) in [(Some("job".into()), None), (None, Some("job".into()))] {
            assert!(AddReview::for_attempt(resume, restart, Some("survey".into())).is_err());
        }
        assert!(matches!(
            AddReview::for_attempt(None, None, Some("survey".into())).unwrap(),
            AddReview::Fresh { aws_payer: Some(profile) } if profile == "survey"
        ));
    }

    #[test]
    fn catalog_cli_landsat_payer_is_separate_from_offline_plan() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("review.bcarto");
        let mut s = Session::new("Landsat");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(-105.3, 40., -105.28, 40.02))
            .unwrap();
        s.save_package(&package).unwrap();
        let p = package.to_str().unwrap();
        let id = carto_session::LANDSAT_DATASET;
        let scene = "LC09_L2SP_033032_20261227_02_T1";
        let open = |path: &Path| crate::open_cli_session_in(path, None);
        let args = [
            "plan",
            p,
            id,
            "--scenes",
            scene,
            "--profile",
            "survey",
            "--json",
        ];
        let plan = lines(action(&args), open).unwrap();
        let plan: AcquisitionPlan = serde_json::from_str(&plan[0]).unwrap();
        assert!(plan.acquirable, "{:?}", plan.blockers);
        assert!(
            plan_lines(&plan)
                .iter()
                .any(|line| line.contains("--approve-aws-payer"))
        );
        let raw = serde_json::to_value(&plan).unwrap();
        assert_eq!(raw["connection_scope"]["cost"], "aws_requester_pays");
        assert_eq!(raw["connection_scope"]["profile_id"], "survey");
        assert_eq!(raw["service_options"]["imagery"]["scenes"][0], scene);
        assert!(raw.get("aws_payer").is_none());
        let error = lines(action(&["add", p, id, "--scenes", scene]), open).unwrap_err();
        assert!(format!("{error:#}").contains("landsat-aws"));
        let add = action(&[
            "add",
            p,
            id,
            "--scenes",
            scene,
            "--approve-aws-payer",
            "survey",
        ]);
        assert!(
            matches!(add, CatalogAction::Add {approve_aws_payer: Some(ref account), ..} if account=="survey")
        );
    }

    #[test]
    fn catalog_cli_stac_search_plan_and_add_on_loopback() {
        use carto_testkit::catalog::fixtures::{read, service_document};
        use carto_testkit::catalog::server::{FaultServer, Resource};
        let server = FaultServer::start();
        let root = server.base_url();
        let doc = |name: &str| service_document(name, &root);
        let json = |bytes: Vec<u8>| Resource::new(bytes, "\"s\"", "application/json");
        server.set_resource("/stac/api", json(doc("stac/api/landing.json")));
        server.set_resource(
            "/stac/api/collections/s2-fixture",
            json(doc("stac/api/collection-s2.json")),
        );
        let page1 = doc("stac/api/search-page-1.json");
        server.set_resource(
            "/stac/api/collections/s2-fixture/items?limit=1",
            json(page1.clone()),
        );
        server.set_resource(
            "/stac/api/search?collections=s2-fixture&bbox=10,50,10.1,50.08&limit=100",
            json(page1),
        );
        server.set_resource(
            "/stac/api/search?page=2",
            json(doc("stac/api/search-page-2.json")),
        );
        for item in ["partial", "s2-32633"] {
            server.set_resource(
                &format!("/stac/api/collections/s2-fixture/items/{item}"),
                json(doc(&format!("stac/items/{item}.json"))),
            );
            for b in ["B04", "B03", "B02"] {
                let name = format!("stac/bands/{item}/{b}.tif");
                server.set_resource(
                    &format!("/{name}"),
                    Resource::new(read(&name), &format!("\"{item}-{b}\""), "image/tiff"),
                );
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("m.bcarto");
        let mut s = Session::new("STAC");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(10.0, 50.0, 10.1, 50.08))
            .unwrap();
        s.save_package(&package).unwrap();
        let p = package.to_str().unwrap();
        let open = |p: &Path| crate::open_cli_session_in(p, None);
        let base = server.url("/stac/api");
        let collection = format!("{base}/collections/s2-fixture");

        let out = run_lines(&["service", "describe", &collection]);
        assert_eq!(
            out[0],
            format!("service STAC 1.0.0 {base}  Fixture STAC API")
        );
        let line = out
            .iter()
            .find(|l| l.starts_with("stac.s2-fixture-"))
            .unwrap();
        let id = line.split_whitespace().next().unwrap().to_string();
        assert!(line.contains("raster  licence varies"), "{line}");

        let scenes = run_lines(&["stac", "search", p, &id, "--service", &collection]);
        assert_eq!(
            scenes[0],
            format!("search {id} bbox 10,50,10.1,50.08 datetime any matched 4")
        );
        assert!(
            scenes.contains(
                &"scene s2-32632 2026-08-01T10:00:00Z cloud 5 covers yes epsg 32632".to_string()
            ),
            "{scenes:?}"
        );
        assert!(
            scenes.contains(
                &"scene partial 2026-07-20T10:00:00Z cloud 2 covers no epsg 32632".to_string()
            ),
            "{scenes:?}"
        );
        let refused = lines(
            action(&[
                "stac",
                "search",
                p,
                &id,
                "--service",
                &collection,
                "--datetime",
                "yesterday",
            ]),
            open,
        )
        .unwrap_err();
        assert!(
            format!("{refused:#}").contains("not a date-time"),
            "{refused:#}"
        );

        let licence = [
            "--service",
            collection.as_str(),
            "--licence-name",
            "CC0-1.0",
            "--licence-attribution",
            "Fixture imagery",
        ];
        let mut plan_args = vec!["plan", p, id.as_str()];
        plan_args.extend(licence);
        plan_args.extend([
            "--scenes",
            "partial,s2-32633",
            "--stretch",
            "fixed",
            "--stretch-range",
            "0,0.3",
        ]);
        let plan = run_lines(&plan_args);
        assert!(
            plan.contains(&"scenes partial,s2-32633".to_string()),
            "{plan:?}"
        );
        assert!(
            plan.contains(&"stretch fixed 0–0.3".to_string()),
            "{plan:?}"
        );
        assert!(
            plan.contains(&"detail 1000 m native (collection metadata)".to_string()),
            "{plan:?}"
        );
        assert!(
            plan.last().unwrap().starts_with("acquirable yes"),
            "{plan:?}"
        );

        let mut add_args = vec!["add", p, id.as_str()];
        add_args.extend(licence);
        add_args.extend([
            "--scenes",
            "partial,s2-32633",
            "--stretch",
            "fixed",
            "--stretch-range",
            "0,0.3",
            "--name",
            "Imagery",
        ]);
        let out = lines(action(&add_args), open).unwrap();
        let stages: Vec<&String> = out.iter().filter(|l| l.starts_with("stage ")).collect();
        assert_eq!(
            stages
                .iter()
                .map(|l| l.split_whitespace().nth(1).unwrap())
                .collect::<Vec<_>>(),
            [
                "resolve_release",
                "download",
                "verify",
                "clip_write",
                "add_layer"
            ],
            "{out:?}"
        );
        let added = out.last().unwrap();
        assert!(added.starts_with("added "), "{out:?}");
        let reopened = open(&package).unwrap();
        let layers = reopened.list_layers();
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0].kind, "raster");
        let rasters: Vec<_> = std::fs::read_dir(package.join("assets/rasters"))
            .unwrap()
            .collect();
        assert_eq!(rasters.len(), 1);
        let source = run_lines(&["source", p, &layers[0].id]);
        assert!(
            source
                .iter()
                .any(|l| l.contains("full assets were not downloaded")),
            "{source:?}"
        );
    }

    #[test]
    fn catalog_cli_service_describe_and_add_on_loopback() {
        use carto_testkit::catalog::fixtures::{page_with_next, service_document};
        use carto_testkit::catalog::server::{FaultServer, Resource};
        let server = FaultServer::start();
        let base = server.url("/ogc");
        let json = |bytes: Vec<u8>| Resource::new(bytes, "\"f\"", "application/json");
        for (route, name) in [
            ("/ogc", "ogc/landing.json"),
            ("/ogc/conformance", "ogc/conformance.json"),
            ("/ogc/collections", "ogc/collections.json"),
            ("/ogc/collections/places", "ogc/collections.json"),
            ("/ogc/collections/places/queryables", "ogc/queryables.json"),
        ] {
            server.set_resource(route, json(service_document(name, &base)));
        }
        server.set_resource(
            "/ogc/collections/places/items?limit=1",
            json(page_with_next(1, None)),
        );
        server.set_resource(
            "/ogc/collections/places/items?bbox=10,50,10.1,50.08&limit=1000",
            json(page_with_next(1, Some(&server.url("/ogc/n/2")))),
        );
        server.set_resource(
            "/ogc/n/2",
            json(page_with_next(2, Some(&server.url("/ogc/n/3")))),
        );
        server.set_resource("/ogc/n/3", json(page_with_next(3, None)));
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("m.bcarto");
        let mut s = Session::new("Service");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(10.0, 50.0, 10.1, 50.08))
            .unwrap();
        s.save_package(&package).unwrap();
        let p = package.to_str().unwrap();
        let open = |p: &Path| crate::open_cli_session_in(p, None);

        let listing: carto_session::ServiceInspection =
            serde_json::from_str(&run_lines(&["service", "inspect", &base])[0]).unwrap();
        assert_eq!(listing.uninspected[0].name, "places");
        assert!(listing.description.datasets.is_empty());
        let target: carto_session::ServiceInspection = serde_json::from_str(
            &run_lines(&["service", "inspect", &base, "--collection", "places"])[0],
        )
        .unwrap();
        assert_eq!(target.description.datasets.len(), 1);
        let before = server.requests().len();
        let error = lines(
            action(&["service", "inspect", &format!("{base}?key=bad-secret")]),
            open,
        )
        .unwrap_err();
        assert!(!error.to_string().contains("bad-secret"));
        assert_eq!(before, server.requests().len());
        let out = run_lines(&["service", "describe", &base]);
        assert_eq!(
            out[0],
            format!("service OGC API Features 1.0 {base}  Fixture features")
        );
        let line = out
            .iter()
            .find(|l| l.starts_with("ogc-features.places-"))
            .unwrap();
        let id = line.split_whitespace().next().unwrap().to_string();
        assert!(
            line.contains("licence check") && line.contains("features 7"),
            "{line}"
        );
        assert!(
            out.iter().any(|l| l.starts_with("unsupported coverage: ")),
            "{out:?}"
        );
        let json_out: serde_json::Value =
            serde_json::from_str(&run_lines(&["service", "describe", &base, "--json"])[0]).unwrap();
        assert_eq!(json_out["datasets"][0]["id"], id.as_str());

        // Planned, it is blocked by the licence; nothing is saved.
        let before = std::fs::read(package.join("project.json")).unwrap();
        let plan = run_lines(&["plan", p, &id, "--service", &base]);
        assert!(
            plan.last()
                .unwrap()
                .starts_with("acquirable no: licence to check"),
            "{plan:?}"
        );
        let error = lines(action(&["add", p, &id, "--service", &base]), open).unwrap_err();
        assert!(
            format!("{error:#}").contains("licence to check"),
            "{error:#}"
        );
        assert_eq!(std::fs::read(package.join("project.json")).unwrap(), before);
        let pages = server.requests_for("/ogc/n/2").len();
        assert_eq!(pages, 0);

        // An explicit service URL cannot make an unreadable plan valid.
        let plan_path = dir.path().join("service-plan.json");
        std::fs::write(&plan_path, "{}").unwrap();
        let reviewed = [
            "add",
            p,
            "--plan",
            plan_path.to_str().unwrap(),
            "--service",
            &base,
            "--licence-name",
            "CC0-1.0",
            "--licence-attribution",
            "Fixture service",
            "--licence-release",
            "stale-edition",
            "--licence-printing",
            "true",
        ];
        let requests = server.requests().len();
        let error = lines(action(&reviewed), open).unwrap_err();
        assert!(format!("{error:#}").contains("not an AcquisitionPlan"));
        assert_eq!(server.requests().len(), requests);

        // A public service cannot replace the provider in a saved file plan.
        let countries = run_lines(&[
            "plan",
            p,
            "natural-earth.ne_110m_admin_0_countries",
            "--json",
        ]);
        std::fs::write(&plan_path, &countries[0]).unwrap();
        let error = lines(action(&reviewed), open).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("--service requires a saved plan"),
            "{error}"
        );
        assert_eq!(server.requests().len(), requests);

        // A provider label alone cannot turn a file plan into a service plan.
        let mut edited: serde_json::Value = serde_json::from_str(&countries[0]).unwrap();
        edited["provider_id"] = json!("wfs");
        std::fs::write(&plan_path, edited.to_string()).unwrap();
        let error = lines(action(&reviewed), open).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("--service requires a saved plan"),
            "{error}"
        );
        assert_eq!(server.requests().len(), requests);

        // A saved plan supplies the dataset identity for the edition check,
        // never the destination or publication permission.
        let json = run_lines(&["plan", p, &id, "--service", &base, "--json"]);
        std::fs::write(&plan_path, &json[0]).unwrap();
        let error = lines(action(&reviewed), open).unwrap_err();
        assert!(
            format!("{error:#}").contains("service edition changed"),
            "{error:#}"
        );
        assert_eq!(server.requests_for("/ogc/n/2").len(), 0);
        assert_eq!(std::fs::read(package.join("project.json")).unwrap(), before);

        // The licence recorded: shown, not saved.
        let recorded = run_lines(&[
            "service",
            "licence",
            p,
            "--service",
            &base,
            "--dataset",
            &id,
            "--name",
            "CC0-1.0",
            "--attribution",
            "Fixture service",
        ]);
        assert!(
            recorded
                .iter()
                .any(|l| l.starts_with("licence known: CC0-1.0")),
            "{recorded:?}"
        );
        assert_eq!(std::fs::read(package.join("project.json")).unwrap(), before);

        // Added with the licence entered: one layer, saved once.
        let out = lines(
            action(&[
                "add",
                p,
                &id,
                "--service",
                &base,
                "--licence-name",
                "CC0-1.0",
                "--licence-attribution",
                "Fixture service",
            ]),
            open,
        )
        .unwrap();
        assert!(out.last().unwrap().starts_with("added "), "{out:?}");
        let saved = open(&package).unwrap();
        let layers = saved.list_layers();
        assert_eq!(layers.len(), 1);
        let source = saved.layer_source(&layers[0].id).unwrap().unwrap();
        assert_eq!(source.snapshot.provider_id, "ogc-features");
        assert_eq!(source.snapshot.delivered_count, Some(7));
        assert!(source.snapshot.transformations[0].starts_with("requested items of places"));
        // A query string is refused before anything is sent.
        let requests = server.requests().len();
        let error = lines(
            action(&["service", "describe", &format!("{base}?token=x")]),
            open,
        )
        .unwrap_err();
        assert!(
            format!("{error:#}").contains("connection profile"),
            "{error:#}"
        );
        assert_eq!(server.requests().len(), requests);
    }

    /// WMS imagery on loopback (#348): `catalog service describe` reads the
    /// GetCapabilities URL, `catalog plan` prints the imagery lines, and
    /// `catalog add --service … --resolution … --licence-…` adds one raster
    /// layer and saves the package once.
    #[test]
    fn catalog_cli_wms_describe_plan_and_add_on_loopback() {
        use carto_testkit::catalog::fixtures::service_document;
        use carto_testkit::catalog::server::{FaultServer, Resource};
        let server = FaultServer::start();
        let base = server.url("/wms");
        let caps = format!("{base}?SERVICE=WMS&REQUEST=GetCapabilities&VERSION=1.1.1");
        server.set_resource(
            &caps[caps.find("/wms").unwrap()..],
            Resource::new(
                service_document("ogc-imagery/wms-1.1.1-capabilities.xml", &base),
                "\"c\"",
                "application/xml",
            ),
        );
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("m.bcarto");
        let mut s = Session::new("Imagery");
        s.set_crs("EPSG:2056").unwrap();
        s.set_view_extent(Bbox::new(
            2_600_000.0,
            1_199_000.0,
            2_602_000.0,
            1_200_000.0,
        ))
        .unwrap();
        s.save_package(&package).unwrap();
        let p = package.to_str().unwrap();
        let open = |p: &Path| crate::open_cli_session_in(p, None);

        let out = run_lines(&["service", "describe", &caps]);
        assert_eq!(out[0], format!("service WMS 1.1.1 {base}  Fixture WMS"));
        let line = out
            .iter()
            .find(|l| l.starts_with("wms.fx_relief-"))
            .unwrap();
        let id = line.split_whitespace().next().unwrap().to_string();
        assert!(
            line.contains("raster") && line.contains("licence check"),
            "{line}"
        );
        // Planned: the imagery lines, blocked by the licence until recorded.
        let plan = run_lines(&[
            "plan",
            p,
            &id,
            "--service",
            &caps,
            "--resolution",
            "8",
            "--style",
            "grey",
            "--licence-name",
            "Fixture terms",
            "--licence-attribution",
            "Fixture Survey",
        ]);
        for expected in [
            "imagery WMS 1.1.1 layer fx:relief style grey format image/png opaque",
            "crs EPSG:2056 (EPSG:2056, axis order east, north)",
            "resolution requested 8 metre/px in EPSG:2056",
            "image 250×125 pixels",
            "requests 2 (GetCapabilities read again, then 1 GetMap request(s))",
        ] {
            assert!(
                plan.iter().any(|l| l == expected),
                "{expected:?} not in {plan:?}"
            );
        }
        assert!(
            plan.iter().any(|l| l.starts_with(
                "storage service image copy (the capabilities advertise no AccessConstraints"
            )),
            "{plan:?}"
        );
        assert!(
            plan.last().unwrap().starts_with("acquirable yes"),
            "{plan:?}"
        );
        // --style on a vector dataset is refused.
        let error = lines(
            action(&[
                "plan",
                p,
                "natural-earth.ne_110m_admin_0_countries",
                "--style",
                "x",
            ]),
            open,
        )
        .unwrap_err();
        assert!(
            format!("{error:#}").contains("not a WMS or WMTS dataset"),
            "{error:#}"
        );
        // Added: one raster layer, saved once.
        let json: serde_json::Value = serde_json::from_str(
            &run_lines(&[
                "plan",
                p,
                &id,
                "--service",
                &caps,
                "--resolution",
                "8",
                "--style",
                "grey",
                "--licence-name",
                "Fixture terms",
                "--licence-attribution",
                "Fixture Survey",
                "--json",
            ])[0],
        )
        .unwrap();
        let imagery: carto_session::OgcImageryPlan =
            serde_json::from_value(json["ogc_imagery"].clone()).unwrap();
        let getmap = format!(
            "/wms?SERVICE=WMS&VERSION=1.1.1&REQUEST=GetMap&LAYERS=fx%3Arelief&STYLES=grey&SRS=EPSG%3A2056\
             &BBOX={},{},{},{}&WIDTH=250&HEIGHT=125&FORMAT=image%2Fpng&TRANSPARENT=FALSE\
             &EXCEPTIONS=application%2Fvnd.ogc.se_xml&TIME=2026-01-01&ELEVATION=0",
            imagery.extent[0], imagery.extent[1], imagery.extent[2], imagery.extent[3]
        );
        let mut image = Vec::new();
        {
            let mut e = png::Encoder::new(&mut image, 250, 125);
            e.set_color(png::ColorType::Rgba);
            e.set_depth(png::BitDepth::Eight);
            let mut w = e.write_header().unwrap();
            w.write_image_data(&[40u8; 250 * 125 * 4]).unwrap();
        }
        server.set_resource(&getmap, Resource::new(image, "\"m\"", "image/png"));
        let out = lines(
            action(&[
                "add",
                p,
                &id,
                "--service",
                &caps,
                "--resolution",
                "8",
                "--style",
                "grey",
                "--licence-name",
                "Fixture terms",
                "--licence-attribution",
                "Fixture Survey",
            ]),
            open,
        )
        .unwrap();
        assert!(out.last().unwrap().starts_with("added "), "{out:?}");
        let saved = open(&package).unwrap();
        let layers = saved.list_layers();
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0].kind, "raster");
        let source = saved.layer_source(&layers[0].id).unwrap().unwrap();
        assert_eq!(source.snapshot.provider_id, "wms");
        assert_eq!(
            source.snapshot.ogc_imagery.as_ref().unwrap().plan.style,
            "grey"
        );
        assert_eq!(server.requests_for(&getmap).len(), 1);
    }

    #[test]
    fn catalog_cli_add_runs_overture_on_loopback() {
        use carto_testkit::catalog::fixtures;
        use carto_testkit::catalog::server::{FaultServer, Resource};
        if carto_data::provider_connection::for_test(
            "catalog_cli_add_runs_overture_on_loopback",
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        )
        .is_none()
        {
            return;
        }
        let server = FaultServer::start();
        for n in [0, 1] {
            server.set_resource(
                &format!("/{}", carto_session::overture_fixture_key(n)),
                Resource::new(
                    fixtures::read(&format!("vector/overture/part-{n}.parquet")),
                    carto_catalog::overture_fixture_parts()[n as usize]
                        .etag
                        .as_deref()
                        .unwrap(),
                    "application/vnd.apache.parquet",
                ),
            );
        }
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("town.bcarto");
        let mut s = Session::new("Town");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(10.0, 50.0, 10.1, 50.08))
            .unwrap();
        s.save_package(&package).unwrap();
        let p = package.to_str().unwrap();
        let base = server.base_url();
        let open = |p: &Path| crate::open_cli_session_in(p, None);
        let out = lines(
            action(&["add", p, "overture.places", "--overture-base-url", &base]),
            open,
        )
        .unwrap();
        let has = |prefix: &str| out.iter().any(|l| l.starts_with(prefix));
        assert!(has("source Places (overture.places)"), "{out:?}");
        assert!(
            has("release 2026-12-16.0 (pinned, verified 2026-12-28)"),
            "{out:?}"
        );
        assert!(has("destination 127.0.0.1:"), "{out:?}");
        assert!(
            out.iter()
                .any(|l| l.ends_with("(requests can reveal the area)")),
            "{out:?}"
        );
        assert!(has("credentials none"), "{out:?}");
        assert!(
            out.iter()
                .any(|l| l.starts_with("licence") && l.contains("CDLA-Permissive-2.0")),
            "{out:?}"
        );
        let job = out.iter().position(|l| l.starts_with("job ")).unwrap();
        let footer = 1652 + 8;
        assert_eq!(
            out[job + 1..job + 7],
            [
                "stage resolve_release".to_string(),
                format!("stage read_footers {footer}/{footer} bytes"),
                "stage download 596/596 bytes".to_string(),
                "stage verify".to_string(),
                "stage clip_write".to_string(),
                "stage add_layer".to_string(),
            ],
            "{out:?}"
        );
        assert!(out[job + 7].starts_with("added "), "{out:?}");
        let reopened = crate::open_cli_session_in(&package, None).unwrap();
        let layers = reopened.list_layers();
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0].name, "Places");
        let source = lines(action(&["source", p, &layers[0].id]), open).unwrap();
        assert!(
            source.iter().any(|l| l.starts_with("release 2026-12-16.0")),
            "{source:?}"
        );
        assert!(
            server
                .requests_for(&format!("/{}", carto_session::overture_fixture_key(1)))
                .is_empty()
        );
    }

    /// `carto catalog source` and `sources` print the stored record of an
    /// added layer after a save and reopen, `--json` the engine's JSON, and
    /// `carto layers` the layer's credit (#57).
    #[test]
    fn catalog_cli_source_prints_the_snapshot_and_credits() {
        use carto_testkit::catalog::server::{FaultServer, Resource};
        let server = FaultServer::start();
        server.set_resource(
            carto_session::FIXTURE_ASSET_PATH,
            Resource::new(
                carto_testkit::catalog::fixtures::read("vector/places-v1.geojson"),
                "\"v1\"",
                "application/geo+json",
            ),
        );
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("m.bcarto");
        let mut s = Session::new("Catalog");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(10.0, 50.0, 10.1, 50.08))
            .unwrap();
        s.save_package(&package).unwrap();
        let p = package.to_str().unwrap();
        let base = server.base_url();
        let open = |p: &Path| crate::open_cli_session_in(p, None);
        assert_eq!(run_lines(&["sources", p]), ["no layers from the catalog"]);
        let out = lines(
            action(&["add", p, "fixture.places", "--fixture-base-url", &base]),
            open,
        )
        .unwrap();
        let id = out
            .iter()
            .find_map(|l| l.strip_prefix("added "))
            .unwrap()
            .to_string();

        let out = run_lines(&["source", p, &id]);
        let keys = [
            "layer ",
            "provider ",
            "dataset ",
            "release ",
            "plan ",
            "requested area ",
            "delivered area ",
            "requested detail ",
            "delivered detail ",
            "delivered ",
            "completeness ",
            "transformations ",
            "licence ",
            "attribution ",
            "retrieved ",
            "asset ",
            "usage ",
            "review ",
        ];
        assert_eq!(out.len(), keys.len(), "{out:?}");
        for (line, key) in out.iter().zip(keys) {
            assert!(line.starts_with(key), "{line:?} is not {key:?}");
        }
        assert_eq!(out[0], format!("layer {id}  Fixture Places"));
        // Reopened without the fixture provider: its descriptor is not
        // bundled, so the provider is its id.
        assert_eq!(out[1], "provider fixture (fixture)");
        assert_eq!(out[2], "dataset fixture.places");
        assert_eq!(out[3], "release v1 (pinned, not verified live)");
        assert!(
            out[5].starts_with(
                "requested area map_extent 10.000000,50.000000,10.100000,50.080000 EPSG:4326 lon_lat, read in EPSG:4326 at revision "
            ),
            "{}",
            out[5]
        );
        assert!(out[6].ends_with(" EPSG:4326 lon_lat"), "{}", out[6]);
        assert_eq!(out[9], "delivered 7 features");
        assert_eq!(out[10], "completeness complete");
        assert_eq!(
            out[11],
            "transformations kept features intersecting the area"
        );
        assert_eq!(out[13], "attribution Catalog fixture pack (synthetic)");
        assert!(
            out[15].starts_with(&format!(
                "asset {} 1230 bytes sha256 ",
                server.url(carto_session::FIXTURE_ASSET_PATH)
            )),
            "{}",
            out[15]
        );

        // --json is the engine's report, exactly.
        let session = open(&package).unwrap();
        let direct = session.layer_source(&id).unwrap().unwrap();
        assert_eq!(direct.rights.printing, carto_session::UseDecision::Unknown);
        assert!(out[16].contains("printing unknown"));
        assert_eq!(
            run_lines(&["source", p, &id, "--json"]),
            [serde_json::to_string(&direct).unwrap()]
        );
        assert_eq!(
            run_lines(&["sources", p, "--json"]),
            [serde_json::to_string(&session.list_layer_sources()).unwrap()]
        );
        let out = run_lines(&["sources", p]);
        assert_eq!(
            out,
            [
                format!(
                    "{id}  Fixture Places  fixture.places  release v1  retrieved {}  attribution Catalog fixture pack (synthetic)",
                    direct.snapshot.retrieved_on
                ),
                "credit Catalog fixture pack (synthetic)".to_string(),
            ]
        );
        // `carto layers` shows the credit.
        let row = session.layer(&id).unwrap();
        assert!(
            crate::layer_line(&row).contains(r#"attribution="Catalog fixture pack (synthetic)""#),
            "{}",
            crate::layer_line(&row)
        );
        // An unknown layer, and one without a source, exit 1.
        let error = lines(action(&["source", p, "nope"]), open).unwrap_err();
        assert_eq!(format!("{error:#}"), "no layer nope");
        let mut s = open(&package).unwrap();
        let local = dir.path().join("square.geojson");
        std::fs::write(
            &local,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
            "geometry":{"type":"Polygon","coordinates":[[[9,49],[11,49],[11,51],[9,51],[9,49]]]}}]}"#,
        )
        .unwrap();
        let square = s.import_vector(&local, None).unwrap().id;
        s.save_package(&package).unwrap();
        let error = lines(action(&["source", p, &square]), open).unwrap_err();
        assert_eq!(format!("{error:#}"), "square has no catalog source");
    }

    /// A source record this build cannot read is listed, and the credits
    /// say they are incomplete, rather than dropping it (#57).
    #[test]
    fn catalog_cli_sources_lists_an_unreadable_record() {
        let report = carto_session::LayerSourcesReport {
            sources: Vec::new(),
            credits: Vec::new(),
            unreadable: vec![carto_session::UnreadableLayerSource {
                layer_id: "L1".into(),
                layer_name: "Future".into(),
                reason: "its source record is not readable by this build: missing field".into(),
            }],
        };
        assert_eq!(
            sources_lines(&report),
            [
                "L1  Future  unreadable source: its source record is not readable by this build: missing field",
                "credits incomplete: 1 source record(s) not readable by this build",
            ]
        );
    }

    /// With a journal, as the real CLI has, an earlier run's job is listed
    /// too: the `job` line still names this run's job.
    #[test]
    fn catalog_cli_add_prints_its_own_job_with_a_journal() {
        use carto_testkit::catalog::server::{FaultServer, Resource};
        let server = FaultServer::start();
        server.set_resource(
            carto_session::FIXTURE_ASSET_PATH,
            Resource::new(
                carto_testkit::catalog::fixtures::read("vector/places-v1.geojson"),
                "\"v1\"",
                "application/geo+json",
            ),
        );
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join("journal");
        let package = dir.path().join("m.bcarto");
        let mut s = Session::new("Catalog");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(10.0, 50.0, 10.1, 50.08))
            .unwrap();
        s.save_package(&package).unwrap();
        let p = package.to_str().unwrap();
        let base = server.base_url();
        let open = |p: &Path| crate::open_cli_session_in(p, Some(journal.clone()));
        let mut seen = Vec::new();
        for name in ["First", "Second"] {
            let out = lines(
                action(&[
                    "add",
                    p,
                    "fixture.places",
                    "--name",
                    name,
                    "--fixture-base-url",
                    &base,
                ]),
                open,
            )
            .unwrap();
            let job = out
                .iter()
                .find_map(|l| l.strip_prefix("job "))
                .unwrap()
                .to_string();
            let layer = out
                .iter()
                .find_map(|l| l.strip_prefix("added "))
                .unwrap()
                .to_string();
            seen.push((job, layer));
        }
        assert_ne!(seen[0].0, seen[1].0);
        // Each printed job is the one that added the printed layer.
        let reopened = open(&package).unwrap();
        for (job, layer) in &seen {
            let record = reopened.job_record(job).expect("the journaled job");
            assert_eq!(record.result.unwrap()["layer_id"], json!(layer));
        }
    }

    /// #359 on loopback: `prepare-offline` pins the fixture layer's file
    /// and saves once; a refusal or failure saves nothing; `offline`
    /// reports the layer pinned with the server gone, and the package
    /// renders.
    #[test]
    fn catalog_cli_prepare_offline_saves_once_on_loopback() {
        use carto_testkit::catalog::server::{FaultServer, Resource};
        let server = FaultServer::start();
        let bytes = carto_testkit::catalog::fixtures::read("vector/places-v1.geojson");
        server.set_resource(
            carto_session::FIXTURE_ASSET_PATH,
            Resource::new(bytes, "\"v1\"", "application/geo+json"),
        );
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("offline.bcarto");
        let mut s = Session::new("Offline");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(10.0, 50.0, 10.1, 50.08))
            .unwrap();
        s.save_package(&package).unwrap();
        let p = package.to_str().unwrap();
        let base = server.base_url();
        let open = |p: &Path| crate::open_cli_session_in(p, None);
        lines(
            action(&["add", p, "fixture.places", "--fixture-base-url", &base]),
            open,
        )
        .unwrap();
        let layer = open(&package).unwrap().list_layers()[0].id.clone();
        let before = std::fs::read(package.join("project.json")).unwrap();

        // Before: offline, not pinned.
        let out = run_lines(&["offline", p, "--fixture-base-url", &base]);
        assert!(out[0].starts_with(&format!("{layer}  Fixture Places  offline  covers ")));
        assert!(
            out[0].ends_with("sources not pinned: 1 pinnable, 1230 bytes"),
            "{out:?}"
        );
        assert_eq!(out.last().unwrap(), "ready yes");
        // An unknown layer, and a failure (the file gone), exit 1 and save
        // nothing.
        let error = lines(action(&["prepare-offline", p, "nope"]), open).unwrap_err();
        assert!(format!("{error:#}").contains("no layer nope"), "{error:#}");
        server.remove(carto_session::FIXTURE_ASSET_PATH);
        let error = lines(
            action(&["prepare-offline", p, &layer, "--fixture-base-url", &base]),
            open,
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("not found"), "{error:#}");
        assert_eq!(std::fs::read(package.join("project.json")).unwrap(), before);

        // Pinned and saved.
        server.set_resource(
            carto_session::FIXTURE_ASSET_PATH,
            Resource::new(
                carto_testkit::catalog::fixtures::read("vector/places-v1.geojson"),
                "\"v1\"",
                "application/geo+json",
            ),
        );
        let out = lines(
            action(&["prepare-offline", p, &layer, "--fixture-base-url", &base]),
            open,
        )
        .unwrap();
        assert!(out[0].starts_with("job "), "{out:?}");
        assert!(out[1].starts_with("pinned assets/sources/"), "{out:?}");
        assert!(out[1].ends_with(".geojson 1230 bytes"), "{out:?}");
        assert_eq!(out[2], "already pinned 0");
        assert!(out[3].starts_with("covers "), "{out:?}");
        let pinned = out[1].split(' ').nth(1).unwrap().to_string();
        assert!(package.join(&pinned).exists());
        let reopened = open(&package).unwrap();
        assert_eq!(reopened.undo_label(), None, "saved, not an open edit");

        // With the server gone: still offline and pinned, as JSON too.
        drop(server);
        let out = run_lines(&["offline", p, "--layer", &layer]);
        assert!(
            out[0].ends_with("sources pinned 1 files, 1230 bytes"),
            "{out:?}"
        );
        let json = run_lines(&["offline", p, "--layer", &layer, "--json"]);
        let report: serde_json::Value = serde_json::from_str(&json[0]).unwrap();
        assert_eq!(report["ready"], true);
        assert_eq!(report["layers"][0]["source_pinning"]["state"], "pinned");
        assert!(!reopened.render_png(64, 64).unwrap().is_empty());
    }

    /// #778: the area choices parse (bounds across 180° included), plan
    /// offline with the requested area's size, and refuse arguments their
    /// area does not read; `add --plan` refuses them too.
    #[test]
    fn catalog_cli_parses_area_choices() {
        assert_eq!(
            parse_lonlat_bounds("170,-20,-170,-10").unwrap(),
            carto_session::GeographicBounds {
                west: 170.0,
                south: -20.0,
                east: -170.0,
                north: -10.0
            }
        );
        assert!(parse_lonlat_bounds("1,2,3").is_err());
        assert!(parse_lonlat_bounds("1,2,3,inf").is_err());
        assert_eq!(
            parse_line("-110.7,43.5; -110.6,43.6").unwrap().0,
            vec![[-110.7, 43.5], [-110.6, 43.6]]
        );
        assert!(parse_line("1,2,3").is_err());
        let f = parse_feature("4d1c-aa:7").unwrap();
        assert_eq!((f.layer_id.as_str(), f.feature_id), ("4d1c-aa", 7));
        assert!(parse_feature("4d1c").is_err() && parse_feature(":3").is_err());

        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("m.bcarto");
        Session::new("Catalog").save_package(&package).unwrap();
        let p = package.to_str().unwrap();
        let id = "natural-earth.ne_10m_populated_places";
        let out = run_lines(&[
            "plan",
            p,
            id,
            "--area",
            "route-corridor",
            "--line",
            "-110.7,43.5;-110.7,43.6",
            "--distance",
            "1000",
            "--area-rule",
            "clip",
        ]);
        assert!(
            out[2].starts_with("area route_corridor 1000 m (2 vertices) -110.71"),
            "{out:?}"
        );
        assert!(out[3].starts_with("area_km2 ≈ 2"), "{out:?}");
        assert_eq!(out[4], "area_rule clip (features cut to the area)");
        let blocked = run_lines(&[
            "plan",
            p,
            id,
            "--area",
            "typed-bounds",
            "--bounds",
            "170,-20,-170,-10",
        ]);
        let verdict = blocked.last().unwrap();
        assert!(
            verdict.starts_with("acquirable no: ")
                && verdict.contains("plan 170…180 and -180…-170"),
            "{blocked:?}"
        );
        let typed = run_lines(&[
            "plan",
            p,
            id,
            "--area",
            "typed-bounds",
            "--bounds=-110.9,43.4,-110.6,43.6",
        ]);
        assert!(
            typed[2].starts_with("area typed_bounds -110.900000,43.400000"),
            "{typed:?}"
        );
        let open = |p: &Path| crate::open_cli_session_in(p, None);
        for args in [
            vec!["plan", p, id, "--bounds", "1,2,3,4"],
            vec!["plan", p, id, "--area", "typed-bounds"],
            vec!["plan", p, id, "--area", "route-corridor"],
            vec![
                "plan",
                p,
                id,
                "--area",
                "selected-polygon",
                "--line",
                "1,2;3,4",
            ],
            vec![
                "plan",
                p,
                id,
                "--area",
                "typed-bounds",
                "--bounds",
                "1,2,3,4",
                "--distance",
                "9",
            ],
        ] {
            assert!(lines(action(&args), open).is_err(), "{args:?}");
        }
        let error = lines(
            action(&["add", p, "--plan", "-", "--bounds", "1,2,3,4"]),
            open,
        )
        .unwrap_err();
        assert!(
            error.to_string().contains("not read with --plan"),
            "{error}"
        );
    }
}
