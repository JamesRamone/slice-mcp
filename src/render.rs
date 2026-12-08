use crate::gcode::{FeatureType, LayerData, ParsedGcode};
use std::io::Cursor;

const BG_COLOR: [u8; 3] = [20, 23, 28];
const PANEL_BG: [u8; 3] = [26, 30, 37];
const BORDER_COLOR: [u8; 3] = [56, 63, 74];
const GRID_COLOR: [u8; 3] = [36, 42, 52];
const TEXT_COLOR: [u8; 3] = [228, 232, 240];
const MUTED_TEXT: [u8; 3] = [148, 158, 174];
const TRAVEL_COLOR: [u8; 3] = [88, 98, 114];
const SEAM_COLOR: [u8; 3] = [255, 255, 255];
const FLOATING_COLOR: [u8; 3] = [255, 48, 200];

pub struct Canvas {
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<u8>,
}

impl Canvas {
    pub fn new(width: usize, height: usize, bg: [u8; 3]) -> Self {
        let mut rgb = vec![0u8; width * height * 3];
        for px in rgb.as_chunks_mut::<3>().0 {
            *px = bg;
        }
        Self { width, height, rgb }
    }

    #[inline]
    pub fn set_px(&mut self, x: i32, y: i32, c: [u8; 3]) {
        if x >= 0 && y >= 0 && (x as usize) < self.width && (y as usize) < self.height {
            let i = ((y as usize) * self.width + (x as usize)) * 3;
            self.rgb[i] = c[0];
            self.rgb[i + 1] = c[1];
            self.rgb[i + 2] = c[2];
        }
    }

    #[inline]
    pub fn blend_px(&mut self, x: i32, y: i32, c: [u8; 3], alpha: f32) {
        if x >= 0 && y >= 0 && (x as usize) < self.width && (y as usize) < self.height {
            let a = alpha.clamp(0.0, 1.0);
            let inv = 1.0 - a;
            let i = ((y as usize) * self.width + (x as usize)) * 3;
            self.rgb[i] = (self.rgb[i] as f32 * inv + c[0] as f32 * a) as u8;
            self.rgb[i + 1] = (self.rgb[i + 1] as f32 * inv + c[1] as f32 * a) as u8;
            self.rgb[i + 2] = (self.rgb[i + 2] as f32 * inv + c[2] as f32 * a) as u8;
        }
    }

