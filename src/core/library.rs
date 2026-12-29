use crate::core::config::{CropSpec, Settings};
use crate::core::paths::{format_bytes, AppPaths};
use crate::core::startup::to_wide;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::UNIX_EPOCH;
use windows::core::{GUID, PCWSTR, PROPVARIANT};
use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, SIZE};
use windows::Win32::Graphics::Gdi::{DeleteObject, HGDIOBJ};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatJpeg, GUID_WICPixelFormat24bppBGR,
    GUID_WICPixelFormat32bppBGRA, IWICBitmapSource, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapEncoderNoCache, WICBitmapIgnoreAlpha,
    WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
    WICRect,
};
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFSample, MFCreateAttributes, MFCreateMediaType, MFCreateSourceReaderFromURL,
    MFMediaType_Video, MFStartup, MFVideoFormat_RGB32, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE,
    MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_PD_DURATION,
    MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, MF_SOURCE_READER_FIRST_VIDEO_STREAM,
    MF_SOURCE_READER_MEDIASOURCE, MF_VERSION, MFSTARTUP_NOSOCKET,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK, SIIGBF_RESIZETOFIT,
    SIIGBF_THUMBNAILONLY,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MediaItem {
    pub id: String,
    pub path: String,
    pub name: String,
    pub kind: String, // "video" | "gif" | "image"
    pub fmt: String,
    pub w: u32,       // Display width
    pub h: u32,       // Display height
    pub stored_w: u32,
    pub stored_h: u32,
    pub fps: u32,
    pub size_bytes: u64,
    pub size: String,
    pub thumb_url: String,
    pub cropped_thumb_url: Option<String>,
    pub crop: CropSpec,
    pub chosen_h: u32,
    pub chosen_fps: u32,
    pub applied: bool,
}

pub fn stable_id(path: &str) -> String {
    let norm = path.to_lowercase();
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in norm.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{:012x}", hash & 0xFFFF_FFFF_FFFF)
}

pub fn classify_ext(path: &Path) -> Option<(&'static str, String)> {
    let ext = path.extension()?.to_string_lossy().to_lowercase();
    let kind = match ext.as_str() {
        "mp4" | "mkv" | "mov" | "wmv" | "webm" | "avi" | "m4v" => "video",
        "gif" => "gif",
        "png" | "jpg" | "jpeg" | "webp" | "bmp" => "image",
        _ => return None,
    };
    Some((kind, ext.to_uppercase()))
}

static MF_INIT_ONCE: OnceLock<()> = OnceLock::new();

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CachedMediaMeta {
    size_bytes: u64,
    mtime_secs: u64,
    stored_w: u32,
    stored_h: u32,
    disp_w: u32,
    disp_h: u32,
    fps: u32,
}

fn ensure_mf_started() {
    MF_INIT_ONCE.get_or_init(|| unsafe {
        let _ = MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET);
    });
}

