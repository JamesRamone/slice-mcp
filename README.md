# slice-mcp

**A ~1.1 MB pure-Rust MCP server & CLI that gives AI agents headless 3D-print slicing, real print time/filament/support metrics, G-code toolpath diagnostics, Printables/MakerWorld project `.3mf` export, and CPU layer PNG renders — with zero GUI, Python, or Node.js dependencies.**

`slice-mcp` closes the gap between parametric CAD ([`scad-mcp`](https://github.com/JamesRamone/scad-mcp), CadQuery, FreeCAD) and the physical printer by turning `.3mf` / `.stl` files into verified G-code and slicer project files with visual toolpath feedback.

<table>
  <tr>
    <td><img src="assets/hero_quad.png" alt="CPU-rendered 2x2 diagnostic quad PNG (Layer 1 / Mid / Worst Bridge / X-Z Profile)" width="100%" /></td>
    <td><img src="assets/hero_layer.png" alt="Pure-Rust single-layer toolpath zoom showing perimeters, infill, seams, and travel moves" width="100%" /></td>
  </tr>
</table>

```text
PROFILE: prusa | Original Prusa MINI & MINI+ Input Shaper | 0.20mm STRUCTURAL @MINIIS 0.4 | Generic PLA @MINIIS
STATUS:  OK | layers=110 | time=31m 7s (L1=1m 41s) | filament=6.77g (2.27m, $0.17) | 1819ms
BED:     180x180x180 mm | footprint=44.6 x 45.3 x 22.0 mm | L1_area=1533.2 mm²
PATHS:   ext_perim=17.7% | perim=17.2% | infill=60.6% | overhang=0.0% | bridge=4.5% | support=0.0%
ALERTS:  worst_bridge=L21 (Z=4.20mm, 2444.5mm, max_span=39.6mm) | seams=180 | flow_p99=10.8mm³/s (peak=15.0)
```

## Features

- **Lean 4-tool MCP surface (<900 tokens total schema):** `profiles`, `slice`, `layer`, and `compare` over standard newline-delimited JSON-RPC 2.0 stdio.
- **Auto-detects native & Flatpak slicers:**
  - **PrusaSlicer (`v0.1+`):** Native `PATH`, Flatpak `com.prusa3d.PrusaSlicer`, macOS `.app`, Windows, or `SLICE_MCP_SLICER`. Enforces plain-text G-code (`--binary-gcode=0`), auto-centers models on the bed, and exports Printables-ready project `.3mf` files (`--out-3mf`, `Metadata/Slic3r_PE.config`, and `--thumbnail` or auto-rendered X-Z thumbnail).
  - **OrcaSlicer & Bambu Studio (`v0.2+`):** Shared JSON & OrcaSlicer 2.5+ `.opc` (`ZCRO`) preset backend (`--slicer bambu|orca`, Flatpak `com.bambulab.BambuStudio` / `com.orcaslicer.OrcaSlicer` / `io.github.softfever.OrcaSlicer`) with `"inherits"`/`"include"` preset resolution, CLI overrides, `--auto-orient`, and MakerWorld-ready `.gcode.3mf` export & direct inspection.
  - **Multi-file plating (`v0.2`):** Pass multiple models or `files: [{path, copies, rotate_x/y/z}]` to arrange and slice whole plates without overlap.
  - **v0.3 (roadmap):** Per-part AMS/MMU filament assignment, toolchange & flush-waste metrics, and multi-plate projects.
- **Pure-Rust G-code toolpath analyzer:** Normalizes PrusaSlicer, OrcaSlicer, and Bambu Studio `;TYPE:` / `; FEATURE:` comments, parses `G0`/`G1` (`M82`/`M83`, `G90`/`G91`, `G92`, `F`), widths, external-perimeter seams, overhangs, bridges (including max span), supports, first-layer adhesion area, floating/unanchored perimeter checks, minimum-layer-time cooling hotspots, peak/p99 volumetric flow, and footer time/filament/cost stats.
- **Pure-Rust `.3mf` & `.gcode.3mf` ZIP handler:** In-memory `flate2`/`crc32fast` reader/writer (zero external `unzip`/`zip` dependencies) for `layer`/`inspect` on `.gcode.3mf` archives and Printables project `.3mf` patching.
- **Pure-Rust CPU PNG renderer:**
  - `slice`: `1024×768` 2×2 diagnostic quad (**Layer 1** / **Worst Overhang or Mid** / **Worst Bridge or Upper** / **X-Z Side Profile Overview**) with color legend, scale bar, and seam markers.
  - `layer`: `1024×768` single-layer zoom by layer index or `Z` height with optional travel overlay.
  - `compare`: Side-by-side X-Z profile contact sheet + comparison table across 2–6 orientations or support/infill settings.

## Prerequisites

- **Rust toolchain** (`cargo`, Rust 2021 edition) to build from source.
- **One or more supported slicers** (native or Flatpak):
  - **PrusaSlicer** (`prusa-slicer` / `com.prusa3d.PrusaSlicer`)
  - **OrcaSlicer** (`orca-slicer` / `com.orcaslicer.OrcaSlicer` / `io.github.softfever.OrcaSlicer`, including 2.5+ `.opc` preset bundles)
  - **Bambu Studio** (`bambu-studio` / `com.bambulab.BambuStudio`)

## Quickstart & Installation

### Option 1 — Prebuilt Binary (No Rust Required)

Download the latest archive for Linux, macOS (Apple Silicon / Intel), or Windows from **GitHub Releases**, extract `slice-mcp` onto your `PATH`, and verify detected slicers:

```bash
slice-mcp profiles
```

### Option 2 — Build from Source with Cargo

Install directly into Cargo's bin directory (`~/.cargo/bin/slice-mcp`):

```bash
cargo install --path .
```

Or build a standalone release binary at `target/release/slice-mcp`:

```bash
cargo build --release
```

### Locating Slicers (`SLICE_MCP_SLICER`)

By default, `slice-mcp` auto-detects installed slicers across `PATH`, Linux Flatpaks, macOS `.app` bundles, and Windows `Program Files` paths. To force a specific binary, set `SLICE_MCP_SLICER`:

- **Linux:** `SLICE_MCP_SLICER=/usr/bin/prusa-slicer` (or `flatpak run com.prusa3d.PrusaSlicer` is auto-detected)
- **macOS:** `SLICE_MCP_SLICER=/Applications/PrusaSlicer.app/Contents/MacOS/PrusaSlicer`
- **Windows:** `SLICE_MCP_SLICER="C:\Program Files\Prusa3D\PrusaSlicer\prusa-slicer-console.exe"`

## MCP Client Configuration

Add `slice-mcp` to your MCP client configuration (Claude Code, Claude Desktop, Cursor, VS Code, or any stdio MCP client):

```json
{
  "mcpServers": {
    "slice-mcp": {
      "command": "slice-mcp",
      "args": ["mcp"]
    }
  }
}
```

If `slice-mcp` or your preferred slicer is not on your client's default `PATH`, provide explicit paths:

```json
{
  "mcpServers": {
    "slice-mcp": {
      "command": "/path/to/slice-mcp",
      "args": ["mcp"],
      "env": {
        "SLICE_MCP_SLICER": "/path/to/prusa-slicer"
      }
    }
  }
}
```

## MCP Tools

| Tool | Purpose |
| --- | --- |
| `profiles` | Lists detected slicer backends, installed printers (nozzle, bed dimensions, extruders), and compatible print/material profiles. |
| `slice` | Headlessly slices a `.3mf`/`.stl` model (or multi-file plate), returning a ~100-token toolpath summary (time, grams, cost, overhangs, bridges, supports, alerts) plus a `1024×768` 2×2 diagnostic quad PNG. |
| `layer` | Inspects a specific layer (by 1-based index or `Z` height in mm) from `.gcode`, `.gcode.3mf`, or a model, with per-feature metrics and a `1024×768` single-layer PNG (optional travel overlay). |
| `compare` | Slices 2–6 orientations or settings, returning a pipe-delimited comparison table plus a side-by-side X-Z profile contact sheet PNG. |

Example `slice` and `layer` text output:

```text
PROFILE: prusa | Original Prusa MINI & MINI+ Input Shaper | 0.20mm STRUCTURAL @MINIIS 0.4 | Generic PLA @MINIIS
STATUS:  OK | layers=110 | time=31m 7s (L1=1m 41s) | filament=6.77g (2.27m, $0.17) | 1819ms
BED:     180x180x180 mm | footprint=44.6 x 45.3 x 22.0 mm | L1_area=1533.2 mm²
PATHS:   ext_perim=17.7% | perim=17.2% | infill=60.6% | overhang=0.0% | bridge=4.5% | support=0.0%
ALERTS:  worst_bridge=L21 (Z=4.20mm, 2444.5mm, max_span=39.6mm) | seams=180 | flow_p99=10.8mm³/s (peak=15.0)
```

```text
LAYER:  1/110 | Z=0.20 mm | height=0.20 mm | area=1533.2 mm² | seams=4
PATHS:  ext=229.0mm | perim=221.6mm | overhang=0.0mm | bridge=0.0mm | support=0.0mm | travel=278.5mm
```

## CLI Usage

```bash
# List detected slicers, printers, and compatible profiles
slice-mcp profiles
slice-mcp profiles --slicer bambu
slice-mcp profiles --printer "MINI"

# Slice a model, print toolpath summary, and save a 2x2 diagnostic quad PNG
slice-mcp slice --out quad.png model.3mf
slice-mcp slice --supports organic --infill 20 --rotate-x 90 --gcode out.gcode --out-3mf kit.3mf --thumbnail hero.png --out quad.png model.3mf
slice-mcp slice --slicer bambu --out-3mf plate.gcode.3mf model.stl

# Multi-file plating
slice-mcp slice --out-3mf plate.3mf base.stl lid.stl lid.stl

# Inspect a specific layer or Z height (from .gcode, .gcode.3mf, or model)
slice-mcp layer --layer 1 --travel --out layer1.png out.gcode
slice-mcp layer --z 12.0 --plate 1 --out z12.png plate.gcode.3mf

# Compare orientations or settings
slice-mcp compare --variants '[{"label":"flat","rotate_x":0},{"label":"side","rotate_x":90}]' --out compare.png model.3mf

# Analyze an existing .gcode or .gcode.3mf file without re-slicing
slice-mcp inspect --out quad.png existing.gcode.3mf

# Run the stdio MCP server
slice-mcp mcp
```

## Documentation

- [`SPEC.md`](SPEC.md) — Full technical specification, v0.2/v0.3 roadmap (OrcaSlicer/Bambu Studio, Printables/MakerWorld `.3mf` export, multi-file plating), and Gherkin verification scenarios.
- [`AGENTS.md`](AGENTS.md) — Architecture overview and contributor/agent verification checklist.

## License

Licensed under the [MIT License](LICENSE).
