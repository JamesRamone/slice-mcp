use crate::gcode::{FeatureType, ParsedGcode};
use crate::render::{render_compare_sheet, render_diagnostic_quad, render_single_layer};
use crate::slicer::{
    match_printer, query_compatible_profiles, query_printers, slice_model, slice_plate, PlateInput,
    SliceOptions, SlicerBackend,
};
use crate::threemf;
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

const SERVER_NAME: &str = "slice-mcp";
const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn run_stdio_server() -> Result<(), String> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();

    for line_res in stdin.lock().lines() {
        let line = line_res.map_err(|e| format!("stdin read error: {e}"))?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let err = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("Parse error: {e}") }
                });
                write_json(&mut out, &err)?;
                continue;
            }
        };

        let id = req.get("id").cloned();
        let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or(Value::Null);

        // Notifications have no id and expect no response
        if id.is_none() || method.starts_with("notifications/") {
            continue;
        }
        let id = id.unwrap();

        let resp = match method {
            "initialize" => {
                let protocol = params
                    .get("protocolVersion")
                    .and_then(|v| v.as_str())
                    .unwrap_or("2024-11-05");
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "protocolVersion": protocol,
                        "capabilities": { "tools": {} },
                        "serverInfo": { "name": SERVER_NAME, "version": SERVER_VERSION },
                        "instructions": "slice-mcp slices 3D models (.3mf/.stl) headlessly with PrusaSlicer, OrcaSlicer, or Bambu Studio, exports project .3mf files, and returns toolpath diagnostics + layer PNGs. Use `profiles`, `slice`, `layer`, and `compare`."
                    }
                })
            }
            "ping" => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": { "tools": tools_schema() }
            }),
            "tools/call" => {
                let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let result = dispatch_tool(name, &args);
                json!({ "jsonrpc": "2.0", "id": id, "result": result })
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("Unknown method: {method}") }
            }),
        };

        write_json(&mut out, &resp)?;
    }

    Ok(())
}

fn write_json(out: &mut io::StdoutLock<'_>, v: &Value) -> Result<(), String> {
    let s = serde_json::to_string(v).map_err(|e| format!("JSON serialize error: {e}"))?;
    writeln!(out, "{s}").map_err(|e| format!("stdout write error: {e}"))?;
    out.flush().map_err(|e| format!("stdout flush error: {e}"))
}

