# Test data

Small fixtures are committed. Larger public datasets are fetched by
`fetch.sh` into gitignored directories:

- `natural-earth/` — Natural Earth 1:110m vectors (public domain), from the
  `nvkelso/natural-earth-vector` GitHub mirror.

Terrain fixtures and explicit opt-in DEM recipes are documented in
[terrain/README.md](terrain/README.md). Their small analytical self-tests are
offline; downloaded sources and generated references use `downloads/terrain/`.