    pub fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: [u8; 3]) {
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(self.width as i32);
        let y1 = (y + h).min(self.height as i32);
        for py in y0..y1 {
            for px in x0..x1 {
                self.set_px(px, py, c);
            }
        }
    }

    pub fn stroke_rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: [u8; 3]) {
        for px in x..(x + w) {
            self.set_px(px, y, c);
            self.set_px(px, y + h - 1, c);
        }
        for py in y..(y + h) {
            self.set_px(x, py, c);
            self.set_px(x + w - 1, py, c);
        }
    }

    pub fn draw_circle(&mut self, cx: f32, cy: f32, r: f32, c: [u8; 3]) {
        let r_ceil = r.ceil() as i32;
        let x0 = (cx.floor() as i32 - r_ceil).max(0);
        let x1 = (cx.ceil() as i32 + r_ceil).min(self.width as i32 - 1);
        let y0 = (cy.floor() as i32 - r_ceil).max(0);
        let y1 = (cy.ceil() as i32 + r_ceil).min(self.height as i32 - 1);
        let r2 = r * r;
        for py in y0..=y1 {
            for px in x0..=x1 {
                let dx = px as f32 - cx;
                let dy = py as f32 - cy;
                if dx * dx + dy * dy <= r2 {
                    self.set_px(px, py, c);
                }
            }
        }
    }

    /// Draw a thick capsule segment clipped to `[clip_x0..clip_x1, clip_y0..clip_y1]`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_capsule(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        radius: f32,
        color: [u8; 3],
        alpha: f32,
        clip: (i32, i32, i32, i32),
    ) {
        let r = radius.max(0.6);
        let min_x = (x0.min(x1) - r - 1.0).floor() as i32;
        let max_x = (x0.max(x1) + r + 1.0).ceil() as i32;
        let min_y = (y0.min(y1) - r - 1.0).floor() as i32;
        let max_y = (y0.max(y1) + r + 1.0).ceil() as i32;

        let cx0 = min_x.max(clip.0).max(0);
        let cx1 = max_x.min(clip.2 - 1).min(self.width as i32 - 1);
        let cy0 = min_y.max(clip.1).max(0);
        let cy1 = max_y.min(clip.3 - 1).min(self.height as i32 - 1);
        if cx0 > cx1 || cy0 > cy1 {
            return;
        }

        let vx = x1 - x0;
        let vy = y1 - y0;
        let len2 = vx * vx + vy * vy;

        for py in cy0..=cy1 {
            let fy = py as f32;
            for px in cx0..=cx1 {
                let fx = px as f32;
                let t = if len2 > 1e-6 {
                    (((fx - x0) * vx + (fy - y0) * vy) / len2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let proj_x = x0 + t * vx;
                let proj_y = y0 + t * vy;
                let dist = ((fx - proj_x).powi(2) + (fy - proj_y).powi(2)).sqrt();
                if dist <= r + 0.5 {
                    let cov = (r + 0.5 - dist).clamp(0.0, 1.0) * alpha;
                    if cov >= 0.99 {
                        self.set_px(px, py, color);
                    } else if cov > 0.02 {
                        self.blend_px(px, py, color, cov);
                    }
                }
            }
        }
    }

    pub fn draw_text(&mut self, x: i32, y: i32, text: &str, scale: i32, color: [u8; 3]) {
        let mut cursor_x = x;
        for ch in text.chars() {
            let glyph = glyph_5x7(ch.to_ascii_uppercase());
            for (row_idx, &bits) in glyph.iter().enumerate() {
                for col_idx in 0..5 {
                    if (bits >> (4 - col_idx)) & 1 != 0 {
                        for sy in 0..scale {
                            for sx in 0..scale {
                                self.set_px(
                                    cursor_x + col_idx * scale + sx,
                                    y + (row_idx as i32) * scale + sy,
                                    color,
                                );
                            }
                        }
                    }
                }
            }
            cursor_x += 6 * scale;
        }
    }

    pub fn encode_png(&self) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        {
            let mut encoder =
                png::Encoder::new(Cursor::new(&mut out), self.width as u32, self.height as u32);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder
                .write_header()
                .map_err(|e| format!("PNG header error: {e}"))?;
            writer
                .write_image_data(&self.rgb)
                .map_err(|e| format!("PNG write error: {e}"))?;
        }
        Ok(out)
    }
}

/// Render a 1024x768 2x2 diagnostic quad:
/// TL: Layer 1 (bed adhesion)
/// TR: Worst overhang/support layer (or mid-height)
/// BL: Worst bridge layer (or 75% height)
/// BR: X-Z Side Profile overview of the full print
pub fn render_diagnostic_quad(gcode: &ParsedGcode) -> Result<Vec<u8>, String> {
    let w = 1024usize;
    let h = 768usize;
    let legend_h = 34i32;
    let pad = 8i32;
    let pw = (w as i32 - pad * 3) / 2;
    let ph = (h as i32 - legend_h - pad * 3) / 2;

    let mut canvas = Canvas::new(w, h, BG_COLOR);
    let n = gcode.layers.len();
    if n == 0 {
        canvas.draw_text(40, 40, "EMPTY GCODE - NO LAYERS", 2, TEXT_COLOR);
        return canvas.encode_png();
    }

    let l1 = &gcode.layers[0];

    let (tr_layer, tr_title) = if let Some((idx, z, mm)) = gcode.worst_overhang_layer {
        (
            &gcode.layers[idx - 1],
            format!("WORST OVERHANG L{} Z={:.2}MM ({:.0}MM)", idx, z, mm),
        )
    } else if let Some((idx, z, mm)) = gcode.worst_support_layer {
        (
            &gcode.layers[idx - 1],
            format!("WORST SUPPORT L{} Z={:.2}MM ({:.0}MM)", idx, z, mm),
        )
    } else {
        let mid = n / 2;
        let l = &gcode.layers[mid];
        (l, format!("MID LAYER L{} Z={:.2}MM", l.index, l.z))
    };

    let (bl_layer, bl_title) = if let Some((idx, z, mm, _)) = gcode.worst_bridge_layer {
        (
            &gcode.layers[idx - 1],
            format!("WORST BRIDGE L{} Z={:.2}MM ({:.0}MM)", idx, z, mm),
        )
    } else {
        let hi = (n * 3 / 4).min(n - 1);
        let l = &gcode.layers[hi];
        (l, format!("UPPER LAYER L{} Z={:.2}MM", l.index, l.z))
    };

    let global_xy = compute_global_xy_bounds(gcode);

    let l1_title = format!(
        "LAYER 1 Z={:.2}MM AREA={:.0}MM2",
        l1.z, l1.extruded_area_mm2
    );
    draw_layer_panel(
        &mut canvas,
        pad,
        pad,
        pw,
        ph,
        l1,
        &l1_title,
        global_xy,
        false,
        true,
    );
    draw_layer_panel(
        &mut canvas,
        pad * 2 + pw,
        pad,
        pw,
        ph,
        tr_layer,
        &tr_title,
        global_xy,
        false,
        true,
    );
    draw_layer_panel(
        &mut canvas,
        pad,
        pad * 2 + ph,
        pw,
        ph,
        bl_layer,
        &bl_title,
        global_xy,
        false,
        true,
    );
    draw_xz_profile_panel(
        &mut canvas,
        pad * 2 + pw,
        pad * 2 + ph,
        pw,
        ph,
        gcode,
        &format!("SIDE PROFILE X-Z ({} LAYERS, Z={:.1}MM)", n, gcode.max_z),
    );

    draw_legend_bar(&mut canvas, 0, h as i32 - legend_h, w as i32, legend_h);
    canvas.encode_png()
}

