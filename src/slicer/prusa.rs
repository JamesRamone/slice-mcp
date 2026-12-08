use super::{
    cache_dir, match_printer, match_profile_name, stage_input_for_slicer, CompatibleProfiles,
    PlateInput, PrinterProfileInfo, SliceOptions, SliceOutput, SlicerBackend,
};
use crate::gcode::ParsedGcode;
use crate::render::render_thumbnail_png;
use crate::threemf::{self, CombinePart};
use serde_json::Value;
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::process::Command;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub fn query_printers(backend: &SlicerBackend) -> Result<Vec<PrinterProfileInfo>, String> {
    let dir = cache_dir()?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let out_path = dir.join(format!("printers_{}_{}.json", std::process::id(), stamp));

    let output = backend
        .command()
        .args(["--query-printer-models", "-o"])
        .arg(&out_path)
        .output()
        .map_err(|e| format!("Failed to invoke slicer ({}): {e}", backend.describe()))?;

    let raw = fs::read_to_string(&out_path);
    let _ = fs::remove_file(&out_path);
    let raw = raw.map_err(|_| {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        format!(
            "Slicer did not write printer models JSON. stdout: {} stderr: {}",
            stdout.trim(),
            stderr.trim()
        )
    })?;

    let v: Value = serde_json::from_str(&raw)
        .map_err(|e| format!("Invalid JSON from --query-printer-models: {e}"))?;

    let mut printers = Vec::new();
    if let Some(models) = v.get("printer_models").and_then(|m| m.as_array()) {
        for model in models {
            let model_name = model
                .get("name")
                .and_then(|s| s.as_str())
                .unwrap_or("Unknown")
                .replace("&&", "&");
            if let Some(variants) = model.get("variants").and_then(|v| v.as_array()) {
                for var in variants {
                    let nozzle = var
                        .get("name")
                        .and_then(|n| {
                            n.as_f64()
                                .or_else(|| n.as_str().and_then(|s| s.parse::<f64>().ok()))
                        })
                        .unwrap_or(0.4);

                    for (key, is_user) in
                        [("printer_profiles", false), ("user_printer_profiles", true)]
                    {
                        if let Some(arr) = var.get(key).and_then(|a| a.as_array()) {
                            for p in arr {
                                let Some(name) = p.get("name").and_then(|s| s.as_str()) else {
                                    continue;
                                };
                                let extruders =
                                    p.get("extruders_cnt").and_then(|n| n.as_u64()).unwrap_or(1)
                                        as u32;
                                let bed = p.get("bed");
                                let bed_w = bed
                                    .and_then(|b| b.get("width"))
                                    .and_then(|n| n.as_f64())
                                    .unwrap_or(200.0);
                                let bed_h = bed
                                    .and_then(|b| b.get("height"))
                                    .and_then(|n| n.as_f64())
                                    .unwrap_or(200.0);
                                let max_z = bed
                                    .and_then(|b| b.get("max_print_height"))
                                    .and_then(|n| n.as_f64())
                                    .unwrap_or(200.0);
                                printers.push(PrinterProfileInfo {
                                    name: name.to_string(),
                                    model: model_name.clone(),
                                    nozzle_mm: nozzle,
                                    bed_width: bed_w,
                                    bed_height: bed_h,
                                    max_z,
                                    extruders,
                                    is_user,
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(printers)
}

pub fn query_compatible_profiles(
    backend: &SlicerBackend,
    printer_profile: &str,
) -> Result<CompatibleProfiles, String> {
    let dir = cache_dir()?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let out_path = dir.join(format!("compat_{}_{}.json", std::process::id(), stamp));

    let output = backend
        .command()
        .args([
            "--query-print-filament-profiles",
            "--printer-profile",
            printer_profile,
            "-o",
        ])
        .arg(&out_path)
        .output()
        .map_err(|e| format!("Failed to invoke slicer: {e}"))?;

    let raw = fs::read_to_string(&out_path);
    let _ = fs::remove_file(&out_path);
    let raw = raw.map_err(|_| {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        format!(
            "Slicer did not write compatible profiles JSON for '{}'. stdout: {} stderr: {}",
            printer_profile,
            stdout.trim(),
            stderr.trim()
        )
    })?;

    let v: Value = serde_json::from_str(&raw)
        .map_err(|e| format!("Invalid JSON from --query-print-filament-profiles: {e}"))?;

    let mut print_profiles = Vec::new();
    let mut material_profiles = Vec::new();

    collect_profile_names(&v, "print_profiles", &mut print_profiles);
    collect_profile_names(&v, "user_print_profiles", &mut print_profiles);
    collect_profile_names(&v, "filament_profiles", &mut material_profiles);
    collect_profile_names(&v, "user_filament_profiles", &mut material_profiles);
    collect_profile_names(&v, "material_profiles", &mut material_profiles);

    for key in ["print_profiles", "user_print_profiles"] {
        if let Some(arr) = v.get(key).and_then(|a| a.as_array()) {
            for item in arr {
                collect_profile_names(item, "filament_profiles", &mut material_profiles);
                collect_profile_names(item, "user_filament_profiles", &mut material_profiles);
                collect_profile_names(item, "material_profiles", &mut material_profiles);
            }
        }
    }

    if print_profiles.is_empty() || material_profiles.is_empty() {
        collect_nested_profiles(&v, &mut print_profiles, &mut material_profiles);
    }

    Ok(CompatibleProfiles {
        printer: printer_profile.to_string(),
        print_profiles,
        material_profiles,
    })
}

fn collect_profile_names(v: &Value, key: &str, out: &mut Vec<String>) {
    if let Some(arr) = v.get(key).and_then(|a| a.as_array()) {
        for item in arr {
            if let Some(s) = item.as_str() {
                if !out.iter().any(|x| x == s) {
                    out.push(s.to_string());
                }
            } else if let Some(s) = item.get("name").and_then(|n| n.as_str()) {
                if !out.iter().any(|x| x == s) {
                    out.push(s.to_string());
                }
            }
        }
    }
}

fn collect_nested_profiles(v: &Value, prints: &mut Vec<String>, mats: &mut Vec<String>) {
    match v {
        Value::Object(map) => {
            for (k, val) in map {
                if k.contains("print") && k.contains("profile") {
                    collect_profile_names(v, k, prints);
                } else if (k.contains("filament") || k.contains("material"))
                    && k.contains("profile")
                {
                    collect_profile_names(v, k, mats);
                } else {
                    collect_nested_profiles(val, prints, mats);
                }
            }
        }
        Value::Array(arr) => {
            for item in arr {
                collect_nested_profiles(item, prints, mats);
            }
        }
        _ => {}
    }
}

pub fn resolve_defaults(
    backend: &SlicerBackend,
    opts: &SliceOptions,
) -> Result<(PrinterProfileInfo, String, String), String> {
    let printers = query_printers(backend)?;
    if printers.is_empty() {
        return Err("No printer profiles found in slicer configuration. Open PrusaSlicer once and add a printer profile, or pass --config <file.ini>.".to_string());
    }

    let chosen_printer = if let Some(ref wanted) = opts.printer {
        match_printer(&printers, wanted).cloned().ok_or_else(|| {
            let names: Vec<&str> = printers.iter().map(|p| p.name.as_str()).take(8).collect();
            format!(
                "Printer profile '{}' not found. Available: {}",
                wanted,
                names.join(", ")
            )
        })?
    } else {
        printers
            .iter()
            .find(|p| !p.is_user && (p.nozzle_mm - 0.4).abs() < 0.05 && p.extruders == 1)
            .or_else(|| printers.first())
            .cloned()
            .unwrap()
    };

    let compat = query_compatible_profiles(backend, &chosen_printer.name)?;

    let chosen_print = if let Some(ref wanted) = opts.print {
        match_profile_name(&compat.print_profiles, wanted).unwrap_or_else(|| wanted.clone())
    } else {
        compat
            .print_profiles
            .iter()
            .find(|p| p.contains("0.20mm") && (p.contains("STRUCTURAL") || p.contains("QUALITY")))
            .or_else(|| compat.print_profiles.iter().find(|p| p.contains("0.20mm")))
            .or_else(|| compat.print_profiles.first())
            .cloned()
            .ok_or_else(|| {
                format!(
                    "No compatible print profiles found for printer '{}'",
                    chosen_printer.name
                )
            })?
    };

    let chosen_material = if let Some(ref wanted) = opts.material {
        match_profile_name(&compat.material_profiles, wanted).unwrap_or_else(|| wanted.clone())
    } else {
        compat
            .material_profiles
            .iter()
            .find(|p| p.starts_with("Generic PLA"))
            .or_else(|| compat.material_profiles.iter().find(|p| p.contains("PLA")))
            .or_else(|| compat.material_profiles.first())
            .cloned()
            .ok_or_else(|| {
                format!(
                    "No compatible material profiles found for printer '{}'",
                    chosen_printer.name
                )
            })?
    };

    Ok((chosen_printer, chosen_print, chosen_material))
}

fn push_profile_and_overrides(
    cmd: &mut Command,
    opts: &SliceOptions,
    printer_name: &str,
    print_profile: &str,
    material_profile: &str,
) -> Result<(), String> {
    if let Some(ref cfg) = opts.config {
        cmd.arg("--load").arg(cfg);
    } else {
        cmd.arg("--printer-profile").arg(printer_name);
        cmd.arg("--print-profile").arg(print_profile);
        cmd.arg("--material-profile").arg(material_profile);
    }

    if let Some(ref sup) = opts.supports {
        match sup.to_lowercase().as_str() {
            "none" | "off" | "false" => {
                cmd.arg("--support-material=0");
            }
            "buildplate" | "bed" => {
                cmd.arg("--support-material");
                cmd.arg("--support-material-buildplate-only");
            }
            "everywhere" | "all" | "on" | "true" => {
                cmd.arg("--support-material");
                cmd.arg("--support-material-buildplate-only=0");
            }
            "organic" | "tree" => {
                cmd.arg("--support-material");
                cmd.arg("--support-material-style=organic");
                cmd.arg("--support-material-buildplate-only");
            }
            other => {
                return Err(format!(
                    "Invalid supports value '{}'. Expected: none | buildplate | everywhere | organic",
                    other
                ));
            }
        }
    }

    if let Some(inf) = opts.infill {
        cmd.arg(format!("--fill-density={}%", inf.min(100)));
    }
    if let Some(lh) = opts.layer_height {
        if lh <= 0.0 || lh > 2.0 {
            return Err(format!("Invalid layer_height: {} mm", lh));
        }
        cmd.arg(format!("--layer-height={:.3}", lh));
    }
    if let Some(brim) = opts.brim {
        if brim < 0.0 {
            return Err(format!("Invalid brim width: {} mm", brim));
        }
        cmd.arg(format!("--brim-width={:.2}", brim));
    }
    Ok(())
}

fn push_transforms(
    cmd: &mut Command,
    rx: Option<f64>,
    ry: Option<f64>,
    rz: Option<f64>,
    scale: Option<f64>,
) {
    if let Some(rx) = rx {
        if rx.abs() > 1e-6 {
            cmd.arg("--rotate-x").arg(format!("{:.3}", rx));
        }
    }
    if let Some(ry) = ry {
        if ry.abs() > 1e-6 {
            cmd.arg("--rotate-y").arg(format!("{:.3}", ry));
        }
    }
    if let Some(rz) = rz {
        if rz.abs() > 1e-6 {
            cmd.arg("--rotate").arg(format!("{:.3}", rz));
        }
    }
    if let Some(sc) = scale {
        if (sc - 1.0).abs() > 1e-6 {
            cmd.arg("--scale").arg(format!("{:.6}", sc));
        }
    }
}

fn prepare_multi_plate_3mf(
    backend: &SlicerBackend,
    inputs: &[PlateInput],
    scale: Option<f64>,
    bed_width: f64,
    bed_height: f64,
    stamp: u128,
) -> Result<(PathBuf, Vec<PathBuf>), String> {
    let dir = cache_dir()?;
    let mut temp_files = Vec::new();
    let mut part_paths: Vec<(PathBuf, u32)> = Vec::with_capacity(inputs.len());

    for (idx, item) in inputs.iter().enumerate() {
        let staged_in = stage_input_for_slicer(backend, &item.path)?;
        let part_3mf = dir.join(format!(
            "plate_part_{}_{}_{}.3mf",
            std::process::id(),
            stamp,
            idx
        ));
        let mut cmd = backend.command();
        cmd.arg("--export-3mf");
        push_transforms(
            cmd.by_ref(),
            item.rotate_x,
            item.rotate_y,
            item.rotate_z,
            scale,
        );
        cmd.arg("-o").arg(&part_3mf).arg(&staged_in);

        let out = cmd
            .output()
            .map_err(|e| format!("Failed to prepare plate part {}: {e}", item.path.display()))?;
        if !out.status.success() || !part_3mf.exists() {
            let err_txt = format!(
                "{} {}",
                String::from_utf8_lossy(&out.stdout).trim(),
                String::from_utf8_lossy(&out.stderr).trim()
            );
            return Err(format!(
                "Failed to convert {} to 3MF for plating: {}",
                item.path.display(),
                err_txt.trim()
            ));
        }
        temp_files.push(part_3mf.clone());
        part_paths.push((part_3mf, item.copies.max(1)));
    }

    let combined_3mf = dir.join(format!(
        "plate_combined_{}_{}.3mf",
        std::process::id(),
        stamp
    ));
    let combine_parts: Vec<CombinePart<'_>> = part_paths
        .iter()
        .map(|(p, c)| CombinePart {
            three_mf_path: p.as_path(),
            copies: *c,
        })
        .collect();
    threemf::combine_3mfs(&combine_parts, &combined_3mf, bed_width, bed_height)?;
    temp_files.push(combined_3mf.clone());
    Ok((combined_3mf, temp_files))
}

trait CommandExt {
    fn by_ref(&mut self) -> &mut Self;
}
impl CommandExt for Command {
    fn by_ref(&mut self) -> &mut Self {
        self
    }
}

pub fn slice_plate(backend: &SlicerBackend, opts: &SliceOptions) -> Result<SliceOutput, String> {
    let inputs = &opts.files;
    if inputs.is_empty() {
        return Err("Missing input model file".to_string());
    }
    for inp in inputs {
        if !inp.path.exists() {
            return Err(format!("Input file not found: {}", inp.path.display()));
        }
    }

    let (printer_info, print_profile, material_profile) = if opts.config.is_some() {
        (
            PrinterProfileInfo {
                name: opts
                    .printer
                    .clone()
                    .unwrap_or_else(|| "custom-config".to_string()),
                model: "custom".to_string(),
                nozzle_mm: 0.4,
                bed_width: 200.0,
                bed_height: 200.0,
                max_z: 200.0,
                extruders: 1,
                is_user: true,
            },
            opts.print.clone().unwrap_or_else(|| "custom".to_string()),
            opts.material
                .clone()
                .unwrap_or_else(|| "custom".to_string()),
        )
    } else {
        resolve_defaults(backend, opts)?
    };

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = cache_dir()?;

    let is_multi = inputs.len() > 1 || inputs[0].copies > 1;
    let mut cleanup_files: Vec<PathBuf> = Vec::new();

    let (effective_input, apply_transforms_on_cmd, preserve_arrangement) = if is_multi {
        let (combined, temps) = prepare_multi_plate_3mf(
            backend,
            inputs,
            opts.scale,
            printer_info.bed_width,
            printer_info.bed_height,
            stamp,
        )?;
        cleanup_files.extend(temps);
        (combined, false, true)
    } else {
        let staged = stage_input_for_slicer(backend, &inputs[0].path)?;
        (staged, true, false)
    };

    // Always write G-code into cache_dir first (Flatpak-accessible), then copy to opts.out_gcode if needed.
    let mut h = DefaultHasher::new();
    for inp in inputs {
        fs::canonicalize(&inp.path)
            .unwrap_or_else(|_| inp.path.clone())
            .hash(&mut h);
        inp.copies.hash(&mut h);
        inp.rotate_x.map(|v| v.to_bits()).hash(&mut h);
        inp.rotate_y.map(|v| v.to_bits()).hash(&mut h);
        inp.rotate_z.map(|v| v.to_bits()).hash(&mut h);
    }
    printer_info.name.hash(&mut h);
    print_profile.hash(&mut h);
    material_profile.hash(&mut h);
    opts.rotate_x.map(|v| v.to_bits()).hash(&mut h);
    opts.rotate_y.map(|v| v.to_bits()).hash(&mut h);
    opts.rotate_z.map(|v| v.to_bits()).hash(&mut h);
    opts.supports.hash(&mut h);
    opts.infill.hash(&mut h);
    opts.layer_height.map(|v| v.to_bits()).hash(&mut h);
    opts.brim.map(|v| v.to_bits()).hash(&mut h);
    let stem = inputs[0]
        .path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("model");
    let staged_gcode = dir.join(format!("{}_{:08x}.gcode", stem, (h.finish() & 0xffff_ffff)));
    let _ = fs::remove_file(&staged_gcode);

    let mut cmd = backend.command();
    cmd.arg("--export-gcode");
    cmd.arg("--binary-gcode=0");
    push_profile_and_overrides(
        &mut cmd,
        opts,
        &printer_info.name,
        &print_profile,
        &material_profile,
    )?;

    if preserve_arrangement || opts.dont_arrange {
        cmd.arg("--dont-arrange");
    } else if let Some((cx, cy)) = opts.center {
        cmd.arg("--center").arg(format!("{:.2},{:.2}", cx, cy));
    } else {
        cmd.arg("--center").arg(format!(
            "{:.2},{:.2}",
            printer_info.bed_width * 0.5,
            printer_info.bed_height * 0.5
        ));
    }

    if apply_transforms_on_cmd {
        let rx = inputs[0].rotate_x.or(opts.rotate_x);
        let ry = inputs[0].rotate_y.or(opts.rotate_y);
        let rz = inputs[0].rotate_z.or(opts.rotate_z);
        push_transforms(&mut cmd, rx, ry, rz, opts.scale);
    }

    for extra in &opts.extra_args {
        cmd.arg(extra);
    }

    cmd.arg("-o").arg(&staged_gcode);
    cmd.arg(&effective_input);

    let start = Instant::now();
    let output = cmd
        .output()
        .map_err(|e| format!("Failed to run slicer: {e}"))?;
    let elapsed_ms = start.elapsed().as_millis();

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    let mut warnings = Vec::new();
    for line in stdout.lines().chain(stderr.lines()) {
        let l = line.trim();
        if l.is_empty() {
            continue;
        }
        let low = l.to_lowercase();
        if low.contains("warning") || low.contains("stability") || low.contains("floating") {
            warnings.push(l.to_string());
        }
    }

    if !output.status.success() || !staged_gcode.exists() {
        for f in &cleanup_files {
            let _ = fs::remove_file(f);
        }
        let combined = format!("{}\n{}", stdout.trim(), stderr.trim());
        return Err(format!(
            "Slicing failed (exit={:?}): {}",
            output.status.code(),
            combined.trim()
        ));
    }

    let meta = fs::metadata(&staged_gcode).map_err(|e| {
        format!(
            "Failed to stat output gcode {}: {e}",
            staged_gcode.display()
        )
    })?;
    if meta.len() == 0 {
        for f in &cleanup_files {
            let _ = fs::remove_file(f);
        }
        return Err(format!(
            "Slicer produced an empty G-code file. Output: {} {}",
            stdout.trim(),
            stderr.trim()
        ));
    }

    let final_gcode = if let Some(ref dest) = opts.out_gcode {
        if let Some(parent) = dest.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("Failed to create output dir: {e}"))?;
            }
        }
        if dest != &staged_gcode {
            fs::copy(&staged_gcode, dest)
                .map_err(|e| format!("Failed to copy G-code to {}: {e}", dest.display()))?;
        }
        dest.clone()
    } else {
        staged_gcode
    };

    // Optional Printables-ready project .3mf export
    let project_3mf_path = if let Some(ref out_3mf) = opts.out_3mf {
        let tmp_3mf = dir.join(format!("proj_{}_{}.3mf", std::process::id(), stamp));
        let tmp_ini = dir.join(format!("proj_{}_{}.ini", std::process::id(), stamp));

        let mut cmd_3mf = backend.command();
        cmd_3mf.arg("--export-3mf");
        push_profile_and_overrides(
            &mut cmd_3mf,
            opts,
            &printer_info.name,
            &print_profile,
            &material_profile,
        )?;
        if preserve_arrangement || opts.dont_arrange {
            cmd_3mf.arg("--dont-arrange");
        } else if let Some((cx, cy)) = opts.center {
            cmd_3mf.arg("--center").arg(format!("{:.2},{:.2}", cx, cy));
        } else {
            cmd_3mf.arg("--center").arg(format!(
                "{:.2},{:.2}",
                printer_info.bed_width * 0.5,
                printer_info.bed_height * 0.5
            ));
        }
        if apply_transforms_on_cmd {
            let rx = inputs[0].rotate_x.or(opts.rotate_x);
            let ry = inputs[0].rotate_y.or(opts.rotate_y);
            let rz = inputs[0].rotate_z.or(opts.rotate_z);
            push_transforms(&mut cmd_3mf, rx, ry, rz, opts.scale);
        }
        cmd_3mf.arg("-o").arg(&tmp_3mf).arg(&effective_input);
        let res_3mf = cmd_3mf
            .output()
            .map_err(|e| format!("Failed to export 3MF: {e}"))?;
        if !res_3mf.status.success() || !tmp_3mf.exists() {
            let _ = fs::remove_file(&tmp_3mf);
            for f in &cleanup_files {
                let _ = fs::remove_file(f);
            }
            return Err(format!(
                "PrusaSlicer --export-3mf failed: {} {}",
                String::from_utf8_lossy(&res_3mf.stdout).trim(),
                String::from_utf8_lossy(&res_3mf.stderr).trim()
            ));
        }

        let mut cmd_ini = backend.command();
        push_profile_and_overrides(
            &mut cmd_ini,
            opts,
            &printer_info.name,
            &print_profile,
            &material_profile,
        )?;
        cmd_ini.arg("--save").arg(&tmp_ini).arg(&effective_input);
        let res_ini = cmd_ini
            .output()
            .map_err(|e| format!("Failed to export Slic3r_PE.config: {e}"))?;
        if !res_ini.status.success() || !tmp_ini.exists() {
            let _ = fs::remove_file(&tmp_3mf);
            let _ = fs::remove_file(&tmp_ini);
            for f in &cleanup_files {
                let _ = fs::remove_file(f);
            }
            return Err(format!(
                "PrusaSlicer --save failed: {} {}",
                String::from_utf8_lossy(&res_ini.stdout).trim(),
                String::from_utf8_lossy(&res_ini.stderr).trim()
            ));
        }

        let ini_text = fs::read_to_string(&tmp_ini)
            .map_err(|e| format!("Failed to read exported INI: {e}"))?;
        let thumb_bytes = if let Some(ref tp) = opts.thumbnail {
            if !tp.exists() {
                let _ = fs::remove_file(&tmp_3mf);
                let _ = fs::remove_file(&tmp_ini);
                return Err(format!("Thumbnail PNG not found: {}", tp.display()));
            }
            Some(
                fs::read(tp)
                    .map_err(|e| format!("Failed to read thumbnail {}: {e}", tp.display()))?,
            )
        } else {
            let parsed_for_thumb = ParsedGcode::parse_file(&final_gcode)?;
            Some(render_thumbnail_png(&parsed_for_thumb)?)
        };

        threemf::patch_prusa_3mf(&tmp_3mf, out_3mf, &ini_text, thumb_bytes.as_deref())?;
        let _ = fs::remove_file(&tmp_3mf);
        let _ = fs::remove_file(&tmp_ini);
        Some(out_3mf.clone())
    } else {
        None
    };

    for f in &cleanup_files {
        let _ = fs::remove_file(f);
    }

    Ok(SliceOutput {
        slicer_used: backend.kind.as_str().to_string(),
        gcode_path: final_gcode,
        project_3mf_path,
        printer_used: printer_info.name,
        print_used: print_profile,
        material_used: material_profile,
        bed_width: printer_info.bed_width,
        bed_height: printer_info.bed_height,
        max_z: printer_info.max_z,
        elapsed_ms,
        warnings,
    })
}