fn file_mtime_secs(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Instant (<0.1ms) aspect-ratio lookup from `cache/media_meta.json` without scanning directories
/// or opening Media Foundation decoders (used on silent `--autostart` boot).
pub fn cached_media_aspect_ratio(paths: &AppPaths, file_path: &Path) -> Option<f32> {
    let meta_cache_path = paths.cache_dir.join("media_meta.json");
    let raw = fs::read_to_string(&meta_cache_path).ok()?;
    let cache: HashMap<String, CachedMediaMeta> = serde_json::from_str(&raw).ok()?;
    let key = file_path.to_string_lossy().to_lowercase();
    let entry = cache.get(&key)?;
    if entry.disp_w > 0 && entry.disp_h > 0 {
        Some((entry.disp_w as f32) / (entry.disp_h as f32))
    } else {
        None
    }
}

pub fn scan_library(paths: &AppPaths, settings: &Settings) -> Vec<MediaItem> {
    paths.ensure_dirs();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    let meta_cache_path = paths.cache_dir.join("media_meta.json");
    let mut meta_cache: HashMap<String, CachedMediaMeta> = fs::read_to_string(&meta_cache_path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    let mut meta_dirty = false;

    let mut seen = HashSet::<String>::new();
    let mut candidates = Vec::<PathBuf>::new();

    let dir = settings.effective_wallpaper_dir(paths);
    if let Ok(entries) = fs::read_dir(&dir) {
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect();
        files.sort();
        for p in files {
            let key = p.to_string_lossy().to_lowercase();
            if seen.insert(key) {
                candidates.push(p);
            }
        }
    }

    for extra in &settings.extra_files {
        let p = PathBuf::from(extra);
        if p.is_file() {
            let key = p.to_string_lossy().to_lowercase();
            if seen.insert(key) {
                candidates.push(p);
            }
        }
    }

    let mut out = Vec::new();
    for path in candidates {
        let Some((kind, fmt)) = classify_ext(&path) else {
            continue;
        };
        let path_str = path.to_string_lossy().to_string();
        let path_key = path_str.to_lowercase();
        let id = stable_id(&path_str);

        let prefs = settings.items.get(&id).cloned().unwrap_or_default();
        if prefs.hidden {
            continue;
        }

        let name = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "Untitled".to_string());
        let (size_bytes, mtime_secs) = fs::metadata(&path)
            .map(|m| (m.len(), file_mtime_secs(&m)))
            .unwrap_or((0, 0));

        // Reuse cached dimensions & FPS when file size & mtime haven't changed (avoids opening heavy MF decoders!)
        let (stored_w, stored_h, disp_w, disp_h, fps) = match meta_cache.get(&path_key) {
            Some(c) if c.size_bytes == size_bytes && c.mtime_secs == mtime_secs => {
                (c.stored_w, c.stored_h, c.disp_w, c.disp_h, c.fps)
            }
            _ => {
                let probed = if kind == "video" {
                    ensure_mf_started();
                    probe_video_meta(&path).unwrap_or((1920, 1080, 1920, 1080, 60))
                } else {
                    let (iw, ih) = probe_image_size(&path).unwrap_or((1920, 1080));
                    (iw, ih, iw, ih, if kind == "gif" { 24 } else { 0 })
                };
                meta_cache.insert(
                    path_key,
                    CachedMediaMeta {
                        size_bytes,
                        mtime_secs,
                        stored_w: probed.0,
                        stored_h: probed.1,
                        disp_w: probed.2,
                        disp_h: probed.3,
                        fps: probed.4,
                    },
                );
                meta_dirty = true;
                probed
            }
        };

        let thumb_file = format!("t_{id}.jpg");
        let thumb_disk = paths.thumb_cache_dir.join(&thumb_file);
        if !thumb_disk.exists() {
            if kind == "video" {
                ensure_mf_started();
                let _ = extract_video_thumbnail_trimmed(&path, &thumb_disk);
            } else {
                let _ = extract_image_thumbnail(&path, &thumb_disk);
            }
        }

        let cropped_thumb_url = prefs
            .cropped_thumb
            .as_ref()
            .filter(|f| paths.thumb_cache_dir.join(f).exists())
            .map(|f| format!("http://altwall.localhost/thumb/{f}"));

        out.push(MediaItem {
            id,
            path: path_str,
            name,
            kind: kind.to_string(),
            fmt,
            w: disp_w,
            h: disp_h,
            stored_w,
            stored_h,
            fps,
            size_bytes,
            size: format_bytes(size_bytes),
            thumb_url: format!("http://altwall.localhost/thumb/{thumb_file}"),
            cropped_thumb_url,
            crop: prefs.crop,
            chosen_h: prefs.chosen_h,
            chosen_fps: prefs.chosen_fps,
            applied: prefs.applied,
        });
    }

    if meta_dirty {
        if let Ok(json) = serde_json::to_string(&meta_cache) {
            let _ = fs::write(&meta_cache_path, json);
        }
    }

    out
}

/// Probes exact stored dimensions, anamorphic display dimensions, and FPS using Media Foundation.
pub fn probe_video_meta(path: &Path) -> Option<(u32, u32, u32, u32, u32)> {
    unsafe {
        let wide = to_wide(&path.to_string_lossy());
        let reader = MFCreateSourceReaderFromURL(PCWSTR(wide.as_ptr()), None).ok()?;
        let mt = reader
            .GetNativeMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, 0)
            .ok()?;

        let fs_packed = mt.GetUINT64(&MF_MT_FRAME_SIZE).ok()?;
        let stored_w = (fs_packed >> 32) as u32;
        let stored_h = (fs_packed & 0xFFFF_FFFF) as u32;
        if stored_w == 0 || stored_h == 0 {
            return None;
        }

        let mut disp_w = stored_w;
        let mut disp_h = match stored_h {
            1088 => 1080,
            2176 => 2160,
            _ => stored_h,
        };

        if let Ok(par_packed) = mt.GetUINT64(&MF_MT_PIXEL_ASPECT_RATIO) {
            let par_n = (par_packed >> 32) as u64;
            let par_d = (par_packed & 0xFFFF_FFFF) as u64;
            if par_n > 0 && par_d > 0 && par_n != par_d {
                // Compute true display width from PAR (e.g., 3840x2176 @ 645:272 -> 5160x2160)
                let scaled_w = ((stored_w as f64) * (par_n as f64) / (par_d as f64)).round() as u32;
                if scaled_w >= 64 && scaled_w <= 15360 {
                    disp_w = (scaled_w / 2) * 2;
                }
            }
        }

        let mut fps = 30u32;
        if let Ok(fr_packed) = mt.GetUINT64(&MF_MT_FRAME_RATE) {
            let fr_n = (fr_packed >> 32) as f64;
            let fr_d = (fr_packed & 0xFFFF_FFFF) as f64;
            if fr_d > 0.0 && fr_n > 0.0 {
                fps = (fr_n / fr_d).round().clamp(1.0, 240.0) as u32;
            }
        }

        if disp_h == 0 {
            disp_h = stored_h;
        }
        Some((stored_w, stored_h, disp_w, disp_h, fps))
    }
}

