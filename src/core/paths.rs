use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct AppPaths {
    pub root: PathBuf,
    pub default_wallpapers_dir: PathBuf,
    pub config_dir: PathBuf,
    pub settings_file: PathBuf,
    pub cache_dir: PathBuf,
    pub media_cache_dir: PathBuf,
    pub thumb_cache_dir: PathBuf,
    pub webview2_cache_dir: PathBuf,
    pub backups_dir: PathBuf,
    pub original_wallpaper_backup: PathBuf,
    pub instant_frame_jpg: PathBuf,
    pub lockscreen_jpg: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> Self {
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("altwall.exe"));
        let root = exe
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));

        let default_wallpapers_dir = root.join("wallpapers");
        let config_dir = root.join("config");
        let cache_dir = root.join("cache");
        let backups_dir = root.join("backups");

        Self {
            settings_file: config_dir.join("settings.json"),
            media_cache_dir: cache_dir.join("media"),
            thumb_cache_dir: cache_dir.join("thumbnails"),
            webview2_cache_dir: cache_dir.join("webview2"),
            original_wallpaper_backup: backups_dir.join("original_wallpaper.jpg"),
            instant_frame_jpg: cache_dir.join("instant_frame.jpg"),
            lockscreen_jpg: cache_dir.join("lockscreen.jpg"),
            root,
            default_wallpapers_dir,
            config_dir,
            cache_dir,
            backups_dir,
        }
    }

    pub fn ensure_dirs(&self) {
        let _ = fs::create_dir_all(&self.default_wallpapers_dir);
        let _ = fs::create_dir_all(&self.config_dir);
        let _ = fs::create_dir_all(&self.media_cache_dir);
        let _ = fs::create_dir_all(&self.thumb_cache_dir);
        let _ = fs::create_dir_all(&self.webview2_cache_dir);
        let _ = fs::create_dir_all(&self.backups_dir);
    }

    pub fn cache_size_bytes(&self) -> u64 {
        dir_size(&self.media_cache_dir) + dir_size(&self.thumb_cache_dir)
    }

    pub fn clear_media_and_thumb_cache(&self) {
        clear_dir_contents(&self.media_cache_dir);
        clear_dir_contents(&self.thumb_cache_dir);
    }
}

pub fn dir_size(path: &Path) -> u64 {
    let mut total = 0u64;
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                total = total.saturating_add(dir_size(&p));
            } else if let Ok(meta) = entry.metadata() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

fn clear_dir_contents(path: &Path) {
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                let _ = fs::remove_dir_all(&p);
            } else {
                let _ = fs::remove_file(&p);
            }
        }
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{} B", bytes)
    }
}
