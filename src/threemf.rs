use crate::gcode::ParsedGcode;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::Compression;
use std::fs::{self, File};
use std::io::{Cursor, Read, Write};
use std::path::Path;

#[derive(Debug, Clone)]
pub struct ZipEntry {
    pub name: String,
    pub data: Vec<u8>,
    pub compressed: bool,
}

pub fn is_zip_file(path: &Path) -> bool {
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    let mut magic = [0u8; 4];
    if f.read_exact(&mut magic).is_err() {
        return false;
    }
    &magic == b"PK\x03\x04"
}

fn read_u16_le(bytes: &[u8], off: usize) -> Result<u16, String> {
    let slice = bytes
        .get(off..off + 2)
        .ok_or_else(|| "Unexpected EOF reading ZIP u16".to_string())?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(bytes: &[u8], off: usize) -> Result<u32, String> {
    let slice = bytes
        .get(off..off + 4)
        .ok_or_else(|| "Unexpected EOF reading ZIP u32".to_string())?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

pub fn read_zip(bytes: &[u8]) -> Result<Vec<ZipEntry>, String> {
    if bytes.len() < 22 {
        return Err("Invalid ZIP archive: file too small".to_string());
    }
    let min_eocd = bytes.len().saturating_sub(22 + 65535);
    let mut eocd_off: Option<usize> = None;
    let mut pos = bytes.len() - 22;
    loop {
        if bytes.get(pos..pos + 4) == Some(b"PK\x05\x06") {
            let comment_len = read_u16_le(bytes, pos + 20)? as usize;
            if pos + 22 + comment_len == bytes.len() {
                eocd_off = Some(pos);
                break;
            }
        }
        if pos == min_eocd {
            break;
        }
        pos -= 1;
    }
    let eocd = eocd_off.ok_or_else(|| "Invalid ZIP archive: EOCD not found".to_string())?;

    let entry_count = read_u16_le(bytes, eocd + 10)? as usize;
    let cd_size = read_u32_le(bytes, eocd + 12)? as usize;
    let cd_offset = read_u32_le(bytes, eocd + 16)? as usize;

    if cd_offset
        .checked_add(cd_size)
        .is_none_or(|end| end > bytes.len())
    {
        return Err("Invalid ZIP archive: central directory out of bounds".to_string());
    }

    let mut entries = Vec::with_capacity(entry_count);
    let mut cur = cd_offset;
    for _ in 0..entry_count {
        if bytes.get(cur..cur + 4) != Some(b"PK\x01\x02") {
            return Err("Invalid ZIP archive: bad central directory signature".to_string());
        }
        let method = read_u16_le(bytes, cur + 10)?;
        let expected_crc = read_u32_le(bytes, cur + 16)?;
        let comp_size = read_u32_le(bytes, cur + 20)? as usize;
        let uncomp_size = read_u32_le(bytes, cur + 24)? as usize;
        let name_len = read_u16_le(bytes, cur + 28)? as usize;
        let extra_len = read_u16_le(bytes, cur + 30)? as usize;
        let comment_len = read_u16_le(bytes, cur + 32)? as usize;
        let local_offset = read_u32_le(bytes, cur + 42)? as usize;

        let name_start = cur + 46;
        let name_end = name_start + name_len;
        let name_bytes = bytes
            .get(name_start..name_end)
            .ok_or_else(|| "Invalid ZIP archive: filename out of bounds".to_string())?;
        let name = String::from_utf8_lossy(name_bytes).to_string();
        cur = name_end + extra_len + comment_len;

        if bytes.get(local_offset..local_offset + 4) != Some(b"PK\x03\x04") {
            return Err(format!(
                "Invalid ZIP archive: bad local header for '{name}'"
            ));
        }
        let l_name_len = read_u16_le(bytes, local_offset + 26)? as usize;
        let l_extra_len = read_u16_le(bytes, local_offset + 28)? as usize;
        let data_start = local_offset + 30 + l_name_len + l_extra_len;
        let data_end = data_start
            .checked_add(comp_size)
            .ok_or_else(|| "Invalid ZIP archive: data size overflow".to_string())?;
        let payload = bytes
            .get(data_start..data_end)
            .ok_or_else(|| format!("Invalid ZIP archive: payload out of bounds for '{name}'"))?;

        let (data, compressed) = match method {
            0 => (payload.to_vec(), false),
            8 => {
                let mut decoder = DeflateDecoder::new(payload);
                let mut out = Vec::with_capacity(uncomp_size);
                decoder
                    .read_to_end(&mut out)
                    .map_err(|e| format!("Failed to deflate '{name}': {e}"))?;
                (out, true)
            }
            other => {
                return Err(format!(
                    "Unsupported ZIP compression method {other} for '{name}'"
                ));
            }
        };

        let actual_crc = crc32fast::hash(&data);
        if actual_crc != expected_crc {
            return Err(format!(
                "ZIP CRC32 mismatch for '{name}': expected {expected_crc:#010x}, got {actual_crc:#010x}"
            ));
        }

        entries.push(ZipEntry {
            name,
            data,
            compressed,
        });
    }

    Ok(entries)
}

pub fn write_zip(entries: &[ZipEntry]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut central = Vec::new();

    for entry in entries {
        let crc = crc32fast::hash(&entry.data);
        let uncomp_len = u32::try_from(entry.data.len())
            .map_err(|_| format!("ZIP entry '{}' exceeds 4 GiB limit", entry.name))?;

        let (method, payload): (u16, Vec<u8>) = if entry.compressed {
            let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
            enc.write_all(&entry.data)
                .map_err(|e| format!("Deflate error for '{}': {e}", entry.name))?;
            let compressed = enc
                .finish()
                .map_err(|e| format!("Deflate finish error for '{}': {e}", entry.name))?;
            if compressed.len() < entry.data.len() {
                (8, compressed)
            } else {
                (0, entry.data.clone())
            }
        } else {
            (0, entry.data.clone())
        };

        let comp_len = u32::try_from(payload.len())
            .map_err(|_| format!("Compressed ZIP entry '{}' exceeds 4 GiB", entry.name))?;
        let name_bytes = entry.name.as_bytes();
        let name_len = u16::try_from(name_bytes.len())
            .map_err(|_| format!("ZIP entry name too long: '{}'", entry.name))?;
        let local_offset =
            u32::try_from(out.len()).map_err(|_| "ZIP archive exceeds 4 GiB limit".to_string())?;

        // Local file header
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&method.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0x5421u16.to_le_bytes()); // mod date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&comp_len.to_le_bytes());
        out.extend_from_slice(&uncomp_len.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(&payload);

        // Central directory header
        central.extend_from_slice(b"PK\x01\x02");
        central.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central.extend_from_slice(&0u16.to_le_bytes()); // flags
        central.extend_from_slice(&method.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // mod time
        central.extend_from_slice(&0x5421u16.to_le_bytes()); // mod date
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&comp_len.to_le_bytes());
        central.extend_from_slice(&uncomp_len.to_le_bytes());
        central.extend_from_slice(&name_len.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra len
        central.extend_from_slice(&0u16.to_le_bytes()); // comment len
        central.extend_from_slice(&0u16.to_le_bytes()); // disk start
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&local_offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }

    let cd_offset =
        u32::try_from(out.len()).map_err(|_| "ZIP central dir exceeds 4 GiB".to_string())?;
    let cd_size =
        u32::try_from(central.len()).map_err(|_| "ZIP central dir too large".to_string())?;
    let count = u16::try_from(entries.len()).map_err(|_| "Too many ZIP entries".to_string())?;

    out.extend_from_slice(&central);
    out.extend_from_slice(b"PK\x05\x06");
    out.extend_from_slice(&0u16.to_le_bytes()); // disk num
    out.extend_from_slice(&0u16.to_le_bytes()); // cd start disk
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // comment len

    Ok(out)
}

pub fn has_embedded_gcode(path: &Path) -> bool {
    if !is_zip_file(path) {
        return false;
    }
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    let Ok(entries) = read_zip(&bytes) else {
        return false;
    };
    entries
        .iter()
        .any(|e| e.name.to_ascii_lowercase().ends_with(".gcode"))
}

pub fn extract_plate_gcode(path: &Path, plate: usize) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
    let entries = read_zip(&bytes)?;
    let target_exact = format!("Metadata/plate_{plate}.gcode");
    let target_lower = target_exact.to_ascii_lowercase();

    let found = entries
        .iter()
        .find(|e| e.name == target_exact)
        .or_else(|| {
            entries
                .iter()
                .find(|e| e.name.to_ascii_lowercase() == target_lower)
        })
        .or_else(|| {
            if plate == 1 {
                entries
                    .iter()
                    .find(|e| {
                        let low = e.name.to_ascii_lowercase();
                        low.starts_with("metadata/plate_") && low.ends_with(".gcode")
                    })
                    .or_else(|| {
                        entries
                            .iter()
                            .find(|e| e.name.to_ascii_lowercase().ends_with(".gcode"))
                    })
            } else {
                None
            }
        });

    let Some(entry) = found else {
        let available: Vec<&str> = entries
            .iter()
            .filter(|e| e.name.to_ascii_lowercase().ends_with(".gcode"))
            .map(|e| e.name.as_str())
            .collect();
        if available.is_empty() {
            return Err(format!(
                "{} is a 3MF archive without embedded G-code (no .gcode entries found).",
                path.display()
            ));
        }
        return Err(format!(
            "Plate {plate} G-code not found in {}. Available: {}",
            path.display(),
            available.join(", ")
        ));
    };

    String::from_utf8(entry.data.clone()).map_err(|e| {
        format!(
            "Embedded G-code '{}' in {} is not valid UTF-8: {e}",
            entry.name,
            path.display()
        )
    })
}

pub fn parse_gcode_or_3mf(path: &Path, plate: usize) -> Result<ParsedGcode, String> {
    if is_zip_file(path) {
        let gcode = extract_plate_gcode(path, plate)?;
        ParsedGcode::parse_reader(Cursor::new(gcode))
    } else {
        ParsedGcode::parse_file(path)
    }
}

pub fn patch_prusa_3mf(
    src_3mf: &Path,
    dst_3mf: &Path,
    config_ini: &str,
    thumbnail_png: Option<&[u8]>,
) -> Result<(), String> {
    let bytes =
        fs::read(src_3mf).map_err(|e| format!("Failed to read {}: {e}", src_3mf.display()))?;
    let mut entries = read_zip(&bytes)?;

    let config_body = if config_ini.trim_start().starts_with('#') {
        config_ini.to_string()
    } else {
        format!("# generated by slice-mcp\n{config_ini}")
    };
    upsert_entry(
        &mut entries,
        "Metadata/Slic3r_PE.config",
        config_body.into_bytes(),
        true,
    );

    if let Some(thumb) = thumbnail_png {
        upsert_entry(
            &mut entries,
            "Metadata/thumbnail.png",
            thumb.to_vec(),
            false,
        );
        ensure_content_type_png(&mut entries);
        ensure_thumbnail_rel(&mut entries);
    }

    if let Some(parent) = dst_3mf.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create dir {}: {e}", parent.display()))?;
        }
    }
    let out_bytes = write_zip(&entries)?;
    fs::write(dst_3mf, out_bytes).map_err(|e| format!("Failed to write {}: {e}", dst_3mf.display()))
}

