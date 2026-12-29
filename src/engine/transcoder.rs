use crate::core::config::CropSpec;
use crate::core::library::{generate_cropped_jpeg, probe_video_meta, stable_id};
use crate::core::paths::AppPaths;
use std::path::{Path, PathBuf};
use windows::core::HSTRING;
use windows::Media::MediaProperties::{MediaEncodingProfile, VideoEncodingQuality};
use windows::Media::Transcoding::MediaTranscoder;
use windows::Storage::{CreationCollisionOption, StorageFile, StorageFolder};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

/// Resolves the playable video path for the given source and optional lower resolution tier (`chosen_h`)
/// and/or lower framerate cap (`chosen_fps`).
/// - Cropping is performed **instantaneously in hardware on the GPU** via EVR `SetVideoSourceRect`,
///   so changing crop/ratio/zoom/manual bounds NEVER re-encodes the video, takes ~0.05s, and uses 0 disk cache!
/// - Only when the user explicitly selects a lower resolution (`chosen_h > 0`) or lower FPS (`chosen_fps > 0`)
///   do we transcode once on a dedicated MTA thread into private `cache/media/` (reused across all future crop edits).
pub fn prepare_video_for_playback(
    paths: &AppPaths,
    src_path: &Path,
    _crop: &CropSpec,
    chosen_h: u32,
    chosen_fps: u32,
    _screen_ar: f32,
) -> Result<PathBuf, String> {
    if chosen_h == 0 && chosen_fps == 0 {
        return Ok(src_path.to_path_buf());
    }

    let (_stored_w, _stored_h, disp_w, disp_h, src_fps) =
        probe_video_meta(src_path).unwrap_or((1920, 1080, 1920, 1080, 60));

    let want_res = chosen_h > 0 && chosen_h < disp_h;
    let want_fps = chosen_fps > 0 && chosen_fps < src_fps;
    if !want_res && !want_fps {
        return Ok(src_path.to_path_buf());
    }

    let target_h = ((if want_res { chosen_h } else { disp_h }) & !1).max(144);
    let target_fps = (if want_fps { chosen_fps } else { src_fps }).clamp(15, 120);

    let cache_key = format!(
        "scale|{}|{}p|{}fps",
        src_path.to_string_lossy().to_lowercase(),
        target_h,
        target_fps
    );
    let hash = stable_id(&cache_key);
    let out_name = format!("alt_{hash}_{target_h}p_{target_fps}fps.mp4");
    let out_path = paths.media_cache_dir.join(&out_name);
    if out_path.exists()
        && std::fs::metadata(&out_path)
            .map(|m| m.len() > 16_384)
            .unwrap_or(false)
    {
        return Ok(out_path);
    }

    paths.ensure_dirs();

    let src_ar = (disp_w as f32) / (disp_h as f32).max(1.0);
    let target_w = (((target_h as f32 * src_ar).round() as u32) & !1).max(144);

    // Run WinRT MediaTranscoder on a clean MTA thread (calling .get() on STA deadlocks WinRT!)
    let src_owned = src_path.to_path_buf();
    let cache_dir = paths.media_cache_dir.clone();
    let out_name_owned = out_name.clone();
    let out_path_clone = out_path.clone();

    std::thread::spawn(move || {
        unsafe {
            let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            let res = run_mta_downscale(
                &src_owned,
                &cache_dir,
                &out_name_owned,
                &out_path_clone,
                target_w,
                target_h,
                target_fps,
            );
            if hr.is_ok() {
                CoUninitialize();
            }
            res
        }
    })
    .join()
    .map_err(|_| "Video downscale thread panicked".to_string())?
}