pub fn tools_schema() -> Value {
    json!([
        {
            "name": "profiles",
            "description": "List detected slicers and printers (nozzle, bed mm), or compatible print/material profiles for a printer.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "slicer": { "type": "string", "enum": ["prusa", "orca", "bambu"], "description": "Filter to slicer backend." },
                    "printer": { "type": "string", "description": "Printer name/substring to list compatible print & material profiles." }
                }
            }
        },
        {
            "name": "slice",
            "description": "Headlessly slice 1+ .3mf/.stl files; returns time, grams, cost, toolpath alerts, optional project .3mf, and 2x2 quad PNG.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file": { "type": "string", "description": "Single .3mf or .stl path (exclusive with files)." },
                    "files": {
                        "type": "array",
                        "description": "Multi-file plating entries (string or {path, copies, rotate_x, rotate_y, rotate_z}).",
                        "items": {
                            "type": ["string", "object"],
                            "properties": {
                                "path": { "type": "string" },
                                "copies": { "type": "integer", "minimum": 1 },
                                "rotate_x": { "type": "number" },
                                "rotate_y": { "type": "number" },
                                "rotate_z": { "type": "number" }
                            }
                        }
                    },
                    "slicer": { "type": "string", "enum": ["prusa", "orca", "bambu"] },
                    "printer": { "type": "string" },
                    "print": { "type": "string" },
                    "material": { "type": "string" },
                    "supports": { "type": "string", "enum": ["none", "buildplate", "everywhere", "organic"] },
                    "infill": { "type": "integer", "minimum": 0, "maximum": 100 },
                    "layer_height": { "type": "number" },
                    "brim": { "type": "number" },
                    "rotate_x": { "type": "number" },
                    "rotate_y": { "type": "number" },
                    "rotate_z": { "type": "number" },
                    "auto_orient": { "type": "boolean" },
                    "out": { "type": "string", "description": "Save .gcode path." },
                    "out_3mf": { "type": "string", "description": "Save project .3mf path." },
                    "thumbnail": { "type": "string", "description": "PNG thumbnail path for out_3mf." },
                    "render": { "type": "boolean", "description": "Return 2x2 PNG (default true)." }
                }
            }
        },
        {
            "name": "layer",
            "description": "Inspect one layer (by 1-based index or Z mm) of a .gcode, .gcode.3mf, or model, with metrics and single-layer PNG.",
            "inputSchema": {
                "type": "object",
                "required": ["file"],
                "properties": {
                    "file": { "type": "string", "description": "Path to .gcode, .gcode.3mf, or .3mf/.stl." },
                    "plate": { "type": "integer", "minimum": 1, "description": "Plate index for .gcode.3mf (default 1)." },
                    "layer": { "type": "integer", "minimum": 1 },
                    "z": { "type": "number" },
                    "show_travel": { "type": "boolean" }
                }
            }
        },
        {
            "name": "compare",
            "description": "Compare 2-6 orientations or settings; returns metrics table and X-Z profile contact sheet PNG.",
            "inputSchema": {
                "type": "object",
                "required": ["file", "variants"],
                "properties": {
                    "file": { "type": "string" },
                    "slicer": { "type": "string", "enum": ["prusa", "orca", "bambu"] },
                    "printer": { "type": "string" },
                    "print": { "type": "string" },
                    "material": { "type": "string" },
                    "render": { "type": "boolean" },
                    "variants": {
                        "type": "array",
                        "minItems": 2,
                        "maxItems": 6,
                        "items": {
                            "type": "object",
                            "properties": {
                                "label": { "type": "string" },
                                "rotate_x": { "type": "number" },
                                "rotate_y": { "type": "number" },
                                "rotate_z": { "type": "number" },
                                "supports": { "type": "string", "enum": ["none", "buildplate", "everywhere", "organic"] },
                                "infill": { "type": "integer" },
                                "layer_height": { "type": "number" },
                                "brim": { "type": "number" }
                            }
                        }
                    }
                }
            }
        }
    ])
}

fn dispatch_tool(name: &str, args: &Value) -> Value {
    match name {
        "profiles" => handle_profiles(args),
        "slice" => handle_slice(args),
        "layer" => handle_layer(args),
        "compare" => handle_compare(args),
        _ => tool_error(&format!("Unknown tool: {name}")),
    }
}

fn tool_error(msg: &str) -> Value {
    json!({
        "isError": true,
        "content": [{ "type": "text", "text": msg }]
    })
}

fn tool_text_and_png(text: String, png_bytes: Option<Vec<u8>>) -> Value {
    let mut content = vec![json!({ "type": "text", "text": text })];
    if let Some(bytes) = png_bytes {
        content.push(json!({
            "type": "image",
            "data": base64_encode(&bytes),
            "mimeType": "image/png"
        }));
    }
    json!({ "content": content })
}

