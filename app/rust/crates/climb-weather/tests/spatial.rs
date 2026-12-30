use climb_weather::{
    coverage::{Coverage, PNW_V1, track_coverage},
    spatial::{
        GridPosition, SnodasGrid, haversine_m, hrrr_grid, hrrr_grid_lat_lon, hrrr_grid_position,
        nearest_hrrr_cell,
    },
};

const WINDOW_GOLDEN: &str =
    include_str!("../../../fixtures/contracts/weather-window-requests-v1.json");

#[test]
fn haversine_matches_known_distances() {
    assert_eq!(haversine_m(47.0, -121.0, 47.0, -121.0), 0.0);
    let degree = haversine_m(0.0, 0.0, 1.0, 0.0);
    assert!((degree - 111_195.0).abs() < 5.0, "{degree}");
    let symmetric = haversine_m(46.0, -122.0, 47.5, -120.5);
    assert!((symmetric - haversine_m(47.5, -120.5, 46.0, -122.0)).abs() < 1e-6);
}

#[test]
fn hrrr_grid_corners_match_the_published_corner_points() {
    let first = hrrr_grid_position(21.138, -122.72).unwrap();
    assert!(first.i.abs() < 0.5 && first.j.abs() < 0.5, "{first:?}");
    let last = hrrr_grid_position(47.8424, -60.9157).unwrap();
    assert!(
        (last.i - 1_798.0).abs() < 0.5 && (last.j - 1_058.0).abs() < 0.5,
        "{last:?}"
    );
    let first_cell = nearest_hrrr_cell(21.138, -122.72).unwrap();
    assert_eq!((first_cell.i, first_cell.j, first_cell.cell_id), (0, 0, 0));
    assert!(first_cell.distance_m < 1_500.0);
    let last_cell = nearest_hrrr_cell(47.8424, -60.9157).unwrap();
    assert_eq!((last_cell.i, last_cell.j), (1_798, 1_058));
    assert_eq!(
        last_cell.cell_id,
        (hrrr_grid::NX * hrrr_grid::NY - 1) as u64
    );
    assert!(last_cell.distance_m < 1_500.0);
}

#[test]
fn hrrr_projection_round_trips_and_cell_centres_are_within_half_a_cell() {
    for i in [0.0, 1.0, 450.5, 899.0, 1_200.25, 1_798.0] {
        for j in [0.0, 10.0, 529.75, 800.0, 1_058.0] {
            let (lat, lon) = hrrr_grid_lat_lon(GridPosition { i, j });
            let back = hrrr_grid_position(lat, lon).unwrap();
            assert!((back.i - i).abs() < 1e-6 && (back.j - j).abs() < 1e-6);
        }
    }
    for lat in [42.0, 44.25, 46.8523, 48.9] {
        for lon in [-124.9, -121.7603, -116.2, -111.0] {
            let cell = nearest_hrrr_cell(lat, lon).unwrap();
            assert!(cell.distance_m <= 3_000.0_f64.hypot(3_000.0) / 2.0 + 50.0);
            let (centre_lat, centre_lon) = hrrr_grid_lat_lon(GridPosition {
                i: cell.i as f64,
                j: cell.j as f64,
            });
            assert_eq!(nearest_hrrr_cell(centre_lat, centre_lon).unwrap(), {
                let mut same = cell;
                same.distance_m = nearest_hrrr_cell(centre_lat, centre_lon)
                    .unwrap()
                    .distance_m;
                same
            });
            assert_eq!(cell.cell_id, (cell.j * hrrr_grid::NX + cell.i) as u64);
        }
    }
}

#[test]
fn points_outside_the_hrrr_grid_have_no_cell() {
    for (lat, lon) in [
        (10.0, -100.0),
        (60.0, -150.0),
        (35.0, 10.0),
        (-30.0, -97.5),
        (f64::NAN, -100.0),
        (40.0, f64::INFINITY),
        (90.0, -97.5),
    ] {
        assert!(nearest_hrrr_cell(lat, lon).is_none(), "{lat} {lon}");
    }
}

fn synthetic_grid() -> SnodasGrid {
    SnodasGrid {
        rows: 3_351,
        columns: 6_935,
        west_deg: -124.733_75,
        north_deg: 52.875,
        x_resolution_deg: 0.008_333_333_333_333,
        y_resolution_deg: 0.008_333_333_333_333,
    }
}

#[test]
fn snodas_cells_follow_the_header_origin_and_spacing() {
    let grid = synthetic_grid();
    let first = grid.cell(52.874, -124.733).unwrap();
    assert_eq!((first.row, first.column, first.cell_id), (0, 0, 0));
    let last = grid.cell(24.952, -66.943).unwrap();
    assert_eq!((last.row, last.column), (3_350, 6_934));
    assert_eq!(last.cell_id, 3_351 * 6_935 - 1);
    let inside = grid.cell(46.8523, -121.7603).unwrap();
    assert!(inside.distance_m < 700.0);
    assert!(grid.cell(53.0, -120.0).is_none());
    assert!(grid.cell(45.0, -125.0).is_none());
    assert!(grid.cell(24.0, -100.0).is_none());
    assert!(grid.cell(45.0, -60.0).is_none());
    assert!(grid.cell(f64::NAN, -100.0).is_none());
}

#[test]
fn pnw_v1_bounds_match_the_shared_golden_values() {
    let golden: serde_json::Value = serde_json::from_str(WINDOW_GOLDEN).unwrap();
    let bounds = &golden["pnw_v1_bounds"];
    assert_eq!(bounds["south_deg"].as_f64().unwrap(), PNW_V1.south_deg);
    assert_eq!(bounds["north_deg"].as_f64().unwrap(), PNW_V1.north_deg);
    assert_eq!(bounds["west_deg"].as_f64().unwrap(), PNW_V1.west_deg);
    assert_eq!(bounds["east_deg"].as_f64().unwrap(), PNW_V1.east_deg);
}

#[test]
fn track_coverage_is_outside_when_any_point_leaves_pnw_v1() {
    assert_eq!(
        track_coverage(&[
            (46.85, -121.76),
            (47.5, -121.7),
            (41.5, -125.3),
            (49.5, -110.5)
        ]),
        Coverage::Inside
    );
    for outside in [
        (41.49, -121.0),
        (49.51, -121.0),
        (45.0, -125.31),
        (45.0, -110.49),
    ] {
        assert_eq!(
            track_coverage(&[(46.85, -121.76), outside]),
            Coverage::Outside
        );
    }
    assert_eq!(track_coverage(&[(f64::NAN, -121.0)]), Coverage::Outside);
    assert_eq!(track_coverage(&[(39.7, -105.0)]), Coverage::Outside);
}
