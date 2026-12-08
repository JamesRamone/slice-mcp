use super::{
    cache_dir, match_printer, match_profile_name, opc, stage_input_for_slicer, CompatibleProfiles,
    PlateInput, PrinterProfileInfo, SliceOptions, SliceOutput, SlicerBackend, SlicerKind,
};
use crate::threemf;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone)]
struct PresetEntry {
    is_user: bool,
    obj: Map<String, Value>,
}

#[derive(Default)]
struct PresetIndex {
    entries: HashMap<(String, String), PresetEntry>,
    by_name: HashMap<String, PresetEntry>,
    machines: Vec<String>,
    processes: Vec<String>,
    filaments: Vec<String>,
}

impl PresetIndex {
    fn get(&self, kind: &str, name: &str) -> Option<&PresetEntry> {
        self.entries
            .get(&(kind.to_string(), name.to_string()))
            .or_else(|| self.by_name.get(name))
    }

    fn resolve_merged(&self, kind: &str, name: &str) -> Map<String, Value> {
        let mut visited = HashSet::new();
        self.resolve_rec(kind, name, &mut visited, 0)
    }

    fn resolve_rec(
        &self,
        kind: &str,
        name: &str,
        visited: &mut HashSet<String>,
        depth: usize,
    ) -> Map<String, Value> {
        if depth > 16 || !visited.insert(format!("{kind}:{name}")) {
            return Map::new();
        }
        let Some(entry) = self.get(kind, name) else {
            return Map::new();
        };

        let mut merged = Map::new();
        if let Some(parent) = entry.obj.get("inherits").and_then(|v| v.as_str()) {
            if !parent.is_empty() {
                let parent_map = self.resolve_rec(kind, parent, visited, depth + 1);
                for (k, v) in parent_map {
                    merged.insert(k, v);
                }
            }
        }

        if let Some(includes) = entry.obj.get("include").and_then(|v| v.as_array()) {
            for inc in includes {
                if let Some(inc_name) = inc.as_str() {
                    let inc_map = self.resolve_rec("template", inc_name, visited, depth + 1);
                    for (k, v) in inc_map {
                        merged.insert(k, v);
                    }
                }
            }
        }

        for (k, v) in &entry.obj {
            if k != "inherits" && k != "include" {
                merged.insert(k.clone(), v.clone());
            }
        }
        merged
    }
}

fn app_folder_name(kind: SlicerKind) -> &'static str {
    match kind {
        SlicerKind::Orca => "OrcaSlicer",
        SlicerKind::Bambu => "BambuStudio",
        _ => "BambuStudio",
    }
}

fn discover_preset_roots(backend: &SlicerBackend) -> Vec<(PathBuf, bool)> {
    let mut roots: Vec<(PathBuf, bool)> = Vec::new();

    if let Ok(env_dirs) = std::env::var("SLICE_MCP_PRESET_DIR") {
        for part in env_dirs.split([';', ':']) {
            let trimmed = part.trim();
            if !trimmed.is_empty() {
                let p = PathBuf::from(trimmed);
                if p.exists() {
                    roots.push((p, false));
                }
            }
        }
        if !roots.is_empty() {
            return roots;
        }
    }

    let app_name = app_folder_name(backend.dispatch_kind);

    if let Some(ref fid) = backend.flatpak_id {
        if let Ok(out) = Command::new("flatpak")
            .args(["info", "--show-location", fid])
            .output()
        {
            if out.status.success() {
                let loc = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !loc.is_empty() {
                    let sys = PathBuf::from(&loc)
                        .join("files")
                        .join("share")
                        .join(app_name)
                        .join("profiles");
                    if sys.exists() {
                        roots.push((sys, false));
                    }
                }
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            let cfg = PathBuf::from(home)
                .join(".var/app")
                .join(fid)
                .join("config")
                .join(app_name);
            for (sub, is_user) in [("system", false), ("user", true)] {
                let p = cfg.join(sub);
                if p.exists() {
                    roots.push((p, is_user));
                }
            }
        }
    }

    for sys in [
        format!("/usr/share/{app_name}/profiles"),
        format!("/usr/local/share/{app_name}/profiles"),
        format!("/Applications/{app_name}.app/Contents/Resources/profiles"),
    ] {
        let p = PathBuf::from(sys);
        if p.exists() && !roots.iter().any(|(r, _)| r == &p) {
            roots.push((p, false));
        }
    }

    if let Ok(home) = std::env::var("HOME") {
        let h = PathBuf::from(home);
        for base in [
            h.join(".config").join(app_name),
            h.join("Library/Application Support").join(app_name),
        ] {
            for (sub, is_user) in [("system", false), ("user", true)] {
                let p = base.join(sub);
                if p.exists() && !roots.iter().any(|(r, _)| r == &p) {
                    roots.push((p, is_user));
                }
            }
        }
    }

    roots
}

fn collect_preset_files(dir: &Path, json_out: &mut Vec<PathBuf>, opc_out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_preset_files(&path, json_out, opc_out);
        } else if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            if ext.eq_ignore_ascii_case("json") {
                json_out.push(path);
            } else if ext.eq_ignore_ascii_case("opc") {
                opc_out.push(path);
            }
        }
    }
}