#[derive(Debug, Clone)]
pub struct CombinePart<'a> {
    pub three_mf_path: &'a Path,
    pub copies: u32,
}

/// Merge one or more single-mesh `.3mf` files (already oriented) into a single
/// non-overlapping arranged `.3mf` centered on `(bed_width / 2, bed_height / 2)`.
pub fn combine_3mfs(
    parts: &[CombinePart<'_>],
    dst_3mf: &Path,
    bed_width: f64,
    bed_height: f64,
) -> Result<(), String> {
    if parts.is_empty() {
        return Err("No parts to combine into 3MF".to_string());
    }

    struct ExtractedMesh {
        mesh_xml: String,
        min_x: f64,
        min_y: f64,
        min_z: f64,
        max_x: f64,
        max_y: f64,
        copies: u32,
    }

    let mut extracted = Vec::with_capacity(parts.len());
    let mut base_entries: Option<Vec<ZipEntry>> = None;

    for part in parts {
        let bytes = fs::read(part.three_mf_path)
            .map_err(|e| format!("Failed to read {}: {e}", part.three_mf_path.display()))?;
        let entries = read_zip(&bytes)?;
        let model_entry = entries
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case("3D/3dmodel.model"))
            .ok_or_else(|| {
                format!(
                    "Missing 3D/3dmodel.model in {}",
                    part.three_mf_path.display()
                )
            })?;
        let model_xml = String::from_utf8(model_entry.data.clone())
            .map_err(|e| format!("Invalid UTF-8 in 3dmodel.model: {e}"))?;
        if base_entries.is_none() {
            base_entries = Some(entries);
        }

        let mesh_xml = extract_first_mesh(&model_xml).ok_or_else(|| {
            format!(
                "No <mesh> found in {} (complex multi-component 3MF inputs can be passed directly in single-file mode)",
                part.three_mf_path.display()
            )
        })?;
        let (min_x, min_y, min_z, max_x, max_y) = compute_mesh_bbox(&mesh_xml)?;
        extracted.push(ExtractedMesh {
            mesh_xml,
            min_x,
            min_y,
            min_z,
            max_x,
            max_y,
            copies: part.copies.max(1),
        });
    }

    // Shelf-pack instances with 6mm clearance, then center whole group on bed
    let gap = 6.0f64;
    let max_row_w = (bed_width - 10.0).max(40.0);
    struct Placement {
        obj_id: usize,
        x: f64,
        y: f64,
        z: f64,
        w: f64,
        d: f64,
    }

    let mut resources_xml = String::new();
    let mut placements = Vec::new();
    let mut next_obj_id = 1usize;

    let mut cur_x = 0.0f64;
    let mut cur_y = 0.0f64;
    let mut row_h = 0.0f64;

    for part in &extracted {
        let base_id = next_obj_id;
        next_obj_id += 1;
        resources_xml.push_str(&format!(
            "  <object id=\"{base_id}\" type=\"model\">\n   {}\n  </object>\n",
            part.mesh_xml
        ));

        let w = (part.max_x - part.min_x).max(0.1);
        let d = (part.max_y - part.min_y).max(0.1);

        for copy_idx in 0..part.copies {
            let obj_id = if copy_idx == 0 {
                base_id
            } else {
                let cid = next_obj_id;
                next_obj_id += 1;
                resources_xml.push_str(&format!(
                    "  <object id=\"{cid}\" type=\"model\">\n   <components>\n    <component objectid=\"{base_id}\"/>\n   </components>\n  </object>\n"
                ));
                cid
            };

            if cur_x > 0.0 && cur_x + w > max_row_w {
                cur_x = 0.0;
                cur_y += row_h + gap;
                row_h = 0.0;
            }
            placements.push(Placement {
                obj_id,
                x: cur_x - part.min_x,
                y: cur_y - part.min_y,
                z: -part.min_z,
                w,
                d,
            });
            // Track packed box extent using cur_x/cur_y before shifting
            cur_x += w + gap;
            row_h = row_h.max(d);
        }
    }

    // Compute packed bounding box in bed-local coords
    let mut pack_min_x = f64::INFINITY;
    let mut pack_max_x = f64::NEG_INFINITY;
    let mut pack_min_y = f64::INFINITY;
    let mut pack_max_y = f64::NEG_INFINITY;
    for (p_idx, pl) in placements.iter().enumerate() {
        let mut cursor = 0usize;
        let mut found_part = None;
        for part in &extracted {
            if p_idx >= cursor && p_idx < cursor + part.copies as usize {
                found_part = Some(part);
                break;
            }
            cursor += part.copies as usize;
        }
        let part = found_part.unwrap();
        let bx0 = pl.x + part.min_x;
        let by0 = pl.y + part.min_y;
        pack_min_x = pack_min_x.min(bx0);
        pack_max_x = pack_max_x.max(bx0 + pl.w);
        pack_min_y = pack_min_y.min(by0);
        pack_max_y = pack_max_y.max(by0 + pl.d);
    }

    let shift_x = bed_width * 0.5 - (pack_min_x + pack_max_x) * 0.5;
    let shift_y = bed_height * 0.5 - (pack_min_y + pack_max_y) * 0.5;

    let mut build_xml = String::new();
    for pl in &placements {
        build_xml.push_str(&format!(
            "  <item objectid=\"{}\" transform=\"1 0 0 0 1 0 0 0 1 {:.4} {:.4} {:.4}\" printable=\"1\"/>\n",
            pl.obj_id,
            pl.x + shift_x,
            pl.y + shift_y,
            pl.z
        ));
    }

    let combined_xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<model unit=\"millimeter\" xml:lang=\"en-US\" xmlns=\"http://schemas.microsoft.com/3dmanufacturing/core/2015/02\">\n\
 <resources>\n{resources_xml} </resources>\n\
 <build>\n{build_xml} </build>\n\
</model>\n"
    );

    let mut entries = base_entries.unwrap_or_default();
    upsert_entry(
        &mut entries,
        "3D/3dmodel.model",
        combined_xml.into_bytes(),
        true,
    );

    if let Some(parent) = dst_3mf.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create dir {}: {e}", parent.display()))?;
        }
    }
    let out_bytes = write_zip(&entries)?;
    fs::write(dst_3mf, out_bytes).map_err(|e| format!("Failed to write {}: {e}", dst_3mf.display()))
}

