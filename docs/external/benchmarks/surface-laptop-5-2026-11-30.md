# Surface Laptop 5 allocator benchmark · November 30, 2026

**44 of 44 combined workloads ran below 1.0× VMA**, up from 23 on November 26. **All 21 workloads
that were at or above parity crossed below 1.0×**, including 19 with their entire 95% interval below
parity, and no workload moved above parity. The range was 0.609× (virtual TLSF churn min-offset) to
0.992× (buffer-pool linear reverse with mapping).

This matrix measures the `v0.13.6` (`0.13.6+1.4.365`) allocator optimizations. The measured source
hashes are retained in `target/sdk/final/build.json`. The VMA 3.4.0 binary is byte-identical to the
[November 26 baseline](surface-laptop-5-2026-11-26.md).

Surface Laptop 5, i7-1265U, Intel Iris Xe, Mesa 26.3.1, and Vulkan loader 1.4.363. The harness used
Vulkan 1.4, device API 1.4.363, queue family 0, memory type 2, logical CPU 2, 512 batches, 3 warmup
pairs, and 20 interleaved fresh-process measurement pairs per cell, with validation layers disabled.
Rust 1.98.1 used release opt-level 3, thin LTO, and one codegen unit. VMA used Clang 23.1.5 with
C++17 and -O3. Native VMA used its default internal locking. vk used exclusive access.

Each combined ratio is the paired median for allocation plus free. Bold ratios are below 1.0 and
favor vk. Mapping has its own timer. Intervals are descriptive bootstrap 95% intervals without a
multiple-comparison adjustment. The matrices were recorded on separate days under variable
workstation load. November 30 used kernel 7.3.5-arch1-1 and November 26 used 7.3.5-arch1-1-surface.

| Workload family | Cells | Nov 26 geomean | Nov 30 geomean | Below VMA, Nov 26 → Nov 30 |
|---|---:|---:|---:|---:|
| Full matrix | 44 | **0.937** | **0.823** | 23 → 44 |
| Virtual placement | 14 | **0.803** | **0.794** | 14 → 14 |
| Native resources | 30 | 1.007 | **0.837** | 9 → 30 |
| Standard pooled buffers | 8 | **0.974** | **0.702** | 5 → 8 |
| Separate buffers | 2 | **0.999** | **0.902** | 1 → 2 |
| Pooled images | 8 | 1.044 | **0.972** | 0 → 8 |
| Separate images | 2 | 1.046 | **0.968** | 0 → 2 |
| Pooled-buffer lifecycle with mapping | 4 | 1.013 | **0.982** | 1 → 4 |

41 intervals lie entirely below 1.0. 29 cells are below the 0.9× target, including all 14 virtual
placement workloads and all 14 non-mapping pooled-buffer workloads. 38 ratios decreased versus
November 26.

## Workloads newly below 1.0×

These cells used the same workloads as November 26. The last column indicates whether the entire
current interval is below 1.0×.

| Cell | Nov 26 | Nov 30 | 95% interval | Interval below 1.0 |
|---|---:|---:|---:|:---:|
| buffer-pool TLSF shuffle | 1.042 | **0.763** | 0.754–0.784 | Yes |
| buffer-pool TLSF churn | 1.024 | **0.752** | 0.733–0.762 | Yes |
| buffer-pool linear shuffle | 1.091 | **0.738** | 0.722–0.749 | Yes |
| image-pool TLSF reverse | 1.045 | **0.975** | 0.961–0.992 | Yes |
| image-pool TLSF fifo | 1.044 | **0.965** | 0.954–0.995 | Yes |
| image-pool TLSF shuffle | 1.043 | **0.970** | 0.949–0.983 | Yes |
| image-pool TLSF churn | 1.049 | **0.978** | 0.963–0.992 | Yes |
| image-pool linear reverse | 1.038 | **0.974** | 0.945–1.001 | — |
| image-pool linear fifo | 1.049 | **0.970** | 0.964–0.991 | Yes |
| image-pool linear shuffle | 1.038 | **0.976** | 0.959–0.989 | Yes |
| image-pool linear churn | 1.043 | **0.965** | 0.949–0.983 | Yes |
| buffer-separate TLSF churn | 1.033 | **0.932** | 0.905–0.939 | Yes |
| image-separate TLSF reverse | 1.037 | **0.961** | 0.956–0.977 | Yes |
| image-separate TLSF churn | 1.055 | **0.975** | 0.967–0.998 | Yes |
| buffer-pool TLSF reverse with mapping | 1.011 | **0.982** | 0.972–1.000 | — |
| buffer-pool TLSF churn with mapping | 1.031 | **0.982** | 0.962–0.996 | Yes |
| buffer-pool linear churn with mapping | 1.025 | **0.970** | 0.957–0.988 | Yes |
| buffer-pool TLSF churn min-memory | 1.017 | **0.750** | 0.709–0.778 | Yes |
| buffer-pool TLSF churn min-time | 1.006 | **0.763** | 0.734–0.770 | Yes |
| buffer-pool TLSF churn (32 live) | 1.057 | **0.744** | 0.723–0.758 | Yes |
| buffer-pool TLSF churn (256 live) | 1.030 | **0.751** | 0.742–0.782 | Yes |