pub fn probe_image_size(path: &Path) -> Option<(u32, u32)> {
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let wide = to_wide(&path.to_string_lossy());
        let decoder = factory
            .CreateDecoderFromFilename(
                PCWSTR(wide.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let mut w = 0u32;
        let mut h = 0u32;
        frame.GetSize(&mut w, &mut h).ok()?;
        if w > 0 && h > 0 {
            Some((w, h))
        } else {
            None
        }
    }
}

/// Extracts a clean JPEG thumbnail for a video via Windows Shell IShellItemImageFactory,
/// trims baked-in black letterbox bars, and falls back to decoding a mid-video frame via
/// Media Foundation IMFSourceReader whenever the Shell thumbnail fails or is solid black.
pub fn extract_video_thumbnail_trimmed(video_path: &Path, out_jpg: &Path) -> Result<(), String> {
    if extract_video_thumb_shell(video_path, out_jpg).is_ok() {
        return Ok(());
    }
    extract_video_thumb_mf(video_path, out_jpg)
}

fn extract_video_thumb_shell(video_path: &Path, out_jpg: &Path) -> Result<(), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let wide = to_wide(&video_path.to_string_lossy());
        let shell_item: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None)
                .map_err(|e| format!("Shell item failed: {e}"))?;

        let hbm = shell_item
            .GetImage(
                SIZE { cx: 640, cy: 360 },
                SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK,
            )
            .or_else(|_| shell_item.GetImage(SIZE { cx: 640, cy: 360 }, SIIGBF_RESIZETOFIT))
            .map_err(|e| format!("GetImage failed: {e}"))?;

        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("WIC factory failed: {e}"))?;

        let wic_bmp = factory
            .CreateBitmapFromHBITMAP(hbm, None, WICBitmapIgnoreAlpha)
            .map_err(|e| {
                let _ = DeleteObject(HGDIOBJ(hbm.0));
                format!("CreateBitmapFromHBITMAP failed: {e}")
            })?;
        let _ = DeleteObject(HGDIOBJ(hbm.0));

        // Convert to 32bpp BGRA to inspect & trim baked-in black letterbox bars
        let conv = factory
            .CreateFormatConverter()
            .map_err(|e| format!("Converter failed: {e}"))?;
        conv.Initialize(
            &wic_bmp,
            &GUID_WICPixelFormat32bppBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
        .map_err(|e| format!("Converter init failed: {e}"))?;

        let mut w = 0u32;
        let mut h = 0u32;
        conv.GetSize(&mut w, &mut h)
            .map_err(|e| format!("GetSize failed: {e}"))?;

        let stride = w * 4;
        let mut pixels = vec![0u8; (stride * h) as usize];
        conv.CopyPixels(std::ptr::null(), stride, &mut pixels)
            .map_err(|e| format!("CopyPixels failed: {e}"))?;

        let (top, bot) = detect_black_letterbox_rows(&pixels, w, h);
        // Reject solid-black thumbnails (e.g. fade-in or screen recordings with dark intro)
        if is_mostly_black(&pixels, w, top, bot) {
            return Err("Shell thumbnail is mostly black".to_string());
        }

        let source: IWICBitmapSource = if top > 2 || bot + 2 < h {
            let crop_h = bot.saturating_sub(top).max(16);
            let clipper = factory
                .CreateBitmapClipper()
                .map_err(|e| format!("Clipper failed: {e}"))?;
            clipper
                .Initialize(
                    &conv,
                    &WICRect {
                        X: 0,
                        Y: top as i32,
                        Width: w as i32,
                        Height: crop_h as i32,
                    },
                )
                .map_err(|e| format!("Clipper init failed: {e}"))?;
            clipper.into()
        } else {
            conv.into()
        };

        save_wic_source_as_jpeg(&factory, &source, out_jpg)
    }
}