fn handle_profiles(args: &Value) -> Value {
    let slicer_arg = args.get("slicer").and_then(|v| v.as_str());
    let backends = if let Some(s) = slicer_arg {
        match SlicerBackend::select(Some(s)) {
            Ok(b) => vec![b],
            Err(e) => return tool_error(&e),
        }
    } else {
        let all = SlicerBackend::detect_all();
        if all.is_empty() {
            return tool_error("No supported slicer found.");
        }
        all
    };

    if let Some(wanted) = args.get("printer").and_then(|v| v.as_str()) {
        for backend in &backends {
            let printers = match query_printers(backend) {
                Ok(p) => p,
                Err(e) => {
                    if slicer_arg.is_some() {
                        return tool_error(&e);
                    }
                    continue;
                }
            };
            if let Some(p) = match_printer(&printers, wanted) {
                let compat = match query_compatible_profiles(backend, &p.name) {
                    Ok(c) => c,
                    Err(e) => return tool_error(&e),
                };
                let mut text = format!(
                    "SLICER:  {}\nPRINTER: {} (nozzle={:.2}mm, bed={:.0}x{:.0}x{:.0}mm)\n",
                    backend.describe(),
                    p.name,
                    p.nozzle_mm,
                    p.bed_width,
                    p.bed_height,
                    p.max_z
                );
                text.push_str(&format!(
                    "PRINT_PROFILES ({}):\n  {}\n",
                    compat.print_profiles.len(),
                    compat
                        .print_profiles
                        .iter()
                        .take(25)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join("\n  ")
                ));
                text.push_str(&format!(
                    "MATERIAL_PROFILES ({}):\n  {}",
                    compat.material_profiles.len(),
                    compat
                        .material_profiles
                        .iter()
                        .take(25)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join("\n  ")
                ));
                return tool_text_and_png(text, None);
            }
        }
        return tool_error(&format!("Printer '{}' not found.", wanted));
    }

    let mut text = String::new();
    let mut any_ok = false;
    let mut errs = Vec::new();
    for backend in &backends {
        text.push_str(&format!("SLICER:   {}\n", backend.describe()));
        match query_printers(backend) {
            Ok(printers) => {
                any_ok = true;
                text.push_str(&format!("PRINTERS ({}):\n", printers.len()));
                for p in printers.iter().take(40) {
                    let tag = if p.is_user { " [user]" } else { "" };
                    text.push_str(&format!(
                        "  - {}{} | nozzle={:.2}mm | bed={:.0}x{:.0}x{:.0}mm | extruders={}\n",
                        p.name, tag, p.nozzle_mm, p.bed_width, p.bed_height, p.max_z, p.extruders
                    ));
                }
                if printers.len() > 40 {
                    text.push_str(&format!("  ... and {} more\n", printers.len() - 40));
                }
            }
            Err(e) => {
                text.push_str(&format!("  (unavailable: {e})\n"));
                errs.push(e);
            }
        }
    }

    if !any_ok {
        return tool_error(&errs.join("; "));
    }
    tool_text_and_png(text.trim_end().to_string(), None)
}

fn parse_slice_options(args: &Value) -> SliceOptions {
    SliceOptions {
        slicer: args
            .get("slicer")
            .and_then(|v| v.as_str())
            .map(String::from),
        printer: args
            .get("printer")
            .and_then(|v| v.as_str())
            .map(String::from),
        print: args.get("print").and_then(|v| v.as_str()).map(String::from),
        material: args
            .get("material")
            .and_then(|v| v.as_str())
            .map(String::from),
        rotate_x: args.get("rotate_x").and_then(|v| v.as_f64()),
        rotate_y: args.get("rotate_y").and_then(|v| v.as_f64()),
        rotate_z: args.get("rotate_z").and_then(|v| v.as_f64()),
        auto_orient: args
            .get("auto_orient")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        supports: args
            .get("supports")
            .and_then(|v| v.as_str())
            .map(String::from),
        infill: args
            .get("infill")
            .and_then(|v| v.as_u64())
            .map(|n| n as u32),
        layer_height: args.get("layer_height").and_then(|v| v.as_f64()),
        brim: args.get("brim").and_then(|v| v.as_f64()),
        out_gcode: args.get("out").and_then(|v| v.as_str()).map(PathBuf::from),
        out_3mf: args
            .get("out_3mf")
            .and_then(|v| v.as_str())
            .map(PathBuf::from),
        thumbnail: args
            .get("thumbnail")
            .and_then(|v| v.as_str())
            .map(PathBuf::from),
        ..Default::default()
    }
}