fn run_mta_downscale(
    src_path: &Path,
    cache_dir: &Path,
    out_name: &str,
    out_path: &Path,
    target_w: u32,
    target_h: u32,
    fps: u32,
) -> Result<PathBuf, String> {
    let src_file = StorageFile::GetFileFromPathAsync(&HSTRING::from(
        src_path.to_string_lossy().as_ref(),
    ))
    .map_err(|e| format!("Open src file: {e}"))?
    .get()
    .map_err(|e| format!("Get src file: {e}"))?;

    let dst_folder = StorageFolder::GetFolderFromPathAsync(&HSTRING::from(
        cache_dir.to_string_lossy().as_ref(),
    ))
    .map_err(|e| format!("Open cache folder: {e}"))?
    .get()
    .map_err(|e| format!("Get cache folder: {e}"))?;

    let dst_file = dst_folder
        .CreateFileAsync(
            &HSTRING::from(out_name),
            CreationCollisionOption::ReplaceExisting,
        )
        .map_err(|e| format!("Create out file: {e}"))?
        .get()
        .map_err(|e| format!("Get out file: {e}"))?;

    let quality = if target_h >= 2160 {
        VideoEncodingQuality::Uhd2160p
    } else if target_h >= 1080 {
        VideoEncodingQuality::HD1080p
    } else {
        VideoEncodingQuality::HD720p
    };

    let profile =
        MediaEncodingProfile::CreateMp4(quality).map_err(|e| format!("CreateMp4 profile: {e}"))?;
    if let Ok(vp) = profile.Video() {
        let _ = vp.SetWidth(target_w);
        let _ = vp.SetHeight(target_h);
        if let Ok(fr) = vp.FrameRate() {
            let _ = fr.SetNumerator(fps.clamp(15, 120));
            let _ = fr.SetDenominator(1);
        }
        let bitrate: u32 = match target_h {
            h if h >= 4320 => 45_000_000,
            h if h >= 2160 => 24_000_000,
            h if h >= 1440 => 14_000_000,
            h if h >= 1080 => 10_000_000,
            h if h >= 720 => 5_000_000,
            _ => 2_500_000,
        };
        let _ = vp.SetBitrate(bitrate);
    }

    let transcoder = MediaTranscoder::new().map_err(|e| format!("MediaTranscoder::new: {e}"))?;
    let _ = transcoder.SetHardwareAccelerationEnabled(true);

    let prep = transcoder
        .PrepareFileTranscodeAsync(&src_file, &dst_file, &profile)
        .map_err(|e| format!("PrepareFileTranscodeAsync: {e}"))?
        .get()
        .map_err(|e| format!("Prepare result: {e}"))?;

    if !prep.CanTranscode().unwrap_or(false) {
        let reason = prep.FailureReason().ok();
        let _ = std::fs::remove_file(out_path);
        return Err(format!("Cannot downscale video: {reason:?}"));
    }

    prep.TranscodeAsync()
        .map_err(|e| format!("TranscodeAsync: {e}"))?
        .get()
        .map_err(|e| {
            let _ = std::fs::remove_file(out_path);
            format!("Transcode execution: {e}")
        })?;

    Ok(out_path.to_path_buf())
}

/// Prepares a cropped static image inside `cache/media/` when the user crops a PNG/JPG/WEBP.
pub fn prepare_image_for_playback(
    paths: &AppPaths,
    src_path: &Path,
    crop: &CropSpec,
    screen_ar: f32,
) -> Result<PathBuf, String> {
    if crop.is_full_frame() {
        return Ok(src_path.to_path_buf());
    }
    let key = format!(
        "img|{}|{}|{}|{:.3}|{:.3}|{:.3}|{:.3}|{:.3}|{:.3}|{:.3}",
        src_path.to_string_lossy().to_lowercase(),
        crop.mode,
        crop.ratio,
        crop.zoom,
        crop.cx,
        crop.cy,
        crop.x,
        crop.y,
        crop.w,
        crop.h
    );
    let out_path = paths
        .media_cache_dir
        .join(format!("img_{}.jpg", stable_id(&key)));
    generate_cropped_jpeg(src_path, crop, screen_ar, &out_path)?;
    Ok(out_path)
}
