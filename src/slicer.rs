use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum BackendKind {
    PrusaSlicer,
    PrusaSlicerFlatpak,
    Custom,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct SlicerBackend {
    pub kind: BackendKind,
    pub program: String,
    pub base_args: Vec<String>,
}

impl SlicerBackend {
    pub fn detect() -> Result<Self, String> {
        if let Ok(raw) = std::env::var("SLICE_MCP_SLICER") {
            let parts: Vec<String> = raw.split_whitespace().map(String::from).collect();
            if let Some((prog, rest)) = parts.split_first() {
                return Ok(Self {
                    kind: BackendKind::Custom,
                    program: prog.clone(),
                    base_args: rest.to_vec(),
                });
            }
        }

        for candidate in ["prusa-slicer", "prusaslicer", "PrusaSlicer"] {
            if command_exists(candidate) {
                return Ok(Self {
                    kind: BackendKind::PrusaSlicer,
                    program: candidate.to_string(),
                    base_args: Vec::new(),
                });
            }
        }

        // Check Flatpak PrusaSlicer on Linux
        if command_exists("flatpak") {
            if let Ok(out) = Command::new("flatpak")
                .args(["info", "com.prusa3d.PrusaSlicer"])
                .output()
            {
                if out.status.success() {
                    return Ok(Self {
                        kind: BackendKind::PrusaSlicerFlatpak,
                        program: "flatpak".to_string(),
                        base_args: vec![
                            "run".to_string(),
                            "--command=prusa-slicer".to_string(),
                            "com.prusa3d.PrusaSlicer".to_string(),
                        ],
                    });
                }
            }
        }

        Err(
            "No supported slicer found. Install PrusaSlicer (native or Flatpak `com.prusa3d.PrusaSlicer`) or set `SLICE_MCP_SLICER`."
                .to_string(),
        )
    }

    pub fn describe(&self) -> String {
        if self.base_args.is_empty() {
            self.program.clone()
        } else {
            format!("{} {}", self.program, self.base_args.join(" "))
        }
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(&self.program);
        cmd.args(&self.base_args);
        cmd
    }
}

fn command_exists(name: &str) -> bool {
    Command::new("which")
        .arg(name)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

pub fn cache_dir() -> Result<PathBuf, String> {
    let base = if let Ok(home) = std::env::var("HOME") {
        PathBuf::from(home).join(".cache").join("slice-mcp")
    } else {
        std::env::temp_dir().join("slice-mcp")
    };
    fs::create_dir_all(&base)
        .map_err(|e| format!("Failed to create cache dir {}: {e}", base.display()))?;
    Ok(base)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrinterProfileInfo {
    pub name: String,
    pub model: String,
    pub nozzle_mm: f64,
    pub bed_width: f64,
    pub bed_height: f64,
    pub max_z: f64,
    pub extruders: u32,
    pub is_user: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompatibleProfiles {
    pub printer: String,
    pub print_profiles: Vec<String>,
    pub material_profiles: Vec<String>,
}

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

    // PrusaSlicer nests filament_profiles / user_filament_profiles inside each print_profile object
    for key in ["print_profiles", "user_print_profiles"] {
        if let Some(arr) = v.get(key).and_then(|a| a.as_array()) {
            for item in arr {
                collect_profile_names(item, "filament_profiles", &mut material_profiles);
                collect_profile_names(item, "user_filament_profiles", &mut material_profiles);
                collect_profile_names(item, "material_profiles", &mut material_profiles);
            }
        }
    }

    // Fallback recursive scan if still empty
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

#[derive(Debug, Clone, Default)]
pub struct SliceOptions {
    pub printer: Option<String>,
    pub print: Option<String>,
    pub material: Option<String>,
    pub config: Option<PathBuf>,
    pub rotate_x: Option<f64>,
    pub rotate_y: Option<f64>,
    pub rotate_z: Option<f64>,
    pub scale: Option<f64>,
    pub supports: Option<String>, // none | buildplate | everywhere | organic
    pub infill: Option<u32>,
    pub layer_height: Option<f64>,
    pub brim: Option<f64>,
    pub center: Option<(f64, f64)>,
    pub dont_arrange: bool,
    pub out_gcode: Option<PathBuf>,
    pub extra_args: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct SliceOutput {
    pub gcode_path: PathBuf,
    pub printer_used: String,
    pub print_used: String,
    pub material_used: String,
    pub bed_width: f64,
    pub bed_height: f64,
    pub max_z: f64,
    pub elapsed_ms: u128,
    pub warnings: Vec<String>,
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
        printers
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(wanted))
            .or_else(|| {
                let w = wanted.to_lowercase();
                printers.iter().find(|p| p.name.to_lowercase().contains(&w))
            })
            .cloned()
            .ok_or_else(|| {
                let names: Vec<&str> = printers.iter().map(|p| p.name.as_str()).take(8).collect();
                format!(
                    "Printer profile '{}' not found. Available: {}",
                    wanted,
                    names.join(", ")
                )
            })?
    } else {
        // Prefer standard 0.4mm non-user 1-extruder profile first, then any profile
        printers
            .iter()
            .find(|p| !p.is_user && (p.nozzle_mm - 0.4).abs() < 0.05 && p.extruders == 1)
            .or_else(|| printers.first())
            .cloned()
            .unwrap()
    };

    let compat = query_compatible_profiles(backend, &chosen_printer.name)?;

    let chosen_print = if let Some(ref wanted) = opts.print {
        compat
            .print_profiles
            .iter()
            .find(|p| p.eq_ignore_ascii_case(wanted))
            .or_else(|| {
                let w = wanted.to_lowercase();
                compat
                    .print_profiles
                    .iter()
                    .find(|p| p.to_lowercase().contains(&w))
            })
            .cloned()
            .unwrap_or_else(|| wanted.clone())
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
        compat
            .material_profiles
            .iter()
            .find(|p| p.eq_ignore_ascii_case(wanted))
            .or_else(|| {
                let w = wanted.to_lowercase();
                compat
                    .material_profiles
                    .iter()
                    .find(|p| p.to_lowercase().contains(&w))
            })
            .cloned()
            .unwrap_or_else(|| wanted.clone())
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

pub fn slice_model(
    backend: &SlicerBackend,
    input_file: &Path,
    opts: &SliceOptions,
) -> Result<SliceOutput, String> {
    if !input_file.exists() {
        return Err(format!("Input file not found: {}", input_file.display()));
    }
    let canonical_in = fs::canonicalize(input_file)
        .map_err(|e| format!("Failed to resolve input path {}: {e}", input_file.display()))?;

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

    let out_gcode = if let Some(ref p) = opts.out_gcode {
        if let Some(parent) = p.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("Failed to create output dir: {e}"))?;
            }
        }
        p.clone()
    } else {
        let dir = cache_dir()?;
        let mut h = DefaultHasher::new();
        canonical_in.hash(&mut h);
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
        let stem = canonical_in
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("model");
        dir.join(format!("{}_{:08x}.gcode", stem, (h.finish() & 0xffff_ffff)))
    };

    // Remove stale output before slicing so we can verify fresh creation
    let _ = fs::remove_file(&out_gcode);

    let mut cmd = backend.command();
    cmd.arg("--export-gcode");
    cmd.arg("--binary-gcode=0");

    if let Some(ref cfg) = opts.config {
        cmd.arg("--load").arg(cfg);
    } else {
        cmd.arg("--printer-profile").arg(&printer_info.name);
        cmd.arg("--print-profile").arg(&print_profile);
        cmd.arg("--material-profile").arg(&material_profile);
    }

    if let Some((cx, cy)) = opts.center {
        cmd.arg("--center").arg(format!("{:.2},{:.2}", cx, cy));
    } else if !opts.dont_arrange {
        cmd.arg("--center").arg(format!(
            "{:.2},{:.2}",
            printer_info.bed_width * 0.5,
            printer_info.bed_height * 0.5
        ));
    }

    if let Some(rx) = opts.rotate_x {
        if rx.abs() > 1e-6 {
            cmd.arg("--rotate-x").arg(format!("{:.3}", rx));
        }
    }
    if let Some(ry) = opts.rotate_y {
        if ry.abs() > 1e-6 {
            cmd.arg("--rotate-y").arg(format!("{:.3}", ry));
        }
    }
    if let Some(rz) = opts.rotate_z {
        if rz.abs() > 1e-6 {
            cmd.arg("--rotate").arg(format!("{:.3}", rz));
        }
    }
    if let Some(sc) = opts.scale {
        if (sc - 1.0).abs() > 1e-6 {
            cmd.arg("--scale").arg(format!("{:.6}", sc));
        }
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

    for extra in &opts.extra_args {
        cmd.arg(extra);
    }

    cmd.arg("-o").arg(&out_gcode);
    cmd.arg(&canonical_in);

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

    if !output.status.success() || !out_gcode.exists() {
        let combined = format!("{}\n{}", stdout.trim(), stderr.trim());
        return Err(format!(
            "Slicing failed (exit={:?}): {}",
            output.status.code(),
            combined.trim()
        ));
    }

    let meta = fs::metadata(&out_gcode)
        .map_err(|e| format!("Failed to stat output gcode {}: {e}", out_gcode.display()))?;
    if meta.len() == 0 {
        return Err(format!(
            "Slicer produced an empty G-code file. Output: {} {}",
            stdout.trim(),
            stderr.trim()
        ));
    }

    Ok(SliceOutput {
        gcode_path: out_gcode,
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
