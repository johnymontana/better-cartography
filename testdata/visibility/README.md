# Visibility reference cases, version 1

These hand-constructed profiles, observer identities and expectations are original CC0-1.0 test data. They represent no real site, staffing record or coverage statistic. The literals in `analytical-v1.json` were fixed before implementing viewsheds.

## Constructing the DEMs

Repeat each five-value west-to-east profile across all five rows of its own north-up grid. NULL is a masked cell. Zero is valid ground elevation. The affine step is (+10, −10) metres. Column 0 of row 2 is centred at (500005, 200025). The probes connect cell centres in this row, including the first and last in-grid columns. Column −1 lies outside the dataset. The range comparison includes equality. Only the flat-Earth, cell-centre cases here use curvature coefficient zero. The real reference preset declares its own atmosphere.

For a 40 m sightline, compare intervening cell-centre elevations with the straight line from ground plus eye height to ground plus target height. A ridge at the midpoint is 4 m high. The low-to-ground ray there is 1 m high. Raising the eye to 10 m or the target to 8 m raises the ray at the ridge to 5 m. None of these comparisons depend on a floating-point grazing convention. A 39 m range excludes the endpoint. A ray across missing terrain has unknown visibility. An implementation that refuses the observer window before processing must return the documented missing-terrain diagnostic and publish no result. An observer outside the available DEM is rejected.

An international foot equals 0.3048 m exactly. The conversion tolerance accounts only for numeric representation. Missing height stays missing. Categorical expectations and counts are exact.

## Comparing networks

The observer key in each tuple is a physical site within one scenario. Two identical A records contribute once. B is a distinct site. `known_visible` is a lower bound when an eligible observer or its result is missing. A completed, deliberately empty scenario is a known empty set. An out-of-range site contributes zero within the reporting boundary; cells outside the reporting mask are excluded from statistics. In the overflow probe, create 300 distinct site IDs, each seeing the same cell. Summing 300 unit contributions must give 300.

Rows in the comparison matrix are historical coverage and columns are current coverage. Either unknown input leaves the comparison unresolved. The labels denote potential visibility; a historical operating network needs dated evidence for its selected episodes.
