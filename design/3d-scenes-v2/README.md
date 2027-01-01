# 3D scenes v2 · Tetons study

Open [index.html](index.html) from disk. Select the 25° east view at 2× and then the west view at 2×. The hidden share of mapped lake cells changes from 0.60% to 23.05%. Compare both with the overhead and plan-oblique controls. These are six static illustrations, not a live renderer. Metrics count projected grid samples hidden by nearer terrain in the crop. The figures neither predict observer visibility nor establish user demand.

See the [product package](../../docs/design/3d-scenes/README.md) and [research methods](../../docs/design/3d-scenes/research.pdf) pp. 2–3, 15. The next decision is whether authors can keep every required feature visible through revision. Use the two project proofs and a permissioned user brief. No customer files or user observations are included.

## Source and repeatability

The illustrations use U.S. Geological Survey 3DEP tile n44w111 and selected USGS National Hydrography Dataset features from HU8 17040101 and 17040103, U.S. public domain. The [fixture manifest](../../testdata/tetons/sources.json) records the source and license details. Retrieve the full tile explicitly from its pinned source or use a verified local copy. The study uses a 25 m grid rather than the app sample's window. No input imagery from a drone is included.

From the repository root with GDAL CLI tools, NumPy, SciPy and Pillow available, run the offline example with a **new** output directory outside the repository.

```sh
python3 design/3d-scenes-v2/reference.py /path/to/USGS_1_n44w111.tif /path/to/new-directory
```

The script produces projected rasters, the measures above, a reference GLB and coordinate metadata. This is a fixture generator. Never use the generator as the independent oracle for the application writer. Import the GLB in Blender, frame the object and set the far clipping plane to at least 120,000 m. At 1×, verify 393,216 vertices, 783,874 triangles, one UV set and dimensions 25,550 × 38,350 m before comparing the projection. The open mesh has baked relief, no type and no solid base. For the original view, use a 40 km orthographic width, look west at 25° down and target about 450 m above the local origin. Source and model files stay out of Git.
