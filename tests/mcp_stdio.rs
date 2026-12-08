use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

fn make_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();

    for &(name, data) in entries {
        let crc = crc32fast::hash(data);
        let len = data.len() as u32;
        let nbytes = name.as_bytes();
        let nlen = nbytes.len() as u16;
        let offset = out.len() as u32;

        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // stored
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0x5421u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&nlen.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(nbytes);
        out.extend_from_slice(data);

        central.extend_from_slice(b"PK\x01\x02");
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0x5421u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&nlen.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(nbytes);
    }

    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    let count = entries.len() as u16;
    out.extend_from_slice(&central);
    out.extend_from_slice(b"PK\x05\x06");
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[test]
fn mcp_stdio_handshake_tools_list_error_and_gcode_3mf_layer() {
    let bin = env!("CARGO_BIN_EXE_slice-mcp");
    let dir = std::env::temp_dir().join(format!("slice_mcp_stdio_test_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();

    let gcode_bytes = b"\
M83
;LAYER_CHANGE
;Z:0.2
;HEIGHT:0.2
;TYPE:External perimeter
G0 X0 Y0 F1800
G1 X10 Y0 E0.4
G1 X10 Y10 E0.4
G1 X0 Y10 E0.4
G1 X0 Y0 E0.4
;LAYER_CHANGE
;Z:0.4
;HEIGHT:0.2
;TYPE:External perimeter
G0 X0 Y0
G1 X10 Y0 E0.4
";
    let gcode_3mf = dir.join("sample.gcode.3mf");
    fs::write(
        &gcode_3mf,
        make_stored_zip(&[("Metadata/plate_1.gcode", gcode_bytes)]),
    )
    .unwrap();

    let mut child = Command::new(bin)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn slice-mcp mcp");

    let mut stdin = child.stdin.take().unwrap();
    let stdout = BufReader::new(child.stdout.take().unwrap());

    let requests = [
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "test", "version": "1.0" }
            }
        }),
        json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list"
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "slice",
                "arguments": { "file": "/tmp/does-not-exist-slice-mcp-test.3mf" }
            }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "layer",
                "arguments": { "file": gcode_3mf.to_str().unwrap(), "layer": 1, "show_travel": true }
            }
        }),
    ];

    for req in &requests {
        writeln!(stdin, "{}", serde_json::to_string(req).unwrap()).unwrap();
    }
    stdin.flush().unwrap();
    drop(stdin);

    let mut responses = Vec::new();
    for line in stdout.lines() {
        let line = line.unwrap();
        assert!(!line.trim().is_empty());
        let val: Value = serde_json::from_str(&line)
            .unwrap_or_else(|e| panic!("Non-JSON line leaked to stdout: {line} ({e})"));
        responses.push(val);
    }
    let status = child.wait().unwrap();
    assert!(status.success());

    // 4 responses (notifications/initialized produces no response)
    assert_eq!(responses.len(), 4);
    assert_eq!(responses[0]["id"], 1);
    assert_eq!(responses[0]["result"]["serverInfo"]["name"], "slice-mcp");

    // tools/list exact 4 tools
    let tools = responses[1]["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["profiles", "slice", "layer", "compare"]);

    // Missing file returns JSON-RPC result with isError: true
    assert_eq!(responses[2]["id"], 3);
    assert_eq!(responses[2]["result"]["isError"], json!(true));
    let err_txt = responses[2]["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert!(
        err_txt.to_lowercase().contains("not found") || err_txt.contains("No supported slicer"),
        "unexpected error text: {err_txt}"
    );

    // .gcode.3mf layer inspection returns metrics + valid PNG image
    assert_eq!(responses[3]["id"], 4);
    assert!(responses[3]["result"]["isError"].is_null());
    let layer_txt = responses[3]["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert!(layer_txt.contains("LAYER:  1/2"));
    assert_eq!(responses[3]["result"]["content"][1]["type"], "image");
    assert_eq!(
        responses[3]["result"]["content"][1]["mimeType"],
        "image/png"
    );

    // Also test CLI `inspect` on the .gcode.3mf
    let out_png = dir.join("quad.png");
    let inspect = Command::new(bin)
        .args(["inspect", "--out"])
        .arg(&out_png)
        .arg(&gcode_3mf)
        .output()
        .unwrap();
    assert!(
        inspect.status.success(),
        "inspect failed: {}",
        String::from_utf8_lossy(&inspect.stderr)
    );
    let png_bytes = fs::read(&out_png).unwrap();
    assert_eq!(&png_bytes[..8], b"\x89PNG\r\n\x1a\n");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
#[cfg(unix)]
fn respects_explicit_slice_mcp_slicer_override() {
    use std::os::unix::fs::PermissionsExt;
    let bin = env!("CARGO_BIN_EXE_slice-mcp");
    let dir = std::env::temp_dir().join(format!("slice_mcp_override_test_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();

    let mock_script = dir.join("mock_slicer.sh");
    fs::write(
        &mock_script,
        r#"#!/usr/bin/env sh
out=""
prev=""
for a in "$@"; do
  if [ "$prev" = "-o" ]; then out="$a"; fi
  prev="$a"
done
cat << 'JSON' > "$out"
{"printer_models":[{"name":"Mock Printer","variants":[{"name":"0.4","printer_profiles":[{"name":"Mock 0.4","extruders_cnt":1,"bed":{"width":220,"height":220,"max_print_height":250}}]}]}]}
JSON
"#,
    )
    .unwrap();
    let mut perms = fs::metadata(&mock_script).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&mock_script, perms).unwrap();

    let output = Command::new(bin)
        .arg("profiles")
        .env("SLICE_MCP_SLICER", &mock_script)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "profiles failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Mock 0.4"), "stdout was: {stdout}");
    assert!(stdout.contains("220x220x250mm"), "stdout was: {stdout}");

    let _ = fs::remove_dir_all(&dir);
}
