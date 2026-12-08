use serde_json::{Map, Value};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct OpcPreset {
    pub kind: String, // machine | process | filament | template
    pub name: String,
    pub obj: Map<String, Value>,
}

struct Cursor<'a> {
    data: &'a [u8],
    off: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8], off: usize) -> Self {
        Self { data, off }
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.off)
    }

    fn read_u8(&mut self) -> Result<u8, String> {
        let b = *self
            .data
            .get(self.off)
            .ok_or_else(|| "Unexpected EOF reading u8 in .opc".to_string())?;
        self.off += 1;
        Ok(b)
    }

    fn read_u16(&mut self) -> Result<u16, String> {
        let s = self
            .data
            .get(self.off..self.off + 2)
            .ok_or_else(|| "Unexpected EOF reading u16 in .opc".to_string())?;
        self.off += 2;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    }

    fn read_u32(&mut self) -> Result<u32, String> {
        let s = self
            .data
            .get(self.off..self.off + 4)
            .ok_or_else(|| "Unexpected EOF reading u32 in .opc".to_string())?;
        self.off += 4;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    fn read_i32(&mut self) -> Result<i32, String> {
        let s = self
            .data
            .get(self.off..self.off + 4)
            .ok_or_else(|| "Unexpected EOF reading i32 in .opc".to_string())?;
        self.off += 4;
        Ok(i32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    fn read_u64(&mut self) -> Result<u64, String> {
        let s = self
            .data
            .get(self.off..self.off + 8)
            .ok_or_else(|| "Unexpected EOF reading u64 in .opc".to_string())?;
        self.off += 8;
        Ok(u64::from_le_bytes([
            s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
        ]))
    }

    fn read_f64(&mut self) -> Result<f64, String> {
        let s = self
            .data
            .get(self.off..self.off + 8)
            .ok_or_else(|| "Unexpected EOF reading f64 in .opc".to_string())?;
        self.off += 8;
        Ok(f64::from_le_bytes([
            s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
        ]))
    }

    fn read_str(&mut self) -> Result<String, String> {
        let n = self.read_u64()? as usize;
        let s = self
            .data
            .get(self.off..self.off + n)
            .ok_or_else(|| format!("Unexpected EOF reading string of len {n} in .opc"))?;
        self.off += n;
        Ok(String::from_utf8_lossy(s).to_string())
    }

    fn read_str_vec(&mut self) -> Result<Vec<String>, String> {
        let cnt = self.read_u64()? as usize;
        let mut out = Vec::with_capacity(cnt.min(4096));
        for _ in 0..cnt {
            out.push(self.read_str()?);
        }
        Ok(out)
    }
}

fn fmt_num(v: f64) -> String {
    if !v.is_finite() {
        return "0".to_string();
    }
    if v.abs() < 1e-9 {
        return "0".to_string();
    }
    if (v - v.round()).abs() < 1e-9 && v.abs() < 1e15 {
        return format!("{}", v.round() as i64);
    }
    let s = format!("{v:.6}");
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    if trimmed == "-0" || trimmed.is_empty() {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

fn read_scalar_value(c: &mut Cursor<'_>, base: u16, str_pool: &[String]) -> Result<Value, String> {
    let s = match base {
        1 => fmt_num(c.read_f64()?),
        2 => c.read_i32()?.to_string(),
        3 => c.read_str()?,
        4 => format!("{}%", fmt_num(c.read_f64()?)),
        5 => {
            let val = c.read_f64()?;
            let is_pct = c.read_u8()?;
            if is_pct != 0 {
                format!("{}%", fmt_num(val))
            } else {
                fmt_num(val)
            }
        }
        6 => {
            let x = c.read_f64()?;
            let y = c.read_f64()?;
            format!("{}x{}", fmt_num(x), fmt_num(y))
        }
        8 => {
            if c.read_u8()? != 0 {
                "1".to_string()
            } else {
                "0".to_string()
            }
        }
        9 => {
            let ev = c.read_i32()?;
            let sidx = c.read_u16()? as usize;
            if sidx > 0 && sidx < str_pool.len() {
                str_pool[sidx].clone()
            } else if let Some(found) = str_pool.get(sidx).filter(|x| !x.is_empty()) {
                found.clone()
            } else if ev == i32::MAX {
                return Ok(Value::Null);
            } else {
                ev.to_string()
            }
        }
        other => return Err(format!("Unsupported .opc option base type 0x{other:x}")),
    };
    Ok(Value::String(s))
}

fn read_option_value(
    c: &mut Cursor<'_>,
    opt_type: u16,
    str_pool: &[String],
) -> Result<Value, String> {
    if opt_type == 0x4009 {
        let n = c.read_u32()? as usize;
        let mut arr = Vec::with_capacity(n.min(256));
        for _ in 0..n {
            let sidx = c.read_u16()? as usize;
            if sidx == 0 {
                let ev = c.read_i32()?;
                if ev != i32::MAX {
                    arr.push(Value::String(ev.to_string()));
                }
            } else {
                let s = str_pool
                    .get(sidx)
                    .ok_or_else(|| format!("Invalid .opc string pool index {sidx}"))?;
                arr.push(Value::String(s.clone()));
            }
        }
        return if arr.is_empty() {
            Ok(Value::Null)
        } else {
            Ok(Value::Array(arr))
        };
    }

    if opt_type == 0x400a {
        let outer = c.read_u64()? as usize;
        let mut pts = Vec::new();
        for _ in 0..outer {
            let inner = c.read_u64()? as usize;
            for _ in 0..inner {
                let x = c.read_f64()?;
                let y = c.read_f64()?;
                pts.push(Value::String(format!("{}x{}", fmt_num(x), fmt_num(y))));
            }
        }
        return Ok(Value::Array(pts));
    }

    let is_vec = (opt_type & 0x4000) != 0;
    let base = opt_type & 0x3fff;
    if is_vec {
        let n = c.read_u64()? as usize;
        let mut arr = Vec::with_capacity(n.min(1024));
        for _ in 0..n {
            arr.push(read_scalar_value(c, base, str_pool)?);
        }
        Ok(Value::Array(arr))
    } else {
        read_scalar_value(c, base, str_pool)
    }
}

pub fn read_opc_file(path: &Path) -> Result<Vec<OpcPreset>, String> {
    let bytes = fs::read(path).map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
    read_opc_bytes(&bytes).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn read_opc_bytes(bytes: &[u8]) -> Result<Vec<OpcPreset>, String> {
    if bytes.len() < 24 || &bytes[..4] != b"ZCRO" {
        return Err("Not a valid ZCRO .opc file".to_string());
    }
    let mut c = Cursor::new(bytes, 4);
    let _hdr_ver = c.read_u32()?;
    let _payload_len = c.read_u64()?;
    let _hash = c.read_u32()?;

    let _ver2 = c.read_u32()?;
    let _vendor = c.read_str()?;
    let profile_ver = c.read_str()?;

    let keys = c.read_str_vec()?;
    let type_cnt = c.read_u64()? as usize;
    let mut types = Vec::with_capacity(type_cnt.min(4096));
    for _ in 0..type_cnt {
        types.push(c.read_u16()?);
    }
    if keys.len() != types.len() {
        return Err(format!(
            "Mismatched .opc key/type counts ({} vs {})",
            keys.len(),
            types.len()
        ));
    }
    let str_pool = c.read_str_vec()?;

    // Vendor metadata block
    let vcnt = c.read_u64()? as usize;
    for _ in 0..vcnt {
        for _ in 0..6 {
            let _ = c.read_str()?;
        }
        let mcnt = c.read_u64()? as usize;
        for _ in 0..mcnt {
            for _ in 0..3 {
                let _ = c.read_str()?;
            }
            let _ = c.read_u8()?;
            let _ = c.read_str()?; // family
            let _ = c.read_str_vec()?; // variants
            let _ = c.read_str_vec()?; // default_materials
            let _ = c.read_str_vec()?; // bed_types
            let _ = c.read_str()?; // bed_model
            let _ = c.read_str()?; // bed_texture
            for _ in 0..7 {
                let _ = c.read_str()?;
            }
        }
        for _ in 0..2 {
            let _ = c.read_str_vec()?;
        }
    }

    let section_kinds = ["process", "filament", "machine", "template", "template"];
    let mut presets = Vec::new();

    for sec_kind in section_kinds {
        if c.remaining() < 4 {
            break;
        }
        let pcnt = c.read_u32()? as usize;
        for _ in 0..pcnt {
            let name = c.read_str()?;
            let _subpath = c.read_str()?;
            let ocnt = c.read_u32()? as usize;

            let mut obj = Map::new();
            obj.insert("type".to_string(), Value::String(sec_kind.to_string()));
            obj.insert("name".to_string(), Value::String(name.clone()));
            obj.insert("from".to_string(), Value::String("system".to_string()));
            if !profile_ver.is_empty() {
                obj.insert("version".to_string(), Value::String(profile_ver.clone()));
            }

            for _ in 0..ocnt {
                let kidx = c.read_u16()? as usize;
                let key = keys
                    .get(kidx)
                    .ok_or_else(|| format!("Invalid .opc key index {kidx}"))?;
                let opt_type = types[kidx];
                let val = read_option_value(&mut c, opt_type, &str_pool)?;
                if !val.is_null() {
                    obj.insert(key.clone(), val);
                }
            }

            let inherits = c.read_str()?;
            let includes = c.read_str_vec()?;
            let _m2 = c.read_str()?;
            let instantiation = c.read_str()?;
            let setting_id = c.read_str()?;
            let _m5 = c.read_str()?;
            let _m6 = c.read_str_vec()?;

            if !inherits.is_empty() {
                obj.insert("inherits".to_string(), Value::String(inherits));
            }
            if !includes.is_empty() {
                obj.insert(
                    "include".to_string(),
                    Value::Array(includes.into_iter().map(Value::String).collect()),
                );
            }
            obj.insert(
                "instantiation".to_string(),
                Value::String(if instantiation.is_empty() {
                    "true".to_string()
                } else {
                    instantiation
                }),
            );
            if !setting_id.is_empty() {
                obj.insert("setting_id".to_string(), Value::String(setting_id));
            }

            presets.push(OpcPreset {
                kind: sec_kind.to_string(),
                name,
                obj,
            });
        }
    }

    Ok(presets)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_str(buf: &mut Vec<u8>, s: &str) {
        buf.extend_from_slice(&(s.len() as u64).to_le_bytes());
        buf.extend_from_slice(s.as_bytes());
    }

    #[test]
    fn decodes_synthetic_zcro_opc_across_option_types() {
        let mut p = Vec::new();
        p.extend_from_slice(&2u32.to_le_bytes()); // ver2
        push_str(&mut p, "TestVendor");
        push_str(&mut p, "2.5.0.0");

        let keys = [
            "layer_height",            // 0x0001 float
            "sparse_infill_density",   // 0x0005 float_or_percent
            "bottom_shell_layers",     // 0x0002 int
            "enable_support",          // 0x0008 bool
            "printable_area",          // 0x4006 vec point
            "filament_z_hop_types",    // 0x4009 vec enum
            "extruder_printable_area", // 0x400a vec<vec<point>>
            "compatible_printers",     // 0x4003 vec string
        ];
        let types: [u16; 8] = [
            0x0001, 0x0005, 0x0002, 0x0008, 0x4006, 0x4009, 0x400a, 0x4003,
        ];
        p.extend_from_slice(&(keys.len() as u64).to_le_bytes());
        for k in keys {
            push_str(&mut p, k);
        }
        p.extend_from_slice(&(types.len() as u64).to_le_bytes());
        for t in types {
            p.extend_from_slice(&t.to_le_bytes());
        }
        // string pool
        p.extend_from_slice(&2u64.to_le_bytes());
        push_str(&mut p, "");
        push_str(&mut p, "Normal Lift");

        // 0 vendors
        p.extend_from_slice(&0u64.to_le_bytes());

        // sec 0: 1 process preset
        p.extend_from_slice(&1u32.to_le_bytes());
        push_str(&mut p, "0.20mm Standard @Test");
        push_str(&mut p, "process/0.20.json");
        p.extend_from_slice(&3u32.to_le_bytes()); // 3 opts
        p.extend_from_slice(&0u16.to_le_bytes());
        p.extend_from_slice(&0.20f64.to_le_bytes());
        p.extend_from_slice(&1u16.to_le_bytes());
        p.extend_from_slice(&15.0f64.to_le_bytes());
        p.push(1); // percent=true
        p.extend_from_slice(&2u16.to_le_bytes());
        p.extend_from_slice(&3i32.to_le_bytes());
        push_str(&mut p, ""); // inherits
        p.extend_from_slice(&0u64.to_le_bytes()); // include
        push_str(&mut p, "");
        push_str(&mut p, "true");
        push_str(&mut p, "GP01");
        push_str(&mut p, "");
        p.extend_from_slice(&0u64.to_le_bytes());

        // sec 1: 1 filament preset (with vec enum sidx=0 + sidx=1)
        p.extend_from_slice(&1u32.to_le_bytes());
        push_str(&mut p, "Test PLA");
        push_str(&mut p, "filament/pla.json");
        p.extend_from_slice(&2u32.to_le_bytes());
        p.extend_from_slice(&5u16.to_le_bytes());
        p.extend_from_slice(&2u32.to_le_bytes());
        p.extend_from_slice(&1u16.to_le_bytes()); // pool[1]
        p.extend_from_slice(&0u16.to_le_bytes()); // sidx=0 -> read i32
        p.extend_from_slice(&7i32.to_le_bytes());
        p.extend_from_slice(&7u16.to_le_bytes());
        p.extend_from_slice(&1u64.to_le_bytes());
        push_str(&mut p, "Test Printer 0.4");
        push_str(&mut p, "");
        p.extend_from_slice(&0u64.to_le_bytes());
        push_str(&mut p, "");
        push_str(&mut p, "true");
        push_str(&mut p, "GF01");
        push_str(&mut p, "");
        p.extend_from_slice(&0u64.to_le_bytes());

        // sec 2: 1 machine preset
        p.extend_from_slice(&1u32.to_le_bytes());
        push_str(&mut p, "Test Printer 0.4");
        push_str(&mut p, "machine/test.json");
        p.extend_from_slice(&3u32.to_le_bytes());
        p.extend_from_slice(&3u16.to_le_bytes());
        p.push(1);
        p.extend_from_slice(&4u16.to_le_bytes());
        p.extend_from_slice(&2u64.to_le_bytes());
        p.extend_from_slice(&0.0f64.to_le_bytes());
        p.extend_from_slice(&0.0f64.to_le_bytes());
        p.extend_from_slice(&180.0f64.to_le_bytes());
        p.extend_from_slice(&180.0f64.to_le_bytes());
        p.extend_from_slice(&6u16.to_le_bytes());
        p.extend_from_slice(&1u64.to_le_bytes());
        p.extend_from_slice(&1u64.to_le_bytes());
        p.extend_from_slice(&10.0f64.to_le_bytes());
        p.extend_from_slice(&20.0f64.to_le_bytes());
        push_str(&mut p, "");
        p.extend_from_slice(&0u64.to_le_bytes());
        push_str(&mut p, "");
        push_str(&mut p, "true");
        push_str(&mut p, "GM01");
        push_str(&mut p, "");
        p.extend_from_slice(&0u64.to_le_bytes());

        let mut full = Vec::new();
        full.extend_from_slice(b"ZCRO");
        full.extend_from_slice(&2u32.to_le_bytes());
        full.extend_from_slice(&(p.len() as u64).to_le_bytes());
        full.extend_from_slice(&0u32.to_le_bytes());
        full.extend_from_slice(&p);

        let presets = read_opc_bytes(&full).unwrap();
        assert_eq!(presets.len(), 3);
        assert_eq!(presets[0].kind, "process");
        assert_eq!(
            presets[0].obj.get("layer_height").and_then(|v| v.as_str()),
            Some("0.2")
        );
        assert_eq!(
            presets[0]
                .obj
                .get("sparse_infill_density")
                .and_then(|v| v.as_str()),
            Some("15%")
        );
        assert_eq!(presets[1].kind, "filament");
        assert_eq!(
            presets[1]
                .obj
                .get("filament_z_hop_types")
                .and_then(|v| v.as_array())
                .map(|a| a.len()),
            Some(2)
        );
        assert_eq!(presets[2].kind, "machine");
        assert_eq!(
            presets[2]
                .obj
                .get("printable_area")
                .and_then(|v| v.as_array())
                .and_then(|a| a.get(1))
                .and_then(|v| v.as_str()),
            Some("180x180")
        );
    }
}