/// Decodes a real non-black video frame via Media Foundation IMFSourceReader (samples 15%, 35%, 55%, 5%).
fn extract_video_thumb_mf(video_path: &Path, out_jpg: &Path) -> Result<(), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        ensure_mf_started();

        let mut attrs_opt: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attrs_opt, 2).map_err(|e| format!("MFCreateAttributes: {e}"))?;
        let attrs = attrs_opt.ok_or_else(|| "Empty attrs".to_string())?;
        let _ = attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1);

        let wide = to_wide(&video_path.to_string_lossy());
        let reader = MFCreateSourceReaderFromURL(PCWSTR(wide.as_ptr()), &attrs)
            .map_err(|e| format!("MFCreateSourceReaderFromURL: {e}"))?;

        let mt = MFCreateMediaType().map_err(|e| format!("MFCreateMediaType: {e}"))?;
        mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .map_err(|e| format!("SetGUID major: {e}"))?;
        mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)
            .map_err(|e| format!("SetGUID RGB32: {e}"))?;
        reader
            .SetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, None, &mt)
            .map_err(|e| format!("SetCurrentMediaType: {e}"))?;

        let cur_mt = reader
            .GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32)
            .map_err(|e| format!("GetCurrentMediaType: {e}"))?;
        let fs_packed = cur_mt
            .GetUINT64(&MF_MT_FRAME_SIZE)
            .map_err(|e| format!("MF_MT_FRAME_SIZE: {e}"))?;
        let w = (fs_packed >> 32) as u32;
        let h = (fs_packed & 0xFFFF_FFFF) as u32;
        if w == 0 || h == 0 {
            return Err("Empty video frame size".to_string());
        }
        let default_stride = cur_mt
            .GetUINT32(&MF_MT_DEFAULT_STRIDE)
            .map(|v| v as i32)
            .unwrap_or((w * 4) as i32);

        let dur_100ns: i64 = reader
            .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
            .ok()
            .and_then(|pv| {
                u64::try_from(&pv)
                    .map(|v| v as i64)
                    .or_else(|_| i64::try_from(&pv))
                    .ok()
            })
            .unwrap_or(100_000_000); // fallback 10s

        let seek_points: [i64; 4] = if dur_100ns > 10_000_000 {
            [
                (dur_100ns * 15) / 100,
                (dur_100ns * 35) / 100,
                (dur_100ns * 55) / 100,
                (dur_100ns * 5) / 100,
            ]
        } else {
            [0, dur_100ns / 3, dur_100ns / 2, 0]
        };

        let mut best_bgra: Option<Vec<u8>> = None;

        for &pos in &seek_points {
            let pv = PROPVARIANT::from(pos);
            let _ = reader.SetCurrentPosition(&GUID::zeroed(), &pv);

            for _ in 0..8 {
                let mut stream_idx = 0u32;
                let mut flags = 0u32;
                let mut ts = 0i64;
                let mut sample_opt: Option<IMFSample> = None;
                if reader
                    .ReadSample(
                        MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                        0,
                        Some(&mut stream_idx),
                        Some(&mut flags),
                        Some(&mut ts),
                        Some(&mut sample_opt),
                    )
                    .is_err()
                {
                    break;
                }
                let Some(sample) = sample_opt else {
                    if (flags & 0x2) != 0 {
                        break; // EOS
                    }
                    continue;
                };
                if let Ok(buf) = sample.ConvertToContiguousBuffer() {
                    let mut ptr = std::ptr::null_mut();
                    let mut cur_len = 0u32;
                    if buf.Lock(&mut ptr, None, Some(&mut cur_len)).is_ok() {
                        let row_bytes = (w * 4) as usize;
                        let src_stride = default_stride.unsigned_abs() as usize;
                        let need = src_stride.saturating_mul(h as usize);
                        let mut out_bgra = vec![0u8; row_bytes * (h as usize)];
                        if !ptr.is_null() && (cur_len as usize) >= need && src_stride >= row_bytes {
                            let src = std::slice::from_raw_parts(ptr as *const u8, cur_len as usize);
                            let bottom_up = default_stride < 0;
                            for y in 0..(h as usize) {
                                let src_y = if bottom_up { (h as usize) - 1 - y } else { y };
                                let s_off = src_y * src_stride;
                                let d_off = y * row_bytes;
                                out_bgra[d_off..d_off + row_bytes]
                                    .copy_from_slice(&src[s_off..s_off + row_bytes]);
                            }
                        }
                        let _ = buf.Unlock();

                        let (top, bot) = detect_black_letterbox_rows(&out_bgra, w, h);
                        let dark = is_mostly_black(&out_bgra, w, top, bot);
                        best_bgra = Some(out_bgra);
                        if !dark {
                            break;
                        }
                    }
                }
                break;
            }
            if let Some(ref b) = best_bgra {
                let (top, bot) = detect_black_letterbox_rows(b, w, h);
                if !is_mostly_black(b, w, top, bot) {
                    break;
                }
            }
        }

        let pixels = best_bgra.ok_or_else(|| "No video frame decoded".to_string())?;
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("WIC factory: {e}"))?;
        let bmp = factory
            .CreateBitmapFromMemory(w, h, &GUID_WICPixelFormat32bppBGRA, w * 4, &pixels)
            .map_err(|e| format!("CreateBitmapFromMemory: {e}"))?;

        let (top, bot) = detect_black_letterbox_rows(&pixels, w, h);
        let cropped: IWICBitmapSource = if top > 2 || bot + 2 < h {
            let crop_h = bot.saturating_sub(top).max(16);
            let clipper = factory
                .CreateBitmapClipper()
                .map_err(|e| format!("Clipper: {e}"))?;
            clipper
                .Initialize(
                    &bmp,
                    &WICRect {
                        X: 0,
                        Y: top as i32,
                        Width: w as i32,
                        Height: crop_h as i32,
                    },
                )
                .map_err(|e| format!("Clipper init: {e}"))?;
            clipper.into()
        } else {
            bmp.into()
        };

        let mut cw = 0u32;
        let mut ch = 0u32;
        let _ = cropped.GetSize(&mut cw, &mut ch);
        let final_src: IWICBitmapSource = if cw > 640 {
            let dst_h = ((ch as f64) * 640.0 / (cw as f64)).round().max(1.0) as u32;
            let scaler = factory
                .CreateBitmapScaler()
                .map_err(|e| format!("Scaler: {e}"))?;
            scaler
                .Initialize(&cropped, 640, dst_h, WICBitmapInterpolationModeFant)
                .map_err(|e| format!("Scaler init: {e}"))?;
            scaler.into()
        } else {
            cropped
        };

        save_wic_source_as_jpeg(&factory, &final_src, out_jpg)
    }
}

