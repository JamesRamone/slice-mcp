pub mod opc;
pub mod orca_bambu;
pub mod prusa;

use serde::{Deserialize, Serialize};
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SlicerKind {
    Prusa,
    Orca,
    Bambu,
    Custom,
}

impl SlicerKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Prusa => "prusa",
            Self::Orca => "orca",
            Self::Bambu => "bambu",
            Self::Custom => "custom",
        }
    }

    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "prusa" | "prusaslicer" => Ok(Self::Prusa),
            "orca" | "orcaslicer" => Ok(Self::Orca),
            "bambu" | "bambustudio" | "bambu-studio" => Ok(Self::Bambu),
            other => Err(format!(
                "Unknown slicer '{other}'. Expected: prusa | orca | bambu"
            )),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SlicerBackend {
    pub kind: SlicerKind,
    pub dispatch_kind: SlicerKind,
    pub is_flatpak: bool,
    pub flatpak_id: Option<String>,
    pub program: String,
    pub base_args: Vec<String>,
}

impl SlicerBackend {
    pub fn detect() -> Result<Self, String> {
        Self::select(None)
    }

    pub fn detect_all() -> Vec<Self> {
        let mut out = Vec::new();
        if let Ok(raw) = std::env::var("SLICE_MCP_SLICER") {
            let parts: Vec<String> = raw.split_whitespace().map(String::from).collect();
            if let Some((prog, rest)) = parts.split_first() {
                let low = raw.to_ascii_lowercase();
                let dispatch_kind = if low.contains("bambu") {
                    SlicerKind::Bambu
                } else if low.contains("orca") {
                    SlicerKind::Orca
                } else {
                    SlicerKind::Prusa
                };
                out.push(Self {
                    kind: SlicerKind::Custom,
                    dispatch_kind,
                    is_flatpak: prog == "flatpak",
                    flatpak_id: rest.last().cloned().filter(|_| prog == "flatpak"),
                    program: prog.clone(),
                    base_args: rest.to_vec(),
                });
                return out;
            }
        }

        if let Some(b) = detect_prusa() {
            out.push(b);
        }
        if let Some(b) = detect_orca() {
            out.push(b);
        }
        if let Some(b) = detect_bambu() {
            out.push(b);
        }
        out
    }

    pub fn select(wanted: Option<&str>) -> Result<Self, String> {
        let all = Self::detect_all();
        if let Some(w) = wanted {
            let target = SlicerKind::parse(w)?;
            if let Some(found) = all.into_iter().find(|b| {
                b.kind == target || (b.kind == SlicerKind::Custom && b.dispatch_kind == target)
            }) {
                return Ok(found);
            }
            return Err(format!(
                "Requested slicer '{}' is not installed or not detected.",
                target.as_str()
            ));
        }

        all.into_iter().next().ok_or_else(|| {
            "No supported slicer found. Install PrusaSlicer, OrcaSlicer, or Bambu Studio (native or Flatpak), or set `SLICE_MCP_SLICER`."
                .to_string()
        })
    }

    pub fn describe(&self) -> String {
        if self.base_args.is_empty() {
            format!("{} ({})", self.kind.as_str(), self.program)
        } else {
            format!(
                "{} ({} {})",
                self.kind.as_str(),
                self.program,
                self.base_args.join(" ")
            )
        }
    }

    pub fn command(&self) -> Command {
        let mut cmd = Command::new(&self.program);
        cmd.args(&self.base_args);
        cmd
    }
}

fn detect_prusa() -> Option<SlicerBackend> {
    for candidate in [
        "prusa-slicer",
        "prusaslicer",
        "PrusaSlicer",
        "prusa-slicer-console",
    ] {
        if let Some(found) = find_in_path(candidate) {
            return Some(SlicerBackend {
                kind: SlicerKind::Prusa,
                dispatch_kind: SlicerKind::Prusa,
                is_flatpak: false,
                flatpak_id: None,
                program: found.to_string_lossy().to_string(),
                base_args: Vec::new(),
            });
        }
    }
    if flatpak_installed("com.prusa3d.PrusaSlicer") {
        return Some(SlicerBackend {
            kind: SlicerKind::Prusa,
            dispatch_kind: SlicerKind::Prusa,
            is_flatpak: true,
            flatpak_id: Some("com.prusa3d.PrusaSlicer".to_string()),
            program: "flatpak".to_string(),
            base_args: vec![
                "run".to_string(),
                "--command=prusa-slicer".to_string(),
                "com.prusa3d.PrusaSlicer".to_string(),
            ],
        });
    }
    for path in [
        "/Applications/PrusaSlicer.app/Contents/MacOS/PrusaSlicer",
        r"C:\Program Files\Prusa3D\PrusaSlicer\prusa-slicer-console.exe",
        r"C:\Program Files\Prusa3D\PrusaSlicer\prusa-slicer.exe",
    ] {
        if Path::new(path).exists() {
            return Some(SlicerBackend {
                kind: SlicerKind::Prusa,
                dispatch_kind: SlicerKind::Prusa,
                is_flatpak: false,
                flatpak_id: None,
                program: path.to_string(),
                base_args: Vec::new(),
            });
        }
    }
    None
}

