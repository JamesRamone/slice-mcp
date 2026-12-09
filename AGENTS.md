# AGENTS.md — `slice-mcp` Architecture & Contributor Guide

This repository contains **`slice-mcp`**, a single-binary Rust MCP server and CLI that gives AI agents headless 3D-print slicing, G-code toolpath diagnostics, Printables/MakerWorld project `.3mf` export, and CPU layer PNG visualization across **PrusaSlicer**, **OrcaSlicer**, and **Bambu Studio**.

## 1. Development Environment

Build and test with a standard Rust toolchain (`cargo`) and one or more installed slicers (PrusaSlicer, OrcaSlicer, or Bambu Studio — native or Flatpak):

```bash
cargo check
cargo test
cargo clippy --all-targets -- -D warnings
cargo build --release
slice-mcp profiles
```

### Slicer Discovery
- **Explicit override:** `SLICE_MCP_SLICER` takes precedence over auto-detection.
- **Auto-detection (`src/slicer/mod.rs`):** Scans native `PATH` (pure-Rust `find_in_path`, no Unix `which`), Linux Flatpaks (`com.prusa3d.PrusaSlicer`, `com.orcaslicer.OrcaSlicer`, `io.github.softfever.OrcaSlicer`, `com.bambulab.BambuStudio`), macOS `.app` bundles, and Windows `Program Files` paths.
- **Flatpak staging:** Temporary work directories for Flatpak slicers are created under `~/.cache/slice-mcp/` (instead of `/tmp`) so sandboxed slicers can read inputs and write outputs cleanly.

## 2. Design Non-Negotiables

1. **Single Static-Friendly Rust Binary (~1–2 MB target):**
   - No Python, no Node.js, no GUI/Xvfb, no external `zip`/`unzip` commands, and no GPU/OpenGL crates.
   - Keep `Cargo.toml` minimal (`serde`, `serde_json`, `png`, `flate2`, `crc32fast` — RFC 4648 base64, ZIP32 `.3mf`/`.gcode.3mf` reading/writing, and OrcaSlicer `.opc` decoding live in-tree). Avoid heavy async runtimes (`std::io` + `std::thread` + `std::process::Command`).
2. **Lean MCP Surface (<900 tokens total tool schema):**
   - Expose exactly 4 tools: `profiles`, `slice`, `layer`, and `compare`.
   - Use newline-delimited JSON-RPC 2.0 over stdio, `isError: true` for tool execution failures, and strict stderr-only logging.
3. **Normalized Multi-Slicer Diagnostics & Compact Output:**
   - Normalize PrusaSlicer (`;TYPE:`), OrcaSlicer, and Bambu Studio (`; FEATURE:`, `; CHANGE_LAYER`, `; Z_HEIGHT:`, `; LAYER_HEIGHT:`, `; LINE_WIDTH:`) G-code into one `GcodeAnalysis` model.
   - Return a compact ~100-token keyed summary (profile, time/filament/cost, bed footprint & L1 adhesion area, path breakdown, overhang/bridge/seam/cooling-hotspot/volumetric-flow/floating-perimeter alerts) alongside the `1024×768` PNG.
4. **Pure-Rust Rendering, `.3mf` Handling & Preset Loading:**
   - Render `1024×768` diagnostic quads, single-layer zooms, X-Z comparison contact sheets, and `512×384` `.3mf` fallback thumbnails directly in pure Rust (`src/render.rs`).
   - Read/write `.3mf` and `.gcode.3mf` ZIP32 archives in memory (`src/threemf.rs`) without shelling out.
   - Decode OrcaSlicer 2.5+ `.opc` (`ZCRO`) preset bundles directly in pure Rust (`src/slicer/opc.rs`).

## 3. Module Layout

Read [`SPEC.md`](SPEC.md) for the full technical specification:

1. `src/slicer/mod.rs` — Multi-slicer backend registry, pure-Rust `PATH`/Flatpak/macOS/Windows detection, `SLICE_MCP_SLICER` override, Flatpak-safe `~/.cache/slice-mcp/` staging, and shared `SliceRequest`/`SliceOutput` types.
2. `src/slicer/prusa.rs` — PrusaSlicer INI bundle & user-profile scanner, `--binary-gcode=0` headless slicing, pure-Rust multi-file `.3mf` plating (`combine_3mfs` + `--dont-arrange`), and Printables-ready project `.3mf` export (`Metadata/Slic3r_PE.config` + thumbnail).
3. `src/slicer/orca_bambu.rs` — Shared OrcaSlicer & Bambu Studio JSON/OPC profile resolver (`"inherits"` / `"include"`), `--load-settings`/`--load-filaments` + `--slice` runner, `--auto-orient`, and MakerWorld `.gcode.3mf` export (with isolated `current_dir` to avoid `result.json` CWD leaks).
4. `src/slicer/opc.rs` — Pure-Rust binary reader for OrcaSlicer 2.5+ `.opc` (`ZCRO`) preset bundles (header, dictionary, string/enum/float/int/bool/array option decoding, `i32::MAX` nil sentinel handling).
5. `src/gcode.rs` — Pure-Rust G-code toolpath analyzer (`G0`/`G1`, `M82`/`M83`, `G90`/`G91`, `G92`, `F`, Prusa/Orca/Bambu comment normalization, overhang/bridge/max-span/seam metrics, 0.5 mm occupancy-grid `FLOATING_EXTRUSION` check, `<5s` cooling hotspot alert, peak/p99 volumetric flow).
6. `src/threemf.rs` — Pure-Rust ZIP32 reader/writer (Stored + Deflate, CRC32 verification), `.gcode.3mf` plate G-code extraction, PrusaSlicer `.3mf` metadata/thumbnail patcher, and shelf-packed multi-part `combine_3mfs`.
7. `src/render.rs` — Pure-Rust CPU PNG renderer (`1024×768` 2×2 diagnostic quad, single-layer zoom with optional travel overlay, side-by-side X-Z `compare` contact sheet, and `512×384` X-Z `.3mf` thumbnail fallback).
8. `src/mcp.rs` & `src/main.rs` — Newline-delimited stdio MCP JSON-RPC 2.0 server (with built-in RFC 4648 base64 encoder, `initialize` `instructions`, and `isError: true` semantics) + CLI subcommands (`profiles`, `slice`, `layer`, `compare`, `inspect`, `mcp`).

## 4. Verification Checklist

- `cargo fmt --all -- --check` passes.
- `cargo clippy --all-targets -- -D warnings` passes with zero warnings.
- `cargo test` passes:
  - Unit tests (`src/`): G-code parsing (Prusa + Orca/Bambu dialects, `M82`/`G92`, floating perimeters, cooling hotspots, volumetric flow), `.opc` `ZCRO` decoding, `inherits`/`include` resolution, ZIP32 `.3mf`/`.gcode.3mf` roundtrip & patching, PNG rendering, MCP tool schema token budget & base64 encoding.
  - Integration tests (`tests/mcp_stdio.rs`): stdio JSON-RPC handshake, `tools/list`, `isError: true` handling, `.gcode.3mf` `layer` inspection, and `SLICE_MCP_SLICER` override.
  - Live slicer tests (`tests/live_slicers.rs`): end-to-end slicing, `.3mf`/`.gcode.3mf` export, multi-file plating, and `compare` against installed PrusaSlicer, OrcaSlicer, and Bambu Studio backends (auto-skipped when a slicer is not installed).
- `cargo publish --dry-run` packages cleanly with zero warnings.