fn is_mostly_black(bgra: &[u8], w: u32, top: u32, bot: u32) -> bool {
    if w == 0 || bot <= top {
        return true;
    }
    let step_x = (w / 32).max(1) as usize;
    let step_y = ((bot - top) / 24).max(1);
    let mut sum_luma = 0f64;
    let mut non_black = 0u32;
    let mut total = 0u32;

    let mut y = top;
    while y < bot {
        let row_off = (y * w * 4) as usize;
        let mut x = 0usize;
        while x < w as usize {
            let i = row_off + x * 4;
            if i + 2 < bgra.len() {
                let luma = 0.114 * (bgra[i] as f64)
                    + 0.587 * (bgra[i + 1] as f64)
                    + 0.299 * (bgra[i + 2] as f64);
                sum_luma += luma;
                if luma > 18.0 {
                    non_black += 1;
                }
                total += 1;
            }
            x += step_x;
        }
        y += step_y;
    }
    if total == 0 {
        return true;
    }
    let avg = sum_luma / (total as f64);
    let ratio = (non_black as f64) / (total as f64);
    avg < 11.0 && ratio < 0.05
}

fn detect_black_letterbox_rows(bgra: &[u8], w: u32, h: u32) -> (u32, u32) {
    let row_is_black = |y: u32| -> bool {
        let row_off = (y * w * 4) as usize;
        let step = (w / 48).max(1) as usize;
        let mut x = 0usize;
        while x < w as usize {
            let i = row_off + x * 4;
            if i + 2 < bgra.len() && (bgra[i] > 14 || bgra[i + 1] > 14 || bgra[i + 2] > 14) {
                return false;
            }
            x += step;
        }
        true
    };

    let mut top = 0u32;
    while top < h / 3 && row_is_black(top) {
        top += 1;
    }
    let mut bot = h;
    while bot > (h * 2) / 3 && row_is_black(bot - 1) {
        bot -= 1;
    }
    if bot <= top + 16 {
        (0, h)
    } else {
        (top, bot)
    }
}