fn extract_first_mesh(xml: &str) -> Option<String> {
    let start = xml.find("<mesh>")?;
    let end = xml[start..].find("</mesh>")?;
    Some(xml[start..start + end + "</mesh>".len()].to_string())
}

fn compute_mesh_bbox(mesh_xml: &str) -> Result<(f64, f64, f64, f64, f64), String> {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut min_z = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut count = 0usize;

    let mut rest = mesh_xml;
    while let Some(pos) = rest.find("<vertex ") {
        rest = &rest[pos + 8..];
        let Some(end) = rest.find('>') else {
            break;
        };
        let tag = &rest[..end];
        if let (Some(x), Some(y), Some(z)) = (
            parse_xml_attr(tag, "x"),
            parse_xml_attr(tag, "y"),
            parse_xml_attr(tag, "z"),
        ) {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            min_z = min_z.min(z);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
            count += 1;
        }
    }

    if count == 0 {
        return Err("Mesh contains no vertices".to_string());
    }
    Ok((min_x, min_y, min_z, max_x, max_y))
}

fn parse_xml_attr(tag: &str, name: &str) -> Option<f64> {
    let pat = format!("{name}=\"");
    let pos = tag.find(&pat)?;
    let after = &tag[pos + pat.len()..];
    let end = after.find('"')?;
    after[..end].parse::<f64>().ok()
}