fn detect_orca() -> Option<SlicerBackend> {
    for candidate in ["orca-slicer", "orcaslicer", "OrcaSlicer"] {
        if let Some(found) = find_in_path(candidate) {
            return Some(SlicerBackend {
                kind: SlicerKind::Orca,
                dispatch_kind: SlicerKind::Orca,
                is_flatpak: false,
                flatpak_id: None,
                program: found.to_string_lossy().to_string(),
                base_args: Vec::new(),
            });
        }
    }
    for id in [
        "com.orcaslicer.OrcaSlicer",
        "io.github.softfever.OrcaSlicer",
    ] {
        if flatpak_installed(id) {
            return Some(SlicerBackend {
                kind: SlicerKind::Orca,
                dispatch_kind: SlicerKind::Orca,
                is_flatpak: true,
                flatpak_id: Some(id.to_string()),
                program: "flatpak".to_string(),
                base_args: vec!["run".to_string(), id.to_string()],
            });
        }
    }
    for path in [
        "/Applications/OrcaSlicer.app/Contents/MacOS/OrcaSlicer",
        r"C:\Program Files\OrcaSlicer\orca-slicer.exe",
    ] {
        if Path::new(path).exists() {
            return Some(SlicerBackend {
                kind: SlicerKind::Orca,
                dispatch_kind: SlicerKind::Orca,
                is_flatpak: false,
                flatpak_id: None,
                program: path.to_string(),
                base_args: Vec::new(),
            });
        }
    }
    None
}

fn detect_bambu() -> Option<SlicerBackend> {
    for candidate in ["bambu-studio", "BambuStudio"] {
        if let Some(found) = find_in_path(candidate) {
            return Some(SlicerBackend {
                kind: SlicerKind::Bambu,
                dispatch_kind: SlicerKind::Bambu,
                is_flatpak: false,
                flatpak_id: None,
                program: found.to_string_lossy().to_string(),
                base_args: Vec::new(),
            });
        }
    }
    if flatpak_installed("com.bambulab.BambuStudio") {
        return Some(SlicerBackend {
            kind: SlicerKind::Bambu,
            dispatch_kind: SlicerKind::Bambu,
            is_flatpak: true,
            flatpak_id: Some("com.bambulab.BambuStudio".to_string()),
            program: "flatpak".to_string(),
            base_args: vec!["run".to_string(), "com.bambulab.BambuStudio".to_string()],
        });
    }
    for path in [
        "/Applications/BambuStudio.app/Contents/MacOS/BambuStudio",
        r"C:\Program Files\Bambu Studio\bambu-studio.exe",
    ] {
        if Path::new(path).exists() {
            return Some(SlicerBackend {
                kind: SlicerKind::Bambu,
                dispatch_kind: SlicerKind::Bambu,
                is_flatpak: false,
                flatpak_id: None,
                program: path.to_string(),
                base_args: Vec::new(),
            });
        }
    }
    None
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
        if cfg!(windows) && !name.to_ascii_lowercase().ends_with(".exe") {
            let exe = dir.join(format!("{name}.exe"));
            if exe.is_file() {
                return Some(exe);
            }
        }
    }
    None
}

