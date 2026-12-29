use crate::core::paths::AppPaths;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CropSpec {
    #[serde(default = "default_crop_mode")]
    pub mode: String, // "ratio" | "manual"
    #[serde(default = "default_crop_ratio")]
    pub ratio: String, // "screen" | "16:9" | "16:10" | "21:9" | "32:9" | "4:3" | "9:16" | "orig"
    #[serde(default = "default_one")]
    pub zoom: f32,
    #[serde(default = "default_half")]
    pub cx: f32,
    #[serde(default = "default_half")]
    pub cy: f32,
    #[serde(default)]
    pub x: f32,
    #[serde(default)]
    pub y: f32,
    #[serde(default = "default_one")]
    pub w: f32,
    #[serde(default = "default_one")]
    pub h: f32,
}

impl Default for CropSpec {
    fn default() -> Self {
        Self {
            mode: "ratio".to_string(),
            ratio: "orig".to_string(),
            zoom: 1.0,
            cx: 0.5,
            cy: 0.5,
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
        }
    }
}

impl CropSpec {
    /// Returns true if this crop covers the entire source frame (no cropping needed).
    pub fn is_full_frame(&self) -> bool {
        if self.mode == "manual" {
            self.x <= 0.004 && self.y <= 0.004 && self.w >= 0.992 && self.h >= 0.992
        } else {
            self.ratio == "orig" && (self.zoom - 1.0).abs() < 0.01
        }
    }

    /// Computes normalized (x, y, rw, rh) inside the source frame given source AR & screen AR.
    pub fn normalized_rect(&self, src_ar: f32, screen_ar: f32) -> (f32, f32, f32, f32) {
        if self.mode == "manual" {
            let rw = self.w.clamp(0.12, 1.0);
            let rh = self.h.clamp(0.12, 1.0);
            let x = self.x.clamp(0.0, 1.0 - rw);
            let y = self.y.clamp(0.0, 1.0 - rh);
            return (x, y, rw, rh);
        }

        let target_ar = match self.ratio.as_str() {
            "screen" => screen_ar,
            "16:9" => 16.0 / 9.0,
            "16:10" => 16.0 / 10.0,
            "21:9" => 21.0 / 9.0,
            "32:9" => 32.0 / 9.0,
            "4:3" => 4.0 / 3.0,
            "9:16" => 9.0 / 16.0,
            _ => src_ar,
        };

        let (base_w, base_h) = if (src_ar / target_ar - 1.0).abs() < 0.005 {
            (1.0, 1.0)
        } else if src_ar > target_ar {
            (target_ar / src_ar, 1.0)
        } else {
            (1.0, src_ar / target_ar)
        };

        let z = self.zoom.clamp(1.0, 2.5);
        let rw = (base_w / z).clamp(0.10, 1.0);
        let rh = (base_h / z).clamp(0.10, 1.0);
        let x = ((1.0 - rw) * self.cx.clamp(0.0, 1.0)).clamp(0.0, 1.0 - rw);
        let y = ((1.0 - rh) * self.cy.clamp(0.0, 1.0)).clamp(0.0, 1.0 - rh);
        (x, y, rw, rh)
    }