fn upsert_entry(entries: &mut Vec<ZipEntry>, name: &str, data: Vec<u8>, compressed: bool) {
    if let Some(existing) = entries.iter_mut().find(|e| e.name == name) {
        existing.data = data;
        existing.compressed = compressed;
    } else {
        entries.push(ZipEntry {
            name: name.to_string(),
            data,
            compressed,
        });
    }
}

fn ensure_content_type_png(entries: &mut Vec<ZipEntry>) {
    let ct_name = "[Content_Types].xml";
    if let Some(entry) = entries.iter_mut().find(|e| e.name == ct_name) {
        let text = String::from_utf8_lossy(&entry.data).to_string();
        if !text.contains("image/png") {
            let inserted = text.replacen(
                "</Types>",
                "<Default Extension=\"png\" ContentType=\"image/png\"/></Types>",
                1,
            );
            entry.data = inserted.into_bytes();
            entry.compressed = true;
        }
    } else {
        let xml = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
<Default Extension=\"model\" ContentType=\"application/vnd.ms-package.3dmanufacturing-3dmodel+xml\"/>\
<Default Extension=\"png\" ContentType=\"image/png\"/>\
</Types>";
        entries.push(ZipEntry {
            name: ct_name.to_string(),
            data: xml.as_bytes().to_vec(),
            compressed: true,
        });
    }
}