fn insert_preset(
    index: &mut PresetIndex,
    eff_kind: String,
    name: String,
    is_user: bool,
    obj: Map<String, Value>,
) {
    let entry = PresetEntry { is_user, obj };
    let key = (eff_kind.clone(), name.clone());
    if !index.entries.contains_key(&key) || is_user {
        if !index.entries.contains_key(&key) {
            match eff_kind.as_str() {
                "machine" => index.machines.push(name.clone()),
                "process" => index.processes.push(name.clone()),
                "filament" => index.filaments.push(name.clone()),
                _ => {}
            }
        }
        index.entries.insert(key, entry.clone());
        index.by_name.insert(name, entry);
    }
}

fn load_preset_index(backend: &SlicerBackend) -> Result<PresetIndex, String> {
    let roots = discover_preset_roots(backend);
    let mut index = PresetIndex::default();

    for (root, is_user) in &roots {
        let mut json_files = Vec::new();
        let mut opc_files = Vec::new();
        collect_preset_files(root, &mut json_files, &mut opc_files);
        opc_files.sort();
        json_files.sort();

        for opc_path in opc_files {
            if let Ok(presets) = opc::read_opc_file(&opc_path) {
                for p in presets {
                    insert_preset(&mut index, p.kind, p.name, false, p.obj);
                }
            }
        }

        for path in json_files {
            let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if matches!(
                fname,
                "blacklist.json"
                    | "cli_config.json"
                    | "filament_id_map.json"
                    | "filament_name_map.json"
                    | "filaments_color_codes.json"
                    | "support_recommended_params.json"
            ) {
                continue;
            }
            let Ok(raw) = fs::read_to_string(&path) else {
                continue;
            };
            let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            let Some(name) = obj.get("name").and_then(|v| v.as_str()).map(String::from) else {
                continue;
            };

            let kind = obj
                .get("type")
                .and_then(|v| v.as_str())
                .map(String::from)
                .unwrap_or_else(|| "template".to_string());

            let is_template = fname.contains("template") || kind == "template";
            let eff_kind = if is_template {
                "template".to_string()
            } else {
                kind
            };

            insert_preset(&mut index, eff_kind, name, *is_user, obj);
        }
    }

    if index.machines.is_empty() {
        return Err(
            "No machine presets (.json or .opc) found for slicer. Open the slicer once or set `SLICE_MCP_PRESET_DIR`."
                .to_string(),
        );
    }

    Ok(index)
}

fn is_instantiable(obj: &Map<String, Value>) -> bool {
    match obj.get("instantiation") {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s.eq_ignore_ascii_case("true"),
        None => true,
        _ => false,
    }
}

fn parse_first_float(val: Option<&Value>) -> Option<f64> {
    match val? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        Value::Array(arr) => arr.first().and_then(|v| parse_first_float(Some(v))),
        _ => None,
    }
}

fn parse_printable_area(val: Option<&Value>) -> (f64, f64) {
    let Some(Value::Array(pts)) = val else {
        return (200.0, 200.0);
    };
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut count = 0usize;

    for pt in pts {
        if let Some(s) = pt.as_str() {
            if let Some((xs, ys)) = s.split_once('x').or_else(|| s.split_once(',')) {
                if let (Ok(x), Ok(y)) = (xs.trim().parse::<f64>(), ys.trim().parse::<f64>()) {
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                    count += 1;
                }
            }
        }
    }

    if count >= 2 && max_x > min_x && max_y > min_y {
        (max_x - min_x, max_y - min_y)
    } else {
        (200.0, 200.0)
    }
}

