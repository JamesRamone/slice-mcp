# `slice-mcp` Technical Specification

## Overview

`slice-mcp` is a single-binary, pure-Rust MCP server and CLI that gives AI agents headless 3D-print slicing, real print economics (time, grams, cost, support waste), G-code toolpath diagnostics, Printables/MakerWorld `.3mf` project export, and CPU-rendered layer PNGs—with **zero** GUI, Python, or Node.js runtime dependencies.

It complements `scad-mcp` (CAD authoring & mesh DFM) and `printshot` (studio Cycles product renders) via clean file-based handoff (`.3mf` / `.stl` → `.gcode` / project `.3mf` + diagnostic PNGs).

### Design Principles
- **Minimal crate footprint:** Pure Rust (`png`, `serde`, `serde_json`, plus `flate2`/`crc32fast` already in the `png` dependency graph for `.3mf` ZIP handling).
- **Lean 4-tool MCP surface (<900 tokens total schema):** `profiles`, `slice`, `layer`, `compare`.
- **Headless & sandbox-friendly:** Works with native binaries, Flatpaks (staging temp/cache files under `~/.cache/slice-mcp/` so sandboxed slicers have read/write access), AppImages, and macOS `.app` bundles.
- **Slicer-agnostic diagnostics:** G-code parsing, defect detection, and PNG rendering are implemented in pure Rust and normalize comments across PrusaSlicer, OrcaSlicer, and Bambu Studio.

---

## 1. CLI & MCP Interface

### CLI Subcommands
```text
slice-mcp mcp                                                               # Run stdio MCP JSON-RPC 2.0 server
slice-mcp profiles [--slicer prusa|orca|bambu] [--printer <name>]           # List detected slicers, printers, or compatible profiles
slice-mcp slice [OPTIONS] <file.3mf|file.stl>...                            # Slice 1+ models, print diagnostics, optional quad PNG / .gcode / project .3mf
slice-mcp layer [--layer <N> | --z <mm>] [--travel] [--out layer.png] <file.gcode|file.gcode.3mf|model>
slice-mcp compare --variants <json> [--out sheet.png] <file.3mf|file.stl>   # Sweep orientations/settings and compare metrics
slice-mcp inspect [--out quad.png] <file.gcode|file.gcode.3mf>              # Analyze an existing G-code or sliced 3MF without re-slicing
```

### MCP Tools (4 tools)

#### 1. `profiles`
- **Inputs:**
  - `slicer?: "prusa" | "orca" | "bambu"` — Filter to a specific installed slicer (default: all detected).
  - `printer?: string` — Printer profile name or substring; when provided, lists compatible print/process and material/filament profiles for that printer.
- **Output:** Compact text listing detected slicer backends, printer names, nozzle diameters, bed dimensions (`WxDxH mm`), extruder counts, and (when `printer` is specified) compatible print and filament profiles.

#### 2. `slice`
- **Inputs:**
  - `file?: string` — Path to a single `.3mf` or `.stl` file (mutually exclusive with `files`).
  - `files?: Array<string | { path: string, copies?: number, rotate_x?: number, rotate_y?: number, rotate_z?: number, filament?: number }>` — Multi-file plating input (v0.2: `copies` + rotations; v0.3: `filament` slot).
  - `slicer?: "prusa" | "orca" | "bambu"` — Backend override (default: auto-detected).
  - `printer?: string` — Printer profile name or substring (auto-selected if omitted).
  - `print?: string` — Print/process profile name or substring (auto-selected `0.20mm` if omitted).
  - `material?: string` — Filament/material profile name or substring (auto-selected `PLA` if omitted).
  - `supports?: "none" | "buildplate" | "everywhere" | "organic"` — Support generation mode.
  - `infill?: number` — Infill density `0..=100` (%).
  - `layer_height?: number` — Layer height in mm (`0.04..=2.0`).
  - `brim?: number` — Brim width in mm (`>= 0`).
  - `rotate_x?: number`, `rotate_y?: number`, `rotate_z?: number` — Model rotation in degrees (single-file mode).
  - `auto_orient?: boolean` — Use native slicer auto-orient when supported (Orca/Bambu).
  - `out?: string` — Optional destination path for `.gcode`.
  - `out_3mf?: string` — Optional destination path for a **Printables/MakerWorld-ready project `.3mf`** (with embedded slicer settings and optional thumbnail).
  - `thumbnail?: string` — Optional PNG path (e.g., from `printshot`) to embed as `Metadata/thumbnail.png` inside `out_3mf`.
  - `render?: boolean` (default `true`) — Return `1024×768` 2×2 diagnostic quad PNG as MCP `image` content.
