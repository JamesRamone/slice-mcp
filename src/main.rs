mod gcode;
mod mcp;
mod render;
mod slicer;
mod threemf;

use gcode::{FeatureType, ParsedGcode};
use render::{render_diagnostic_quad, render_single_layer};
use serde_json::Value;
use slicer::{
    query_compatible_profiles, query_printers, slice_model, slice_plate, PlateInput, SliceOptions,
    SlicerBackend,
};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" {
        print_usage();
        return;
    }

    let res = match args[0].as_str() {
        "mcp" => mcp::run_stdio_server(),
        "profiles" => cmd_profiles(&args[1..]),
        "slice" => cmd_slice(&args[1..]),
        "layer" => cmd_layer(&args[1..]),
        "compare" => cmd_compare(&args[1..]),
        "inspect" => cmd_inspect(&args[1..]),
        other => Err(format!(
            "Unknown subcommand: `{other}`. Run `slice-mcp --help`."
        )),
    };

    if let Err(e) = res {
        eprintln!("error: {e}");
        process::exit(1);
    }
}

fn print_usage() {
    println!(
        "slice-mcp {} — Headless 3D-print slicer MCP server & CLI\n\n\
USAGE:\n  \
  slice-mcp mcp                                                               # Run stdio MCP JSON-RPC 2.0 server\n  \
  slice-mcp profiles [--slicer prusa|orca|bambu] [--printer <name>]           # List detected slicers, printers, or compatible profiles\n  \
  slice-mcp slice [OPTIONS] <file.3mf|file.stl>...                            # Slice 1+ models, print diagnostics, optional quad PNG / .gcode / project .3mf\n  \
  slice-mcp layer [--layer <N> | --z <mm>] [--plate <N>] [--travel] [--out layer.png] <file.gcode|file.gcode.3mf|model>\n  \
  slice-mcp compare --variants <json> [--out sheet.png] <file.3mf|file.stl>   # Sweep orientations/settings and compare metrics\n  \
  slice-mcp inspect [--plate <N>] [--out quad.png] <file.gcode|file.gcode.3mf> # Analyze existing G-code or sliced 3MF without re-slicing\n\n\
SLICE OPTIONS:\n  \
  --slicer <backend>     prusa | orca | bambu (auto-detected if omitted)\n  \
  --printer <name>       Printer profile (auto-selected if omitted)\n  \
  --print <name>         Print/process profile (default: 0.20mm)\n  \
  --material <name>      Filament/material profile (default: PLA)\n  \
  --config <file.ini>    Load PrusaSlicer .ini config directly\n  \
  --supports <mode>      none | buildplate | everywhere | organic\n  \
  --infill <0..100>      Infill density percent\n  \
  --layer-height <mm>    Layer height in mm\n  \
  --brim <mm>            Brim width in mm\n  \
  --rotate-x <deg>       Rotate around X axis\n  \
  --rotate-y <deg>       Rotate around Y axis\n  \
  --rotate-z <deg>       Rotate around Z axis\n  \
  --auto-orient          Use native slicer auto-orient (Orca/Bambu)\n  \
  --gcode <out.gcode>    Save sliced G-code to path\n  \
  --out-3mf <out.3mf>    Export Printables/MakerWorld project .3mf\n  \
  --thumbnail <img.png>  Embed thumbnail PNG inside PrusaSlicer project .3mf\n  \
  --out <quad.png>       Save 2x2 diagnostic quad PNG to path",
        env!("CARGO_PKG_VERSION")
    );
}