fn ensure_thumbnail_rel(entries: &mut Vec<ZipEntry>) {
    let rels_name = "_rels/.rels";
    let thumb_rel = "<Relationship Target=\"/Metadata/thumbnail.png\" Id=\"rel-thumb\" Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/thumbnail\"/>";
    if let Some(entry) = entries.iter_mut().find(|e| e.name == rels_name) {
        let text = String::from_utf8_lossy(&entry.data).to_string();
        if !text.contains("metadata/thumbnail") {
            let inserted = text.replacen(
                "</Relationships>",
                &format!("{thumb_rel}</Relationships>"),
                1,
            );
            entry.data = inserted.into_bytes();
            entry.compressed = true;
        }
    } else {
        let xml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
{thumb_rel}</Relationships>"
        );
        entries.push(ZipEntry {
            name: rels_name.to_string(),
            data: xml.into_bytes(),
            compressed: true,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zip_roundtrip_stored_and_deflated() {
        let entries = vec![
            ZipEntry {
                name: "hello.txt".to_string(),
                data: b"hello world hello world hello world".to_vec(),
                compressed: true,
            },
            ZipEntry {
                name: "img.png".to_string(),
                data: vec![0x89, b'P', b'N', b'G', 1, 2, 3, 4],
                compressed: false,
            },
        ];
        let zipped = write_zip(&entries).unwrap();
        assert_eq!(&zipped[..4], b"PK\x03\x04");
        let back = read_zip(&zipped).unwrap();
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].name, "hello.txt");
        assert_eq!(back[0].data, entries[0].data);
        assert_eq!(back[1].name, "img.png");
        assert_eq!(back[1].data, entries[1].data);
    }

    #[test]
    fn extract_plate_gcode_supports_multiple_plates() {
        let dir = std::env::temp_dir().join(format!("slice_mcp_3mf_test_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.gcode.3mf");
        let entries = vec![
            ZipEntry {
                name: "Metadata/plate_1.gcode".to_string(),
                data: b";LAYER_CHANGE\n;Z:0.2\n".to_vec(),
                compressed: true,
            },
            ZipEntry {
                name: "Metadata/plate_2.gcode".to_string(),
                data: b";LAYER_CHANGE\n;Z:0.4\n".to_vec(),
                compressed: true,
            },
        ];
        fs::write(&path, write_zip(&entries).unwrap()).unwrap();

        assert!(has_embedded_gcode(&path));
        let p1 = extract_plate_gcode(&path, 1).unwrap();
        assert!(p1.contains(";Z:0.2"));
        let p2 = extract_plate_gcode(&path, 2).unwrap();
        assert!(p2.contains(";Z:0.4"));
        assert!(extract_plate_gcode(&path, 3).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn patch_prusa_3mf_injects_config_and_thumbnail() {
        let dir = std::env::temp_dir().join(format!("slice_mcp_patch_test_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("src.3mf");
        let dst = dir.join("dst.3mf");
        let base_entries = vec![
            ZipEntry {
                name: "[Content_Types].xml".to_string(),
                data: b"<Types></Types>".to_vec(),
                compressed: true,
            },
            ZipEntry {
                name: "_rels/.rels".to_string(),
                data: b"<Relationships></Relationships>".to_vec(),
                compressed: true,
            },
            ZipEntry {
                name: "3D/3dmodel.model".to_string(),
                data: b"<model/>".to_vec(),
                compressed: true,
            },
        ];
        fs::write(&src, write_zip(&base_entries).unwrap()).unwrap();

        let thumb = b"\x89PNG\r\n\x1a\nFAKEPNG";
        patch_prusa_3mf(
            &src,
            &dst,
            "fill_density = 20%\nsupport_material_style = organic\n",
            Some(thumb),
        )
        .unwrap();

        let out = read_zip(&fs::read(&dst).unwrap()).unwrap();
        let cfg = out
            .iter()
            .find(|e| e.name == "Metadata/Slic3r_PE.config")
            .unwrap();
        let cfg_s = String::from_utf8_lossy(&cfg.data);
        assert!(cfg_s.contains("fill_density = 20%"));
        assert!(cfg_s.contains("support_material_style = organic"));

        let t = out
            .iter()
            .find(|e| e.name == "Metadata/thumbnail.png")
            .unwrap();
        assert_eq!(t.data, thumb);

        let ct = String::from_utf8_lossy(
            &out.iter()
                .find(|e| e.name == "[Content_Types].xml")
                .unwrap()
                .data,
        )
        .to_string();
        assert!(ct.contains("image/png"));

        let rels =
            String::from_utf8_lossy(&out.iter().find(|e| e.name == "_rels/.rels").unwrap().data)
                .to_string();
        assert!(rels.contains("/Metadata/thumbnail.png"));

        let _ = fs::remove_dir_all(&dir);
    }
}