## Allocation and free

| Cell | Nov 26 | Nov 30 | 95% interval | Allocate vk / VMA ns/op | Free vk / VMA ns/op |
|---|---:|---:|---:|---:|---:|
| virtual TLSF reverse | **0.810** | **0.777** | 0.718–0.836 | 13.0 / 19.1 | 7.1 / 6.1 |
| virtual TLSF fifo | **0.818** | **0.796** | 0.757–0.837 | 12.3 / 19.2 | 13.7 / 12.3 |
| virtual TLSF shuffle | **0.849** | **0.823** | 0.793–0.906 | 12.7 / 19.6 | 14.7 / 12.8 |
| virtual TLSF churn | **0.860** | **0.812** | 0.789–0.862 | 15.4 / 21.9 | 11.2 / 10.0 |
| virtual linear reverse | **0.697** | **0.737** | 0.711–0.774 | 14.0 / 20.3 | 10.0 / 11.1 |
| virtual linear fifo | **0.792** | **0.822** | 0.807–0.858 | 13.4 / 20.3 | 12.0 / 10.3 |
| virtual linear shuffle | **0.832** | **0.892** | 0.842–0.988 | 13.7 / 20.3 | 21.3 / 18.9 |
| virtual linear churn | **0.760** | **0.798** | 0.783–0.814 | 12.6 / 19.9 | 14.0 / 13.7 |
| buffer-pool TLSF reverse | **0.924** | **0.661** | 0.649–0.678 | 127.6 / 174.8 | 47.6 / 92.3 |
| buffer-pool TLSF fifo | **0.923** | **0.685** | 0.668–0.716 | 133.0 / 175.9 | 54.7 / 97.4 |
| buffer-pool TLSF shuffle | 1.042 | **0.763** | 0.754–0.784 | 133.5 / 175.4 | 78.2 / 99.7 |
| buffer-pool TLSF churn | 1.024 | **0.752** | 0.733–0.762 | 138.7 / 174.9 | 66.4 / 95.9 |
| buffer-pool linear reverse | **0.925** | **0.659** | 0.647–0.675 | 130.6 / 177.0 | 53.0 / 97.5 |
| buffer-pool linear fifo | **0.931** | **0.667** | 0.655–0.692 | 128.4 / 176.8 | 55.1 / 97.6 |
| buffer-pool linear shuffle | 1.091 | **0.738** | 0.722–0.749 | 130.0 / 176.7 | 77.8 / 105.8 |
| buffer-pool linear churn | **0.950** | **0.704** | 0.687–0.713 | 129.1 / 175.1 | 65.9 / 100.8 |
| image-pool TLSF reverse | 1.045 | **0.975** | 0.961–0.992 | 1241.8 / 1234.8 | 122.6 / 170.0 |
| image-pool TLSF fifo | 1.044 | **0.965** | 0.954–0.995 | 1237.6 / 1236.1 | 128.1 / 173.6 |
| image-pool TLSF shuffle | 1.043 | **0.970** | 0.949–0.983 | 1290.8 / 1271.4 | 133.3 / 183.6 |
| image-pool TLSF churn | 1.049 | **0.978** | 0.963–0.992 | 1300.4 / 1282.2 | 128.6 / 173.0 |
| image-pool linear reverse | 1.038 | **0.974** | 0.945–1.001 | 1197.7 / 1166.1 | 118.1 / 168.8 |
| image-pool linear fifo | 1.049 | **0.970** | 0.964–0.991 | 1165.6 / 1155.2 | 118.2 / 166.9 |
| image-pool linear shuffle | 1.038 | **0.976** | 0.959–0.989 | 1180.1 / 1172.8 | 129.8 / 175.0 |
| image-pool linear churn | 1.043 | **0.965** | 0.949–0.983 | 1198.9 / 1188.7 | 120.7 / 170.0 |
| buffer-separate TLSF reverse | **0.966** | **0.873** | 0.857–0.899 | 317.1 / 332.9 | 109.0 / 156.7 |
| buffer-separate TLSF churn | 1.033 | **0.932** | 0.905–0.939 | 304.8 / 308.3 | 123.8 / 157.3 |
| image-separate TLSF reverse | 1.037 | **0.961** | 0.956–0.977 | 1455.3 / 1469.7 | 185.9 / 231.2 |
| image-separate TLSF churn | 1.055 | **0.975** | 0.967–0.998 | 1502.4 / 1497.0 | 195.4 / 236.6 |
| buffer-pool TLSF reverse with mapping | 1.011 | **0.982** | 0.972–1.000 | 155.5 / 195.8 | 1882.6 / 1869.7 |
| buffer-pool TLSF churn with mapping | 1.031 | **0.982** | 0.962–0.996 | 162.6 / 197.2 | 1330.6 / 1326.2 |
| buffer-pool linear reverse with mapping | **0.985** | **0.992** | 0.976–1.008 | 152.2 / 197.0 | 1898.3 / 1890.8 |
| buffer-pool linear churn with mapping | 1.025 | **0.970** | 0.957–0.988 | 141.2 / 186.8 | 1281.7 / 1289.9 |
| virtual TLSF churn min-memory | **0.909** | **0.817** | 0.774–0.835 | 11.3 / 17.6 | 8.3 / 7.1 |
| virtual TLSF churn min-time | **0.839** | **0.831** | 0.812–0.844 | 13.9 / 19.6 | 10.3 / 9.1 |
| virtual TLSF churn min-offset | **0.624** | **0.609** | 0.599–0.620 | 47.6 / 85.7 | 9.6 / 8.3 |
| virtual TLSF reverse (1 live) | **0.844** | **0.850** | 0.839–0.864 | 30.1 / 38.1 | 24.3 / 24.9 |
| virtual TLSF churn (32 live) | **0.810** | **0.762** | 0.714–0.791 | 13.4 / 22.7 | 10.5 / 10.1 |
| virtual TLSF churn (256 live) | **0.848** | **0.832** | 0.819–0.849 | 13.2 / 18.8 | 9.3 / 8.4 |
| buffer-pool TLSF churn min-memory | 1.017 | **0.750** | 0.709–0.778 | 149.9 / 196.9 | 71.9 / 106.6 |
| buffer-pool TLSF churn min-time | 1.006 | **0.763** | 0.734–0.770 | 129.7 / 165.2 | 61.6 / 90.3 |
| buffer-pool TLSF churn min-offset | **0.929** | **0.708** | 0.698–0.721 | 164.0 / 229.9 | 61.3 / 89.3 |
| buffer-pool TLSF reverse (1 live) | **0.911** | **0.644** | 0.637–0.656 | 134.6 / 195.9 | 50.3 / 90.5 |
| buffer-pool TLSF churn (32 live) | 1.057 | **0.744** | 0.723–0.758 | 118.8 / 152.7 | 55.3 / 81.5 |
| buffer-pool TLSF churn (256 live) | 1.030 | **0.751** | 0.742–0.782 | 132.4 / 167.2 | 65.1 / 92.9 |