fn cmd_profiles(args: &[String]) -> Result<(), String> {
    let mut slicer_filter: Option<String> = None;
    let mut printer_filter: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--slicer" => slicer_filter = Some(next_arg(args, &mut i)?),
            "--printer" => printer_filter = Some(next_arg(args, &mut i)?),
            other => return Err(format!("Unexpected argument: {other}")),
        }
    }

    let backends = if let Some(ref s) = slicer_filter {
        vec![SlicerBackend::select(Some(s))?]
    } else {
        let all = SlicerBackend::detect_all();
        if all.is_empty() {
            return Err("No supported slicer found.".to_string());
        }
        all
    };

    if let Some(wanted) = printer_filter {
        for backend in &backends {
            let Ok(printers) = query_printers(backend) else {
                if slicer_filter.is_some() {
                    query_printers(backend)?;
                }
                continue;
            };
            if let Some(matched) = slicer::match_printer(&printers, &wanted) {
                let compat = query_compatible_profiles(backend, &matched.name)?;
                println!("SLICER: {}", backend.describe());
                println!(
                    "PRINTER: {} (nozzle={:.2}mm, bed={:.0}x{:.0}x{:.0}mm)",
                    matched.name,
                    matched.nozzle_mm,
                    matched.bed_width,
                    matched.bed_height,
                    matched.max_z
                );
                println!("PRINT PROFILES ({}):", compat.print_profiles.len());
                for p in &compat.print_profiles {
                    println!("  - {p}");
                }
                println!("MATERIAL PROFILES ({}):", compat.material_profiles.len());
                for m in &compat.material_profiles {
                    println!("  - {m}");
                }
                return Ok(());
            }
        }
        return Err(format!("Printer '{}' not found.", wanted));
    }

    let mut any_ok = false;
    let mut errors = Vec::new();
    for backend in &backends {
        println!("SLICER: {}", backend.describe());
        match query_printers(backend) {
            Ok(printers) => {
                any_ok = true;
                println!("PRINTERS ({}):", printers.len());
                for p in &printers {
                    let tag = if p.is_user { " [user]" } else { "" };
                    println!(
                        "  - {}{} | nozzle={:.2}mm | bed={:.0}x{:.0}x{:.0}mm | extruders={}",
                        p.name, tag, p.nozzle_mm, p.bed_width, p.bed_height, p.max_z, p.extruders
                    );
                }
            }
            Err(e) => {
                println!("  (unavailable: {e})");
                errors.push(e);
            }
        }
    }

    if !any_ok {
        return Err(errors.join("; "));
    }
    Ok(())
}

fn cmd_slice(args: &[String]) -> Result<(), String> {
    let mut opts = SliceOptions::default();
    let mut png_out: Option<PathBuf> = None;
    let mut inputs: Vec<PathBuf> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--slicer" => {
                opts.slicer = Some(next_arg(args, &mut i)?);
            }
            "--printer" => {
                opts.printer = Some(next_arg(args, &mut i)?);
            }
            "--print" => {
                opts.print = Some(next_arg(args, &mut i)?);
            }
            "--material" => {
                opts.material = Some(next_arg(args, &mut i)?);
            }
            "--config" => {
                opts.config = Some(PathBuf::from(next_arg(args, &mut i)?));
            }
            "--supports" => {
                opts.supports = Some(next_arg(args, &mut i)?);
            }
            "--infill" => {
                let s = next_arg(args, &mut i)?;
                opts.infill = Some(s.parse().map_err(|_| format!("Invalid --infill: {s}"))?);
            }
            "--layer-height" => {
                let s = next_arg(args, &mut i)?;
                opts.layer_height = Some(
                    s.parse()
                        .map_err(|_| format!("Invalid --layer-height: {s}"))?,
                );
            }
            "--brim" => {
                let s = next_arg(args, &mut i)?;
                opts.brim = Some(s.parse().map_err(|_| format!("Invalid --brim: {s}"))?);
            }
            "--rotate-x" => {
                let s = next_arg(args, &mut i)?;
                opts.rotate_x = Some(s.parse().map_err(|_| format!("Invalid --rotate-x: {s}"))?);
            }
            "--rotate-y" => {
                let s = next_arg(args, &mut i)?;
                opts.rotate_y = Some(s.parse().map_err(|_| format!("Invalid --rotate-y: {s}"))?);
            }
            "--rotate-z" => {
                let s = next_arg(args, &mut i)?;
                opts.rotate_z = Some(s.parse().map_err(|_| format!("Invalid --rotate-z: {s}"))?);
            }
            "--auto-orient" => {
                opts.auto_orient = true;
                i += 1;
            }
            "--gcode" => {
                opts.out_gcode = Some(PathBuf::from(next_arg(args, &mut i)?));
            }
            "--out-3mf" => {
                opts.out_3mf = Some(PathBuf::from(next_arg(args, &mut i)?));
            }
            "--thumbnail" => {
                opts.thumbnail = Some(PathBuf::from(next_arg(args, &mut i)?));
            }
            "--out" => {
                png_out = Some(PathBuf::from(next_arg(args, &mut i)?));
            }
            other if !other.starts_with('-') => {
                inputs.push(PathBuf::from(other));
                i += 1;
            }
            other => {
                return Err(format!("Unknown flag: {other}"));
            }
        }
    }

    if inputs.is_empty() {
        return Err("Missing input model file (.3mf or .stl)".to_string());
    }
    opts.files = inputs
        .into_iter()
        .map(|p| PlateInput {
            path: p,
            copies: 1,
            rotate_x: opts.rotate_x,
            rotate_y: opts.rotate_y,
            rotate_z: opts.rotate_z,
        })
        .collect();

    let backend = SlicerBackend::select(opts.slicer.as_deref())?;
    let slice_out = slice_plate(&backend, &opts)?;
    let parsed = ParsedGcode::parse_file(&slice_out.gcode_path)?;

    println!(
        "PROFILE: {} | {} | {} | {}",
        slice_out.slicer_used,
        slice_out.printer_used,
        slice_out.print_used,
        slice_out.material_used
    );
    println!(
        "{}",
        parsed.format_summary(
            &slice_out.gcode_path,
            Some((slice_out.bed_width, slice_out.bed_height, slice_out.max_z)),
            Some(slice_out.elapsed_ms),
            &slice_out.warnings,
        )
    );
    if let Some(ref p3mf) = slice_out.project_3mf_path {
        println!("PROJECT: {}", p3mf.display());
    }

    if let Some(out_p) = png_out {
        let bytes = render_diagnostic_quad(&parsed)?;
        fs::write(&out_p, bytes)
            .map_err(|e| format!("Failed to write {}: {e}", out_p.display()))?;
        println!("PNG:    {}", out_p.display());
    }

    Ok(())
}