fn parse_plate_inputs(args: &Value) -> Result<Vec<PlateInput>, String> {
    let single = args.get("file").and_then(|v| v.as_str());
    let multi = args.get("files");

    if single.is_some() && multi.is_some_and(|v| !v.is_null()) {
        return Err("Provide either `file` or `files`, not both.".to_string());
    }

    if let Some(f) = single {
        return Ok(vec![PlateInput {
            path: PathBuf::from(f),
            copies: 1,
            rotate_x: args.get("rotate_x").and_then(|v| v.as_f64()),
            rotate_y: args.get("rotate_y").and_then(|v| v.as_f64()),
            rotate_z: args.get("rotate_z").and_then(|v| v.as_f64()),
        }]);
    }

    let Some(arr) = multi.and_then(|v| v.as_array()) else {
        return Err("Missing required argument: `file` or `files`".to_string());
    };
    if arr.is_empty() {
        return Err("`files` must contain at least one model entry.".to_string());
    }

    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        if let Some(s) = item.as_str() {
            out.push(PlateInput::single(PathBuf::from(s)));
        } else if let Some(obj) = item.as_object() {
            let Some(p) = obj.get("path").and_then(|v| v.as_str()) else {
                return Err("Each object in `files` must have a `path` string.".to_string());
            };
            let copies = obj
                .get("copies")
                .and_then(|v| v.as_u64())
                .unwrap_or(1)
                .max(1) as u32;
            out.push(PlateInput {
                path: PathBuf::from(p),
                copies,
                rotate_x: obj.get("rotate_x").and_then(|v| v.as_f64()),
                rotate_y: obj.get("rotate_y").and_then(|v| v.as_f64()),
                rotate_z: obj.get("rotate_z").and_then(|v| v.as_f64()),
            });
        } else {
            return Err("Invalid entry in `files` (expected string or object).".to_string());
        }
    }
    Ok(out)
}

fn handle_slice(args: &Value) -> Value {
    let inputs = match parse_plate_inputs(args) {
        Ok(i) => i,
        Err(e) => return tool_error(&e),
    };
    let render = args.get("render").and_then(|v| v.as_bool()).unwrap_or(true);
    let mut opts = parse_slice_options(args);
    opts.files = inputs;

    let backend = match SlicerBackend::select(opts.slicer.as_deref()) {
        Ok(b) => b,
        Err(e) => return tool_error(&e),
    };

    let slice_out = match slice_plate(&backend, &opts) {
        Ok(o) => o,
        Err(e) => return tool_error(&e),
    };
    let parsed = match ParsedGcode::parse_file(&slice_out.gcode_path) {
        Ok(p) => p,
        Err(e) => return tool_error(&e),
    };

    let mut summary = format!(
        "PROFILE: {} | {} | {} | {}\n",
        slice_out.slicer_used,
        slice_out.printer_used,
        slice_out.print_used,
        slice_out.material_used
    );
    summary.push_str(&parsed.format_summary(
        &slice_out.gcode_path,
        Some((slice_out.bed_width, slice_out.bed_height, slice_out.max_z)),
        Some(slice_out.elapsed_ms),
        &slice_out.warnings,
    ));
    if let Some(ref p3mf) = slice_out.project_3mf_path {
        summary.push_str(&format!("\nPROJECT: {}", p3mf.display()));
    }

    let png = if render {
        match render_diagnostic_quad(&parsed) {
            Ok(b) => Some(b),
            Err(e) => return tool_error(&e),
        }
    } else {
        None
    };

    tool_text_and_png(summary, png)
}