fn read_configured_default_machine(backend: &SlicerBackend) -> Option<String> {
    let app_name = app_folder_name(backend.dispatch_kind);
    let conf_name = format!("{app_name}.conf");
    let mut candidates = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        let h = PathBuf::from(home);
        if let Some(ref fid) = backend.flatpak_id {
            candidates.push(
                h.join(".var/app")
                    .join(fid)
                    .join("config")
                    .join(app_name)
                    .join(&conf_name),
            );
        }
        candidates.push(h.join(".config").join(app_name).join(&conf_name));
    }
    for path in candidates {
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                if let Some(m) = v
                    .get("presets")
                    .and_then(|p| p.get("machine"))
                    .and_then(|s| s.as_str())
                {
                    if !m.is_empty() {
                        return Some(m.to_string());
                    }
                }
            }
        }
    }
    None
}

pub fn query_printers(backend: &SlicerBackend) -> Result<Vec<PrinterProfileInfo>, String> {
    let index = load_preset_index(backend)?;
    let mut printers = Vec::new();

    for name in &index.machines {
        let Some(entry) = index.get("machine", name) else {
            continue;
        };
        if !is_instantiable(&entry.obj) {
            continue;
        }
        let resolved = index.resolve_merged("machine", name);
        let nozzle_mm = parse_first_float(resolved.get("nozzle_diameter")).unwrap_or(0.4);
        let extruders = resolved
            .get("nozzle_diameter")
            .and_then(|v| v.as_array())
            .map(|a| a.len().max(1) as u32)
            .unwrap_or(1);
        let (bed_width, bed_height) = parse_printable_area(resolved.get("printable_area"));
        let max_z = parse_first_float(resolved.get("printable_height")).unwrap_or(200.0);
        let model = resolved
            .get("printer_model")
            .and_then(|v| v.as_str())
            .unwrap_or(name.as_str())
            .to_string();

        printers.push(PrinterProfileInfo {
            name: name.clone(),
            model,
            nozzle_mm,
            bed_width,
            bed_height,
            max_z,
            extruders,
            is_user: entry.is_user,
        });
    }

    printers.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(printers)
}

fn preset_matches_printer(
    name: &str,
    resolved: &Map<String, Value>,
    printer_name: &str,
    printer_resolved: &Map<String, Value>,
) -> bool {
    if let Some(compat) = resolved
        .get("compatible_printers")
        .and_then(|v| v.as_array())
    {
        if !compat.is_empty() {
            return compat
                .iter()
                .filter_map(|v| v.as_str())
                .any(|p| p == printer_name);
        }
    }

    if let Some(cond) = resolved
        .get("compatible_printers_condition")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let notes = printer_resolved
            .get("printer_notes")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let model = printer_resolved
            .get("printer_model")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let nozzle = parse_first_float(printer_resolved.get("nozzle_diameter")).unwrap_or(0.4);

        let mut rest = cond;
        while let Some(pos) = rest.find("printer_notes=~/.*") {
            let after = &rest[pos + "printer_notes=~/.*".len()..];
            if let Some(end) = after.find(".*/") {
                let tag = &after[..end];
                if !tag.is_empty() && !notes.contains(tag) {
                    return false;
                }
                rest = &after[end + 3..];
            } else {
                break;
            }
        }
        if let Some(pos) = cond.find("nozzle_diameter[0]==") {
            let after = &cond[pos + "nozzle_diameter[0]==".len()..];
            let num_str: String = after
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            if let Ok(req_n) = num_str.parse::<f64>() {
                if (nozzle - req_n).abs() > 0.02 {
                    return false;
                }
            }
        }
        if cond.contains("printer_model==") && !model.is_empty() && !cond.contains(model) {
            return false;
        }
    }

    if let Some((_, suffix)) = name.rsplit_once('@') {
        let suf = suffix.trim();
        let low = suf.to_ascii_lowercase();
        if !matches!(low.as_str(), "system" | "base" | "orca" | "bbl" | "default") {
            let p_low = printer_name.to_ascii_lowercase();
            let model_low = printer_resolved
                .get("printer_model")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let def_print = printer_resolved
                .get("default_print_profile")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if !p_low.contains(&low) && !model_low.contains(&low) && !def_print.contains(&low) {
                return false;
            }
        }
    }

    true
}