fn cmd_layer(args: &[String]) -> Result<(), String> {
    let mut layer_idx: Option<usize> = None;
    let mut target_z: Option<f32> = None;
    let mut plate: usize = 1;
    let mut show_travel = false;
    let mut png_out: Option<PathBuf> = None;
    let mut input: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--layer" => {
                let s = next_arg(args, &mut i)?;
                layer_idx = Some(s.parse().map_err(|_| format!("Invalid --layer: {s}"))?);
            }
            "--z" => {
                let s = next_arg(args, &mut i)?;
                target_z = Some(s.parse().map_err(|_| format!("Invalid --z: {s}"))?);
            }
            "--plate" => {
                let s = next_arg(args, &mut i)?;
                plate = s.parse().map_err(|_| format!("Invalid --plate: {s}"))?;
                if plate == 0 {
                    return Err("--plate must be >= 1".to_string());
                }
            }
            "--travel" => {
                show_travel = true;
                i += 1;
            }
            "--out" => {
                png_out = Some(PathBuf::from(next_arg(args, &mut i)?));
            }
            other if !other.starts_with('-') => {
                input = Some(PathBuf::from(other));
                i += 1;
            }
            other => return Err(format!("Unknown flag: {other}")),
        }
    }

    let input =
        input.ok_or_else(|| "Missing input .gcode, .gcode.3mf, or model file".to_string())?;
    let parsed = if input
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("gcode"))
        || threemf::has_embedded_gcode(&input)
    {
        threemf::parse_gcode_or_3mf(&input, plate)?
    } else {
        let backend = SlicerBackend::detect()?;
        let out = slice_model(&backend, &input, &SliceOptions::default())?;
        ParsedGcode::parse_file(&out.gcode_path)?
    };

    if parsed.layers.is_empty() {
        return Err("No layers found in G-code.".to_string());
    }

    let layer = if let Some(idx) = layer_idx {
        parsed
            .layer_by_index(idx)
            .ok_or_else(|| format!("Layer {idx} out of range (1..={})", parsed.layers.len()))?
    } else if let Some(z) = target_z {
        parsed.layer_closest_z(z).unwrap()
    } else {
        &parsed.layers[0]
    };

    println!(
        "LAYER:  {}/{} | Z={:.2} mm | height={:.2} mm | area={:.1} mm² | seams={}",
        layer.index,
        parsed.layers.len(),
        layer.z,
        layer.height,
        layer.extruded_area_mm2,
        layer.seams.len()
    );
    println!(
        "PATHS:  ext={:.1}mm | perim={:.1}mm | overhang={:.1}mm | bridge={:.1}mm | support={:.1}mm | travel={:.1}mm",
        layer.feature_len_mm[FeatureType::ExternalPerimeter as usize],
        layer.feature_len_mm[FeatureType::Perimeter as usize],
        layer.overhang_mm(),
        layer.bridge_mm(),
        layer.support_mm(),
        layer.total_travel_mm
    );

    if let Some(out_p) = png_out {
        let bytes = render_single_layer(&parsed, layer, show_travel)?;
        fs::write(&out_p, bytes)
            .map_err(|e| format!("Failed to write {}: {e}", out_p.display()))?;
        println!("PNG:    {}", out_p.display());
    }

    Ok(())
}

