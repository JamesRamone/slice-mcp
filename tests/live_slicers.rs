use flate2::read::DeflateDecoder;
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

fn read_zip_entries(path: &Path) -> HashMap<String, Vec<u8>> {
    let bytes = fs::read(path).unwrap();
    let mut eocd = None;
    let min_pos = bytes.len().saturating_sub(22 + 65535);
    let mut pos = bytes.len() - 22;
    loop {
        if bytes.get(pos..pos + 4) == Some(b"PK\x05\x06") {
            eocd = Some(pos);
            break;
        }
        if pos == min_pos {
            break;
        }
        pos -= 1;
    }
    let eocd = eocd.expect("EOCD");
    let count = u16::from_le_bytes([bytes[eocd + 10], bytes[eocd + 11]]) as usize;
    let mut cur = u32::from_le_bytes([
        bytes[eocd + 16],
        bytes[eocd + 17],
        bytes[eocd + 18],
        bytes[eocd + 19],
    ]) as usize;

    let mut map = HashMap::new();
    for _ in 0..count {
        let method = u16::from_le_bytes([bytes[cur + 10], bytes[cur + 11]]);
        let comp_sz = u32::from_le_bytes([
            bytes[cur + 20],
            bytes[cur + 21],
            bytes[cur + 22],
            bytes[cur + 23],
        ]) as usize;
        let nlen = u16::from_le_bytes([bytes[cur + 28], bytes[cur + 29]]) as usize;
        let elen = u16::from_le_bytes([bytes[cur + 30], bytes[cur + 31]]) as usize;
        let clen = u16::from_le_bytes([bytes[cur + 32], bytes[cur + 33]]) as usize;
        let l_off = u32::from_le_bytes([
            bytes[cur + 42],
            bytes[cur + 43],
            bytes[cur + 44],
            bytes[cur + 45],
        ]) as usize;
        let name = String::from_utf8_lossy(&bytes[cur + 46..cur + 46 + nlen]).to_string();
        cur += 46 + nlen + elen + clen;

        let l_nlen = u16::from_le_bytes([bytes[l_off + 26], bytes[l_off + 27]]) as usize;
        let l_elen = u16::from_le_bytes([bytes[l_off + 28], bytes[l_off + 29]]) as usize;
        let start = l_off + 30 + l_nlen + l_elen;
        let payload = &bytes[start..start + comp_sz];
        let data = match method {
            0 => payload.to_vec(),
            8 => {
                let mut d = DeflateDecoder::new(payload);
                let mut out = Vec::new();
                d.read_to_end(&mut out).unwrap();
                out
            }
            m => panic!("unsupported ZIP method {m}"),
        };
        map.insert(name, data);
    }
    map
}

fn write_test_cube_stl(path: &Path) {
    let stl = "\
solid cube
  facet normal 0 0 -1
    outer loop
      vertex 0 0 0
      vertex 10 10 0
      vertex 10 0 0
    endloop
  endfacet
  facet normal 0 0 -1
    outer loop
      vertex 0 0 0
      vertex 0 10 0
      vertex 10 10 0
    endloop
  endfacet
  facet normal 0 0 1
    outer loop
      vertex 0 0 10
      vertex 10 0 10
      vertex 10 10 10
    endloop
  endfacet
  facet normal 0 0 1
    outer loop
      vertex 0 0 10
      vertex 10 10 10
      vertex 0 10 10
    endloop
  endfacet
  facet normal 0 -1 0
    outer loop
      vertex 0 0 0
      vertex 10 0 0
      vertex 10 0 10
    endloop
  endfacet
  facet normal 0 -1 0
    outer loop
      vertex 0 0 0
      vertex 10 0 10
      vertex 0 0 10
    endloop
  endfacet
  facet normal 1 0 0
    outer loop
      vertex 10 0 0
      vertex 10 10 0
      vertex 10 10 10
    endloop
  endfacet
  facet normal 1 0 0
    outer loop
      vertex 10 0 0
      vertex 10 10 10
      vertex 10 0 10
    endloop
  endfacet
  facet normal 0 1 0
    outer loop
      vertex 10 10 0
      vertex 0 10 0
      vertex 0 10 10
    endloop
  endfacet
  facet normal 0 1 0
    outer loop
      vertex 10 10 0
      vertex 0 10 10
      vertex 10 10 10
    endloop
  endfacet
  facet normal -1 0 0
    outer loop
      vertex 0 10 0
      vertex 0 0 0
      vertex 0 0 10
    endloop
  endfacet
  facet normal -1 0 0
    outer loop
      vertex 0 10 0
      vertex 0 0 10
      vertex 0 10 10
    endloop
  endfacet
endsolid cube
";
    fs::write(path, stl).unwrap();
}