- **Output:**
  - Compact text block (~100 tokens):
    ```text
    PROFILE: prusa | Original Prusa MINI & MINI+ Input Shaper | 0.20mm STRUCTURAL @MINIIS 0.4 | Generic PLA @MINIIS
    STATUS:  OK | layers=120 | time=25m 12s (L1=24s) | filament=4.80g (1.61m, $0.12) | 1617ms
    BED:     180x180x180 mm | footprint=84.7 x 8.7 x 24.0 mm | L1_area=171.7 mm²
    PATHS:   ext_perim=47.9% | perim=46.9% | infill=5.0% | overhang=0.0% | bridge=0.2% | support=0.0%
    ALERTS:  worst_bridge=L116 (Z=23.20mm, 93.0mm, max_span=7.1mm) | seams=120 | min_layer_t=4.2s (L119)
    GCODE:   /path/to/output.gcode
    PROJECT: /path/to/project.3mf
    ```
  - Inline PNG (when `render: true`): `1024×768` 2×2 quad (`mimeType: "image/png"`).

#### 3. `layer`
- **Inputs:**
  - `file: string` (required) — Path to `.gcode`, `.gcode.3mf` (extracts plate G-code automatically), or `.3mf`/`.stl` (slices with defaults first).
  - `plate?: number` (default `1`) — Plate index when inspecting a multi-plate `.gcode.3mf`.
  - `layer?: number` — 1-based layer number.
  - `z?: number` — Target Z height in mm (selects closest layer). Defaults to Layer 1 if neither `layer` nor `z` is given.
  - `show_travel?: boolean` (default `false`) — Overlay non-extruding travel moves.
- **Output:** Per-layer metrics (Z, height, extruded area, 2D bbox, per-feature lengths, max bridge span, seam count, travel length) + `1024×768` single-layer PNG.

#### 4. `compare`
- **Inputs:**
  - `file: string` (required) — Path to `.3mf` or `.stl`.
  - `slicer?: "prusa" | "orca" | "bambu"`, `printer?`, `print?`, `material?` — Shared defaults.
  - `variants: Array<{ label?: string, rotate_x?: number, rotate_y?: number, rotate_z?: number, supports?: string, infill?: number, layer_height?: number, brim?: number }>` (`2..=6` items).
  - `render?: boolean` (default `true`) — Return side-by-side X-Z profile contact sheet PNG.
- **Output:** Pipe-delimited comparison table (`VARIANT | TIME | FILAMENT | LAYERS | L1_AREA | OVERHANG_MM | BRIDGE_MM | SUPPORT%`) + optional contact sheet PNG.

### MCP Stdio Protocol Contract (`src/mcp.rs`)
- Newline-delimited JSON-RPC 2.0 over `stdin`/`stdout` (no LSP `Content-Length` headers).
- Supports `initialize`, `notifications/initialized`, `ping`, `tools/list`, `tools/call`.
- Tool failures (missing file, out-of-bounds object, slicer error, invalid argument) return a normal JSON-RPC result with `isError: true` and diagnostic text; protocol errors are reserved for malformed JSON or unknown methods.
- All logs/diagnostics go to `stderr`; `stdout` carries only JSON-RPC frames.

---

## 2. Multi-Slicer Backend Architecture (`src/slicer/`)

### Detection Order
1. `SLICE_MCP_SLICER` environment variable (explicit command string, e.g. `/usr/bin/prusa-slicer` or `flatpak run ...`).
2. **PrusaSlicer:** `prusa-slicer` / `prusaslicer` on `PATH` → Flatpak `com.prusa3d.PrusaSlicer` → macOS `/Applications/PrusaSlicer.app/Contents/MacOS/PrusaSlicer`.
3. **OrcaSlicer:** `orca-slicer` / `orcaslicer` on `PATH` → Flatpak `com.orcaslicer.OrcaSlicer` / `io.github.softfever.OrcaSlicer` → macOS `/Applications/OrcaSlicer.app/Contents/MacOS/OrcaSlicer` / Windows `C:\Program Files\OrcaSlicer\orca-slicer.exe`. *(Reads both OrcaSlicer 2.5+ binary `.opc` `ZCRO` vendor bundles and unpacked/user JSON presets natively in pure Rust.)*
4. **Bambu Studio:** `bambu-studio` on `PATH` → Flatpak `com.bambulab.BambuStudio` → macOS `/Applications/BambuStudio.app/Contents/MacOS/BambuStudio`.