pub fn extract_image_thumbnail(image_path: &Path, out_jpg: &Path) -> Result<(), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("WIC factory: {e}"))?;
        let wide = to_wide(&image_path.to_string_lossy());
        let decoder = factory
            .CreateDecoderFromFilename(
                PCWSTR(wide.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .map_err(|e| format!("Decoder: {e}"))?;
        let frame = decoder.GetFrame(0).map_err(|e| format!("Frame: {e}"))?;

        let mut w = 0u32;
        let mut h = 0u32;
        frame.GetSize(&mut w, &mut h).map_err(|e| format!("Size: {e}"))?;

        let max_w = 640u32;
        let source: IWICBitmapSource = if w > max_w {
            let dst_h = ((h as f64) * (max_w as f64) / (w as f64)).round().max(1.0) as u32;
            let scaler = factory
                .CreateBitmapScaler()
                .map_err(|e| format!("Scaler: {e}"))?;
            scaler
                .Initialize(&frame, max_w, dst_h, WICBitmapInterpolationModeFant)
                .map_err(|e| format!("Scaler init: {e}"))?;
            scaler.into()
        } else {
            frame.into()
        };

        save_wic_source_as_jpeg(&factory, &source, out_jpg)
    }
}

/// Generates a cropped JPEG thumbnail matching the exact user crop (Rasio or Manual)
/// so Active, Collection, Taskbar preview, and Instant Frame display the exact cropped frame.
pub fn generate_cropped_jpeg(
    src_jpg: &Path,
    crop: &CropSpec,
    screen_ar: f32,
    out_jpg: &Path,
) -> Result<(), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("WIC factory: {e}"))?;
        let wide = to_wide(&src_jpg.to_string_lossy());
        let decoder = factory
            .CreateDecoderFromFilename(
                PCWSTR(wide.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .map_err(|e| format!("Decoder: {e}"))?;
        let frame = decoder.GetFrame(0).map_err(|e| format!("Frame: {e}"))?;
        let mut w = 0u32;
        let mut h = 0u32;
        frame.GetSize(&mut w, &mut h).map_err(|e| format!("Size: {e}"))?;
        if w == 0 || h == 0 {
            return Err("Empty source image".to_string());
        }

        let src_ar = (w as f32) / (h as f32);
        let (nx, ny, nrw, nrh) = crop.screen_fill_rect(src_ar, screen_ar);
        let cx = ((nx * w as f32).round() as i32).clamp(0, (w - 1) as i32);
        let cy = ((ny * h as f32).round() as i32).clamp(0, (h - 1) as i32);
        let cw = ((nrw * w as f32).round() as i32).clamp(8, w as i32 - cx);
        let ch = ((nrh * h as f32).round() as i32).clamp(8, h as i32 - cy);

        let clipper = factory
            .CreateBitmapClipper()
            .map_err(|e| format!("Clipper: {e}"))?;
        clipper
            .Initialize(
                &frame,
                &WICRect {
                    X: cx,
                    Y: cy,
                    Width: cw,
                    Height: ch,
                },
            )
            .map_err(|e| format!("Clipper init: {e}"))?;

        save_wic_source_as_jpeg(&factory, &clipper.into(), out_jpg)
    }
}