pub fn render_single_layer(
    gcode: &ParsedGcode,
    layer: &LayerData,
    show_travel: bool,
) -> Result<Vec<u8>, String> {
    let w = 1024usize;
    let h = 768usize;
    let legend_h = 34i32;
    let pad = 8i32;
    let mut canvas = Canvas::new(w, h, BG_COLOR);

    let bounds = if layer.has_bbox() {
        (layer.min_x, layer.max_x, layer.min_y, layer.max_y)
    } else {
        compute_global_xy_bounds(gcode)
    };
    let title = format!(
        "LAYER {}/{} Z={:.2}MM H={:.2}MM | OVH={:.1}MM BR={:.1}MM SEAMS={}",
        layer.index,
        gcode.layers.len(),
        layer.z,
        layer.height,
        layer.overhang_mm(),
        layer.bridge_mm(),
        layer.seams.len()
    );

    draw_layer_panel(
        &mut canvas,
        pad,
        pad,
        w as i32 - pad * 2,
        h as i32 - legend_h - pad * 2,
        layer,
        &title,
        bounds,
        show_travel,
        true,
    );
    draw_legend_bar(&mut canvas, 0, h as i32 - legend_h, w as i32, legend_h);
    canvas.encode_png()
}

pub fn render_compare_sheet(items: &[(String, &ParsedGcode)]) -> Result<Vec<u8>, String> {
    let count = items.len().max(1);
    let cols = if count <= 2 {
        count
    } else if count <= 4 {
        2
    } else {
        3
    };
    let rows = count.div_ceil(cols);
    let w = 1024usize;
    let h = if rows == 1 { 460usize } else { 768usize };
    let legend_h = 34i32;
    let pad = 8i32;
    let pw = (w as i32 - pad * (cols as i32 + 1)) / cols as i32;
    let ph = (h as i32 - legend_h - pad * (rows as i32 + 1)) / rows as i32;

    let mut canvas = Canvas::new(w, h, BG_COLOR);
    for (idx, (label, gc)) in items.iter().enumerate() {
        let c = (idx % cols) as i32;
        let r = (idx / cols) as i32;
        let x = pad + c * (pw + pad);
        let y = pad + r * (ph + pad);
        draw_xz_profile_panel(&mut canvas, x, y, pw, ph, gc, label);
    }
    draw_legend_bar(&mut canvas, 0, h as i32 - legend_h, w as i32, legend_h);
    canvas.encode_png()
}