### PrusaSlicer Backend (`src/slicer/prusa.rs`)
- **Profile discovery:** `--query-printer-models -o <cache_json>` and `--query-print-filament-profiles --printer-profile <name> -o <cache_json>`. Note: PrusaSlicer may exit non-zero even after writing valid JSON; validate the output file directly.
- **Slicing:** Always passes `--export-gcode --binary-gcode=0` (ensuring plain-text G-code even on Input Shaper profiles) and auto-centers on `(bed_width/2, bed_height/2)` unless disabled.
- **Failure detection:** Checks both exit status and output file existence/non-zero size (PrusaSlicer can exit `0` after printing `All objects are outside of the print volume.`).

### OrcaSlicer & Bambu Studio Backend (`src/slicer/orca_bambu.rs`)
- **Shared JSON preset discovery:** Reads system & user preset JSON directories (`machine/`, `process/`, `filament/`) resolving `"inherits"` chains to compute nozzle size, bed dimensions (`printable_area`, `printable_height`), and compatible process/filament presets.
- **Slicing:** Invokes `--load-settings "machine.json;process.json" --load-filaments "filament.json" --arrange 1 --slice 0 --outputdir <cache_dir> [--export-3mf <out.3mf>] <input...>`.
- **Overrides:** Writes a tiny temporary process override JSON (for `sparse_infill_density`, `layer_height`, `enable_support`, `support_type`, `brim_width`) chained into `--load-settings` so CLI overrides work uniformly across both Orca and Bambu.
- **Output parsing:** Reads `<outputdir>/plate_1.gcode` (or extracts `Metadata/plate_1.gcode` from exported `.gcode.3mf`).

---

## 3. Project `.3mf` Export & `.gcode.3mf` Reader (`src/threemf.rs`)

Implemented in pure Rust using ZIP framing + `flate2` + `crc32fast` (no external `zip` binary required):

1. **PrusaSlicer Printables-ready `.3mf`:**
   - Runs `prusa-slicer --export-3mf` (producing oriented/arranged `3D/3dmodel.model` + `Metadata/Slic3r_PE_model.config`) AND `prusa-slicer --save <tmp.ini>` with the exact same profile + override flags.
   - Patches the `.3mf` ZIP to include:
     - `Metadata/Slic3r_PE.config` (from `--save`, formatted as PrusaSlicer project config)
     - `Metadata/thumbnail.png` (from `thumbnail` if provided, or an auto-rendered X-Z preview PNG from `slice-mcp`)
     - Updates `_rels/.rels` / `[Content_Types].xml` when adding a thumbnail so PrusaSlicer and Printables display it cleanly.
2. **OrcaSlicer / Bambu Studio MakerWorld-ready `.3mf`:**
   - Uses native `--export-3mf <out_3mf>` (with `--slice 0` when producing a sliced `.gcode.3mf` containing embedded toolpaths and plate previews).
3. **`.gcode.3mf` Reader:**
   - Detects ZIP magic (`PK\x03\x04`) in `layer` and `inspect` inputs and extracts `Metadata/plate_<N>.gcode` directly in memory for analysis and rendering.

---

## 4. Pure-Rust G-code Parser & Diagnostics (`src/gcode.rs`)

