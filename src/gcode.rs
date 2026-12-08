use std::collections::HashSet;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum FeatureType {
    ExternalPerimeter = 0,
    Perimeter = 1,
    OverhangPerimeter = 2,
    BridgeInfill = 3,
    SolidInfill = 4,
    TopSolidInfill = 5,
    InternalInfill = 6,
    Support = 7,
    SupportInterface = 8,
    SkirtBrim = 9,
    Other = 10,
}

pub const NUM_FEATURES: usize = 11;

impl FeatureType {
    pub fn from_comment(raw: &str) -> Self {
        let s = raw.trim().to_lowercase();
        if s.contains("overhang") {
            Self::OverhangPerimeter
        } else if s.contains("external perimeter") || s.contains("outer wall") {
            Self::ExternalPerimeter
        } else if s.contains("perimeter") || s.contains("inner wall") {
            Self::Perimeter
        } else if s.contains("bridge") {
            Self::BridgeInfill
        } else if s.contains("top solid") || s.contains("top surface") {
            Self::TopSolidInfill
        } else if s.contains("solid infill") || s.contains("bottom surface") {
            Self::SolidInfill
        } else if s.contains("infill") {
            Self::InternalInfill
        } else if s.contains("support") && s.contains("interface") {
            Self::SupportInterface
        } else if s.contains("support") {
            Self::Support
        } else if s.contains("skirt") || s.contains("brim") {
            Self::SkirtBrim
        } else {
            Self::Other
        }
    }

    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            Self::ExternalPerimeter => "ext_perim",
            Self::Perimeter => "perim",
            Self::OverhangPerimeter => "overhang",
            Self::BridgeInfill => "bridge",
            Self::SolidInfill => "solid",
            Self::TopSolidInfill => "top",
            Self::InternalInfill => "infill",
            Self::Support => "support",
            Self::SupportInterface => "sup_iface",
            Self::SkirtBrim => "skirt_brim",
            Self::Other => "other",
        }
    }

    pub fn color_rgb(self) -> [u8; 3] {
        match self {
            Self::ExternalPerimeter => [255, 152, 34], // vivid orange
            Self::Perimeter => [242, 212, 62],         // warm yellow
            Self::OverhangPerimeter => [56, 152, 255], // bright blue
            Self::BridgeInfill => [52, 224, 245],      // cyan
            Self::SolidInfill => [226, 74, 74],        // red
            Self::TopSolidInfill => [196, 74, 204],    // purple
            Self::InternalInfill => [186, 102, 58],    // rust brown
            Self::Support => [68, 204, 88],            // green
            Self::SupportInterface => [32, 138, 56],   // dark green
            Self::SkirtBrim => [88, 174, 146],         // teal
            Self::Other => [150, 156, 168],            // muted gray
        }
    }

    pub fn is_part_geometry(self) -> bool {
        !matches!(self, Self::SkirtBrim | Self::Other)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Segment {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub width: f32,
    pub feature: FeatureType,
    pub floating: bool,
}

#[allow(dead_code)]
impl Segment {
    #[inline]
    pub fn len(self) -> f32 {
        let dx = self.x1 - self.x0;
        let dy = self.y1 - self.y0;
        (dx * dx + dy * dy).sqrt()
    }
}

#[derive(Debug, Clone)]
pub struct LayerData {
    pub index: usize, // 1-based
    pub z: f32,
    pub height: f32,
    pub extrusions: Vec<Segment>,
    pub travels: Vec<(f32, f32, f32, f32)>,
    pub seams: Vec<(f32, f32)>,
    pub feature_len_mm: [f64; NUM_FEATURES],
    pub total_extrude_len_mm: f64,
    pub total_travel_mm: f64,
    pub extruded_area_mm2: f64,
    pub max_bridge_seg_mm: f64,
    pub estimated_time_secs: f64,
    pub floating_mm: f64,
    pub min_x: f32,
    pub max_x: f32,
    pub min_y: f32,
    pub max_y: f32,
}

impl LayerData {
    fn new(index: usize, z: f32, height: f32) -> Self {
        Self {
            index,
            z,
            height,
            extrusions: Vec::new(),
            travels: Vec::new(),
            seams: Vec::new(),
            feature_len_mm: [0.0; NUM_FEATURES],
            total_extrude_len_mm: 0.0,
            total_travel_mm: 0.0,
            extruded_area_mm2: 0.0,
            max_bridge_seg_mm: 0.0,
            estimated_time_secs: 0.0,
            floating_mm: 0.0,
            min_x: f32::INFINITY,
            max_x: f32::NEG_INFINITY,
            min_y: f32::INFINITY,
            max_y: f32::NEG_INFINITY,
        }
    }

    pub fn overhang_mm(&self) -> f64 {
        self.feature_len_mm[FeatureType::OverhangPerimeter as usize]
    }

    pub fn bridge_mm(&self) -> f64 {
        self.feature_len_mm[FeatureType::BridgeInfill as usize]
    }

    pub fn support_mm(&self) -> f64 {
        self.feature_len_mm[FeatureType::Support as usize]
            + self.feature_len_mm[FeatureType::SupportInterface as usize]
    }

    pub fn has_bbox(&self) -> bool {
        self.min_x.is_finite() && self.max_x.is_finite()
    }
}

#[derive(Debug, Clone, Default)]
pub struct GcodeMetadata {
    pub estimated_time: Option<String>,
    pub estimated_time_secs: Option<u64>,
    pub first_layer_time: Option<String>,
    pub filament_mm: Option<f64>,
    pub filament_cm3: Option<f64>,
    pub filament_g: Option<f64>,
    pub filament_cost: Option<f64>,
    pub wipe_tower_g: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct ParsedGcode {
    pub layers: Vec<LayerData>,
    pub meta: GcodeMetadata,
    pub feature_len_mm: [f64; NUM_FEATURES],
    pub total_extrude_len_mm: f64,
    #[allow(dead_code)]
    pub total_travel_mm: f64,
    pub total_seams: usize,
    pub min_x: f32,
    pub max_x: f32,
    pub min_y: f32,
    pub max_y: f32,
    pub max_z: f32,
    pub worst_overhang_layer: Option<(usize, f32, f64)>, // (1-based idx, z, mm)
    pub worst_bridge_layer: Option<(usize, f32, f64, f64)>, // (idx, z, total_mm, max_seg_mm)
    pub worst_support_layer: Option<(usize, f32, f64)>,  // (idx, z, mm)
    pub worst_floating_layer: Option<(usize, f32, f64)>, // (idx, z, mm)
    pub min_layer_time: Option<(usize, f32, f64)>,       // (idx, z, secs)
    pub peak_flow_mm3_s: f64,
    pub p99_flow_mm3_s: f64,
}

impl ParsedGcode {
    pub fn parse_file(path: &Path) -> Result<Self, String> {
        let f = File::open(path)
            .map_err(|e| format!("Failed to open G-code {}: {e}", path.display()))?;
        let reader = BufReader::with_capacity(256 * 1024, f);
        Self::parse_reader(reader)
    }

    pub fn parse_reader<R: BufRead>(reader: R) -> Result<Self, String> {
        let mut layers: Vec<LayerData> = Vec::new();
        let mut meta = GcodeMetadata::default();

        let mut x: f32 = 0.0;
        let mut y: f32 = 0.0;
        let mut z: f32 = 0.0;
        let mut e_abs: f64 = 0.0;
        let mut rel_xyz = false;
        let mut rel_e = false; // G-code default is absolute until M83
        let mut current_feature = FeatureType::Other;
        let mut current_width: f32 = 0.45;
        let mut current_height: f32 = 0.20;
        let mut current_feed_mm_min: f64 = 1800.0;
        let mut pending_layer_change = false;
        let mut in_extrusion_run = false;
        let mut last_extrude_feature = FeatureType::Other;
        let mut flow_samples: Vec<f64> = Vec::new();
        let mut peak_flow_mm3_s: f64 = 0.0;

        for line_res in reader.lines() {
            let line = line_res.map_err(|e| format!("Error reading G-code: {e}"))?;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }

            if let Some(comment) = trimmed.strip_prefix(';') {
                parse_comment(
                    comment,
                    &mut meta,
                    &mut current_feature,
                    &mut current_width,
                    &mut current_height,
                    &mut z,
                    &mut pending_layer_change,
                    &mut layers,
                );
                continue;
            }

            // Strip inline comment
            let code_part = match trimmed.find(';') {
                Some(idx) => trimmed[..idx].trim(),
                None => trimmed,
            };
            if code_part.is_empty() {
                continue;
            }

            let mut tokens = code_part.split_ascii_whitespace();
            let Some(cmd) = tokens.next() else {
                continue;
            };

            match cmd {
                "G90" => rel_xyz = false,
                "G91" => rel_xyz = true,
                "M82" => rel_e = false,
                "M83" => rel_e = true,
                "G92" => {
                    for tok in tokens {
                        if let Some(val) = tok.strip_prefix('E') {
                            if let Ok(v) = val.parse::<f64>() {
                                e_abs = v;
                            }
                        } else if let Some(val) = tok.strip_prefix('X') {
                            if let Ok(v) = val.parse::<f32>() {
                                x = v;
                            }
                        } else if let Some(val) = tok.strip_prefix('Y') {
                            if let Ok(v) = val.parse::<f32>() {
                                y = v;
                            }
                        } else if let Some(val) = tok.strip_prefix('Z') {
                            if let Ok(v) = val.parse::<f32>() {
                                z = v;
                            }
                        }
                    }
                }
                "G0" | "G1" => {
                    let mut nx = x;
                    let mut ny = y;
                    let mut nz = z;
                    let mut has_xy = false;
                    let mut de: f64 = 0.0;
                    let mut has_e = false;

                    for tok in tokens {
                        let bytes = tok.as_bytes();
                        if bytes.len() < 2 {
                            continue;
                        }
                        match bytes[0] {
                            b'X' => {
                                if let Ok(v) = tok[1..].parse::<f32>() {
                                    nx = if rel_xyz { x + v } else { v };
                                    has_xy = true;
                                }
                            }
                            b'Y' => {
                                if let Ok(v) = tok[1..].parse::<f32>() {
                                    ny = if rel_xyz { y + v } else { v };
                                    has_xy = true;
                                }
                            }
                            b'Z' => {
                                if let Ok(v) = tok[1..].parse::<f32>() {
                                    nz = if rel_xyz { z + v } else { v };
                                }
                            }
                            b'E' => {
                                if let Ok(v) = tok[1..].parse::<f64>() {
                                    has_e = true;
                                    if rel_e {
                                        de = v;
                                        e_abs += v;
                                    } else {
                                        de = v - e_abs;
                                        e_abs = v;
                                    }
                                }
                            }
                            b'F' => {
                                if let Ok(v) = tok[1..].parse::<f64>() {
                                    if v > 0.0 {
                                        current_feed_mm_min = v;
                                    }
                                }
                            }
                            _ => {}
                        }
                    }

                    let is_extruding = has_e && de > 1e-6 && has_xy;
                    let dx = nx - x;
                    let dy = ny - y;
                    let dist = (dx * dx + dy * dy).sqrt();
                    let speed_mm_s = (current_feed_mm_min / 60.0).max(0.1);

                    // Only record moves once we are inside at least one layer (skip purge line before L1)
                    if let Some(layer) = layers.last_mut() {
                        if dist > 1e-4 {
                            layer.estimated_time_secs += (dist as f64) / speed_mm_s;
                        }
                        if is_extruding && dist > 1e-4 {
                            // Detect external perimeter seam start
                            if matches!(
                                current_feature,
                                FeatureType::ExternalPerimeter | FeatureType::OverhangPerimeter
                            ) && (!in_extrusion_run
                                || !matches!(
                                    last_extrude_feature,
                                    FeatureType::ExternalPerimeter | FeatureType::OverhangPerimeter
                                ))
                            {
                                layer.seams.push((x, y));
                            }

                            let seg = Segment {
                                x0: x,
                                y0: y,
                                x1: nx,
                                y1: ny,
                                width: current_width,
                                feature: current_feature,
                                floating: false,
                            };
                            let d64 = dist as f64;
                            layer.feature_len_mm[current_feature as usize] += d64;
                            layer.total_extrude_len_mm += d64;
                            layer.extruded_area_mm2 += d64 * (current_width as f64);
                            if current_feature == FeatureType::BridgeInfill
                                && d64 > layer.max_bridge_seg_mm
                            {
                                layer.max_bridge_seg_mm = d64;
                            }

                            let flow =
                                (current_width as f64) * (current_height as f64) * speed_mm_s;
                            if flow > 0.0 {
                                flow_samples.push(flow);
                                if flow > peak_flow_mm3_s {
                                    peak_flow_mm3_s = flow;
                                }
                            }

                            if current_feature.is_part_geometry() {
                                layer.min_x = layer.min_x.min(x).min(nx);
                                layer.max_x = layer.max_x.max(x).max(nx);
                                layer.min_y = layer.min_y.min(y).min(ny);
                                layer.max_y = layer.max_y.max(y).max(ny);
                            }

                            layer.extrusions.push(seg);
                            in_extrusion_run = true;
                            last_extrude_feature = current_feature;
                        } else if has_xy && dist > 1e-4 {
                            layer.travels.push((x, y, nx, ny));
                            layer.total_travel_mm += dist as f64;
                            in_extrusion_run = false;
                        } else if has_e && de < -1e-5 {
                            in_extrusion_run = false;
                        }
                    }

                    x = nx;
                    y = ny;
                    z = nz;
                }
                _ => {}
            }
        }

        // Drop trailing empty layers (e.g. end-gcode artifact)
        layers.retain(|l| !l.extrusions.is_empty());
        for (i, l) in layers.iter_mut().enumerate() {
            l.index = i + 1;
        }

        // Floating/unanchored perimeter check: rasterize layer i-1 onto a 0.5mm grid
        let mut worst_floating_layer: Option<(usize, f32, f64)> = None;
        for i in 1..layers.len() {
            let mut occ: HashSet<(i32, i32)> = HashSet::new();
            for seg in &layers[i - 1].extrusions {
                let len = seg.len();
                let steps = (len / 0.25).ceil().max(1.0) as usize;
                for s in 0..=steps {
                    let t = s as f32 / steps as f32;
                    let px = seg.x0 + (seg.x1 - seg.x0) * t;
                    let py = seg.y0 + (seg.y1 - seg.y0) * t;
                    let gx = (px / 0.5).round() as i32;
                    let gy = (py / 0.5).round() as i32;
                    for dx in -1..=1 {
                        for dy in -1..=1 {
                            occ.insert((gx + dx, gy + dy));
                        }
                    }
                }
            }

            let mut floating_mm = 0.0f64;
            for seg in &mut layers[i].extrusions {
                if !matches!(
                    seg.feature,
                    FeatureType::ExternalPerimeter | FeatureType::Perimeter
                ) {
                    continue;
                }
                let len = seg.len();
                if len <= 1e-4 {
                    continue;
                }
                let steps = (len / 0.5).ceil().max(2.0) as usize;
                let mut hits = 0usize;
                for s in 0..=steps {
                    let t = s as f32 / steps as f32;
                    let px = seg.x0 + (seg.x1 - seg.x0) * t;
                    let py = seg.y0 + (seg.y1 - seg.y0) * t;
                    let gx = (px / 0.5).round() as i32;
                    let gy = (py / 0.5).round() as i32;
                    if occ.contains(&(gx, gy)) {
                        hits += 1;
                    }
                }
                if (hits as f64) / ((steps + 1) as f64) < 0.20 {
                    seg.floating = true;
                    floating_mm += len as f64;
                }
            }

            layers[i].floating_mm = floating_mm;
            if floating_mm > 0.5 && worst_floating_layer.is_none_or(|w| floating_mm > w.2) {
                worst_floating_layer = Some((layers[i].index, layers[i].z, floating_mm));
            }
        }

        let mut feature_len_mm = [0.0; NUM_FEATURES];
        let mut total_extrude_len_mm = 0.0;
        let mut total_travel_mm = 0.0;
        let mut total_seams = 0usize;
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        let mut max_z = 0.0f32;

        let mut worst_overhang: Option<(usize, f32, f64)> = None;
        let mut worst_bridge: Option<(usize, f32, f64, f64)> = None;
        let mut worst_support: Option<(usize, f32, f64)> = None;
        let mut min_layer_time: Option<(usize, f32, f64)> = None;
        let multi_layer = layers.len() > 1;

        for l in &layers {
            for f in 0..NUM_FEATURES {
                feature_len_mm[f] += l.feature_len_mm[f];
            }
            total_extrude_len_mm += l.total_extrude_len_mm;
            total_travel_mm += l.total_travel_mm;
            total_seams += l.seams.len();
            if l.has_bbox() {
                min_x = min_x.min(l.min_x);
                max_x = max_x.max(l.max_x);
                min_y = min_y.min(l.min_y);
                max_y = max_y.max(l.max_y);
            }
            if l.z > max_z {
                max_z = l.z;
            }

            let ov = l.overhang_mm();
            if ov > 0.1 && worst_overhang.is_none_or(|w| ov > w.2) {
                worst_overhang = Some((l.index, l.z, ov));
            }
            let br = l.bridge_mm();
            if br > 0.1 && worst_bridge.is_none_or(|w| br > w.2) {
                worst_bridge = Some((l.index, l.z, br, l.max_bridge_seg_mm));
            }
            let su = l.support_mm();
            if su > 0.1 && worst_support.is_none_or(|w| su > w.2) {
                worst_support = Some((l.index, l.z, su));
            }

            if l.total_extrude_len_mm > 1.0 && (!multi_layer || l.index > 1) {
                let lt = l.estimated_time_secs;
                if lt > 0.0 && min_layer_time.is_none_or(|m| lt < m.2) {
                    min_layer_time = Some((l.index, l.z, lt));
                }
            }
        }

        let p99_flow_mm3_s = if flow_samples.is_empty() {
            0.0
        } else {
            flow_samples.sort_by(|a, b| a.total_cmp(b));
            let idx = ((flow_samples.len() - 1) * 99) / 100;
            flow_samples[idx]
        };

        Ok(Self {
            layers,
            meta,
            feature_len_mm,
            total_extrude_len_mm,
            total_travel_mm,
            total_seams,
            min_x,
            max_x,
            min_y,
            max_y,
            max_z,
            worst_overhang_layer: worst_overhang,
            worst_bridge_layer: worst_bridge,
            worst_support_layer: worst_support,
            worst_floating_layer,
            min_layer_time,
            peak_flow_mm3_s,
            p99_flow_mm3_s,
        })
    }

    pub fn feature_pct(&self, ft: FeatureType) -> f64 {
        if self.total_extrude_len_mm <= 1e-6 {
            return 0.0;
        }
        100.0 * self.feature_len_mm[ft as usize] / self.total_extrude_len_mm
    }

    pub fn support_pct(&self) -> f64 {
        self.feature_pct(FeatureType::Support) + self.feature_pct(FeatureType::SupportInterface)
    }

    pub fn footprint_dims(&self) -> (f32, f32, f32) {
        if !self.min_x.is_finite() {
            return (0.0, 0.0, self.max_z);
        }
        (self.max_x - self.min_x, self.max_y - self.min_y, self.max_z)
    }

    pub fn layer_by_index(&self, idx_1based: usize) -> Option<&LayerData> {
        if idx_1based == 0 || idx_1based > self.layers.len() {
            None
        } else {
            Some(&self.layers[idx_1based - 1])
        }
    }

    pub fn layer_closest_z(&self, target_z: f32) -> Option<&LayerData> {
        self.layers.iter().min_by(|a, b| {
            (a.z - target_z)
                .abs()
                .partial_cmp(&(b.z - target_z).abs())
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    }

    pub fn format_summary(
        &self,
        gcode_path: &Path,
        bed: Option<(f64, f64, f64)>,
        elapsed_ms: Option<u128>,
        warnings: &[String],
    ) -> String {
        let mut out = String::new();
        let time_str = self.meta.estimated_time.as_deref().unwrap_or("n/a");
        let l1_time = self
            .meta
            .first_layer_time
            .as_deref()
            .map(|t| format!(" (L1={t})"))
            .unwrap_or_default();
        let fil_g = self
            .meta
            .filament_g
            .map(|g| format!("{g:.2}g"))
            .unwrap_or_else(|| "n/a".to_string());
        let fil_m = self
            .meta
            .filament_mm
            .map(|m| format!("{:.2}m", m / 1000.0))
            .unwrap_or_else(|| "n/a".to_string());
        let cost = self
            .meta
            .filament_cost
            .map(|c| format!(", ${c:.2}"))
            .unwrap_or_default();
        let ms_str = elapsed_ms
            .map(|ms| format!(" | {ms}ms"))
            .unwrap_or_default();

        out.push_str(&format!(
            "STATUS: OK | layers={} | time={}{} | filament={} ({}{}){}\n",
            self.layers.len(),
            time_str,
            l1_time,
            fil_g,
            fil_m,
            cost,
            ms_str
        ));

        let (fw, fd, fh) = self.footprint_dims();
        let l1_area = self
            .layers
            .first()
            .map(|l| l.extruded_area_mm2)
            .unwrap_or(0.0);
        if let Some((bw, bh, bz)) = bed {
            out.push_str(&format!(
                "BED:    {:.0}x{:.0}x{:.0} mm | footprint={:.1} x {:.1} x {:.1} mm | L1_area={:.1} mm²\n",
                bw, bh, bz, fw, fd, fh, l1_area
            ));
        } else {
            out.push_str(&format!(
                "BOUNDS: footprint={:.1} x {:.1} x {:.1} mm | L1_area={:.1} mm²\n",
                fw, fd, fh, l1_area
            ));
        }

        let ext_p = self.feature_pct(FeatureType::ExternalPerimeter);
        let perim_p = self.feature_pct(FeatureType::Perimeter);
        let infill_p = self.feature_pct(FeatureType::InternalInfill)
            + self.feature_pct(FeatureType::SolidInfill)
            + self.feature_pct(FeatureType::TopSolidInfill);
        let ov_p = self.feature_pct(FeatureType::OverhangPerimeter);
        let br_p = self.feature_pct(FeatureType::BridgeInfill);
        let sup_p = self.support_pct();
        out.push_str(&format!(
            "PATHS:  ext_perim={:.1}% | perim={:.1}% | infill={:.1}% | overhang={:.1}% | bridge={:.1}% | support={:.1}%\n",
            ext_p, perim_p, infill_p, ov_p, br_p, sup_p
        ));

        let mut alerts = Vec::new();
        if let Some((idx, z, mm)) = self.worst_floating_layer {
            alerts.push(format!("FLOATING_EXTRUSION=L{idx} (Z={z:.2}mm, {mm:.1}mm)"));
        }
        if let Some((idx, z, mm)) = self.worst_overhang_layer {
            alerts.push(format!("worst_overhang=L{idx} (Z={z:.2}mm, {mm:.1}mm)"));
        }
        if let Some((idx, z, mm, max_seg)) = self.worst_bridge_layer {
            alerts.push(format!(
                "worst_bridge=L{idx} (Z={z:.2}mm, {mm:.1}mm, max_span={max_seg:.1}mm)"
            ));
        }
        if let Some((idx, z, mm)) = self.worst_support_layer {
            alerts.push(format!("worst_support=L{idx} (Z={z:.2}mm, {mm:.1}mm)"));
        }
        alerts.push(format!("seams={}", self.total_seams));
        if let Some((idx, _z, lt)) = self.min_layer_time {
            if lt < 5.0 {
                alerts.push(format!("min_layer_t={lt:.1}s (L{idx})"));
            }
        }
        if self.peak_flow_mm3_s > 0.1 {
            alerts.push(format!(
                "flow_p99={:.1}mm³/s (peak={:.1})",
                self.p99_flow_mm3_s, self.peak_flow_mm3_s
            ));
        }
        if fh > 20.0 && l1_area > 0.0 && l1_area < 150.0 {
            alerts.push("LOW_BED_ADHESION (consider brim)".to_string());
        }
        out.push_str(&format!("ALERTS: {}\n", alerts.join(" | ")));

        for w in warnings.iter().take(4) {
            out.push_str(&format!("WARN:   {w}\n"));
        }

        out.push_str(&format!("GCODE:  {}", gcode_path.display()));
        out
    }
}

#[allow(clippy::too_many_arguments)]
fn parse_comment(
    comment: &str,
    meta: &mut GcodeMetadata,
    current_feature: &mut FeatureType,
    current_width: &mut f32,
    current_height: &mut f32,
    z: &mut f32,
    pending_layer_change: &mut bool,
    layers: &mut Vec<LayerData>,
) {
    let c = comment.trim();
    if c == "LAYER_CHANGE" || c == "CHANGE_LAYER" {
        *pending_layer_change = true;
        return;
    }
    if let Some(rest) = c.strip_prefix("Z:").or_else(|| c.strip_prefix("Z_HEIGHT:")) {
        if let Ok(vz) = rest.trim().parse::<f32>() {
            *z = vz;
            if *pending_layer_change {
                let next_idx = layers.len() + 1;
                layers.push(LayerData::new(next_idx, vz, *current_height));
                *pending_layer_change = false;
            }
        }
        return;
    }
    if let Some(rest) = c
        .strip_prefix("HEIGHT:")
        .or_else(|| c.strip_prefix("LAYER_HEIGHT:"))
    {
        if let Ok(vh) = rest.trim().parse::<f32>() {
            *current_height = vh;
            if let Some(last) = layers.last_mut() {
                last.height = vh;
            }
        }
        return;
    }
    if let Some(rest) = c
        .strip_prefix("WIDTH:")
        .or_else(|| c.strip_prefix("LINE_WIDTH:"))
    {
        if let Ok(vw) = rest.trim().parse::<f32>() {
            if vw > 0.05 && vw < 5.0 {
                *current_width = vw;
            }
        }
        return;
    }
    if let Some(rest) = c
        .strip_prefix("TYPE:")
        .or_else(|| c.strip_prefix("FEATURE:"))
    {
        *current_feature = FeatureType::from_comment(rest);
        return;
    }

    // Metadata key = value or key : value lines (PrusaSlicer / OrcaSlicer / Bambu Studio)
    for part in c.split(';') {
        let item = part.trim();
        let Some((k, v)) = item.split_once('=').or_else(|| item.split_once(':')) else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        match key {
            "estimated printing time (normal mode)"
            | "estimated printing time"
            | "total estimated time" => {
                meta.estimated_time = Some(val.to_string());
                meta.estimated_time_secs = parse_duration_secs(val);
            }
            "model printing time" if meta.estimated_time.is_none() => {
                meta.estimated_time = Some(val.to_string());
                meta.estimated_time_secs = parse_duration_secs(val);
            }
            "estimated first layer printing time (normal mode)" => {
                meta.first_layer_time = Some(val.to_string());
            }
            "filament used [mm]" | "total filament length [mm]" => {
                meta.filament_mm = parse_first_f64(val);
            }
            "filament used [cm3]" | "total filament volume [cm^3]" => {
                meta.filament_cm3 = parse_first_f64(val);
            }
            "filament used [g]" | "total filament used [g]" | "total filament weight [g]" => {
                if let Some(g) = parse_first_f64(val) {
                    meta.filament_g = Some(g);
                }
            }
            "total filament cost" | "filament cost" => {
                meta.filament_cost = parse_first_f64(val);
            }
            "total filament used for wipe tower [g]" => {
                meta.wipe_tower_g = parse_first_f64(val);
            }
            _ => {}
        }
    }
}

fn parse_first_f64(s: &str) -> Option<f64> {
    // Handles multi-extruder comma-separated lists by summing them
    let mut sum = 0.0;
    let mut any = false;
    for part in s.split(',') {
        if let Ok(v) = part.trim().parse::<f64>() {
            sum += v;
            any = true;
        }
    }
    if any {
        Some(sum)
    } else {
        None
    }
}

pub fn parse_duration_secs(s: &str) -> Option<u64> {
    let mut total = 0u64;
    let mut any = false;
    for tok in s.split_ascii_whitespace() {
        if let Some(n) = tok.strip_suffix('d').and_then(|x| x.parse::<u64>().ok()) {
            total += n * 86400;
            any = true;
        } else if let Some(n) = tok.strip_suffix('h').and_then(|x| x.parse::<u64>().ok()) {
            total += n * 3600;
            any = true;
        } else if let Some(n) = tok.strip_suffix('m').and_then(|x| x.parse::<u64>().ok()) {
            total += n * 60;
            any = true;
        } else if let Some(n) = tok.strip_suffix('s').and_then(|x| x.parse::<u64>().ok()) {
            total += n;
            any = true;
        }
    }
    if any {
        Some(total)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    const SAMPLE_GCODE: &str = "\
M83
G90
; purge line before first layer
G1 X10 Y10 Z0.2 E1.0
;LAYER_CHANGE
;Z:0.2
;HEIGHT:0.2
;TYPE:Skirt/Brim
;WIDTH:0.45
G0 X0 Y0
G1 X20 Y0 E0.8
;TYPE:External perimeter
G0 X5 Y5
G1 X15 Y5 E0.4
G1 X15 Y15 E0.4
G1 X5 Y15 E0.4
G1 X5 Y5 E0.4
;LAYER_CHANGE
;Z:0.4
;HEIGHT:0.2
;TYPE:Overhang perimeter
;WIDTH:0.42
G0 X5 Y5
G1 X15 Y5 E0.4
;TYPE:Bridge infill
G0 X5 Y10
G1 X15 Y10 E0.5
;TYPE:Support material
G0 X2 Y2
G1 X4 Y2 E0.1
; filament used [mm] = 1234.5
; filament used [cm3] = 2.97
; filament used [g] = 3.68
; total filament cost = 0.09
; estimated printing time (normal mode) = 1h 5m 12s
; estimated first layer printing time (normal mode) = 18s
";

    #[test]
    fn parses_layers_features_seams_and_metadata() {
        let parsed = ParsedGcode::parse_reader(Cursor::new(SAMPLE_GCODE)).unwrap();
        assert_eq!(parsed.layers.len(), 2);
        assert_eq!(parsed.layers[0].index, 1);
        assert!((parsed.layers[0].z - 0.2).abs() < 1e-4);
        assert_eq!(parsed.layers[0].seams.len(), 1);
        assert!(
            (parsed.layers[0].feature_len_mm[FeatureType::ExternalPerimeter as usize] - 40.0).abs()
                < 1e-3
        );
        assert!(
            (parsed.layers[0].feature_len_mm[FeatureType::SkirtBrim as usize] - 20.0).abs() < 1e-3
        );

        assert_eq!(parsed.layers[1].index, 2);
        assert!((parsed.layers[1].overhang_mm() - 10.0).abs() < 1e-3);
        assert!((parsed.layers[1].bridge_mm() - 10.0).abs() < 1e-3);
        assert!((parsed.layers[1].max_bridge_seg_mm - 10.0).abs() < 1e-3);
        assert!((parsed.layers[1].support_mm() - 2.0).abs() < 1e-3);

        assert_eq!(parsed.worst_overhang_layer.map(|w| w.0), Some(2));
        assert_eq!(parsed.worst_bridge_layer.map(|w| w.0), Some(2));
        assert_eq!(parsed.worst_support_layer.map(|w| w.0), Some(2));

        assert_eq!(parsed.meta.estimated_time.as_deref(), Some("1h 5m 12s"));
        assert_eq!(parsed.meta.estimated_time_secs, Some(3912));
        assert_eq!(parsed.meta.first_layer_time.as_deref(), Some("18s"));
        assert!((parsed.meta.filament_g.unwrap() - 3.68).abs() < 1e-6);
        assert!((parsed.meta.filament_cost.unwrap() - 0.09).abs() < 1e-6);
    }

    #[test]
    fn parses_absolute_extrusion_m82_and_g92_reset() {
        let gcode = "\
M82
;LAYER_CHANGE
;Z:0.2
;HEIGHT:0.2
;TYPE:External perimeter
G92 E0
G0 X0 Y0
G1 X10 Y0 E0.5
G1 X10 Y10 E1.0
G1 X0 Y10 E0.5
";
        let parsed = ParsedGcode::parse_reader(Cursor::new(gcode)).unwrap();
        assert_eq!(parsed.layers.len(), 1);
        // First two moves extrude (+0.5 each = 20mm); third retracts (E goes 1.0 -> 0.5)
        assert!((parsed.layers[0].total_extrude_len_mm - 20.0).abs() < 1e-3);
        assert!((parsed.layers[0].total_travel_mm - 10.0).abs() < 1e-3);
    }

    #[test]
    fn classifies_orca_and_prusa_feature_comments() {
        assert_eq!(
            FeatureType::from_comment("Outer wall"),
            FeatureType::ExternalPerimeter
        );
        assert_eq!(
            FeatureType::from_comment("Inner wall"),
            FeatureType::Perimeter
        );
        assert_eq!(
            FeatureType::from_comment("Overhang wall"),
            FeatureType::OverhangPerimeter
        );
        assert_eq!(
            FeatureType::from_comment("Bridge"),
            FeatureType::BridgeInfill
        );
        assert_eq!(
            FeatureType::from_comment("Top surface"),
            FeatureType::TopSolidInfill
        );
        assert_eq!(
            FeatureType::from_comment("Sparse infill"),
            FeatureType::InternalInfill
        );
        assert_eq!(
            FeatureType::from_comment("Support interface"),
            FeatureType::SupportInterface
        );
    }

    #[test]
    fn parses_duration_strings() {
        assert_eq!(parse_duration_secs("25m 12s"), Some(1512));
        assert_eq!(parse_duration_secs("1d 2h 3m 4s"), Some(93784));
        assert_eq!(parse_duration_secs("invalid"), None);
    }

    #[test]
    fn detects_floating_perimeter_cooling_hotspot_and_volumetric_flow() {
        // Layer 1: square at (0..20, 0..20), slow (F600 = 10mm/s -> 8s)
        // Layer 2: supported square at (0..20, 0..20) + floating island loop at (50..60, 50..60) + bridge at (70..80)
        // Layer 3: tiny spire 2mm perimeter at F6000 (100mm/s -> < 0.1s)
        let gcode = "\
M83
;LAYER_CHANGE
;Z:0.2
;HEIGHT:0.2
;WIDTH:0.45
;TYPE:External perimeter
G0 X0 Y0 F600
G1 X20 Y0 E0.8
G1 X20 Y20 E0.8
G1 X0 Y20 E0.8
G1 X0 Y0 E0.8
;LAYER_CHANGE
;Z:10.0
;HEIGHT:0.2
;WIDTH:0.45
;TYPE:External perimeter
G0 X0 Y0 F1800
G1 X20 Y0 E0.8
G1 X20 Y20 E0.8
G1 X0 Y20 E0.8
G1 X0 Y0 E0.8
; floating island far away from layer 1
G0 X50 Y50
G1 X60 Y50 E0.4
G1 X60 Y60 E0.4
G1 X50 Y60 E0.4
G1 X50 Y50 E0.4
; bridge is allowed without underlying support
;TYPE:Bridge infill
G0 X70 Y70
G1 X80 Y70 E0.4
;LAYER_CHANGE
;Z:10.2
;HEIGHT:0.2
;WIDTH:0.45
;TYPE:External perimeter
G0 X5 Y5 F6000
G1 X6.5 Y5 E0.05
";
        let parsed = ParsedGcode::parse_reader(Cursor::new(gcode)).unwrap();
        assert_eq!(parsed.layers.len(), 3);

        // Floating extrusion detected on layer 2 (~40mm island, NOT the 80mm supported base or 10mm bridge)
        let (fl_idx, fl_z, fl_mm) = parsed.worst_floating_layer.expect("floating layer");
        assert_eq!(fl_idx, 2);
        assert!((fl_z - 10.0).abs() < 1e-4);
        assert!((fl_mm - 40.0).abs() < 0.5, "got floating_mm={fl_mm}");

        // Tiny spire on layer 3 (< 5s)
        let (min_idx, _mz, min_t) = parsed.min_layer_time.expect("min layer time");
        assert_eq!(min_idx, 3);
        assert!(min_t < 5.0);

        // Peak flow at F6000 (100mm/s) * 0.45mm * 0.2mm = 9.0 mm^3/s
        assert!((parsed.peak_flow_mm3_s - 9.0).abs() < 0.05);

        let summary = parsed.format_summary(Path::new("test.gcode"), None, None, &[]);
        assert!(summary.contains("FLOATING_EXTRUSION=L2"));
        assert!(summary.contains("min_layer_t="));
        assert!(summary.contains("flow_p99="));
    }

    #[test]
    fn parses_bambu_and_orca_dialect_comments() {
        let gcode = "\
; model printing time: 1m 10s; total estimated time: 2m 30s
; total filament length [mm] : 500.0
; total filament weight [g] : 1.50
M83
; CHANGE_LAYER
; Z_HEIGHT: 0.2
; LAYER_HEIGHT: 0.2
; FEATURE: Outer wall
; LINE_WIDTH: 0.42
G0 X0 Y0 F3000
G1 X10 Y0 E0.4
; FEATURE: Inner wall
G1 X10 Y10 E0.4
";
        let parsed = ParsedGcode::parse_reader(Cursor::new(gcode)).unwrap();
        assert_eq!(parsed.layers.len(), 1);
        assert!((parsed.layers[0].z - 0.2).abs() < 1e-4);
        assert!(
            (parsed.layers[0].feature_len_mm[FeatureType::ExternalPerimeter as usize] - 10.0).abs()
                < 1e-3
        );
        assert!(
            (parsed.layers[0].feature_len_mm[FeatureType::Perimeter as usize] - 10.0).abs() < 1e-3
        );
        assert_eq!(parsed.meta.estimated_time.as_deref(), Some("2m 30s"));
        assert_eq!(parsed.meta.estimated_time_secs, Some(150));
        assert!((parsed.meta.filament_mm.unwrap() - 500.0).abs() < 1e-6);
        assert!((parsed.meta.filament_g.unwrap() - 1.50).abs() < 1e-6);
    }
}