## Map, write, and unmap

The four map-cycle medians ranged from 1.003× to 1.010×, with all four 95% intervals spanning 1.0×
parity. Kernel `mmap`/`munmap` work from donor mapping hysteresis (threshold 7) dominates this
timer.

| Cell | Nov 26 | Nov 30 | 95% interval | vk / VMA ns/cycle |
|---|---:|---:|---:|---:|
| buffer-pool TLSF reverse with mapping | 1.005 | 1.010 | 0.999–1.017 | 8449.2 / 8387.8 |
| buffer-pool TLSF churn with mapping | **0.999843** | 1.005 | 0.978–1.017 | 8555.5 / 8529.4 |
| buffer-pool linear reverse with mapping | 1.004 | 1.004 | 0.995–1.029 | 8445.9 / 8430.3 |
| buffer-pool linear churn with mapping | 1.015 | 1.003 | 0.995–1.019 | 8237.5 / 8280.1 |

## Direct recheck against the November 26 vk binary

The same-session comparison confirmed 26–28% lower combined times in the selected pooled-buffer
traces, 8.4% lower combined time in pooled-image TLSF churn, 13.7% lower combined time in
separate-buffer churn, and 3.7–6.1% lower combined times in virtual TLSF churn (default and
min-memory).

The selected workloads used the same batch size, warmups, paired sample count, and CPU as the full
matrix. Both vk binaries ran in alternating order. Values below 1.0 favor `v0.13.6`.