- **Motion & extrusion tracking:** Supports `G0`/`G1`, `G90`/`G91` (XYZ modes), `M82`/`M83` (absolute/relative E), `G92` resets, and `F` feedrates.
- **Feature normalization (`;TYPE:`):** Maps PrusaSlicer, OrcaSlicer, and Bambu Studio labels into 11 canonical `FeatureType`s (`ExternalPerimeter`, `Perimeter`, `OverhangPerimeter`, `BridgeInfill`, `SolidInfill`, `TopSolidInfill`, `InternalInfill`, `Support`, `SupportInterface`, `SkirtBrim`, `Other`).
- **Diagnostics:**
  - **v0.1 (implemented):** Layer count, footprint bbox, first-layer extruded area (`mm²`), per-feature percentages, worst overhang/bridge/support layers, max bridge span, external-perimeter seam count, low bed adhesion alert, footer time/filament/cost metadata.
  - **v0.2 (planned):**
    - **Floating/unanchored extrusion check:** Rasterize layer `i-1` extrusions onto a coarse 0.5 mm occupancy grid; flag `ExternalPerimeter`/`Perimeter` segments on layer `i` with `<20%` support below that aren't tagged as `BridgeInfill` or `Support`.
    - **Cooling hotspot check:** Estimate per-layer print duration from segment lengths and feedrates `F`; alert when any non-trivial layer takes `< 5s` (risk of melting small tips/spires).
    - **Peak volumetric flow:** Compute `Q = width * height * speed` (`mm³/s`) and report 99th-percentile / peak flow.
  - **v0.3 (planned):** Toolchange (`T0`/`T1`/...) counter, per-extruder filament breakdown, flush/purge & prime-tower waste metrics.

---

## 5. Pure-Rust PNG Renderer (`src/render.rs`)

- **`slice` (2×2 Diagnostic Quad, `1024×768`):**
  - Top-left: Layer 1 (first-layer adhesion, footprint, skirt/brim, seams)
  - Top-right: Worst overhang or support layer (or mid-height layer if none)
  - Bottom-left: Worst bridge layer (or 75%-height layer if none)
  - Bottom-right: X-Z Side Profile overview (full height, with overhangs/bridges/supports composited on top)
  - Shared bottom legend bar + per-panel scale bars.
- **`layer` (`1024×768`):** Single-layer zoom with 10 mm grid, true extrusion-width anti-aliased capsules, seam markers, and optional faint travel overlay.
- **`compare` (`1024×460` or `1024×768`):** 2–6 X-Z side-profile panels labeled with variant name, time, grams, and support %.

---

## 6. Verification Scenarios (Gherkin)

These scenarios define the acceptance contract for `slice-mcp` across unit tests, CLI integration tests, and MCP stdio smoke tests.