fn flatpak_installed(app_id: &str) -> bool {
    if find_in_path("flatpak").is_none() {
        return false;
    }
    Command::new("flatpak")
        .args(["info", app_id])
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

/// Flatpak sandboxes typically expose `$HOME` and deny `/tmp` or arbitrary host dirs.
/// Stage external input models into `~/.cache/slice-mcp/staging/` when running Flatpak.
pub fn stage_input_for_slicer(backend: &SlicerBackend, path: &Path) -> Result<PathBuf, String> {
    if !path.exists() {
        return Err(format!("Input file not found: {}", path.display()));
    }
    let canonical = fs::canonicalize(path)
        .map_err(|e| format!("Failed to resolve input path {}: {e}", path.display()))?;
    if !backend.is_flatpak {
        return Ok(canonical);
    }
    if let Ok(home) = std::env::var("HOME") {
        if canonical.starts_with(&home) {
            return Ok(canonical);
        }
    }
    let staging = cache_dir()?.join("staging");
    fs::create_dir_all(&staging)
        .map_err(|e| format!("Failed to create staging dir {}: {e}", staging.display()))?;
    let mut h = DefaultHasher::new();
    canonical.hash(&mut h);
    let fname = canonical
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("model.stl");
    let dst = staging.join(format!("{:08x}_{}", (h.finish() & 0xffff_ffff), fname));
    fs::copy(&canonical, &dst)
        .map_err(|e| format!("Failed to stage {} for Flatpak: {e}", canonical.display()))?;
    Ok(dst)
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

#[derive(Debug, Clone)]
pub struct PlateInput {
    pub path: PathBuf,
    pub copies: u32,
    pub rotate_x: Option<f64>,
    pub rotate_y: Option<f64>,
    pub rotate_z: Option<f64>,
}

impl PlateInput {
    pub fn single(path: PathBuf) -> Self {
        Self {
            path,
            copies: 1,
            rotate_x: None,
            rotate_y: None,
            rotate_z: None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct SliceOptions {
    pub slicer: Option<String>,
    pub printer: Option<String>,
    pub print: Option<String>,
    pub material: Option<String>,
    pub config: Option<PathBuf>,
    pub files: Vec<PlateInput>,
    pub rotate_x: Option<f64>,
    pub rotate_y: Option<f64>,
    pub rotate_z: Option<f64>,
    pub scale: Option<f64>,
    pub auto_orient: bool,
    pub supports: Option<String>, // none | buildplate | everywhere | organic
    pub infill: Option<u32>,
    pub layer_height: Option<f64>,
    pub brim: Option<f64>,
    pub center: Option<(f64, f64)>,
    pub dont_arrange: bool,
    pub out_gcode: Option<PathBuf>,
    pub out_3mf: Option<PathBuf>,
    pub thumbnail: Option<PathBuf>,
    pub extra_args: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct SliceOutput {
    pub slicer_used: String,
    pub gcode_path: PathBuf,
    pub project_3mf_path: Option<PathBuf>,
    pub printer_used: String,
    pub print_used: String,
    pub material_used: String,
    pub bed_width: f64,
    pub bed_height: f64,
    pub max_z: f64,
    pub elapsed_ms: u128,
    pub warnings: Vec<String>,
}

pub fn query_printers(backend: &SlicerBackend) -> Result<Vec<PrinterProfileInfo>, String> {
    match backend.dispatch_kind {
        SlicerKind::Orca | SlicerKind::Bambu => orca_bambu::query_printers(backend),
        SlicerKind::Prusa | SlicerKind::Custom => prusa::query_printers(backend),
    }
}

pub fn query_compatible_profiles(
    backend: &SlicerBackend,
    printer_profile: &str,
) -> Result<CompatibleProfiles, String> {
    match backend.dispatch_kind {
        SlicerKind::Orca | SlicerKind::Bambu => {
            orca_bambu::query_compatible_profiles(backend, printer_profile)
        }
        SlicerKind::Prusa | SlicerKind::Custom => {
            prusa::query_compatible_profiles(backend, printer_profile)
        }
    }
}

pub fn slice_model(
    backend: &SlicerBackend,
    input_file: &Path,
    opts: &SliceOptions,
) -> Result<SliceOutput, String> {
    let mut cloned = opts.clone();
    if cloned.files.is_empty() {
        cloned.files = vec![PlateInput {
            path: input_file.to_path_buf(),
            copies: 1,
            rotate_x: opts.rotate_x,
            rotate_y: opts.rotate_y,
            rotate_z: opts.rotate_z,
        }];
    }
    slice_plate(backend, &cloned)
}

pub fn slice_plate(backend: &SlicerBackend, opts: &SliceOptions) -> Result<SliceOutput, String> {
    if opts.files.is_empty() {
        return Err("Missing input model file (.3mf or .stl)".to_string());
    }
    match backend.dispatch_kind {
        SlicerKind::Orca | SlicerKind::Bambu => orca_bambu::slice_plate(backend, opts),
        SlicerKind::Prusa | SlicerKind::Custom => prusa::slice_plate(backend, opts),
    }
}

pub fn match_printer<'a>(
    printers: &'a [PrinterProfileInfo],
    wanted: &str,
) -> Option<&'a PrinterProfileInfo> {
    printers
        .iter()
        .find(|p| p.name.eq_ignore_ascii_case(wanted))
        .or_else(|| {
            let w = wanted.to_lowercase();
            printers.iter().find(|p| p.name.to_lowercase().contains(&w))
        })
}

pub fn match_profile_name(list: &[String], wanted: &str) -> Option<String> {
    list.iter()
        .find(|p| p.eq_ignore_ascii_case(wanted))
        .or_else(|| {
            let w = wanted.to_lowercase();
            list.iter().find(|p| p.to_lowercase().contains(&w))
        })
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_in_path_locates_sh_without_which() {
        assert!(find_in_path("definitely_nonexistent_binary_xyz_123").is_none());
        #[cfg(unix)]
        assert!(find_in_path("sh").is_some());
    }
}
