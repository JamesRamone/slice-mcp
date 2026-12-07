use crate::gcode::{FeatureType, ParsedGcode};
use crate::render::{render_compare_sheet, render_diagnostic_quad, render_single_layer};
use crate::slicer::{
    query_compatible_profiles, query_printers, slice_model, SliceOptions, SlicerBackend,
};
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
                        "instructions": "slice-mcp slices 3D models (.3mf/.stl) headlessly with PrusaSlicer and returns toolpath diagnostics + layer PNGs. Call `profiles` to inspect installed printers/filaments, `slice` for full diagnostics + 4-view quad, `layer` to inspect a specific Z/layer, and `compare` to test orientations or support settings."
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

fn tools_schema() -> Value {
    json!([
        {
            "name": "profiles",
            "description": "List installed slicer printer profiles (with bed dimensions and nozzle sizes), or compatible print and material profiles for a specific printer.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "printer": { "type": "string", "description": "Optional printer profile name (or substring) to list compatible print & material profiles." }
                }
            }
        },
        {
            "name": "slice",
            "description": "Headlessly slice a .3mf or .stl model and return real print time, filament grams/cost, toolpath percentages (overhangs, bridges, supports), alerts, and a 2x2 diagnostic PNG (L1, worst overhang, worst bridge, X-Z side profile).",
            "inputSchema": {
                "type": "object",
                "required": ["file"],
                "properties": {
                    "file": { "type": "string", "description": "Path to .3mf or .stl file." },
                    "printer": { "type": "string", "description": "Printer profile name (auto-selected if omitted)." },
                    "print": { "type": "string", "description": "Print profile name (auto-selected 0.20mm if omitted)." },
                    "material": { "type": "string", "description": "Filament/material profile name (auto-selected PLA if omitted)." },
                    "supports": { "type": "string", "enum": ["none", "buildplate", "everywhere", "organic"], "description": "Support generation mode." },
                    "infill": { "type": "integer", "minimum": 0, "maximum": 100, "description": "Infill density percent." },
                    "layer_height": { "type": "number", "description": "Layer height in mm." },
                    "brim": { "type": "number", "description": "Brim width in mm." },
                    "rotate_x": { "type": "number", "description": "Rotate around X axis (degrees)." },
                    "rotate_y": { "type": "number", "description": "Rotate around Y axis (degrees)." },
                    "rotate_z": { "type": "number", "description": "Rotate around Z axis (degrees)." },
                    "out": { "type": "string", "description": "Optional path to save the output .gcode file." },
                    "render": { "type": "boolean", "description": "Return 2x2 diagnostic quad PNG (default true)." }
                }
            }
        },
        {
            "name": "layer",
            "description": "Inspect a single G-code layer (by 1-based layer number or Z height in mm) with per-feature toolpath metrics and a high-res layer PNG showing extrusion widths, overhangs, bridges, seams, and optional travel moves.",
            "inputSchema": {
                "type": "object",
                "required": ["file"],
                "properties": {
                    "file": { "type": "string", "description": "Path to .gcode file (or .3mf/.stl to slice with defaults first)." },
                    "layer": { "type": "integer", "minimum": 1, "description": "1-based layer number." },
                    "z": { "type": "number", "description": "Target Z height in mm (selects closest layer)." },
                    "show_travel": { "type": "boolean", "description": "Overlay non-extruding travel moves (default false)." }
                }
            }
        },
        {
            "name": "compare",
            "description": "Slice a model across 2-6 orientations or settings and return a comparison table (time, grams, support %, overhang mm, bridge mm, L1 area) plus a side-by-side X-Z profile contact sheet PNG.",
            "inputSchema": {
                "type": "object",
                "required": ["file", "variants"],
                "properties": {
                    "file": { "type": "string", "description": "Path to .3mf or .stl file." },
                    "printer": { "type": "string" },
                    "print": { "type": "string" },
                    "material": { "type": "string" },
                    "render": { "type": "boolean", "description": "Return side-by-side contact sheet PNG (default true)." },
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
    let backend = match SlicerBackend::detect() {
        Ok(b) => b,
        Err(e) => return tool_error(&e),
    };
    let printers = match query_printers(&backend) {
        Ok(p) => p,
        Err(e) => return tool_error(&e),
    };

    if let Some(wanted) = args.get("printer").and_then(|v| v.as_str()) {
        let matched = printers
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(wanted))
            .or_else(|| {
                let w = wanted.to_lowercase();
                printers.iter().find(|p| p.name.to_lowercase().contains(&w))
            });
        let Some(p) = matched else {
            return tool_error(&format!("Printer '{}' not found.", wanted));
        };
        let compat = match query_compatible_profiles(&backend, &p.name) {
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

    let mut text = format!(
        "SLICER:   {}\nPRINTERS ({}):\n",
        backend.describe(),
        printers.len()
    );
    for p in &printers {
        let tag = if p.is_user { " [user]" } else { "" };
        text.push_str(&format!(
            "  - {}{} | nozzle={:.2}mm | bed={:.0}x{:.0}x{:.0}mm | extruders={}\n",
            p.name, tag, p.nozzle_mm, p.bed_width, p.bed_height, p.max_z, p.extruders
        ));
    }
    tool_text_and_png(text.trim_end().to_string(), None)
}

fn parse_slice_options(args: &Value) -> SliceOptions {
    SliceOptions {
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
        ..Default::default()
    }
}

fn handle_slice(args: &Value) -> Value {
    let Some(file) = args.get("file").and_then(|v| v.as_str()) else {
        return tool_error("Missing required argument: `file`");
    };
    let render = args.get("render").and_then(|v| v.as_bool()).unwrap_or(true);
    let backend = match SlicerBackend::detect() {
        Ok(b) => b,
        Err(e) => return tool_error(&e),
    };
    let opts = parse_slice_options(args);

    let slice_out = match slice_model(&backend, Path::new(file), &opts) {
        Ok(o) => o,
        Err(e) => return tool_error(&e),
    };
    let parsed = match ParsedGcode::parse_file(&slice_out.gcode_path) {
        Ok(p) => p,
        Err(e) => return tool_error(&e),
    };

    let mut summary = format!(
        "PROFILE: {} | {} | {}\n",
        slice_out.printer_used, slice_out.print_used, slice_out.material_used
    );
    summary.push_str(&parsed.format_summary(
        &slice_out.gcode_path,
        Some((slice_out.bed_width, slice_out.bed_height, slice_out.max_z)),
        Some(slice_out.elapsed_ms),
        &slice_out.warnings,
    ));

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
    let show_travel = args
        .get("show_travel")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let gcode_path = if path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("gcode"))
        .unwrap_or(false)
    {
        path.to_path_buf()
    } else {
        let backend = match SlicerBackend::detect() {
            Ok(b) => b,
            Err(e) => return tool_error(&e),
        };
        match slice_model(&backend, path, &SliceOptions::default()) {
            Ok(o) => o.gcode_path,
            Err(e) => return tool_error(&e),
        }
    };

    let parsed = match ParsedGcode::parse_file(&gcode_path) {
        Ok(p) => p,
        Err(e) => return tool_error(&e),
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

fn handle_compare(args: &Value) -> Value {
    let Some(file) = args.get("file").and_then(|v| v.as_str()) else {
        return tool_error("Missing required argument: `file`");
    };
    let Some(variants) = args.get("variants").and_then(|v| v.as_array()) else {
        return tool_error("Missing required argument: `variants` (array of 2..6 objects)");
    };
    if variants.len() < 2 || variants.len() > 6 {
        return tool_error("`variants` must contain between 2 and 6 items.");
    }
    let render = args.get("render").and_then(|v| v.as_bool()).unwrap_or(true);
    let backend = match SlicerBackend::detect() {
        Ok(b) => b,
        Err(e) => return tool_error(&e),
    };

    let base_printer = args
        .get("printer")
        .and_then(|v| v.as_str())
        .map(String::from);
    let base_print = args.get("print").and_then(|v| v.as_str()).map(String::from);
    let base_material = args
        .get("material")
        .and_then(|v| v.as_str())
        .map(String::from);

    let mut results: Vec<(String, ParsedGcode)> = Vec::new();
    let mut table = String::from(
        "VARIANT | TIME | FILAMENT | LAYERS | L1_AREA | OVERHANG_MM | BRIDGE_MM | SUPPORT%\n",
    );

    for (i, var) in variants.iter().enumerate() {
        let mut opts = parse_slice_options(var);
        if opts.printer.is_none() {
            opts.printer = base_printer.clone();
        }
        if opts.print.is_none() {
            opts.print = base_print.clone();
        }
        if opts.material.is_none() {
            opts.material = base_material.clone();
        }

        let label = var
            .get("label")
            .and_then(|v| v.as_str())
            .map(String::from)
            .unwrap_or_else(|| format!("V{}", i + 1));

        let slice_out = match slice_model(&backend, Path::new(file), &opts) {
            Ok(o) => o,
            Err(e) => return tool_error(&format!("Variant '{}' failed: {}", label, e)),
        };
        let parsed = match ParsedGcode::parse_file(&slice_out.gcode_path) {
            Ok(p) => p,
            Err(e) => return tool_error(&format!("Variant '{}' parse failed: {}", label, e)),
        };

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
        match render_compare_sheet(&refs) {
            Ok(b) => Some(b),
            Err(e) => return tool_error(&e),
        }
    } else {
        None
    };

    tool_text_and_png(table.trim_end().to_string(), png)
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
    fn tools_schema_has_expected_four_tools() {
        let schema = tools_schema();
        let arr = schema.as_array().unwrap();
        let names: Vec<&str> = arr.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["profiles", "slice", "layer", "compare"]);
    }

    #[test]
    fn dispatch_unknown_tool_returns_is_error() {
        let res = dispatch_tool("nonexistent", &json!({}));
        assert_eq!(res["isError"], json!(true));
    }
}