fn live_test_dir(tag: &str) -> PathBuf {
    let base = std::env::var("HOME")
        .map(|h| PathBuf::from(h).join(".cache/slice-mcp/test_tmp"))
        .unwrap_or_else(|_| std::env::temp_dir().join("slice_mcp_test_tmp"));
    let dir = base.join(format!("{tag}_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn slicer_available(slicer: &str) -> bool {
    let bin = env!("CARGO_BIN_EXE_slice-mcp");
    Command::new(bin)
        .args(["profiles", "--slicer", slicer])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[test]
fn live_prusa_slice_project_3mf_multi_plate_and_compare() {
    if !slicer_available("prusa") {
        eprintln!("skipping live_prusa_slice: PrusaSlicer not installed");
        return;
    }

    let bin = env!("CARGO_BIN_EXE_slice-mcp");
    let dir = live_test_dir("prusa");
    let stl_a = dir.join("base.stl");
    let stl_b = dir.join("lid.stl");
    write_test_cube_stl(&stl_a);
    write_test_cube_stl(&stl_b);

    // Create a minimal valid PNG thumbnail (reuse inspect/render or 1x1 PNG bytes)
    let thumb = dir.join("hero.png");
    let gcode_tmp = dir.join("tmp.gcode");
    fs::write(
        &gcode_tmp,
        "M83\n;LAYER_CHANGE\n;Z:0.2\n;HEIGHT:0.2\n;TYPE:External perimeter\nG0 X0 Y0\nG1 X10 Y0 E0.4\n",
    )
    .unwrap();
    let mk_thumb = Command::new(bin)
        .args(["inspect", "--out"])
        .arg(&thumb)
        .arg(&gcode_tmp)
        .output()
        .unwrap();
    assert!(mk_thumb.status.success());

    let out_gcode = dir.join("out.gcode");
    let out_3mf = dir.join("kit.3mf");
    let out_png = dir.join("quad.png");

    let slice = Command::new(bin)
        .args([
            "slice",
            "--slicer",
            "prusa",
            "--supports",
            "organic",
            "--infill",
            "20",
            "--gcode",
        ])
        .arg(&out_gcode)
        .arg("--out-3mf")
        .arg(&out_3mf)
        .arg("--thumbnail")
        .arg(&thumb)
        .arg("--out")
        .arg(&out_png)
        .arg(&stl_a)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&slice.stdout);
    assert!(
        slice.status.success(),
        "prusa slice failed: {}\n{}",
        stdout,
        String::from_utf8_lossy(&slice.stderr)
    );
    assert!(stdout.contains("PROFILE: prusa |"), "{stdout}");
    assert!(stdout.contains("STATUS: OK"), "{stdout}");
    assert!(stdout.contains("PROJECT:"), "{stdout}");
    assert!(out_3mf.exists());
    assert_eq!(&fs::read(&out_png).unwrap()[..8], b"\x89PNG\r\n\x1a\n");
    assert!(
        !Path::new("result.json").exists(),
        "Bambu Studio should not leak result.json into caller CWD"
    );

    let kit_zip = read_zip_entries(&out_3mf);
    assert!(kit_zip.contains_key("3D/3dmodel.model"));
    let cfg = String::from_utf8_lossy(
        kit_zip
            .get("Metadata/Slic3r_PE.config")
            .expect("Metadata/Slic3r_PE.config missing"),
    );
    assert!(cfg.contains("organic"), "missing organic in config");
    assert!(cfg.contains("20%"), "missing 20% infill in config");
    assert_eq!(
        kit_zip
            .get("Metadata/thumbnail.png")
            .expect("Metadata/thumbnail.png missing"),
        &fs::read(&thumb).unwrap()
    );

    // Multi-file plating (base.stl + 2x lid.stl)
    let multi_gcode = dir.join("plate.gcode");
    let multi_3mf = dir.join("plate.3mf");
    let multi = Command::new(bin)
        .args(["slice", "--slicer", "prusa", "--gcode"])
        .arg(&multi_gcode)
        .arg("--out-3mf")
        .arg(&multi_3mf)
        .arg(&stl_a)
        .arg(&stl_b)
        .arg(&stl_b)
        .output()
        .unwrap();
    let m_out = String::from_utf8_lossy(&multi.stdout);
    assert!(
        multi.status.success(),
        "multi-file slice failed: {}\n{}",
        m_out,
        String::from_utf8_lossy(&multi.stderr)
    );
    assert!(multi_3mf.exists());
    let plate_zip = read_zip_entries(&multi_3mf);
    let plate_model = String::from_utf8_lossy(
        plate_zip
            .get("3D/3dmodel.model")
            .expect("3D/3dmodel.model missing"),
    );
    assert_eq!(
        plate_model.matches("<item ").count(),
        3,
        "expected 3 instances in plate.3mf:\n{plate_model}"
    );
    let auto_thumb = plate_zip
        .get("Metadata/thumbnail.png")
        .expect("auto-generated Metadata/thumbnail.png missing");
    assert_eq!(&auto_thumb[..8], b"\x89PNG\r\n\x1a\n");

    // Compare orientations
    let sheet_png = dir.join("compare.png");
    let cmp = Command::new(bin)
        .args([
            "compare",
            "--slicer",
            "prusa",
            "--variants",
            r#"[{"label":"flat","rotate_x":0},{"label":"side","rotate_x":90}]"#,
            "--out",
        ])
        .arg(&sheet_png)
        .arg(&stl_a)
        .output()
        .unwrap();
    let cmp_out = String::from_utf8_lossy(&cmp.stdout);
    assert!(
        cmp.status.success(),
        "compare failed: {}\n{}",
        cmp_out,
        String::from_utf8_lossy(&cmp.stderr)
    );
    assert!(cmp_out.contains("flat |"), "{cmp_out}");
    assert!(cmp_out.contains("side |"), "{cmp_out}");
    assert_eq!(&fs::read(&sheet_png).unwrap()[..8], b"\x89PNG\r\n\x1a\n");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn live_bambu_slice_export_3mf_and_inspect() {
    if !slicer_available("bambu") {
        eprintln!("skipping live_bambu_slice: Bambu Studio not installed");
        return;
    }

    let bin = env!("CARGO_BIN_EXE_slice-mcp");
    let dir = live_test_dir("bambu");
    let stl = dir.join("cube.stl");
    write_test_cube_stl(&stl);

    let out_3mf = dir.join("plate.gcode.3mf");
    let out_png = dir.join("quad.png");

    let slice = Command::new(bin)
        .args(["slice", "--slicer", "bambu", "--infill", "15", "--out-3mf"])
        .arg(&out_3mf)
        .arg("--out")
        .arg(&out_png)
        .arg(&stl)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&slice.stdout);
    assert!(
        slice.status.success(),
        "bambu slice failed: {}\n{}",
        stdout,
        String::from_utf8_lossy(&slice.stderr)
    );
    assert!(stdout.contains("PROFILE: bambu |"), "{stdout}");
    assert!(stdout.contains("STATUS: OK"), "{stdout}");
    assert!(out_3mf.exists());
    assert_eq!(&fs::read(&out_png).unwrap()[..8], b"\x89PNG\r\n\x1a\n");
    assert!(
        !Path::new("result.json").exists(),
        "Bambu Studio should not leak result.json into caller CWD"
    );

    // Inspect the exported .gcode.3mf directly with `layer`
    let layer_png = dir.join("layer1.png");
    let layer = Command::new(bin)
        .args(["layer", "--layer", "1", "--travel", "--out"])
        .arg(&layer_png)
        .arg(&out_3mf)
        .output()
        .unwrap();
    let layer_out = String::from_utf8_lossy(&layer.stdout);
    assert!(
        layer.status.success(),
        "bambu layer failed: {}\n{}",
        layer_out,
        String::from_utf8_lossy(&layer.stderr)
    );
    assert!(layer_out.contains("LAYER:  1/"), "{layer_out}");
    assert_eq!(&fs::read(&layer_png).unwrap()[..8], b"\x89PNG\r\n\x1a\n");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn live_orca_slice_export_3mf_and_inspect() {
    if !slicer_available("orca") {
        eprintln!("skipping live_orca_slice: OrcaSlicer not installed");
        return;
    }

    let bin = env!("CARGO_BIN_EXE_slice-mcp");
    let dir = live_test_dir("orca");
    let stl = dir.join("cube.stl");
    write_test_cube_stl(&stl);

    let out_3mf = dir.join("orca_plate.gcode.3mf");
    let out_png = dir.join("orca_quad.png");

    let slice = Command::new(bin)
        .args([
            "slice",
            "--slicer",
            "orca",
            "--printer",
            "Bambu Lab A1 mini 0.4 nozzle",
            "--infill",
            "20",
            "--out-3mf",
        ])
        .arg(&out_3mf)
        .arg("--out")
        .arg(&out_png)
        .arg(&stl)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&slice.stdout);
    assert!(
        slice.status.success(),
        "orca slice failed: {}\n{}",
        stdout,
        String::from_utf8_lossy(&slice.stderr)
    );
    assert!(stdout.contains("PROFILE: orca |"), "{stdout}");
    assert!(stdout.contains("STATUS: OK"), "{stdout}");
    assert!(
        !stdout.contains("2147483647"),
        "unexpected nil enum warning: {stdout}"
    );
    assert!(out_3mf.exists());
    assert_eq!(&fs::read(&out_png).unwrap()[..8], b"\x89PNG\r\n\x1a\n");
    assert!(
        !Path::new("result.json").exists(),
        "OrcaSlicer should not leak result.json into caller CWD"
    );

    let layer_png = dir.join("orca_layer1.png");
    let layer = Command::new(bin)
        .args(["layer", "--layer", "1", "--out"])
        .arg(&layer_png)
        .arg(&out_3mf)
        .output()
        .unwrap();
    let layer_out = String::from_utf8_lossy(&layer.stdout);
    assert!(
        layer.status.success(),
        "orca layer failed: {}\n{}",
        layer_out,
        String::from_utf8_lossy(&layer.stderr)
    );
    assert!(layer_out.contains("LAYER:  1/"), "{layer_out}");
    assert_eq!(&fs::read(&layer_png).unwrap()[..8], b"\x89PNG\r\n\x1a\n");

    let _ = fs::remove_dir_all(&dir);
}
