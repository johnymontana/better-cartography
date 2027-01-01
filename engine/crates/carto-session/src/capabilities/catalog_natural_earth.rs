use super::prelude::*;

pub(super) const ROWS: &[Capability] = &[Capability {
    id: "catalog.natural_earth.get",
    version: 1,
    domain: Domain::Catalog,
    kind: Kind::Inspect,
    summary: "Compare Natural Earth scales and per-layer editions for intended ground and print widths. Explain unavailable variants without changing the boundary viewpoint. Offline, no job or change.",
    arguments: &[arg(
        "request",
        ValueType::Json {
            schema: "catalog.schema.json#/$defs/NaturalEarthRequest",
        },
        Unit::None,
        "Theme, ground_width_km and print_width_mm. Optional scale_millions is 110, 50 or 10. For countries require explicit boundary de_facto, iso or united_kingdom.",
    )],
    result: ValueType::Json {
        schema: "catalog.schema.json#/$defs/NaturalEarthComparison",
    },
    availability: Availability::Implemented,
    effect: Effect::Inspect,
    prerequisites: &[],
    cancellable: false,
    undoable: false,
    owner: "#1148",
    tests: &[
        "catalog_natural_earth_policy_and_shared_fixtures",
        "catalog_ffi_natural_earth_round_trips",
        "catalog_cli_natural_earth_round_trips",
    ],
    bindings: Bindings {
        session: &["Session.catalog_natural_earth_compare"],
        ffi: &["Engine.catalog_natural_earth_compare"],
        cli: &["catalog natural-earth"],
        native: &["CatalogNaturalEarthView"],
    },
}];