```gherkin
Feature: Slicer backend discovery and profile listing
  Scenario: Auto-detect installed slicers on Linux
    Given PrusaSlicer Flatpak "com.prusa3d.PrusaSlicer" is installed
    When I invoke `profiles` with no arguments
    Then the response succeeds without error
    And the output lists at least one detected slicer backend
    And each listed printer includes nozzle diameter and bed dimensions in mm

  Scenario: Query compatible print and material profiles for a printer
    Given a detected printer matching "MINI"
    When I invoke `profiles` with printer "MINI"
    Then the response lists compatible print profiles including a "0.20mm" profile
    And the response lists compatible material profiles including a "PLA" profile

  Scenario: Detect Bambu Studio or OrcaSlicer JSON presets (v0.2)
    Given Bambu Studio Flatpak "com.bambulab.BambuStudio" or OrcaSlicer is installed
    When I invoke `profiles` with slicer "bambu"
    Then the response lists available Bambu machine profiles with bed dimensions
    And querying a specific Bambu printer resolves inherited process and filament JSON presets

  Scenario: Respect explicit SLICE_MCP_SLICER override
    Given environment variable SLICE_MCP_SLICER is set to a custom slicer command
    When I invoke `profiles`
    Then `slice-mcp` uses the configured command instead of auto-detection

Feature: Headless slicing and G-code toolpath diagnostics
  Scenario: Slice a 3MF model with default profiles
    Given a valid 3MF model on disk
    When I invoke `slice` with `file` and `render: true`
    Then the slicer emits plain-text G-code (never binary `.bgcode`)
    And the model is auto-centered within the printer bed bounds
    And the text response contains `STATUS: OK`, layer count, estimated time, filament grams, `L1_area`, and `PATHS:` percentages
    And the MCP response includes a valid `1024x768` PNG image

  Scenario: Fail cleanly when an object is outside print volume or file is missing
    Given a nonexistent model path "/tmp/does-not-exist.3mf"
    When I invoke `slice` via MCP
    Then the JSON-RPC response succeeds at the transport level with `isError: true`
    And the error text explains that the input file was not found

  Scenario: Detect overhangs, bridges, and supports across slicer dialects
    Given G-code containing PrusaSlicer `;TYPE:Overhang perimeter` and `;TYPE:Bridge infill` or OrcaSlicer `;TYPE:Overhang wall` and `;TYPE:Bridge`
    When the G-code is parsed
    Then overhang length, bridge length, max bridge span, and worst layer indices are accurately reported
    And both `M82` (absolute E) and `M83` (relative E) extrusion modes produce identical extrusion lengths

  Scenario: Detect floating unanchored perimeters and cooling hotspots (v0.2)
    Given G-code with an unsupported perimeter loop floating in mid-air at Z=10.0mm not tagged as bridge or support
    When the G-code is analyzed
    Then `ALERTS:` flags a floating extrusion warning at that layer
    And a tiny top spire layer taking less than 5 seconds triggers a minimum-layer-time cooling alert

Feature: Single-layer inspection and .gcode.3mf support
  Scenario: Inspect a specific layer by index or Z height
    Given a sliced `.gcode` file with 120 layers
    When I invoke `layer` with `layer: 1` and `show_travel: true`
    Then the response reports `LAYER: 1/120`, `Z=0.20 mm`, seam count, and travel length
    And returns a valid `1024x768` PNG showing toolpaths and travel lines
    When I invoke `layer` with `z: 12.0`
    Then `slice-mcp` selects the layer closest to Z=12.0 mm

  Scenario: Inspect a sliced .gcode.3mf archive directly (v0.2)
    Given a Bambu Studio or OrcaSlicer `.gcode.3mf` containing `Metadata/plate_1.gcode`
    When I invoke `layer` or `inspect` on the `.gcode.3mf` file
    Then `slice-mcp` extracts `Metadata/plate_1.gcode` in memory without external `unzip`
    And produces the same toolpath metrics and PNG output as a plain `.gcode` file

Feature: Orientation and settings comparison
  Scenario: Compare flat vs rotated orientations
    Given a valid 3MF model
    When I invoke `compare` with variants `[{label: "flat", rotate_x: 0}, {label: "side", rotate_x: 90}]`
    Then the response contains a table with rows for `flat` and `side`
    And each row reports time, filament grams, layer count, L1 area, overhang mm, bridge mm, and support %
    And when `render: true` the response includes a side-by-side X-Z contact sheet PNG

Feature: Printables and MakerWorld project 3MF export (v0.2)
  Scenario: Export a Printables-ready PrusaSlicer project 3MF with settings and thumbnail
    Given a valid STL or 3MF model and an optional `printshot` PNG thumbnail
    When I invoke `slice` with `supports: "organic"`, `infill: 20`, `out_3mf: "kit.3mf"`, and `thumbnail: "hero.png"`
    Then `kit.3mf` is created as a valid ZIP archive
    And `kit.3mf` contains `3D/3dmodel.model` with the oriented/centered geometry
    And `kit.3mf` contains `Metadata/Slic3r_PE.config` reflecting `organic` supports and `20%` infill
    And `kit.3mf` contains `Metadata/thumbnail.png` matching `hero.png`

  Scenario: Export a multi-file plated project 3MF (v0.2)
    Given two STL files `base.stl` and `lid.stl`
    When I invoke `slice` with `files: [{path: "base.stl"}, {path: "lid.stl", copies: 2}]` and `out_3mf: "plate.3mf"`
    Then all 3 objects are arranged without overlap on the printer bed
    And `plate.3mf` and the resulting G-code include all 3 instances

  Scenario: Export a MakerWorld-ready Bambu/Orca project 3MF (v0.2)
    Given Bambu Studio or OrcaSlicer is selected as the backend
    When I invoke `slice` with `slicer: "bambu"` and `out_3mf: "plate.gcode.3mf"`
    Then `plate.gcode.3mf` is created with embedded machine/process/filament JSON settings and sliced plate G-code

Feature: MCP stdio protocol discipline
  Scenario: Standard JSON-RPC 2.0 handshake and tool discovery
    When a client sends `initialize` followed by `tools/list` over newline-delimited stdio
    Then `slice-mcp` replies with valid JSON-RPC 2.0 responses on `stdout`
    And `tools/list` exposes exactly `["profiles", "slice", "layer", "compare"]`
    And no diagnostic logs or slicer stdout ever leak onto MCP `stdout`
```