pub fn render_thumbnail_png(gcode: &ParsedGcode) -> Result<Vec<u8>, String> {
    let w = 512usize;
    let h = 384usize;
    let pad = 8i32;
    let mut canvas = Canvas::new(w, h, BG_COLOR);
    let title = if gcode.layers.is_empty() {
        "EMPTY MODEL".to_string()
    } else {
        format!(
            "SLICE-MCP ({} LAYERS, Z={:.1}MM)",
            gcode.layers.len(),
            gcode.max_z
        )
    };
    draw_xz_profile_panel(
        &mut canvas,
        pad,
        pad,
        w as i32 - pad * 2,
        h as i32 - pad * 2,
        gcode,
        &title,
    );
    canvas.encode_png()
}

fn compute_global_xy_bounds(gcode: &ParsedGcode) -> (f32, f32, f32, f32) {
    if gcode.min_x.is_finite() && gcode.max_x.is_finite() {
        (gcode.min_x, gcode.max_x, gcode.min_y, gcode.max_y)
    } else {
        (0.0, 100.0, 0.0, 100.0)
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_layer_panel(
    canvas: &mut Canvas,
    px: i32,
    py: i32,
    pw: i32,
    ph: i32,
    layer: &LayerData,
    title: &str,
    bounds: (f32, f32, f32, f32),
    show_travel: bool,
    show_seams: bool,
) {
    canvas.fill_rect(px, py, pw, ph, PANEL_BG);
    canvas.stroke_rect(px, py, pw, ph, BORDER_COLOR);

    let header_h = 24i32;
    canvas.fill_rect(px + 1, py + 1, pw - 2, header_h, [30, 35, 44]);
    canvas.draw_text(px + 8, py + 8, title, 1, TEXT_COLOR);

    let vx0 = px + 10;
    let vy0 = py + header_h + 8;
    let vw = (pw - 20).max(10) as f32;
    let vh = (ph - header_h - 24).max(10) as f32;
    let clip = (px + 2, py + header_h + 1, px + pw - 2, py + ph - 2);

    let (min_x, max_x, min_y, max_y) = bounds;
    let span_x = (max_x - min_x).max(5.0);
    let span_y = (max_y - min_y).max(5.0);
    let scale = (vw / (span_x * 1.12)).min(vh / (span_y * 1.12));
    let cx_world = (min_x + max_x) * 0.5;
    let cy_world = (min_y + max_y) * 0.5;
    let cx_px = vx0 as f32 + vw * 0.5;
    let cy_px = vy0 as f32 + vh * 0.5;

    let to_px = |wx: f32, wy: f32| -> (f32, f32) {
        (
            cx_px + (wx - cx_world) * scale,
            cy_px - (wy - cy_world) * scale,
        )
    };

    // 10mm background grid
    let step = if span_x.max(span_y) > 120.0 {
        20.0
    } else {
        10.0
    };
    let gx_start = ((min_x - step) / step).floor() * step;
    let gx_end = ((max_x + step) / step).ceil() * step;
    let gy_start = ((min_y - step) / step).floor() * step;
    let gy_end = ((max_y + step) / step).ceil() * step;

    let mut gx = gx_start;
    while gx <= gx_end {
        let (sx, _) = to_px(gx, cy_world);
        let ix = sx.round() as i32;
        if ix > clip.0 && ix < clip.2 {
            for y in clip.1..clip.3 {
                canvas.set_px(ix, y, GRID_COLOR);
            }
        }
        gx += step;
    }
    let mut gy = gy_start;
    while gy <= gy_end {
        let (_, sy) = to_px(cx_world, gy);
        let iy = sy.round() as i32;
        if iy > clip.1 && iy < clip.3 {
            for x in clip.0..clip.2 {
                canvas.set_px(x, iy, GRID_COLOR);
            }
        }
        gy += step;
    }

    // Optional travel moves underneath
    if show_travel {
        for &(x0, y0, x1, y1) in &layer.travels {
            let (sx0, sy0) = to_px(x0, y0);
            let (sx1, sy1) = to_px(x1, y1);
            canvas.draw_capsule(sx0, sy0, sx1, sy1, 0.5, TRAVEL_COLOR, 0.45, clip);
        }
    }

    // Draw low-priority features first, then perimeters, then overhangs/bridges on top
    let draw_order = [
        FeatureType::SkirtBrim,
        FeatureType::Support,
        FeatureType::SupportInterface,
        FeatureType::InternalInfill,
        FeatureType::SolidInfill,
        FeatureType::TopSolidInfill,
        FeatureType::Other,
        FeatureType::Perimeter,
        FeatureType::ExternalPerimeter,
        FeatureType::BridgeInfill,
        FeatureType::OverhangPerimeter,
    ];

    for &ft in &draw_order {
        let col = ft.color_rgb();
        for seg in &layer.extrusions {
            if seg.feature != ft {
                continue;
            }
            let (sx0, sy0) = to_px(seg.x0, seg.y0);
            let (sx1, sy1) = to_px(seg.x1, seg.y1);
            let rad = (seg.width * scale * 0.45).clamp(0.7, 4.5);
            canvas.draw_capsule(sx0, sy0, sx1, sy1, rad, col, 1.0, clip);
        }
    }

    // Floating / unanchored perimeter highlights on top
    for seg in &layer.extrusions {
        if !seg.floating {
            continue;
        }
        let (sx0, sy0) = to_px(seg.x0, seg.y0);
        let (sx1, sy1) = to_px(seg.x1, seg.y1);
        let rad = (seg.width * scale * 0.55).clamp(1.0, 5.0);
        canvas.draw_capsule(sx0, sy0, sx1, sy1, rad, FLOATING_COLOR, 1.0, clip);
    }

    // Seam markers
    if show_seams {
        for &(sx, sy) in &layer.seams {
            let (px_s, py_s) = to_px(sx, sy);
            canvas.draw_circle(px_s, py_s, 3.2, [16, 18, 22]);
            canvas.draw_circle(px_s, py_s, 2.0, SEAM_COLOR);
        }
    }

    draw_scale_bar(canvas, px + pw - 95, py + ph - 16, scale);
}

fn draw_xz_profile_panel(
    canvas: &mut Canvas,
    px: i32,
    py: i32,
    pw: i32,
    ph: i32,
    gcode: &ParsedGcode,
    title: &str,
) {
    canvas.fill_rect(px, py, pw, ph, PANEL_BG);
    canvas.stroke_rect(px, py, pw, ph, BORDER_COLOR);

    let header_h = 24i32;
    canvas.fill_rect(px + 1, py + 1, pw - 2, header_h, [30, 35, 44]);
    canvas.draw_text(px + 8, py + 8, title, 1, TEXT_COLOR);

    let vx0 = px + 12;
    let vy0 = py + header_h + 10;
    let vw = (pw - 24).max(10) as f32;
    let vh = (ph - header_h - 26).max(10) as f32;
    let clip = (px + 2, py + header_h + 1, px + pw - 2, py + ph - 2);

    let (min_x, max_x, _, _) = compute_global_xy_bounds(gcode);
    let span_x = (max_x - min_x).max(5.0);
    let span_z = gcode.max_z.max(5.0);
    let scale = (vw / (span_x * 1.15)).min(vh / (span_z * 1.15));
    let cx_world = (min_x + max_x) * 0.5;
    let cx_px = vx0 as f32 + vw * 0.5;
    let z0_px = vy0 as f32 + vh - (vh - span_z * scale) * 0.45;

    // Build plate line (Z = 0)
    let bed_y = z0_px.round() as i32;
    if bed_y > clip.1 && bed_y < clip.3 {
        for x in (clip.0 + 4)..(clip.2 - 4) {
            canvas.set_px(x, bed_y, [96, 108, 126]);
        }
    }

    // Two-pass X-Z projection: normal body first, then highlights (support, bridge, overhang) on top
    let base_features = [
        FeatureType::InternalInfill,
        FeatureType::SolidInfill,
        FeatureType::TopSolidInfill,
        FeatureType::Perimeter,
        FeatureType::ExternalPerimeter,
    ];
    let highlight_features = [
        FeatureType::Support,
        FeatureType::SupportInterface,
        FeatureType::BridgeInfill,
        FeatureType::OverhangPerimeter,
    ];

    for pass in [&base_features[..], &highlight_features[..]] {
        for layer in &gcode.layers {
            let sz = z0_px - layer.z * scale;
            let rad = (layer.height * scale * 0.5).clamp(0.65, 2.2);
            for seg in &layer.extrusions {
                if !pass.contains(&seg.feature) {
                    continue;
                }
                let sx0 = cx_px + (seg.x0 - cx_world) * scale;
                let sx1 = cx_px + (seg.x1 - cx_world) * scale;
                let col = if seg.floating {
                    FLOATING_COLOR
                } else {
                    seg.feature.color_rgb()
                };
                canvas.draw_capsule(sx0, sz, sx1, sz, rad, col, 0.9, clip);
            }
        }
    }

    draw_scale_bar(canvas, px + pw - 95, py + ph - 16, scale);
}

fn draw_scale_bar(canvas: &mut Canvas, x: i32, y: i32, px_per_mm: f32) {
    if px_per_mm <= 0.01 {
        return;
    }
    let candidates = [1.0f32, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0];
    let mut chosen = 10.0f32;
    for &mm in &candidates {
        let len = mm * px_per_mm;
        if (22.0..=80.0).contains(&len) {
            chosen = mm;
            break;
        }
    }
    let bar_px = (chosen * px_per_mm).round() as i32;
    canvas.fill_rect(x, y + 6, bar_px, 2, TEXT_COLOR);
    canvas.fill_rect(x, y + 4, 1, 6, TEXT_COLOR);
    canvas.fill_rect(x + bar_px, y + 4, 1, 6, TEXT_COLOR);
    let label = format!("{:.0}MM", chosen);
    canvas.draw_text(x, y - 3, &label, 1, MUTED_TEXT);
}

fn draw_legend_bar(canvas: &mut Canvas, x: i32, y: i32, w: i32, h: i32) {
    canvas.fill_rect(x, y, w, h, [16, 18, 22]);
    for px in x..(x + w) {
        canvas.set_px(px, y, BORDER_COLOR);
    }
    let items: &[(&str, [u8; 3])] = &[
        ("EXT", FeatureType::ExternalPerimeter.color_rgb()),
        ("PERIM", FeatureType::Perimeter.color_rgb()),
        ("OVH", FeatureType::OverhangPerimeter.color_rgb()),
        ("BRIDGE", FeatureType::BridgeInfill.color_rgb()),
        ("SOLID", FeatureType::SolidInfill.color_rgb()),
        ("TOP", FeatureType::TopSolidInfill.color_rgb()),
        ("INFILL", FeatureType::InternalInfill.color_rgb()),
        ("SUP", FeatureType::Support.color_rgb()),
        ("SEAM", SEAM_COLOR),
    ];

    let mut cx = x + 16;
    let cy = y + 12;
    for &(name, col) in items {
        canvas.fill_rect(cx, cy, 10, 10, col);
        canvas.draw_text(cx + 14, cy + 2, name, 1, TEXT_COLOR);
        cx += 24 + (name.len() as i32) * 6 + 18;
    }
}

fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0E],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x04, 0x04, 0x08],
        ':' => [0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        '=' => [0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00],
        '/' => [0x01, 0x01, 0x02, 0x04, 0x08, 0x10, 0x10],
        '|' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '%' => [0x19, 0x19, 0x02, 0x04, 0x08, 0x13, 0x13],
        '$' => [0x04, 0x0F, 0x14, 0x0E, 0x05, 0x1E, 0x04],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        _ => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn renders_valid_png_headers_for_quad_layer_and_compare() {
        let sample = "\
M83
;LAYER_CHANGE
;Z:0.2
;HEIGHT:0.2
;TYPE:External perimeter
G0 X0 Y0
G1 X20 Y0 E0.8
G1 X20 Y20 E0.8
G1 X0 Y20 E0.8
G1 X0 Y0 E0.8
;LAYER_CHANGE
;Z:0.4
;HEIGHT:0.2
;TYPE:Bridge infill
G0 X0 Y10
G1 X20 Y10 E0.8
";
        let parsed = ParsedGcode::parse_reader(Cursor::new(sample)).unwrap();

        let quad = render_diagnostic_quad(&parsed).unwrap();
        assert_eq!(&quad[..8], b"\x89PNG\r\n\x1a\n");

        let single = render_single_layer(&parsed, &parsed.layers[0], true).unwrap();
        assert_eq!(&single[..8], b"\x89PNG\r\n\x1a\n");

        let sheet =
            render_compare_sheet(&[("FLAT".to_string(), &parsed), ("SIDE".to_string(), &parsed)])
                .unwrap();
        assert_eq!(&sheet[..8], b"\x89PNG\r\n\x1a\n");

        let thumb = render_thumbnail_png(&parsed).unwrap();
        assert_eq!(&thumb[..8], b"\x89PNG\r\n\x1a\n");
    }
}
