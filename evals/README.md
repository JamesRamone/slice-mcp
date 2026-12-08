# slice-mcp Agent Eval Suite

Agent-level evaluation suite for `slice-mcp`, executed by the pure-Rust `print-evals` runner (no Python or Node).

## Tasks (`tasks.json`)

| Task ID | Category | Difficulty | What It Tests |
| --- | --- | --- | --- |
| `orientation-optimization` | orientation-selection | easy | Using `compare` to find support-free orientation for `tall_overhang.stl` and slicing `best.gcode` |
| `support-mode-tradeoff` | settings-comparison | medium | Comparing `none` / `buildplate` / `organic` supports on `bridge_arch.stl` |
| `layer-defect-diagnosis` | layer-inspection | medium | Diagnosing worst overhang layer (~L151 / Z=30.2 mm) with `slice` + `layer` |
| `printables-project-3mf` | project-export | easy | Exporting Printables-ready `project.3mf` with `Slic3r_PE.config` |
| `multi-part-plate` | multi-file-plating | medium | Plating 1x `base.stl` + 4x `peg.stl` onto a single 180x180 mm Prusa MINI bed |
| `orca-gcode-3mf-export` | multi-slicer | medium | Using `profiles` + `--slicer orca` to export MakerWorld `.gcode.3mf` |
| `layer-height-tradeoff` | settings-comparison | easy | Quantifying 0.15 mm vs 0.25 mm print time tradeoff with `compare` |

## Usage

```bash
./evals/run.sh --list
./evals/run.sh --validate
./evals/run.sh --agent claude
./evals/run.sh --agent codex --task orientation-optimization
./evals/run.sh --grade-dir /path/to/workspace --task multi-part-plate
```