fn handle_layer(args: &Value) -> Value {
    let Some(file) = args.get("file").and_then(|v| v.as_str()) else {
        return tool_error("Missing required argument: `file`");
    };
    let path = Path::new(file);
    let plate = args.get("plate").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
    if plate == 0 {
        return tool_error("`plate` must be >= 1.");
    }
    let show_travel = args
        .get("show_travel")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let parsed = if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("gcode"))
        || threemf::has_embedded_gcode(path)
    {
        match threemf::parse_gcode_or_3mf(path, plate) {
            Ok(p) => p,
            Err(e) => return tool_error(&e),
        }
    } else {
        let backend = match SlicerBackend::detect() {
            Ok(b) => b,
            Err(e) => return tool_error(&e),
        };
        let out = match slice_model(&backend, path, &SliceOptions::default()) {
            Ok(o) => o,
            Err(e) => return tool_error(&e),
        };
        match ParsedGcode::parse_file(&out.gcode_path) {
            Ok(p) => p,
            Err(e) => return tool_error(&e),
        }
    };

    if parsed.layers.is_empty() {
        return tool_error("G-code contains no layers.");
    }

    let layer = if let Some(idx) = args.get("layer").and_then(|v| v.as_u64()) {
        match parsed.layer_by_index(idx as usize) {
            Some(l) => l,
            None => {
                return tool_error(&format!(
                    "Layer {} out of range (1..={}).",
                    idx,
                    parsed.layers.len()
                ))
            }
        }
    } else if let Some(z) = args.get("z").and_then(|v| v.as_f64()) {
        parsed.layer_closest_z(z as f32).unwrap()
    } else {
        &parsed.layers[0]
    };

    let mut text = format!(
        "LAYER:  {}/{} | Z={:.2} mm | height={:.2} mm | area={:.1} mm² | seams={}\n",
        layer.index,
        parsed.layers.len(),
        layer.z,
        layer.height,
        layer.extruded_area_mm2,
        layer.seams.len()
    );
    if layer.has_bbox() {
        text.push_str(&format!(
            "BBOX:   X=[{:.1}..{:.1}] ({:.1} mm) x Y=[{:.1}..{:.1}] ({:.1} mm)\n",
            layer.min_x,
            layer.max_x,
            layer.max_x - layer.min_x,
            layer.min_y,
            layer.max_y,
            layer.max_y - layer.min_y
        ));
    }
    text.push_str(&format!(
        "PATHS:  ext={:.1}mm | perim={:.1}mm | overhang={:.1}mm | bridge={:.1}mm (max_span={:.1}mm) | support={:.1}mm | travel={:.1}mm",
        layer.feature_len_mm[FeatureType::ExternalPerimeter as usize],
        layer.feature_len_mm[FeatureType::Perimeter as usize],
        layer.overhang_mm(),
        layer.bridge_mm(),
        layer.max_bridge_seg_mm,
        layer.support_mm(),
        layer.total_travel_mm
    ));

    let png = match render_single_layer(&parsed, layer, show_travel) {
        Ok(b) => Some(b),
        Err(e) => return tool_error(&e),
    };
    tool_text_and_png(text, png)
}