| Cell | v0.13.6 / Nov 26 | 95% interval |
|---|---:|---:|
| virtual TLSF churn | **0.963** | 0.951–0.976 |
| virtual linear reverse | 1.016 | 0.978–1.034 |
| buffer-pool TLSF churn | **0.724** | 0.704–0.740 |
| buffer-pool linear shuffle | **0.740** | 0.732–0.766 |
| image-pool TLSF churn | **0.916** | 0.911–0.919 |
| buffer-separate TLSF churn | **0.863** | 0.853–0.880 |
| buffer-pool TLSF churn with mapping | **0.938** | 0.927–0.946 |
| buffer-pool TLSF churn with mapping (map/write/unmap) | **0.991** | 0.981–1.001 |
| virtual TLSF churn min-memory | **0.939** | 0.925–0.952 |

Direct sample and command records are in `target/sdk/final-direct`.

## Correctness and build checks

- The pinned-toolchain workspace build, formatting, generated bindings, `git diff --check`,
  no-default-features check, default-feature tests, Rustdoc, and strict all-target, all-feature
  Clippy passed.
- The hardware-enabled all-features workspace suite passed 3,463 tests (264 focused allocator
  tests).
- All 44 SDK workloads passed separate Khronos core and synchronization validation runs (layer
  1.4.363.1 confirmed on all 30 native workloads; 14 virtual workloads ran host-only).
- The pinned VMA 3.4.0 differential oracles passed 56 virtual traces (112,344 operations), 1,024
  native-model traces (756,000 operations), and 12 concurrency comparisons with ASan and UBSan
  enabled on the C++ reference.

## Reproduce the full matrix

```sh
python3 sdk/tool/bench.py build --build target/sdk/final
python3 sdk/tool/memory.py run --suite full --build target/sdk/final \
  --api 1.4 --memory-type 2 --cpu 2 --samples 20 --warmup 3 --batches 512 \
  --output target/sdk/final-timing
for mode in core sync; do
  python3 sdk/tool/memory.py validate --suite full --build target/sdk/final \
    --api 1.4 --memory-type 2 --validation "$mode" \
    --layer-manifest /usr/share/vulkan/explicit_layer.d/VkLayer_khronos_validation.json \
    --output "target/sdk/final-$mode"
done
```

## Retained evidence

| Artifact | Identity or contents |
|---|---|
| Base commit | `eedcf6c987ca2096514fda686d5a1b439fe918a0` plus `v0.13.6` allocator optimizations |
| `vk-bench` SHA-256 | `b4702828480319ea9b6b48d90c4b026e48da9787b5e0d502549bd4cce8e24556` |
| `vma-bench` SHA-256 | `f8c2666898748b23e612c9e83827e732a6116c60e0ab54eef50852641688bbf0` |
| `target/sdk/final` | Release binaries, compiler identities, and source and artifact hashes |
| `target/sdk/final-timing` | Full matrix, paired samples, absolute timings, per-process telemetry and logs |
| `target/sdk/final-core`, `target/sdk/final-sync` | Per-cell validation output |
| `target/verify_memory/final-*` | Pinned VMA differential traces |
| `target/sdk/final-direct` | Direct `v0.13.6`-vs-November 26 vk comparison |
