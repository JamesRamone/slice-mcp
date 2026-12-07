mod gcode;
mod mcp;
mod render;
mod slicer;

use gcode::{FeatureType, ParsedGcode};
use render::{render_diagnostic_quad, render_single_layer};
use slicer::{query_compatible_profiles, query_printers, slice_model, SliceOptions, SlicerBackend};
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
  slice-mcp mcp                                              Run stdio MCP JSON-RPC 2.0 server\n  \
  slice-mcp profiles [--printer <name>]                      List installed printers or compatible profiles\n  \
  slice-mcp slice [OPTIONS] <file.3mf|file.stl>              Slice model, print diagnostics & optional quad PNG\n  \
  slice-mcp layer [--layer <N> | --z <mm>] [--travel] [--out layer.png] <file.gcode|model>\n  \
  slice-mcp inspect [--out quad.png] <file.gcode>            Analyze an existing .gcode file\n\n\
SLICE OPTIONS:\n  \
  --printer <name>       Printer profile (auto-detected if omitted)\n  \
  --print <name>         Print profile (default: 0.20mm)\n  \
  --material <name>      Filament/material profile (default: Generic PLA)\n  \
  --config <file.ini>    Load PrusaSlicer .ini config directly\n  \
  --supports <mode>      none | buildplate | everywhere | organic\n  \
  --infill <0..100>      Infill density percent\n  \
  --layer-height <mm>    Layer height in mm\n  \
  --brim <mm>            Brim width in mm\n  \
  --rotate-x <deg>       Rotate around X axis\n  \
  --rotate-y <deg>       Rotate around Y axis\n  \
  --rotate-z <deg>       Rotate around Z axis\n  \
  --gcode <out.gcode>    Save sliced G-code to path\n  \
  --out <quad.png>       Save 2x2 diagnostic quad PNG to path",
        env!("CARGO_PKG_VERSION")
    );
}

fn cmd_profiles(args: &[String]) -> Result<(), String> {
    let mut printer_filter: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--printer" && i + 1 < args.len() {
            printer_filter = Some(args[i + 1].clone());
            i += 2;
        } else {
            return Err(format!("Unexpected argument: {}", args[i]));
        }
    }

    let backend = SlicerBackend::detect()?;
    let printers = query_printers(&backend)?;
    println!("SLICER: {}", backend.describe());

    if let Some(wanted) = printer_filter {
        let matched = printers
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(&wanted))
            .or_else(|| {
                let w = wanted.to_lowercase();
                printers.iter().find(|p| p.name.to_lowercase().contains(&w))
            })
            .ok_or_else(|| format!("Printer '{}' not found.", wanted))?;

        let compat = query_compatible_profiles(&backend, &matched.name)?;
        println!(
            "PRINTER: {} (nozzle={:.2}mm, bed={:.0}x{:.0}x{:.0}mm)",
            matched.name, matched.nozzle_mm, matched.bed_width, matched.bed_height, matched.max_z
        );
        println!("PRINT PROFILES ({}):", compat.print_profiles.len());
        for p in &compat.print_profiles {
            println!("  - {p}");
        }
        println!("MATERIAL PROFILES ({}):", compat.material_profiles.len());
        for m in &compat.material_profiles {
            println!("  - {m}");
        }
    } else {
        println!("PRINTERS ({}):", printers.len());
        for p in &printers {
            let tag = if p.is_user { " [user]" } else { "" };
            println!(
                "  - {}{} | nozzle={:.2}mm | bed={:.0}x{:.0}x{:.0}mm | extruders={}",
                p.name, tag, p.nozzle_mm, p.bed_width, p.bed_height, p.max_z, p.extruders
            );
        }
    }

    Ok(())
}

fn cmd_slice(args: &[String]) -> Result<(), String> {
    let mut opts = SliceOptions::default();
    let mut png_out: Option<PathBuf> = None;
    let mut input: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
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
            "--gcode" => {
                opts.out_gcode = Some(PathBuf::from(next_arg(args, &mut i)?));
            }
            "--out" => {
                png_out = Some(PathBuf::from(next_arg(args, &mut i)?));
            }
            other if !other.starts_with('-') => {
                input = Some(PathBuf::from(other));
                i += 1;
            }
            other => {
                return Err(format!("Unknown flag: {other}"));
            }
        }
    }

    let input = input.ok_or_else(|| "Missing input model file (.3mf or .stl)".to_string())?;
    let backend = SlicerBackend::detect()?;
    let slice_out = slice_model(&backend, &input, &opts)?;
    let parsed = ParsedGcode::parse_file(&slice_out.gcode_path)?;

    println!(
        "PROFILE: {} | {} | {}",
        slice_out.printer_used, slice_out.print_used, slice_out.material_used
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

    let input = input.ok_or_else(|| "Missing input .gcode or model file".to_string())?;
    let gcode_path = if input
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("gcode"))
        .unwrap_or(false)
    {
        input
    } else {
        let backend = SlicerBackend::detect()?;
        slice_model(&backend, &input, &SliceOptions::default())?.gcode_path
    };

    let parsed = ParsedGcode::parse_file(&gcode_path)?;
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

fn cmd_inspect(args: &[String]) -> Result<(), String> {
    let mut png_out: Option<PathBuf> = None;
    let mut input: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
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
    let input = input.ok_or_else(|| "Missing input .gcode file".to_string())?;
    let parsed = ParsedGcode::parse_file(Path::new(&input))?;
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