pub fn save_wic_source_as_jpeg(
    factory: &IWICImagingFactory,
    source: &IWICBitmapSource,
    out_jpg: &Path,
) -> Result<(), String> {
    unsafe {
        let mut w = 0u32;
        let mut h = 0u32;
        source
            .GetSize(&mut w, &mut h)
            .map_err(|e| format!("Source GetSize: {e}"))?;

        let conv = factory
            .CreateFormatConverter()
            .map_err(|e| format!("FormatConverter: {e}"))?;
        conv.Initialize(
            source,
            &GUID_WICPixelFormat24bppBGR,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
        .map_err(|e| format!("FormatConverter init: {e}"))?;

        let stream = factory
            .CreateStream()
            .map_err(|e| format!("CreateStream: {e}"))?;
        let wide_out = to_wide(&out_jpg.to_string_lossy());
        stream
            .InitializeFromFilename(PCWSTR(wide_out.as_ptr()), GENERIC_WRITE.0)
            .map_err(|e| format!("Stream open: {e}"))?;

        let encoder = factory
            .CreateEncoder(&GUID_ContainerFormatJpeg, std::ptr::null())
            .map_err(|e| format!("CreateEncoder: {e}"))?;
        encoder
            .Initialize(&stream, WICBitmapEncoderNoCache)
            .map_err(|e| format!("Encoder init: {e}"))?;

        let mut frame = None;
        encoder
            .CreateNewFrame(&mut frame, std::ptr::null_mut())
            .map_err(|e| format!("CreateNewFrame: {e}"))?;
        let frame = frame.ok_or_else(|| "Empty encoder frame".to_string())?;
        frame
            .Initialize(None)
            .map_err(|e| format!("Frame init: {e}"))?;
        frame
            .SetSize(w, h)
            .map_err(|e| format!("Frame SetSize: {e}"))?;
        let mut fmt = GUID_WICPixelFormat24bppBGR;
        frame
            .SetPixelFormat(&mut fmt)
            .map_err(|e| format!("SetPixelFormat: {e}"))?;
        frame
            .WriteSource(&conv, std::ptr::null())
            .map_err(|e| format!("WriteSource: {e}"))?;
        frame.Commit().map_err(|e| format!("Frame Commit: {e}"))?;
        encoder
            .Commit()
            .map_err(|e| format!("Encoder Commit: {e}"))?;
        Ok(())
    }
}