    /// Computes the exact normalized (x, y, rw, rh) that fills a screen of aspect `screen_ar`
    /// with ZERO black bars and ZERO aspect-ratio distortion, centered inside the user's crop.
    pub fn screen_fill_rect(&self, src_ar: f32, screen_ar: f32) -> (f32, f32, f32, f32) {
        let src_ar = src_ar.max(0.1);
        let screen_ar = screen_ar.max(0.1);
        let (nx, ny, nrw, nrh) = self.normalized_rect(src_ar, screen_ar);
        let crop_ar = (nrw * src_ar) / nrh.max(0.001);

        if (crop_ar - screen_ar).abs() <= 0.01 {
            return (nx, ny, nrw, nrh);
        }

        if crop_ar < screen_ar {
            // Selection is narrower/taller than screen (e.g. half-width or 9:16 manual crop):
            // keep full selected width and center-fit height to exact screen aspect ratio.
            let fit_h = ((nrw * src_ar) / screen_ar).clamp(0.04, nrh);
            let cy = ny + nrh * 0.5;
            let fit_y = (cy - fit_h * 0.5).clamp(ny, (ny + nrh - fit_h).max(ny));
            (nx, fit_y, nrw, fit_h)
        } else {
            // Selection is wider than screen (e.g. 21:9/32:9 strip):
            // keep full selected height and center-fit width to exact screen aspect ratio.
            let fit_w = ((nrh * screen_ar) / src_ar).clamp(0.04, nrw);
            let cx = nx + nrw * 0.5;
            let fit_x = (cx - fit_w * 0.5).clamp(nx, (nx + nrw - fit_w).max(nx));
            (fit_x, ny, fit_w, nrh)
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ItemPrefs {
    #[serde(default)]
    pub crop: CropSpec,
    #[serde(default)]
    pub chosen_h: u32,
    #[serde(default)]
    pub chosen_fps: u32,
    #[serde(default)]
    pub applied: bool,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub cropped_thumb: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TaskbarConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_tb_style")]
    pub style: String, // "normal" | "clear" | "blur" | "acrylic" | "glass" | "solid"
    #[serde(default)]
    pub opacity: u8, // 0..100
    #[serde(default)]
    pub maximized_enabled: bool,
    #[serde(default = "default_tb_max_style")]
    pub maximized_style: String, // "normal" | "clear" | "blur" | "acrylic" | "glass" | "solid"
    #[serde(default)]
    pub maximized_opacity: u8, // 0..100
    #[serde(default = "default_tb_text_color")]
    pub text_color: String, // "auto" | "white" | "black"
    #[serde(default = "default_glass_tex")]
    pub glass_texture: String, // "realistic" | "natural" | "soft"
    #[serde(default)]
    pub dock_style: bool,
    #[serde(default = "default_dock_shape")]
    pub dock_shape: String, // "round" | "rounded" | "square"
    #[serde(default)]
    pub dock_autohide: bool,
    #[serde(default = "default_dock_hide_delay")]
    pub dock_autohide_delay_ms: u16, // 100..5000 ms before hiding Dock (default 500ms)
    #[serde(default)]
    pub dock_fps: u16, // 0 = Auto (monitor VSync), or 30 | 60 | 90 | 120 | 144
    #[serde(default = "default_true")]
    pub hide_border: bool,
    #[serde(default)]
    pub auto_hide: bool,
    #[serde(default)]
    pub orig_auto_hide: Option<bool>,
    #[serde(default)]
    pub orig_system_light: Option<u32>,
}

impl Default for TaskbarConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            style: default_tb_style(),
            opacity: 0,
            maximized_enabled: false,
            maximized_style: default_tb_max_style(),
            maximized_opacity: 0,
            text_color: default_tb_text_color(),
            glass_texture: default_glass_tex(),
            dock_style: false,
            dock_shape: default_dock_shape(),
            dock_autohide: false,
            dock_autohide_delay_ms: default_dock_hide_delay(),
            dock_fps: 0,
            hide_border: true,
            auto_hide: false,
            orig_auto_hide: None,
            orig_system_light: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default = "default_lang")]
    pub language: String,
    #[serde(default = "default_theme")]
    pub theme: String, // "system" | "light" | "dark" | "glass"
    #[serde(default = "default_glass_op")]
    pub glass_opacity: u8,
    #[serde(default = "default_glass_tex")]
    pub glass_texture: String, // "realistic" | "natural" | "soft"
    #[serde(default = "default_scale")]
    pub ui_scale: u16,
    #[serde(default = "default_wall_dir")]
    pub wallpaper_dir: String,
    #[serde(default = "default_true")]
    pub fast_boot: bool,
    #[serde(default = "default_true")]
    pub instant_frame: bool,
    #[serde(default = "default_true")]
    pub pause_fullscreen: bool,
    #[serde(default = "default_true")]
    pub pause_battery: bool,
    #[serde(default = "default_true")]
    pub auto_stop_on_win_change: bool,
    #[serde(default = "default_true")]
    pub close_to_tray: bool,
    #[serde(default)]
    pub active_path: Option<String>,
    #[serde(default)]
    pub active_playing: bool,
    #[serde(default = "default_target")]
    pub active_target: String,
    #[serde(default = "default_one")]
    pub active_speed: f32,
    #[serde(default)]
    pub active_volume: u8,
    #[serde(default)]
    pub extra_files: Vec<String>,
    #[serde(default)]
    pub items: HashMap<String, ItemPrefs>,
    #[serde(default)]
    pub taskbar: TaskbarConfig,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: default_lang(),
            theme: default_theme(),
            glass_opacity: default_glass_op(),
            glass_texture: default_glass_tex(),
            ui_scale: default_scale(),
            wallpaper_dir: default_wall_dir(),
            fast_boot: true,
            instant_frame: true,
            pause_fullscreen: true,
            pause_battery: true,
            auto_stop_on_win_change: true,
            close_to_tray: true,
            active_path: None,
            active_playing: false,
            active_target: default_target(),
            active_speed: 1.0,
            active_volume: 0,
            extra_files: Vec::new(),
            items: HashMap::new(),
            taskbar: TaskbarConfig::default(),
        }
    }
}