fn cmd_compare(args: &[String]) -> Result<(), String> {
    let mut slicer: Option<String> = None;
    let mut printer: Option<String> = None;
    let mut print: Option<String> = None;
    let mut material: Option<String> = None;
    let mut variants_raw: Option<String> = None;
    let mut png_out: Option<PathBuf> = None;
    let mut input: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--slicer" => slicer = Some(next_arg(args, &mut i)?),
            "--printer" => printer = Some(next_arg(args, &mut i)?),
            "--print" => print = Some(next_arg(args, &mut i)?),
            "--material" => material = Some(next_arg(args, &mut i)?),
            "--variants" => variants_raw = Some(next_arg(args, &mut i)?),
            "--out" => png_out = Some(PathBuf::from(next_arg(args, &mut i)?)),
            other if !other.starts_with('-') => {
                input = Some(PathBuf::from(other));
                i += 1;
            }
            other => return Err(format!("Unknown flag: {other}")),
        }
    }

    let input = input.ok_or_else(|| "Missing input model file (.3mf or .stl)".to_string())?;
    let v_str = variants_raw.ok_or_else(|| "Missing required --variants <json>".to_string())?;
    let variants_val: Value =
        serde_json::from_str(&v_str).map_err(|e| format!("Invalid --variants JSON: {e}"))?;
    let variants = variants_val
        .as_array()
        .ok_or_else(|| "--variants must be a JSON array".to_string())?;

    let (table, png) = mcp::execute_compare(
        &input,
        slicer.as_deref(),
        printer.as_deref(),
        print.as_deref(),
        material.as_deref(),
        variants,
        png_out.is_some(),
    )?;
    println!("{table}");
    if let (Some(out_p), Some(bytes)) = (png_out, png) {
        fs::write(&out_p, bytes)
            .map_err(|e| format!("Failed to write {}: {e}", out_p.display()))?;
        println!("PNG:    {}", out_p.display());
    }
    Ok(())
}

fn cmd_inspect(args: &[String]) -> Result<(), String> {
    let mut plate: usize = 1;
    let mut png_out: Option<PathBuf> = None;
    let mut input: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--plate" => {
                let s = next_arg(args, &mut i)?;
                plate = s.parse().map_err(|_| format!("Invalid --plate: {s}"))?;
                if plate == 0 {
                    return Err("--plate must be >= 1".to_string());
                }
            }
            "--out" => {
                png_out = Some(PathBuf::from(next_arg(args, &mut i)?));
            }
            other if !other.starts_with('-') => {
                input = Some(PathBuf::from(other));
                i += 1;
            }
            other => return Err(format!("Unknown flag: {other}")),
        }
    }
    let input = input.ok_or_else(|| "Missing input .gcode or .gcode.3mf file".to_string())?;
    let parsed = threemf::parse_gcode_or_3mf(Path::new(&input), plate)?;
    println!("{}", parsed.format_summary(&input, None, None, &[]));
    if let Some(out_p) = png_out {
        let bytes = render_diagnostic_quad(&parsed)?;
        fs::write(&out_p, bytes)
            .map_err(|e| format!("Failed to write {}: {e}", out_p.display()))?;
        println!("PNG:    {}", out_p.display());
    }
    Ok(())
}

fn next_arg(args: &[String], i: &mut usize) -> Result<String, String> {
    if *i + 1 >= args.len() {
        return Err(format!("Missing value for {}", args[*i]));
    }
    let val = args[*i + 1].clone();
    *i += 2;
    Ok(val)
}