pub fn execute_compare(
    file: &Path,
    slicer: Option<&str>,
    base_printer: Option<&str>,
    base_print: Option<&str>,
    base_material: Option<&str>,
    variants: &[Value],
    render: bool,
) -> Result<(String, Option<Vec<u8>>), String> {
    if variants.len() < 2 || variants.len() > 6 {
        return Err("`variants` must contain between 2 and 6 items.".to_string());
    }
    let backend = SlicerBackend::select(slicer)?;

    let mut results: Vec<(String, ParsedGcode)> = Vec::new();
    let mut table = String::from(
        "VARIANT | TIME | FILAMENT | LAYERS | L1_AREA | OVERHANG_MM | BRIDGE_MM | SUPPORT%\n",
    );

    for (i, var) in variants.iter().enumerate() {
        let mut opts = parse_slice_options(var);
        if opts.printer.is_none() {
            opts.printer = base_printer.map(String::from);
        }
        if opts.print.is_none() {
            opts.print = base_print.map(String::from);
        }
        if opts.material.is_none() {
            opts.material = base_material.map(String::from);
        }

        let label = var
            .get("label")
            .and_then(|v| v.as_str())
            .map(String::from)
            .unwrap_or_else(|| format!("V{}", i + 1));

        let slice_out = slice_model(&backend, file, &opts)
            .map_err(|e| format!("Variant '{}' failed: {}", label, e))?;
        let parsed = ParsedGcode::parse_file(&slice_out.gcode_path)
            .map_err(|e| format!("Variant '{}' parse failed: {}", label, e))?;

        let t = parsed.meta.estimated_time.as_deref().unwrap_or("n/a");
        let g = parsed
            .meta
            .filament_g
            .map(|v| format!("{v:.2}g"))
            .unwrap_or_else(|| "n/a".to_string());
        let l1 = parsed
            .layers
            .first()
            .map(|l| l.extruded_area_mm2)
            .unwrap_or(0.0);
        let ov = parsed.feature_len_mm[FeatureType::OverhangPerimeter as usize];
        let br = parsed.feature_len_mm[FeatureType::BridgeInfill as usize];
        let sup = parsed.support_pct();

        table.push_str(&format!(
            "{} | {} | {} | {} | {:.0}mm² | {:.1}mm | {:.1}mm | {:.1}%\n",
            label,
            t,
            g,
            parsed.layers.len(),
            l1,
            ov,
            br,
            sup
        ));

        let panel_label = format!("{} | {} | {} | SUP {:.0}%", label, t, g, sup);
        results.push((panel_label, parsed));
    }

    let png = if render {
        let refs: Vec<(String, &ParsedGcode)> =
            results.iter().map(|(l, g)| (l.clone(), g)).collect();
        Some(render_compare_sheet(&refs)?)
    } else {
        None
    };

    Ok((table.trim_end().to_string(), png))
}

fn handle_compare(args: &Value) -> Value {
    let Some(file) = args.get("file").and_then(|v| v.as_str()) else {
        return tool_error("Missing required argument: `file`");
    };
    let Some(variants) = args.get("variants").and_then(|v| v.as_array()) else {
        return tool_error("Missing required argument: `variants` (array of 2..6 objects)");
    };
    let render = args.get("render").and_then(|v| v.as_bool()).unwrap_or(true);
    let slicer = args.get("slicer").and_then(|v| v.as_str());
    let base_printer = args.get("printer").and_then(|v| v.as_str());
    let base_print = args.get("print").and_then(|v| v.as_str());
    let base_material = args.get("material").and_then(|v| v.as_str());

    match execute_compare(
        Path::new(file),
        slicer,
        base_printer,
        base_print,
        base_material,
        variants,
        render,
    ) {
        Ok((table, png)) => tool_text_and_png(table, png),
        Err(e) => tool_error(&e),
    }
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_encodes_rfc4648_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn tools_schema_has_expected_four_tools_and_token_budget() {
        let schema = tools_schema();
        let arr = schema.as_array().unwrap();
        let names: Vec<&str> = arr.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["profiles", "slice", "layer", "compare"]);
        let serialized = serde_json::to_string(&schema).unwrap();
        // ~4 chars/token -> < 3600 chars comfortably < 900 tokens
        assert!(
            serialized.len() < 3600,
            "tools schema too large: {} chars",
            serialized.len()
        );
    }

    #[test]
    fn dispatch_unknown_tool_returns_is_error() {
        let res = dispatch_tool("nonexistent", &json!({}));
        assert_eq!(res["isError"], json!(true));
    }

    #[test]
    fn parse_plate_inputs_rejects_both_file_and_files() {
        let err = parse_plate_inputs(&json!({"file": "a.stl", "files": ["b.stl"]})).unwrap_err();
        assert!(err.contains("not both"));
    }
}
