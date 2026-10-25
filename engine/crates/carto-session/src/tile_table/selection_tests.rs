//! #273 selection checks: another tile set's snapshot, a clock that went
//! back before a refetch, and selections larger than one agent call.

use carto_data::tiles::{TileBudget, XyzFetcher};
use carto_testkit::catalog::server::{Fault, Resource};

use super::tests::{BIG, Fixture, coord, serve, spec, stale, tile_bytes};
use super::*;
use crate::TileUrl;

/// Two tile sets with a `water` source layer share fids (a fid hashes the
/// tile, the source layer name and the index): the other set's snapshot is
/// refused at `/snapshot_id` by resolve and zoom, never reconciled with
/// this layer's features, and the view does not move. The session resolves
/// more than [`TILE_SELECTION_MAX_IDS`] fids (the agent and the CLI cap).
#[test]
fn another_tile_sets_snapshot_is_refused_by_selection() {
    let Some(mut f) = Fixture::new() else { return };
    let other_template = f.server.url("/b/{z}/{x}/{y}.pbf");
    let other = f
        .session
        .add_vector_tile_layer(spec(&other_template, "water"))
        .unwrap()
        .id;
    let other_table = TileUrl::Xyz(other_template.clone()).table_name();
    assert_ne!(other_table, f.table);
    let c = coord(1, 0, 0);
    serve(&f.server, c, "t1");
    f.server.script(
        "/b/1/0/0.pbf",
        vec![Fault::Ok(Resource::new(
            tile_bytes(c, "b1"),
            "\"b1\"",
            "application/x-protobuf",
        ))],
    );
    f.fetch(c, BIG);
    let keep = Vec::new;
    let fetcher = XyzFetcher::new(&other_template).unwrap();
    f.session
        .db
        .as_ref()
        .unwrap()
        .fetch_tile_within(
            &other_table,
            c,
            &fetcher,
            &TileBudget {
                max_rows: BIG,
                keep: &keep,
            },
        )
        .unwrap();
    let mine = f.zoom(&f.water, 1);
    let theirs = f.zoom(&other, 1);
    let lake = carto_data::tiles::feature_id(c, "water", 0);
    // The same fid is a feature of both layers.
    assert_eq!(
        f.session
            .resolve_tile_features(&other, &theirs.snapshot_id, &[lake])
            .unwrap()
            .current,
        [lake]
    );
    let refusal = |r: Result<TileSelectionResolution, SessionError>| match r {
        Err(SessionError::Validation(p)) => {
            assert_eq!(
                (p[0].path.as_str(), p[0].code.as_str()),
                ("/snapshot_id", "stale")
            );
            p[0].message.clone()
        }
        other => panic!("not refused: {other:?}"),
    };
    let message = refusal(
        f.session
            .resolve_tile_features(&other, &mine.snapshot_id, &[lake]),
    );
    assert!(message.contains("this snapshot is of “water”"), "{message}");
    let view = f.session.project.view.extent;
    let revision = f.session.revision();
    refusal(
        f.session
            .zoom_to_tile_features(&other, &mine.snapshot_id, &[lake]),
    );
    assert_eq!(f.session.project.view.extent, view);
    assert_eq!(f.session.revision(), revision);
    // More ids than one agent call takes, in one session call.
    let mut many: Vec<i64> = (1..=TILE_SELECTION_MAX_IDS as i64 + 500).collect();
    many.push(lake);
    let r = f
        .session
        .zoom_to_tile_features(&f.water, &mine.snapshot_id, &many)
        .unwrap();
    assert_eq!(r.current, [lake]);
    assert_eq!(r.stale.len(), TILE_SELECTION_MAX_IDS + 500);
    assert!(r.zoomed);
}

/// The wall clock going back (a DST fall-back, a package reopened further
/// west) before a tile is fetched again never makes the refetched feature
/// current for the snapshot taken before: a stored tile is always later
/// than every cached one.
#[test]
fn a_refetch_after_the_clock_went_back_is_stale() {
    let Some(f) = Fixture::new() else { return };
    for c in [coord(1, 0, 0), coord(1, 1, 0), coord(1, 0, 1)] {
        serve(&f.server, c, "t1");
    }
    f.fetch(coord(1, 0, 0), BIG);
    f.fetch(coord(1, 1, 0), BIG);
    // As if both were stored an hour ahead of this clock.
    f.session
        .db
        .as_ref()
        .unwrap()
        .execute_batch(&format!(
            "UPDATE \"{}_fetched\" SET fetched_at = fetched_at + INTERVAL 1 HOUR",
            f.table
        ))
        .unwrap();
    let old = f.zoom(&f.water, 1);
    let page = f.page(&f.water, &old.snapshot_id).unwrap();
    let changed = page.rows[0].feature_id;
    assert_eq!(f.fetch(coord(1, 0, 1), 6).evicted, [coord(1, 0, 0)]);
    serve(&f.server, coord(1, 0, 0), "t2");
    assert_eq!(f.fetch(coord(1, 0, 0), 6).evicted, [coord(1, 1, 0)]);
    let r = f
        .session
        .resolve_tile_features(&f.water, &old.snapshot_id, &[changed])
        .unwrap();
    assert_eq!(r.stale, [changed], "{r:?}");
    assert!(
        r.features[0]
            .reason
            .as_deref()
            .unwrap()
            .contains("fetched again"),
        "{r:?}"
    );
    stale(f.page(&f.water, &old.snapshot_id));
}
