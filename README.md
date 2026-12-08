# slice-mcp

**A ~750 KB pure-Rust MCP server & CLI that gives AI agents headless 3D-print slicing, real print time/filament/support metrics, G-code toolpath diagnostics, Printables/MakerWorld project `.3mf` export, and CPU layer PNG renders — with zero GUI, Python, or Node.js dependencies.**

`slice-mcp` closes the gap between parametric CAD (`scad-mcp`, CadQuery, FreeCAD) and the physical printer by turning `.3mf` / `.stl` files into verified G-code and slicer project files with visual toolpath feedback.

```text
PROFILE: Original Prusa MINI & MINI+ Input Shaper | 0.20mm STRUCTURAL @MINIIS 0.4 | Generic PLA @MINIIS
STATUS:  OK | layers=120 | time=25m 12s (L1=24s) | filament=4.80g (1.61m, $0.12) | 1617ms
BED:     180x180x180 mm | footprint=84.7 x 8.7 x 24.0 mm | L1_area=171.7 mm²
PATHS:   ext_perim=47.9% | perim=46.9% | infill=5.0% | overhang=0.0% | bridge=0.2% | support=0.0%
ALERTS:  worst_bridge=L116 (Z=23.20mm, 93.0mm, max_span=7.1mm) | seams=120
```

## Features

- **Lean 4-tool MCP surface (<900 tokens total schema):** `profiles`, `slice`, `layer`, and `compare` over standard newline-delimited JSON-RPC 2.0 stdio.
- **Auto-detects native & Flatpak slicers:**
  - **v0.1 (live):** PrusaSlicer (native `PATH` or Flatpak `com.prusa3d.PrusaSlicer`, or override via `SLICE_MCP_SLICER`). Automatically enforces plain-text G-code (`--binary-gcode=0`), auto-centers models on the bed, and stages cache files under `~/.cache/slice-mcp/` for Flatpak sandbox compatibility.
  - **v0.2 (specified in [`SPEC.md`](SPEC.md)):** OrcaSlicer & Bambu Studio shared JSON-preset backend, Printables/MakerWorld project `.3mf` export (`out_3mf` + embedded `Slic3r_PE.config` & optional `printshot` thumbnail), multi-file plating (`files`), `.gcode.3mf` direct inspection, and floating-perimeter / cooling-hotspot / peak-flow alerts.
  - **v0.3 (roadmap):** Per-part AMS/MMU filament assignment, toolchange & flush-waste metrics, and multi-plate projects.
- **Pure-Rust G-code toolpath analyzer:** Normalizes PrusaSlicer, OrcaSlicer, and Bambu Studio `;TYPE:` comments, parses `G0`/`G1` (`M82`/`M83`, `G90`/`G91`, `G92`), widths, external-perimeter seams, overhangs, bridges (including max span), supports, first-layer adhesion area, and footer time/filament/cost stats.
- **Pure-Rust CPU PNG renderer:**
  - `slice`: `1024×768` 2×2 diagnostic quad (**Layer 1** / **Worst Overhang or Mid** / **Worst Bridge or Upper** / **X-Z Side Profile Overview**) with color legend, scale bar, and seam markers.
  - `layer`: `1024×768` single-layer zoom by layer index or `Z` height with optional travel overlay.
  - `compare`: Side-by-side X-Z profile contact sheet + comparison table across 2–6 orientations or support/infill settings.

## MCP Tools

| Tool | Purpose |
| --- | --- |
| `profiles` | Lists detected slicer backends, installed printers (nozzle, bed dimensions, extruders), and compatible print/material profiles. |
| `slice` | Headlessly slices a `.3mf`/`.stl` model, returning a ~100-token toolpath summary (time, grams, cost, overhangs, bridges, supports, alerts) plus a `1024×768` 2×2 diagnostic quad PNG. |
| `layer` | Inspects a specific layer (by 1-based index or `Z` height in mm) with per-feature metrics and a `1024×768` single-layer PNG (optional travel overlay). |
| `compare` | Slices 2–6 orientations or settings, returning a pipe-delimited comparison table plus a side-by-side X-Z profile contact sheet PNG. |

## Build & Install

```bash
cargo build --release
# or install to ~/.cargo/bin/slice-mcp
cargo install --path .
```

## MCP Client Configuration

```json
{
  "mcpServers": {
    "slice-mcp": {
      "command": "/path/to/slice-mcp",
      "args": ["mcp"]
    }
  }
}
```

## CLI Usage

```bash
# List installed printers and compatible profiles
slice-mcp profiles
slice-mcp profiles --printer "MINI"

# Slice a model, print toolpath summary, and save a 2x2 diagnostic quad PNG
slice-mcp slice --out quad.png model.3mf
slice-mcp slice --supports organic --infill 20 --rotate-x 90 --gcode out.gcode --out quad.png model.3mf

# Inspect a specific layer or Z height (with optional travel moves)
slice-mcp layer --layer 1 --travel --out layer1.png out.gcode
slice-mcp layer --z 12.0 --out z12.png out.gcode

# Analyze an existing .gcode file without re-slicing
slice-mcp inspect --out quad.png existing.gcode

# Run the stdio MCP server
slice-mcp mcp
```

## Documentation

- [`SPEC.md`](SPEC.md) — Full technical specification, v0.2/v0.3 roadmap (OrcaSlicer/Bambu Studio, Printables/MakerWorld `.3mf` export, multi-file plating), and Gherkin verification scenarios.

## License

Licensed under the [MIT License](LICENSE).
