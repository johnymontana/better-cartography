# Executor qualification

From `engine/`, build once, then run on an otherwise idle machine:

```sh
cargo bench -p carto-terrain --bench executor --no-run
cargo bench -p carto-terrain --bench executor -- --test --backend metal
cargo bench -p carto-terrain --bench executor -- --backend cpu
cargo bench -p carto-terrain --bench executor -- --backend metal
```

`--test` is a 128×128 actual-GPU smoke run. The regular run streams 10000×10000
analytic elevation cells through LegacyHornLambertV0 and ShadeToColorV1 using
400 output tiles (512×512 maximum) and a 256 MiB caller budget. It allocates no
full DEM or RGBA image. `metal` refuses fallback; JSON reports actual node counts.
Source is an absolute-coordinate analytic function, not native raster read/warp.

Streaming elapsed starts after plan/device/pipeline construction. Node wall time
includes allocation, setup, waits and readback; GPU timestamps cover only submitted
compute. CPU node time includes its output allocation. Upload/readback describe
copies between Rust arrays and shared Metal buffers; shared memory does not make
those distinct allocations free. Sink time computes a streaming checksum. The
ledger covers live terrain buffers, retained tiles and bookkeeping; device/runtime
baselines and physical process footprint are different measurements.

## Observed qualification, 2026-10-11

Apple M3 Max, Mac15,8, 16 logical CPUs, 64 GiB RAM; macOS 27.0.1 (26A434).
Optimized Cargo bench profile. One small Metal warm-up followed by **one sample
per backend**, with other builds and native UI activity paused. These observations
are not p50/p95 claims or the integrated #320 acceptance measurement.

| Stage / allocation | CPU | RequireMetal |
|---|---:|---:|
| Streaming elapsed | 7.347606 s | 1.633274 s |
| Source generation | 0.417433 s | 0.415211 s |
| Node wall time | 6.860714 s | 1.149085 s |
| CPU node execution | 6.520520 s | 0 |
| Upload | 0 | 0.191941 s |
| GPU compute timestamps | 0 | 0.044139 s |
| Readback | 0 | 0.147524 s |
| Output checksum sink | 0.068839 s | 0.068542 s |
| Peak leased terrain bytes | 6,303,744 | 12,595,200 |
| Budget bytes | 268,435,456 | 268,435,456 |
| Executed CPU / Metal nodes | 800 / 0 | 0 / 800 |
| Checksum | 70537303.43527949 | 70537302.25639832 |

The checksum accumulates 100M values; it is not a per-cell error measure. Actual
GPU-required tests compare values individually within 1e-4 and masks exactly.
Measured maximum differences were 2.3841858e-7 on the synthetic precision matrix,
1.7881393e-7 on the pinned Alps fixture and 1.1920929e-7 on the coast fixture.

An initial implementation called Objective-C `contents()` inside each mask-copy
iteration. Its Metal stream took 4.734808 s (1.624380 s upload, 1.647263 s readback).
Hoisting the stable addresses outside those loops preserved the exact checksum
and leased peak while removing that overhead. No shader or numeric change was
made for this comparison.

For context only, `/usr/bin/time -l` reported standalone process maximum resident
set sizes of 18,137,088 bytes (CPU) and 33,423,360 bytes (Metal), and peak physical
memory footprints of 13,779,424 and 193,561,224 bytes respectively. These are
different OS metrics and include runtime/driver effects absent from the lease
ledger. They do not establish whole-app memory use or a stable baseline. #320 must
measure the integrated app, native source I/O/warp, cold/warm behavior and repeated
samples before accepting its performance target.
