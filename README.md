# rart-baker

[![License: GPL v3](https://img.shields.io/badge/License-GPLv3-blue.svg)](LICENSE)

**RART Baker** is the offline room acoustics baking CLI and Rust library in the RART ecosystem. It transforms 3D architectural meshes (`.obj`) and frequency-dependent surface absorption/scattering tables (`.csv`) into validated, portable `.sabundle` v1.1 acoustic assets ready for real-time rendering in **[rart-spatial-renderer](https://github.com/tk166/rart-spatial-renderer)**.

Built on **[rart-core](https://github.com/tk166/rart-core)** (`room` + `metrics` features only — the default production build never pulls renderer, HRTF, or head-tracking code).

## What It Includes

- **Production Baking CLI (`rart-baker`, 12 subcommands)**:
  - `build` — typed end-to-end in-memory pipeline: preflight → ART → MoD-ART/EDC → `.sabundle` → QA gates → ISO 3382-1 report
  - `inspect`, `repair`, `dedupe`, `cavity` — mesh geometry hygiene, vertex welding, coplanar clustering, and topological per-component inward-normal checks (closed-shell signed volume + 3-ray parity nesting depth for rooms with interior obstacles/suspended panels)
  - `art`, `modart`, `bake`, `from-raves` — standalone ART form-factor integration, sparse state-space pole/EDC extraction, and bundle packaging
  - `gate`, `report`, `stages` — 7-check bundle QA gatekeeper and structured ISO 3382-1 JSON/text reports (`BakeReport`)
- **Research & Benchmark Suite (`rart-eval`, `--features eval`)**:
  - Separate binary gated behind `--features eval` for reference-scene verification (BRAS CR2–CR4 / RS1–RS6, SRIRACHA SR/SRA), diffraction/ray-tracing comparisons, and analytic cross-checks.
- **Library API for GUI / CI Integration**:
  - `rart_baker::pipeline::build` (typed in-memory baking without temp directory glue)
  - `rart_baker::preflight::check` (structured geometry, patch-resolution, and material checks)
  - `rart_baker::{check_bundle, BakeReport}` (programmatic QA & ISO 3382-1 reporting)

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
```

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

## Ecosystem

- **[rart-core](https://github.com/tk166/rart-core)** — shared acoustics & DSP core library
- **[rart-spatial-renderer](https://github.com/tk166/rart-spatial-renderer)** — real-time binaural renderer & head-tracking host

## License

Licensed under the **GNU General Public License v3.0 or later (`GPL-3.0-or-later`)**. See [LICENSE](LICENSE) for the full text. Any distribution or derivative work must be released under the terms of GPL-3.0.