pub fn query_compatible_profiles(
    backend: &SlicerBackend,
    printer_profile: &str,
) -> Result<CompatibleProfiles, String> {
    let index = load_preset_index(backend)?;
    let printer_resolved = index.resolve_merged("machine", printer_profile);
    let mut print_profiles = Vec::new();
    let mut material_profiles = Vec::new();

    for name in &index.processes {
        let Some(entry) = index.get("process", name) else {
            continue;
        };
        if !is_instantiable(&entry.obj) {
            continue;
        }
        let resolved = index.resolve_merged("process", name);
        if preset_matches_printer(name, &resolved, printer_profile, &printer_resolved) {
            print_profiles.push(name.clone());
        }
    }

    for name in &index.filaments {
        let Some(entry) = index.get("filament", name) else {
            continue;
        };
        if !is_instantiable(&entry.obj) {
            continue;
        }
        let resolved = index.resolve_merged("filament", name);
        if preset_matches_printer(name, &resolved, printer_profile, &printer_resolved) {
            material_profiles.push(name.clone());
        }
    }

    print_profiles.sort();
    material_profiles.sort();

    Ok(CompatibleProfiles {
        printer: printer_profile.to_string(),
        print_profiles,
        material_profiles,
    })
}

fn apply_process_overrides(
    process: &mut Map<String, Value>,
    opts: &SliceOptions,
) -> Result<(), String> {
    if let Some(ref sup) = opts.supports {
        match sup.to_lowercase().as_str() {
            "none" | "off" | "false" => {
                process.insert("enable_support".to_string(), Value::String("0".to_string()));
            }
            "buildplate" | "bed" => {
                process.insert("enable_support".to_string(), Value::String("1".to_string()));
                process.insert(
                    "support_type".to_string(),
                    Value::String("normal(auto)".to_string()),
                );
                process.insert(
                    "support_on_build_plate_only".to_string(),
                    Value::String("1".to_string()),
                );
            }
            "everywhere" | "all" | "on" | "true" => {
                process.insert("enable_support".to_string(), Value::String("1".to_string()));
                process.insert(
                    "support_type".to_string(),
                    Value::String("normal(auto)".to_string()),
                );
                process.insert(
                    "support_on_build_plate_only".to_string(),
                    Value::String("0".to_string()),
                );
            }
            "organic" | "tree" => {
                process.insert("enable_support".to_string(), Value::String("1".to_string()));
                process.insert(
                    "support_type".to_string(),
                    Value::String("tree(auto)".to_string()),
                );
                process.insert(
                    "support_on_build_plate_only".to_string(),
                    Value::String("1".to_string()),
                );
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
        process.insert(
            "sparse_infill_density".to_string(),
            Value::String(format!("{}%", inf.min(100))),
        );
    }

    if let Some(lh) = opts.layer_height {
        if lh <= 0.0 || lh > 2.0 {
            return Err(format!("Invalid layer_height: {} mm", lh));
        }
        process.insert(
            "layer_height".to_string(),
            Value::String(format!("{:.3}", lh)),
        );
    }

    if let Some(brim) = opts.brim {
        if brim < 0.0 {
            return Err(format!("Invalid brim width: {} mm", brim));
        }
        process.insert(
            "brim_width".to_string(),
            Value::String(format!("{:.2}", brim)),
        );
        if brim > 0.0 {
            process.insert(
                "brim_type".to_string(),
                Value::String("outer_only".to_string()),
            );
        } else {
            process.insert(
                "brim_type".to_string(),
                Value::String("no_brim".to_string()),
            );
        }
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

fn has_any_rotation(inp: &PlateInput) -> bool {
    inp.rotate_x.is_some_and(|v| v.abs() > 1e-6)
        || inp.rotate_y.is_some_and(|v| v.abs() > 1e-6)
        || inp.rotate_z.is_some_and(|v| v.abs() > 1e-6)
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

    let index = load_preset_index(backend)?;
    let printers = query_printers(backend)?;
    if printers.is_empty() {
        return Err("No printer profiles found in slicer presets.".to_string());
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
        let configured = read_configured_default_machine(backend);
        configured
            .as_deref()
            .and_then(|c| match_printer(&printers, c))
            .or_else(|| {
                printers
                    .iter()
                    .find(|p| (p.nozzle_mm - 0.4).abs() < 0.05 && p.extruders == 1)
            })
            .or_else(|| printers.first())
            .cloned()
            .unwrap()
    };

    let machine_map = index.resolve_merged("machine", &chosen_printer.name);
    let compat = query_compatible_profiles(backend, &chosen_printer.name)?;

    let default_print = machine_map
        .get("default_print_profile")
        .and_then(|v| v.as_str())
        .map(String::from);
    let default_filament = machine_map
        .get("default_filament_profile")
        .and_then(|v| match v {
            Value::String(s) => Some(s.clone()),
            Value::Array(a) => a.first().and_then(|x| x.as_str()).map(String::from),
            _ => None,
        });

    let chosen_print = if let Some(ref wanted) = opts.print {
        match_profile_name(&compat.print_profiles, wanted).ok_or_else(|| {
            format!(
                "Print profile '{}' not found for '{}'",
                wanted, chosen_printer.name
            )
        })?
    } else {
        default_print
            .filter(|d| compat.print_profiles.iter().any(|p| p == d))
            .or_else(|| {
                compat
                    .print_profiles
                    .iter()
                    .find(|p| p.contains("0.20mm") && p.contains("Standard"))
                    .cloned()
            })
            .or_else(|| {
                compat
                    .print_profiles
                    .iter()
                    .find(|p| p.contains("0.20mm"))
                    .cloned()
            })
            .or_else(|| compat.print_profiles.first().cloned())
            .ok_or_else(|| {
                format!(
                    "No compatible process profiles found for '{}'",
                    chosen_printer.name
                )
            })?
    };

    let chosen_material = if let Some(ref wanted) = opts.material {
        match_profile_name(&compat.material_profiles, wanted).ok_or_else(|| {
            format!(
                "Filament profile '{}' not found for '{}'",
                wanted, chosen_printer.name
            )
        })?
    } else {
        default_filament
            .filter(|d| compat.material_profiles.iter().any(|p| p == d))
            .or_else(|| {
                compat
                    .material_profiles
                    .iter()
                    .find(|p| p.contains("PLA Basic"))
                    .cloned()
            })
            .or_else(|| {
                compat
                    .material_profiles
                    .iter()
                    .find(|p| p.contains("PLA"))
                    .cloned()
            })
            .or_else(|| compat.material_profiles.first().cloned())
            .ok_or_else(|| {
                format!(
                    "No compatible filament profiles found for '{}'",
                    chosen_printer.name
                )
            })?
    };

    let mut process_map = index.resolve_merged("process", &chosen_print);
    apply_process_overrides(&mut process_map, opts)?;
    let filament_map = index.resolve_merged("filament", &chosen_material);

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let work_dir = cache_dir()?.join(format!("orca_bambu_{}_{}", std::process::id(), stamp));
    fs::create_dir_all(&work_dir)
        .map_err(|e| format!("Failed to create work dir {}: {e}", work_dir.display()))?;

    let machine_json_path = work_dir.join("machine.json");
    let process_json_path = work_dir.join("process.json");
    let filament_json_path = work_dir.join("filament.json");

    fs::write(
        &machine_json_path,
        serde_json::to_string_pretty(&Value::Object(machine_map))
            .map_err(|e| format!("Serialize machine.json: {e}"))?,
    )
    .map_err(|e| format!("Write machine.json: {e}"))?;
    fs::write(
        &process_json_path,
        serde_json::to_string_pretty(&Value::Object(process_map))
            .map_err(|e| format!("Serialize process.json: {e}"))?,
    )
    .map_err(|e| format!("Write process.json: {e}"))?;
    fs::write(
        &filament_json_path,
        serde_json::to_string_pretty(&Value::Object(filament_map))
            .map_err(|e| format!("Serialize filament.json: {e}"))?,
    )
    .map_err(|e| format!("Write filament.json: {e}"))?;

    // Stage inputs (and pre-rotate individual parts in multi-file mode if needed)
    let is_multi = inputs.len() > 1;
    let mut input_paths: Vec<PathBuf> = Vec::with_capacity(inputs.len());
    let mut clone_counts: Vec<String> = Vec::with_capacity(inputs.len());
    let mut need_clones = false;

    for (idx, item) in inputs.iter().enumerate() {
        let staged = stage_input_for_slicer(backend, &item.path)?;
        if is_multi && (has_any_rotation(item) || opts.scale.is_some()) {
            let rot_dir = work_dir.join(format!("rot_{idx}"));
            fs::create_dir_all(&rot_dir)
                .map_err(|e| format!("Create rot dir {}: {e}", rot_dir.display()))?;
            let rel_3mf = format!("part_{idx}.3mf");
            let mut prep = backend.command();
            prep.current_dir(&rot_dir);
            push_transforms(
                &mut prep,
                item.rotate_x,
                item.rotate_y,
                item.rotate_z,
                opts.scale,
            );
            prep.arg("--outputdir").arg(&rot_dir);
            prep.arg("--export-3mf").arg(&rel_3mf);
            prep.arg(&staged);
            let out = prep
                .output()
                .map_err(|e| format!("Failed to pre-orient {}: {e}", item.path.display()))?;
            let exported = rot_dir.join(&rel_3mf);
            if !out.status.success() || !exported.exists() {
                return Err(format!(
                    "Failed to pre-orient {}: {} {}",
                    item.path.display(),
                    String::from_utf8_lossy(&out.stdout).trim(),
                    String::from_utf8_lossy(&out.stderr).trim()
                ));
            }
            input_paths.push(exported);
        } else {
            input_paths.push(staged);
        }
        let copies = item.copies.max(1);
        if copies > 1 {
            need_clones = true;
        }
        clone_counts.push(copies.to_string());
    }

    let mut cmd = backend.command();
    cmd.current_dir(&work_dir);
    cmd.arg("--load-settings").arg(format!(
        "{};{}",
        machine_json_path.display(),
        process_json_path.display()
    ));
    cmd.arg("--load-filaments").arg(&filament_json_path);

    if need_clones {
        cmd.arg("--clone-objects").arg(clone_counts.join(","));
    }
    if !opts.dont_arrange {
        cmd.arg("--arrange").arg("1");
    }
    if opts.auto_orient {
        cmd.arg("--orient").arg("1");
    }
    if !is_multi {
        let rx = inputs[0].rotate_x.or(opts.rotate_x);
        let ry = inputs[0].rotate_y.or(opts.rotate_y);
        let rz = inputs[0].rotate_z.or(opts.rotate_z);
        push_transforms(&mut cmd, rx, ry, rz, opts.scale);
    }

    cmd.arg("--slice").arg("0");
    cmd.arg("--outputdir").arg(&work_dir);

    let staged_3mf_name = "export.gcode.3mf";
    if opts.out_3mf.is_some() {
        // Bambu/Orca prepends --outputdir to --export-3mf, so pass a relative filename!
        cmd.arg("--export-3mf").arg(staged_3mf_name);
    }

    for extra in &opts.extra_args {
        cmd.arg(extra);
    }
    for p in &input_paths {
        cmd.arg(p);
    }

    let start = Instant::now();
    let output = cmd
        .output()
        .map_err(|e| format!("Failed to run {}: {e}", backend.describe()))?;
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
        if (low.contains("warning") || low.contains("floating") || low.contains("stability"))
            && !low.contains("glfw")
        {
            warnings.push(l.to_string());
        }
    }

    if !output.status.success() {
        let combined = format!("{}\n{}", stdout.trim(), stderr.trim());
        return Err(format!(
            "Slicing failed (exit={:?}): {}",
            output.status.code(),
            combined.trim()
        ));
    }

    let staged_3mf_path = work_dir.join(staged_3mf_name);
    let loose_gcode = work_dir.join("plate_1.gcode");
    let cached_gcode = cache_dir()?.join(format!(
        "{}_{}_{:x}.gcode",
        backend.kind.as_str(),
        inputs[0]
            .path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("model"),
        stamp
    ));

    if loose_gcode.exists() && fs::metadata(&loose_gcode).map(|m| m.len()).unwrap_or(0) > 0 {
        fs::copy(&loose_gcode, &cached_gcode)
            .map_err(|e| format!("Failed to copy plate_1.gcode: {e}"))?;
    } else if staged_3mf_path.exists() {
        let extracted = threemf::extract_plate_gcode(&staged_3mf_path, 1)?;
        fs::write(&cached_gcode, extracted)
            .map_err(|e| format!("Failed to write extracted plate_1.gcode: {e}"))?;
    } else {
        return Err(format!(
            "Slicer finished without producing plate_1.gcode. Output: {} {}",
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
        fs::copy(&cached_gcode, dest)
            .map_err(|e| format!("Failed to copy G-code to {}: {e}", dest.display()))?;
        dest.clone()
    } else {
        cached_gcode
    };

    let project_3mf_path = if let Some(ref out_3mf) = opts.out_3mf {
        if !staged_3mf_path.exists() {
            return Err("Slicer did not export .3mf archive".to_string());
        }
        if let Some(parent) = out_3mf.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| format!("Failed to create 3MF dir: {e}"))?;
            }
        }
        fs::copy(&staged_3mf_path, out_3mf)
            .map_err(|e| format!("Failed to copy 3MF to {}: {e}", out_3mf.display()))?;
        Some(out_3mf.clone())
    } else {
        None
    };

    let _ = fs::remove_dir_all(&work_dir);

    Ok(SliceOutput {
        slicer_used: backend.kind.as_str().to_string(),
        gcode_path: final_gcode,
        project_3mf_path,
        printer_used: chosen_printer.name,
        print_used: chosen_print,
        material_used: chosen_material,
        bed_width: chosen_printer.bed_width,
        bed_height: chosen_printer.bed_height,
        max_z: chosen_printer.max_z,
        elapsed_ms,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_inherits_include_and_printable_area() {
        let dir = std::env::temp_dir().join(format!("slice_mcp_presets_{}", std::process::id()));
        let m_dir = dir.join("machine");
        let p_dir = dir.join("process");
        let f_dir = dir.join("filament");
        fs::create_dir_all(&m_dir).unwrap();
        fs::create_dir_all(&p_dir).unwrap();
        fs::create_dir_all(&f_dir).unwrap();

        fs::write(
            m_dir.join("base.json"),
            r#"{"type":"machine","name":"base_m","instantiation":"false","printable_height":"180","nozzle_diameter":["0.4"]}"#,
        )
        .unwrap();
        fs::write(
            m_dir.join("tpl.json"),
            r#"{"name":"tpl_start","machine_start_gcode":"G28"}"#,
        )
        .unwrap();
        fs::write(
            m_dir.join("a1m.json"),
            r#"{"type":"machine","name":"Test A1M 0.4","inherits":"base_m","include":["tpl_start"],"instantiation":"true","printable_area":["0x0","180x0","180x180","0x180"]}"#,
        )
        .unwrap();
        fs::write(
            p_dir.join("std.json"),
            r#"{"type":"process","name":"0.20mm Standard","instantiation":"true","compatible_printers":["Test A1M 0.4"]}"#,
        )
        .unwrap();
        fs::write(
            f_dir.join("pla.json"),
            r#"{"type":"filament","name":"Generic PLA","instantiation":"true","compatible_printers":["Test A1M 0.4"]}"#,
        )
        .unwrap();

        std::env::set_var("SLICE_MCP_PRESET_DIR", &dir);
        let dummy = SlicerBackend {
            kind: SlicerKind::Bambu,
            dispatch_kind: SlicerKind::Bambu,
            is_flatpak: false,
            flatpak_id: None,
            program: "bambu-studio".to_string(),
            base_args: Vec::new(),
        };
        let printers = query_printers(&dummy).unwrap();
        assert_eq!(printers.len(), 1);
        assert_eq!(printers[0].name, "Test A1M 0.4");
        assert!((printers[0].bed_width - 180.0).abs() < 1e-6);
        assert!((printers[0].bed_height - 180.0).abs() < 1e-6);
        assert!((printers[0].max_z - 180.0).abs() < 1e-6);

        let compat = query_compatible_profiles(&dummy, "Test A1M 0.4").unwrap();
        assert_eq!(compat.print_profiles, vec!["0.20mm Standard"]);
        assert_eq!(compat.material_profiles, vec!["Generic PLA"]);

        let idx = load_preset_index(&dummy).unwrap();
        let resolved = idx.resolve_merged("machine", "Test A1M 0.4");
        assert_eq!(
            resolved.get("machine_start_gcode").and_then(|v| v.as_str()),
            Some("G28")
        );
        assert_eq!(
            resolved.get("printable_height").and_then(|v| v.as_str()),
            Some("180")
        );

        std::env::remove_var("SLICE_MCP_PRESET_DIR");
        let _ = fs::remove_dir_all(&dir);
    }
}