impl Settings {
    pub fn load(paths: &AppPaths) -> Self {
        if let Ok(raw) = fs::read_to_string(&paths.settings_file) {
            let clean = raw.trim_start_matches('\u{feff}');
            if let Ok(cfg) = serde_json::from_str::<Settings>(clean) {
                return cfg;
            }
        }
        Self::default()
    }

    pub fn save(&self, paths: &AppPaths) {
        paths.ensure_dirs();
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let tmp = paths.settings_file.with_extension("json.tmp");
            if fs::write(&tmp, &json).is_ok() {
                let _ = fs::rename(&tmp, &paths.settings_file);
            } else {
                let _ = fs::write(&paths.settings_file, &json);
            }
        }
    }

    /// Returns the effective wallpaper folder: user's chosen folder, or `<app_dir>\wallpapers` by default.
    pub fn effective_wallpaper_dir(&self, paths: &AppPaths) -> PathBuf {
        let trimmed = self.wallpaper_dir.trim();
        if trimmed.is_empty() {
            paths.default_wallpapers_dir.clone()
        } else {
            PathBuf::from(trimmed)
        }
    }

    pub fn is_default_wallpaper_dir(&self, paths: &AppPaths) -> bool {
        let trimmed = self.wallpaper_dir.trim();
        if trimmed.is_empty() {
            return true;
        }
        trimmed.eq_ignore_ascii_case(&paths.default_wallpapers_dir.to_string_lossy())
    }
}

fn default_crop_mode() -> String { "ratio".to_string() }
fn default_crop_ratio() -> String { "orig".to_string() }
fn default_one() -> f32 { 1.0 }
fn default_half() -> f32 { 0.5 }
fn default_true() -> bool { true }
fn default_lang() -> String { "id".to_string() }
fn default_theme() -> String { "system".to_string() }
fn default_glass_op() -> u8 { 52 }
fn default_glass_tex() -> String { "realistic".to_string() }
fn default_scale() -> u16 { 100 }
fn default_target() -> String { "desktop".to_string() }
fn default_tb_style() -> String { "clear".to_string() }
fn default_tb_max_style() -> String { "blur".to_string() }
fn default_tb_text_color() -> String { "auto".to_string() }
fn default_dock_shape() -> String { "round".to_string() }
fn default_dock_hide_delay() -> u16 { 500 }
fn default_wall_dir() -> String {
    // Portable fresh install: empty string resolves to `<app_dir>\wallpapers`
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_fill_rect_preserves_screen_aspect_for_half_width_manual_crop() {
        let crop = CropSpec {
            mode: "manual".to_string(),
            ratio: "orig".to_string(),
            zoom: 1.0,
            cx: 0.709,
            cy: 0.5,
            x: 0.408,
            y: 0.0,
            w: 0.592,
            h: 1.0,
        };
        let src_ar = 3840.0 / 2160.0;
        let screen_ar = 1920.0 / 1080.0;
        let (x, y, w, h) = crop.screen_fill_rect(src_ar, screen_ar);
        let out_ar = (w * src_ar) / h;
        assert!((x - 0.408).abs() < 1e-4);
        assert!((w - 0.592).abs() < 1e-4);
        assert!((out_ar - screen_ar).abs() < 0.01, "out_ar={out_ar}");
        assert!(y >= 0.0 && y + h <= 1.0001);
    }

    #[test]
    fn screen_fill_rect_preserves_screen_aspect_for_ultrawide_to_16_9() {
        let crop = CropSpec::default();
        let src_ar = 5160.0 / 2160.0;
        let screen_ar = 16.0 / 9.0;
        let (x, y, w, h) = crop.screen_fill_rect(src_ar, screen_ar);
        let out_ar = (w * src_ar) / h;
        assert!((out_ar - screen_ar).abs() < 0.01, "out_ar={out_ar}");
        assert!(x > 0.1 && x + w < 0.9);
        assert!((y - 0.0).abs() < 1e-4 && (h - 1.0).abs() < 1e-4);
    }
}
