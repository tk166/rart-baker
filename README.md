# rart-baker

### ART sampling defaults

`build` and `art` share the five-room website benchmark settings: interior surface
samples, per-triangle coplanarity checks, intersect visibility, and diffuse
fallback for empty specular columns. Sampling budgets, temperature and humidity
remain input parameters. For historical comparisons, `art` accepts
`--sampler raves --skip-coplanar per-patch --no-fill-empty-diffuse`.
Explicit CLI and environment overrides apply to `art`; `build` uses the shared settings.

[![License: GPL v3](https://img.shields.io/badge/License-GPLv3-blue.svg)](LICENSE)

**RART Baker** is the offline room acoustics baking CLI and Rust library in the RART ecosystem. It transforms 3D architectural meshes (`.obj`) and frequency-dependent surface absorption/scattering tables (`.csv`) into validated, portable `.sabundle` v1.1 acoustic assets ready for real-time rendering in **[rart-spatial-renderer](https://github.com/tk166/rart-spatial-renderer)**.

Built on **[rart-core](https://github.com/tk166/rart-core)** (`room` + `metrics` features only — the default production build never pulls renderer, HRTF, or head-tracking code).

## What It Includes

  - **Production Baking CLI (`rart-baker`, 13 subcommands)**:
  - `build` — typed end-to-end in-memory pipeline: preflight → ART → MoD-ART/EDC → `.sabundle` → QA gates → ISO 3382-1 report
  - `preflight` — machine-readable `MeshPreflightReport` JSON (watertightness, open/non-manifold edges, degenerates, signed volume, unit warnings) for `OBJ` / `GLB` / `glTF`
  - `--preset fast|full`, `--extra-elements`, `--face-materials`, `--progress-jsonl` — **sidecar contract for [`rart-ar`](https://github.com/tk166/rart-ar)** background baking (see below)
  - `inspect`, `repair`, `dedupe`, `cavity` — mesh geometry hygiene, vertex welding, coplanar clustering, and topological per-component inward-normal checks (closed-shell signed volume + 3-ray parity nesting depth for rooms with interior obstacles/suspended panels)
  - `art`, `modart`, `bake`, `from-raves` — standalone ART form-factor integration, sparse state-space pole/EDC extraction, and bundle packaging
  - `gate`, `report`, `stages` — 7-check bundle QA gatekeeper and structured ISO 3382-1 JSON/text reports (`BakeReport`)
- **Research & Benchmark Suite (`rart-eval`, `--features eval`)**:
  - Separate binary gated behind `--features eval` for reference-scene verification (BRAS CR2–CR4 / RS1–RS6, SRIRACHA SR/SRA), diffraction/ray-tracing comparisons, and analytic cross-checks.
- **Library API for GUI / CI Integration**:
  - `rart_baker::pipeline::build` / `build_from_parts` / `build_with_progress` (typed in-memory baking without temp directory glue; the last one takes a stage-progress callback)
  - `rart_baker::bake::bake` + `BakeRequest` / `BakePreset` (the whole sidecar flow: presets, element merge, leak probe, 6-band T20/T30/D50)
  - `rart_baker::{analyze_mesh_preflight, MeshPreflightReport, probe_leaks, merge_elements, apply_face_materials}` (the Phase 3B contract types)
  - `rart_baker::preflight::check` (structured geometry, patch-resolution, and material checks)
  - `rart_baker::{check_bundle, BakeReport}` (programmatic QA & ISO 3382-1 reporting)

> **Phase 3 Gate 2** (`tests/phase3b_gate2.rs`): a bare closed shoebox vs. the same room plus four
> broadband `AbsorberBlock` panels, both baked with `--preset fast`, asserts `escaped_rays == 0` for both,
> a physically plausible T20 drop across 500 Hz–4 kHz, a monotonic `--progress-jsonl` stream ending in
> `done`, and `.sabundle` files that `Bundle::read` accepts.

## How to Use

### Build

```bash
# Default production baker only (rart-baker)
cargo build --release

# Include research & evaluation suite (rart-baker + rart-eval)
cargo build --release --features eval

# Run test suite
cargo test
```

> If `rart-core` is located outside the default sibling path `../261211-rart-core`, set `RART_CORE_DIR=/path/to/rart-core` (and optionally `ARPACK_LIB_DIR` / `SUPERLU_LIB_DIR`) before building.

### Quick-Start CLI Examples

```bash
# 1. Inspect mesh topology & inward normals (supports non-convex rooms & interior obstacles)
rart-baker inspect room.obj

# 2. One-shot production bake to .sabundle v1.1 (with explicit measured air conditions)
rart-baker build room.obj --materials mats.csv -o room.sabundle \
  --points 4 --rays 128 --temperature 20.0 --humidity 50.0

# 3. Run 7-rule QA gates on an existing bundle
rart-baker gate room.sabundle

# 4. Generate ISO 3382-1 report (from bundle EDC summary or measured/rendered IR)
rart-baker report room.sabundle
rart-baker report room.sabundle --ir ir.json --fs 48000

# 5. Mesh preflight as JSON (what `rart-ar`'s import dialog & red/yellow 3D overlay consume)
rart-baker preflight --mesh room.glb --json
rart-baker preflight --mesh room_mm.obj --scale 0.001 --y-up-to-z-up --json

# 6. Interactive preview bake with parametric absorbers (what `rart-ar`'s bake button runs)
rart-baker build room.obj --materials mats.csv -o room_fast.sabundle \
  --preset fast --extra-elements acoustic_elements.json \
  --face-materials face_materials.json --progress-jsonl
```

### Phase 3B Sidecar Contract (`rart-ar` → `rart-baker`)

Everything below is a **stable machine-readable interface**; the human-readable report always goes to
`stderr` when `--progress-jsonl` is on.

**1. `preflight --mesh <obj|glb|gltf> [--scale f] [--y-up-to-z-up] [--json]`**

```json
{"num_vertices":8,"num_triangles":12,"bbox_min":[0,0,0],"bbox_max":[6,5,3],
 "extents_m":[6,5,3],"surface_area_m2":126.0,"signed_volume_m3":-90.0,
 "open_boundary_edges":[],"non_manifold_edges":[],"degenerate_triangles":[],
 "is_watertight":true,"scale_warning":null}
```

Field names are byte-identical to `rart_baker::MeshPreflightReport` (and to `rart-core`'s Workstream 3A
struct). `signed_volume_m3` is **negative** for a correctly inward-wound room shell; `scale_warning`
carries an actionable `--scale 0.001` / `--scale 0.01` hint when the model looks like `mm`/`cm`.

**2. `--progress-jsonl`** — one JSON object per line on **stdout**:

```text
{"stage":"load_mesh","pct":8.0,"elapsed_ms":0,"detail":"Loaded 60 tris / 30 patches（房间 12 + 构件 48）"}
{"stage":"art_rays","pct":40.0,"elapsed_ms":5112,"detail":"Traced 570880 rays over 30 patches（escaped 4596）"}
{"stage":"edc_fit","pct":63.0,"elapsed_ms":5744,"detail":"Fitted band 3/6（500 Hz，T20 0.380 s）"}
{"stage":"write_bundle","pct":92.0,"elapsed_ms":5962,"detail":"Writing .sabundle → …"}
{"stage":"done","pct":100.0,"elapsed_ms":5978,"bundle_path":"…","band_hz":[125,250,500,1000,2000,4000],
 "t20_s":[0.490,0.455,0.380,0.326,0.289,0.262],"t30_s":[…],"d50":[0.730,0.755,0.814,0.860,0.891,0.913],
 "escaped_rays":0,"art_escaped_rays":4596,"total_rays":570880,"preset":"fast",
 "num_triangles":60,"num_patches":30}
{"stage":"error","pct":40.0,"elapsed_ms":5240,"error":"[⑤ MoD-ART] …"}
```

* `pct` is monotonic (enforced internally) and `elapsed_ms` never decreases.
* **Parsing rule: only lines starting with `{"stage":` are events.** `rart-core`'s ART kernel prints a
  few Chinese diagnostics to stdout (e.g. `⚠️ 镜面子核有 N 列整列为零…`); a sidecar cannot silence another
  crate's `println!`, so ignore every other line.
* `escaped_rays` is the **geometric leak probe** (`src/leak.rs`): rays cast from each triangle centroid,
  offset 1 mm into the air cavity, in a deterministic Fibonacci sphere. **Exactly `0` ⟺ sealed room.**
* `art_escaped_rays` is `rart-core`'s own counter — reported for transparency only. Measured to be a
  **constant 4596** for a 3 m cube, a 6×5×3 m shoebox *and* a 20×15×8 m hall alike (grazing rays rejected
  by the coplanar/edge epsilon), so it is **not** a leak indicator.
* `d50` comes from the same Schroeder EDC recursion as `t20_s`/`t30_s`
  (`D50 = 1 − EDC(50 ms)/EDC(0)`), so the three numbers never disagree. `null` = band not measurable.

**2b. Exit codes — quality vs. success are separated.** `t60_gate_ok` (M2 gate ①: `max |T60 − Eyring| /
T60 < 15 %`) is a **quality** signal carried in the `done` event, not a crash signal:

| invocation | bundle written | M2 gate | exit code |
|---|---|---|---|
| sidecar (`--progress-jsonl` / `--preset fast` / `--extra-elements`) | ✅ | ✅ or ❌ | **0** |
| sidecar | ❌ (any error) | — | `1` + `{"stage":"error",…}` |
| plain legacy `build` (none of the above flags) | ✅ | ✅ | `0` |
| plain legacy `build` | ✅ | ❌ | `1` (Phase 2 CI semantics kept) |

Heavily treated rooms (a wall of `AbsorberBlock` panels) *always* fail the 15 % gate — ART's diffuse limit
is Eyring and the two approximations diverge under strong absorption — so a sidecar must not report a
successfully written `.sabundle` as a crash. The HUD should surface `t60_gate_ok=false` (and
`worst_t60_err_pct`) as a quality warning.

**3. `--preset fast|full`** — `fast` = 8 pts/m² / 256 rays per hemisphere / 4 poles per band (seconds,
for slider-drag previews); `full` = 20 pts/m² / 500 rays / 6 poles (`--fem` optionally adds low-frequency
pressure modes). The merged geometry is identical in both, so the two presets differ only in sampling
density — they are directly comparable.

**3b. `--materials` is optional.** `rart-ar` only passes it when the CSV really exists, so without it the
material table is **derived from the OBJ's `usemtl Patch_<k>_Mat_<name>` names**: built-in preset when the
name matches, otherwise a documented neutral fallback (`FALLBACK_ABSORPTION` α 0.12–0.20 / s 0.20).
`--face-materials` inline coefficients then override everything, so the "no CSV + full face painting"
flow is fully supported. The fallback warning is emitted **after** painting and is **coefficient-based**:
it names only surfaces that are *still* sitting on the neutral coefficients (a painted face reusing the
same material name is not flagged), so a fully painted room logs "未使用中性兜底" and a bare
`Patch_<k>_Mat_default` catch-all logs exactly which surfaces are guesses. (`default` is deliberately
**not** a preset alias — an untagged surface must stay neutral instead of silently becoming mineral wool.)

**4. `--extra-elements <acoustic_elements.json>`** — watertight `AbsorberBlock` / `AcousticBaffle` boxes
are merged into the room shell **before** ART (ART only sees the cavity bounded by the mesh, so an
extra-room box would be invisible otherwise). Each element becomes 8 vertices / 12 triangles / **6 patches**
(one per box face, because `SkipMode::PerPatch` requires coplanar patches) and 3 material slots
(`front` / `back` / `side`), each 6-band. Boxes are pushed `air_gap_m + 2 mm` along `+normal` so they can
never be coplanar with the wall.

```json
{"elements":[
  {"kind":"absorber_block","id":"A1","enabled":true,"ab_group":"A",
   "width_m":1.2,"height_m":0.6,"thickness_m":0.10,"air_gap_m":0.05,
   "center":[1.5,0.0,1.5],"right":[1,0,0],"up":[0,0,1],"normal":[0,1,0],
   "material":"mineral_wool_absorber"},
  {"kind":"acoustic_baffle","id":"B1","width_m":2.0,"height_m":1.0,"thickness_m":0.10,
   "center":[3.0,2.5,1.2],"yaw_deg":30,
   "front_mat":{"name":"fabric","alpha":[0.10,0.30,0.70,0.90,0.90,0.90]},
   "back_mat":"felt","side_mat":"acoustic_foam"}]}
```

* `kind`: `absorber_block` (aliases `AbsorberBlock`, `wall_flush`, `ceiling_cloud`, `corner_trap`) or
  `acoustic_baffle` (`AcousticBaffle`, `floor_standing`, `ceiling_suspended`).
* Material by **name**: looked up in the materials table first, then the built-in presets —
  the 9 ids of `rart-ar`'s library mirrored band-for-band (`concrete`, `drywall`, `glass`, `carpet`,
  `wood_slats`, `velvet_seats`, `mineral_wool_absorber`, `broadband_bass_trap`, `diffuser`, so a
  name-only payload yields the same acoustics as the AR UI) plus three baker-only conveniences
  (`acoustic_foam`, `ceiling_cloud`, `felt`); or inline `{alpha, scatter}` 6-band arrays.
  `default` is deliberately **not** a preset (it means "untagged surface" → neutral).
* Aliases accepted: `type`, `name`, `visible`, `position`, `size:[w,h,t]`, `airGap`, `rotation_y_deg`.

**5. `--face-materials <face_materials.json>`** — per-face 6-band overrides applied **before** the element
merge (`rart-ar`'s 5-layer face painter output):

```json
{"materials":{"carpet":{"alpha":[0.05,0.10,0.20,0.45,0.65,0.70],"scatter":[0.1,0.1,0.1,0.1,0.1,0.1]}},
 "overrides":[{"triangles":[0,1,2],"material":"carpet"},
              {"patch":3,"material":"felt"},
              {"tri":7,"material":"carpet"}]}
```

> ⚠️ Inserting a material re-sorts the `BTreeMap` that defines ART's `material_id`, so
> `rart-baker` remaps every existing `mesh.material_ids` on each insert. Skipping that step silently bakes
> room walls with absorber coefficients (measured: 500 Hz T20 `0.442 → 0.081 s`).

### Rust Library Usage

```rust
use rart_baker::{check_bundle, BakeReport};
use rart_core::bundle::Bundle;

let bundle = Bundle::read("room.sabundle")?;
let verdict = check_bundle(&bundle);
assert!(verdict.ok());

let report = BakeReport::from_bundle(&bundle);
println!("{}", serde_json::to_string_pretty(&report)?);
```

## Configurable Acoustic Solver Parameters (CLI / Batch JSON / Future Baker GUI)

All physics extensions added during the BRAS RS1–RS6 verification rounds are **strictly opt-in and backward-compatible** (all defaults preserve legacy behavior). The table below serves as the canonical specification for CLI flags, `sim-rs-batch` JSON fields, environment knobs, and the upcoming **RART Baker GUI** parameter panel.

### 1. Atmosphere, Geometry & Batch Execution

| Parameter (CLI / Batch JSON) | Type & Range | Default | Physical Meaning & GUI Control Recommendation | Cost Impact |
|---|---|---|---|---|
| `--sound-speed <m/s>` / `"sound_speed"` | `f64` (`300.0..380.0`) | `343.0` | Speed of sound $c$ for mirror, Fresnel, KA, unified UTD/BTM and transmission propagation (compute from ISO 9613-1 $331.3\sqrt{1+T/273.15}$; e.g., `341.63` at 17.3 °C). **GUI**: Numeric spinbox auto-linked to Temperature/RH, with manual override checkbox. | Zero |
| `--air-iso <T,RH[,atm]>` / `"air_iso"` | `[f64; 2..3]` (`T` °C, `RH` %) | Off | ISO 9613-1 frequency-dependent atmospheric attenuation applied to octave IRs (`125..4000 Hz`). **GUI**: Shared Room Environment card (`Temperature °C`, `Relative Humidity %`, `Pressure atm`). | Zero |
| `sim-rs-batch <jobs.json>` | Subcommand | — | Loads Windows DLLs, OBJ mesh, materials, angle tables, directivity, and air attenuation **once** and executes all `(src, rcv, aim, out)` jobs in one process (bit-exact with single-shot `sim-rs`). Eliminates ~332 ms/launch DLL overhead (**6–14× end-to-end speedup**). **GUI**: Default backend mode for multi-position baking/sweeps. | **−85% to −93% wall time** |
| `"write_meta"` (batch JSON) | `bool` | `true` | Emit provenance `.meta.json` sidecar per output WAV recording all active flags and `OMNI_*` env vars. **GUI**: Toggle under Export/Provenance settings. | Negligible |

### 2. Source Directivity & Complex Phase (`rart-core::Directivity`)

| Parameter / JSON Field | Type & Schema | Default | Physical Meaning & GUI Control Recommendation | Cost Impact |
|---|---|---|---|---|
| `--directivity <path>` / `"directivity"` | Path (`.json`, Klippel H/V dir, CTA-2034 CSV) | `omni` | 3D loudspeaker radiation pattern (`gains_db[el][az][6]`). **GUI**: Speaker library dropdown + custom file picker + 3D polar preview. | Zero–2 ms load |
| `phases_rad` *(optional JSON field)* | `[el][az][6]` (`f64`, rad) | `None` (`0.0`) | **6-band relative phase** under $e^{-j\omega t}$ convention (on-axis = `0`, negative = causal delay). Interpolated via wrap-free unit-phasor bilinear interpolation. Captures front/rear quadrature and 2-way vertical UP/DOWN crossover phase asymmetry (cuts BRAS RS6 MAE `1.48 → 1.14 dB` at +0 ms sim cost, RS3 `2.21 → 1.75 dB`). **GUI**: Auto-detected badge (`Scalar` / `Complex 6-band`) when loading speaker files; optional checkbox *"Use measured phase"* (recommended ON when present). | Load +1–2 ms; Sim **+0 ms** (diffraction) / **+2–10 ms** (KA) |
| `sub_freqs_hz`, `sub_gains_db`, `sub_phases_rad` *(optional JSON fields)* | `freqs[K]` + `[el][az][K]` (`K=19` 1/3-oct) | `None` | **1/3-octave complex subband directivity** (`80..5000 Hz`), interpolated in log-frequency (log-amplitude + shortest-arc phase) inside broadband KA subbands. Pushes BRAS RS3 multi-order KA to **`1.59 dB` (90% ≤3 dB)**. **GUI**: High-precision dropdown *"Directivity Resolution: Octave (Fast) / 1/3-Octave (Studio)"*; avoid on dense 10k-point 1st-order uniform KA (e.g. RS4). | Load +10 ms; RS3 +7 ms; dense uniform 1st-order KA +250 ms |

### 3. Finite-Plate Single & Multi-Order Kirchhoff Integral (`plate_ka.rs`)

| Parameter (CLI / JSON / Env) | Type & Range | Default | Physical Meaning & GUI Control Recommendation | Cost Impact |
|---|---|---|---|---|
| `--plate-ka <margin_m>` / `"plate_ka"` | `Option<f64>` (`0.0..5.0` m) | Off | Replaces 1st-order specular reflection on finite plates (`area ≤ 900 m²`) when the specular point falls within `margin_m` outside the plate edge (fixes grazing/boundary overshoot on RS2). **GUI**: Toggle *"Finite-Plate Kirchhoff"* + margin slider (`0.5–1.5 m`). | 2–21 ms/pos |
| `--ka-inside` / `"ka_inside"` | `bool` | `false` | Extends `--plate-ka` to 1st-order specular points **inside** finite plates (essential for small/array panels like RS4 where plate size < Fresnel zone). **GUI**: Checkbox *"Include interior specular points"*. | Same as `--plate-ka` |
| `--plate-ka-multi` / `"plate_ka_multi"` | `bool` | `false` | **General 3D multi-order cascaded Kirchhoff integral** (`order 1..=N`) with symmetric obliquity $\sqrt{\cos\theta_{\text{in}}\cos\theta_{\text{out}}}$ (exact reciprocity `<10⁻¹⁰ dB` on arbitrary tilted 3D plates), shared `A↔B` matrix cache, Fresnel-slope adaptive Gauss-Legendre quadrature, and automatic per-band aliasing-safe GO handoff on huge walls. Solves multi-bounce finite-plate flutter/Poisson-spot resonances (RS3 `4.29 → 1.59–1.98 dB`). **GUI**: Checkbox *"Multi-Order Finite-Plate KA (Offline)"* under Advanced Reflections. | **10–43 ms/pos** (4th-order RS3) |
| `OMNI_KA_SEPARABLE` | `"0"` \| `"1"` | `"0"` | Enables **1D×1D separable Fresnel fast path** for aligned parallel solid rectangular chains (`fill ≥ 0.98`, `d ≥ 2·hw`, near-normal); tilted/oblique/multi-island plates automatically fall back to general 3D GL. **GUI**: Checkbox *"Fast Separable Path for Parallel Rectangles"* (recommended ON). | **3.6× faster** (`33 → 10.5 ms/pos` on RS3) |
| `OMNI_KA_SUBBANDS` | `usize` (`1..31`) | `5` | Number of log-spaced subband frequencies integrated per octave in multi-order KA (`5` is converged within `0.01 dB` of `9`). **GUI**: Advanced numeric / dropdown (`1 / 5 / 9`, default `5`). | Linear in `NS` |
| `OMNI_KA_NCAP` | `usize` (`6..48`) | `24` | Max 1D Gauss-Legendre order per axis per plate. Bands requiring `n_req > n_cap` (>15 Fresnel cycles) automatically hand off to exact phase-coherent geometric mirror (prevents Nyquist aliasing and bounds CPU). **GUI**: Quality preset (`Fast=20`, `Balanced=24`, `Reference=28`). | $O(N^4)$ worst-case (`cap=20` ~13 ms, `cap=24` ~33 ms) |
| `OMNI_KA_CHAIN_SUM` | `"coherent"` \| `"incoherent"` | `"coherent"` | How degenerate chains arriving within `OMNI_KA_CLUSTER_MS` are combined. Use `"coherent"` when complex directivity (`phases_rad`) is supplied; `"incoherent"` approximates quadrature rear phase for scalar-only directivity. **GUI**: Dropdown under Multi-KA Advanced. | Zero |
| `OMNI_KA_CLUSTER_MS` | `f64` (`0.05..10.0` ms) | `0.5` | Arrival-time grouping window for degenerate multi-KA chains. **GUI**: Hidden/Expert numeric field. | Zero |

### 4. Edge & Double Diffraction + Low-Frequency Coherent Synthesis (`omni.rs`)

| Parameter (CLI / JSON / Env) | Type & Range | Default | Physical Meaning & GUI Control Recommendation | Cost Impact |
|---|---|---|---|---|
| `--diffraction <min_excess_m>` / `"diffraction"` | `Option<f64>` (`0.0..1.0` m) | Off | Enables unified visibility 1st-order UTD edge diffraction + image chains. Open thin-baffle boundary edges (`e.boundary == true`) automatically diffract into the back half-space when source and receiver lie on opposite sides **without** needing `--diff-lit` (fixes RS2 shadow `0/40 → 30/40` and RS5 without contaminating lit-side boundaries). **GUI**: Toggle *"Edge Diffraction (UTD)"*. | 1–10 ms/pos |
| `--diff-refl` / `"diff_refl"` | unsigned integer | Auto | Reflections per side of a diffracted path. Defaults to 1 for up to 32 plane groups and 0 for larger scenes. Pin the depth for reproducible comparisons. | Can grow quadratically or faster |
| `--node-budget` / `"node_budget"` | positive integer | 200000 | Image-source search limit per job. Check `nodes` and `truncated` in the sidecar. Batch summaries include `truncated_jobs` and zero-based `truncated_job_indices` even with metadata disabled. Exclude incomplete jobs from accuracy and timing comparisons. | Limits high-order searches |
| `--diff-lit` / `"diff_lit"` | `bool` | `false` | Forces edge diffraction on same-side lit surfaces (needed for thick solid boxes like RS6 where edges are closed wedges, NOT needed for thin baffles like RS2/RS5). **GUI**: Checkbox *"Lit-Side Edge Diffraction (Thick Obstacles)"*. | +1–5 ms/pos |
| `OMNI_DOUBLE` | `f64` (`0.0..5.0` m) | `0.0` (Off) | Max inter-edge distance for 2nd-order (double) edge diffraction over thick bodies (e.g. `1.0` for BRAS RS6 1 m thick box). **GUI**: Toggle *"Double Edge Diffraction"* + max edge span slider (`m`). | +30 ms/pos (`btm-images`) |
| `OMNI_DOUBLE_MODE` | `""` \| `"btm"` \| `"btm-images"` | `""` (UTD) | Double-diffraction kernel: `"btm-images"` runs fast symmetric 2D BTM integration + up to 1 floor/wall reflection per end (~55× faster than iter1, RS6 **`1.14 dB / 96.3%`** with `complex6`). **GUI**: Dropdown (`Analytical UTD` / `BTM` / `BTM + Ground Images`). | ~33 ms/pos (`btm-images`) |
| `OMNI_SUBBANDS` | `usize` (`1..31`) | `1` (`9` when `band` win) | Octave-band subfrequency averaging for coherent cluster synthesis (reduces narrowband comb bias on RS6/RS5; `5` or `9` recommended). **GUI**: Linked to Quality Preset (`1 / 5 / 9`). | Linear in `NS` (~+5 ms) |
| `OMNI_WIN_MODE` | `""` (`fixed`) \| `"band"` | `""` (`fixed`) | Coherent arrival clustering window mode: `"band"` scales window inversely with frequency ($\Delta t_b = \min(\Delta t_{\max}, \Delta t_{1\text{k}} \cdot 1000 / f_b)$) so low frequencies (`125–250 Hz`) interfere coherently across `3.5 ms` while high frequencies (`4 kHz`) stay separated (`0.35 ms`). **GUI**: Dropdown *"Coherent Window: Fixed / Band-Adaptive (Recommended)"*. | +2–10 ms/pos |
| `OMNI_WIN_MS` / `OMNI_WIN_MAX_MS` | `f64` (`0.1..10.0` ms) | `1.0` / `3.5` | Base coherent window (fixed mode or 1 kHz anchor) and low-frequency cap in `band` mode (`3.5 ms` default; `5.0 ms` max). **GUI**: Expert sliders under Coherent Synthesis. | Zero |
| `OMNI_SYNTH_MODE` | `""` (`pulse`) \| `"bandpass"` | `""` (`pulse`) | Experimental radix-2 zero-phase raised-cosine FFT bandpass synthesizer (exact phase interference across full window; use only with wide evaluation gates due to zero-phase pre-ringing). **GUI**: Lab/Experimental toggle (default Off). | +2–5 ms/pos |

### 5. Recommended Baker GUI Presets

| GUI Preset | Underlying Flags / Env | Target Use Case | Typical Runtime / Pos |
|---|---|---|---|
| **Fast Preview** | `sim-rs-batch`, `--order 2`, `scalar6` | Interactive layout check | `1–3 ms` |
| **Standard Architectural (Recommended)** | `sim-rs-batch`, `--air-iso`, `complex6` (if available), `--diffraction 0.001`, `OMNI_WIN_MODE=band` | General rooms, barriers/screens (RS1, RS2, RS5) | `10–45 ms` |
| **Thick Obstacle / Studio** | Standard + `OMNI_DOUBLE=1.0`, `OMNI_DOUBLE_MODE=btm-images`, `--diff-lit` | Thick boxes/balconies/barriers (RS6: `1.14 dB`) | `~34 ms` |
| **Finite-Plate / Canopy Array** | `sim-rs-batch`, `--air-iso`, `complex6`/`complex19`, `--plate-ka-multi`, `OMNI_KA_SEPARABLE=1` (+ `--plate-ka 0.5` for grazing arrays) | Suspended reflectors, parallel plates (RS3: `1.59–1.72 dB`, RS4: `1.42 dB`) | `11–43 ms` |

### 6. Generality & Default-Safety Classification (For GUI Defaults)

Not all advanced parameters should be enabled globally by default on arbitrary unseen meshes. Use this 3-tier policy when designing Baker GUI defaults:

| Tier | Parameters / Features | Default Policy | Rationale & Known Boundaries |
|---|---|---|---|
| **Tier 1 — Universally Safe** | Seam-bridge occlusion (`early.rs`/`omni.rs`), open-baffle back-half-space diffraction (`edges.rs`), staggered parallel edge & symmetric BTM kernel fixes, `sim-rs-batch`, and **`complex6` (`phases_rad`)** | **Always ON by default** (already active in core/baker; auto-enable `phases_rad` whenever speaker file provides it) | Pure physical correctness or lossless speedup. Zero ART/MoD-ART/EDC regression across 5 real rooms (`SR/SRA/CR2–CR4` 60/60 artifacts SHA-256 bit-exact, `max|ΔT20| = 0.000000 s`); `complex6` adds only `+0.2–0.8 ms/pos` even on 5,136-tri halls (`CR4`), while improving RS6 `1.48→1.14 dB`, RS5 `1.38→1.35 dB`, RS3 `2.21→1.75 dB`. |
| **Tier 2 — General Physics with Cost / Geometry Bounds** | `OMNI_WIN_MODE=band` (+ `OMNI_SUBBANDS=5\|9`), UTD `diff_refl=0` vs `1`, `--plate-ka-multi` (+ `OMNI_KA_SEPARABLE=1`, `OMNI_KA_NCAP=20\|24`), `complex19` (`sub_bands`) | **Preset / Economical Opt-In with Geometry Guardrails** | Post-optimization 5-room benchmark (`SR` 36 tris → `CR4` 5,136 tris) establishes exact GUI guardrails: ① **UTD `diff_refl=0`** is cheap everywhere (`3.4–87.6 ms/pos`, safe for standard architectural preset), whereas **`diff_refl=1`** is fast up to `N_groups ≤ 32` (`SR 4.2 ms`, `SRA 11.4 ms`, `CR2 16.2 ms/pos`, `RS5 2.94 ms/pos`) but still explodes combinatorially on halls with hundreds of plane groups (`CR3` 363 groups = `58.8 s/pos`, `CR4` 1,492 groups > `90 s`) → automatic depth 0 above 32 plane groups, 1 otherwise. Explicit overrides above this threshold emit a warning; ② **`--plate-ka-multi`** (with `m=1` large-wall per-band GO handoff & analytical `ka_margin_m` delay) now runs cleanly on **all 5 enclosed real rooms** in **`6.6–245 ms/pos`** (`CR2 6.6/14.3 ms`, `CR3 53.5/62.3 ms`, `CR4 148.9/170.3 ms`, zero timeouts, `17–1,413×` speedup) while keeping `0.000 dB` exact parity on `RS2`/`RS3`/`RS4` (`10–44 ms/pos`); ③ `complex19` adds `+250 ms/pos` on uniform 1st-order KA (prefer `complex6`); ④ `OMNI_WIN_MODE=band` narrows 4 kHz window to `0.35 ms`. |
| **Tier 3 — Scene-Specific (Must Stay Opt-In)** | `--diff-lit`, `OMNI_DOUBLE` / `btm-images`, `OMNI_SYNTH_MODE=bandpass` | **Strict Opt-In Only** (never enable globally by default) | ① `--diff-lit` double-counts GO+UTD on lit thin plates (degrades RS2 boundary `2.74 → 8.58 dB`); needed **only** for closed thick obstacles like RS6; ② `OMNI_DOUBLE` (`btm-images`, `diff_refl=0`) stays fast on simple boxes (`3.7–5.6 ms/pos` on `SR`/`SRA`/`CR2`) but rises to **`1.15 s/pos`** on dense halls (`CR3`/`CR4`, 10–22× over `T2_utd_r0`) and retains a `0.506 dB` orthogonal-edge step; ③ `OMNI_SYNTH_MODE=bandpass` has zero-phase pre-ringing (`2–3 dB` 125 Hz leak under tight gates). |

## Ecosystem

- **[rart-core](https://github.com/tk166/rart-core)** — shared acoustics & DSP core library
- **[rart-spatial-renderer](https://github.com/tk166/rart-spatial-renderer)** — real-time binaural renderer & head-tracking host

## License

Licensed under the **GNU General Public License v3.0 or later (`GPL-3.0-or-later`)**. See [LICENSE](LICENSE) for the full text. Any distribution or derivative work must be released under the terms of GPL-3.0.
