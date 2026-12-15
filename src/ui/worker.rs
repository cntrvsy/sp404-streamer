//! Background worker and SD poller executing all blocking I/O, audio decoding,
//! slicing, clipboard reads, and disk exports off the TUI render/input thread.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use parking_lot::RwLock;
use tracing::{error, warn};

use crate::audio::PreviewPlayer;
use crate::oled_studio::{
    GrayFrame, MAX_SCREENSAVER_FRAMES, MonoFrame, OledExportTarget, export_oled_pack_to_dir,
    image_to_gray_frame, load_frames_from_path,
};
use crate::sample_crate::conformer::{
    ConformerError, DecodedAudio, decode_audio_file, stage_audio_file,
};
use crate::sample_crate::model::{ConformOptions, SdCardInfo, StagedSample};
use crate::sample_crate::sd_detector::{
    SdDetectionStatus, build_sd_info, detect_sd_card_full, mount_block_device, resolve_import_path,
    safe_eject,
};
use crate::sample_crate::slicer::{
    ChopMode, compute_slice_frames, export_chopped_slices, slice_frames_to_ratios,
};

/// Log severity level for the durable in-app Event Log modal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Success,
    Warn,
    Error,
}

/// Side-effect commands dispatched from TEA state transitions to background worker threads.
pub enum UiEffect {
    ScanSd,
    MountSd(String),
    EjectSd {
        mount: PathBuf,
        dev: Option<String>,
    },
    SelectSdFolder(PathBuf),
    IngestAudioPaths {
        paths: Vec<PathBuf>,
        max_name_len: usize,
    },
    DecodeAndAudition {
        path: PathBuf,
        seek_ratio: Option<f32>,
    },
    ComputeSlices {
        request_id: u64,
        path: PathBuf,
        slice_count: usize,
        even_grid: bool,
        sensitivity: f32,
    },
    ExportChoppedSlices {
        path: PathBuf,
        base_name: String,
        dest_dir: PathBuf,
        slice_count: usize,
        even_grid: bool,
        sensitivity: f32,
        options: ConformOptions,
    },
    LoadOledFile(PathBuf),
    PasteOledClipboard,
    SyncOledToSd {
        frames: Vec<MonoFrame>,
        picture_dir: PathBuf,
        target: OledExportTarget,
        project_name: String,
    },
    ExportOledToDir {
        frames: Vec<MonoFrame>,
        dir: PathBuf,
        target: OledExportTarget,
    },
    PickNativeAudioFiles {
        start_dir: PathBuf,
        max_name_len: usize,
    },
    PickNativeAudioFolder {
        start_dir: PathBuf,
        max_name_len: usize,
    },
}

/// Asynchronous results streamed back from background workers into the TUI state loop.
pub enum WorkerEvent {
    SdScanned(SdDetectionStatus),
    SdMounted {
        info: Option<SdCardInfo>,
        message: String,
        is_err: bool,
    },
    SdEjected {
        message: String,
        is_err: bool,
    },
    SdFolderSelected(Option<SdCardInfo>, String),
    AudioIngestStarted(usize),
    SampleStaged {
        sample: StagedSample,
        suggested_kit: Option<String>,
    },
    AudioIngestFinished {
        added: usize,
    },
    SlicesComputed {
        request_id: u64,
        path: PathBuf,
        slice_frames: Vec<usize>,
        slice_ratios: Vec<f32>,
    },
    OledLoaded {
        source_label: String,
        gray_frames: Vec<GrayFrame>,
    },
    OledSyncFinished {
        message: String,
        is_err: bool,
        show_guide: bool,
    },
    Log {
        level: LogLevel,
        message: String,
    },
}

pub struct UiWorker {
    tx: Sender<UiEffect>,
    rx: Receiver<WorkerEvent>,
}

impl UiWorker {
    pub fn start(
        decoded_cache: Arc<RwLock<HashMap<PathBuf, DecodedAudio>>>,
        preview_player: PreviewPlayer,
    ) -> io::Result<Self> {
        let (effect_tx, effect_rx) = mpsc::channel::<UiEffect>();
        let (event_tx, event_rx) = mpsc::channel::<WorkerEvent>();

        // 1. Dedicated SD Poller Thread (non-blocking periodic lsblk/statvfs scan)
        let sd_event_tx = event_tx.clone();
        thread::Builder::new()
            .name("sp404-sd-poller".into())
            .spawn(move || {
                loop {
                    let status = detect_sd_card_full();
                    if sd_event_tx.send(WorkerEvent::SdScanned(status)).is_err() {
                        break;
                    }
                    thread::sleep(Duration::from_secs(2));
                }
            })?;

        // 2. Main UI Side-Effect Worker Thread
        thread::Builder::new()
            .name("sp404-ui-worker".into())
            .spawn(move || {
                while let Ok(effect) = effect_rx.recv() {
                    handle_effect(effect, &decoded_cache, &preview_player, &event_tx);
                }
            })?;

        Ok(Self {
            tx: effect_tx,
            rx: event_rx,
        })
    }

    #[cfg(test)]
    pub fn disconnected_for_test() -> Self {
        let (tx, _rx) = mpsc::channel();
        let (_ev_tx, rx) = mpsc::channel();
        Self { tx, rx }
    }

    pub fn send(&self, effect: UiEffect) {
        let _ = self.tx.send(effect);
    }

    pub fn try_recv(&self) -> Option<WorkerEvent> {
        self.rx.try_recv().ok()
    }
}

fn handle_effect(
    effect: UiEffect,
    decoded_cache: &Arc<RwLock<HashMap<PathBuf, DecodedAudio>>>,
    preview_player: &PreviewPlayer,
    event_tx: &Sender<WorkerEvent>,
) {
    match effect {
        UiEffect::ScanSd => {
            let status = detect_sd_card_full();
            let _ = event_tx.send(WorkerEvent::SdScanned(status));
        }
        UiEffect::MountSd(dev) => match mount_block_device(&dev) {
            Ok(mount_path) => {
                let import_path = resolve_import_path(&mount_path);
                let info = build_sd_info(&mount_path, &import_path, Some(&dev));
                let _ = event_tx.send(WorkerEvent::SdMounted {
                    info,
                    message: "SD Card mounted successfully.".to_string(),
                    is_err: false,
                });
            }
            Err(e) => {
                let _ = event_tx.send(WorkerEvent::SdMounted {
                    info: None,
                    message: format!("Failed to mount {dev}: {e}"),
                    is_err: true,
                });
            }
        },
        UiEffect::EjectSd { mount, dev } => match safe_eject(&mount, dev.as_deref()) {
            Ok(()) => {
                let _ = event_tx.send(WorkerEvent::SdEjected {
                    message: "SD Card safely unmounted.".to_string(),
                    is_err: false,
                });
                let _ = event_tx.send(WorkerEvent::SdScanned(detect_sd_card_full()));
            }
            Err(err) => {
                let _ = event_tx.send(WorkerEvent::SdEjected {
                    message: format!("Eject failed: {err}"),
                    is_err: true,
                });
            }
        },
        UiEffect::SelectSdFolder(path) => {
            let import_path = resolve_import_path(&path);
            let info = build_sd_info(&path, &import_path, None);
            let _ = event_tx.send(WorkerEvent::SdFolderSelected(
                info,
                format!("SD target folder set: {}", path.display()),
            ));
        }
        UiEffect::IngestAudioPaths {
            paths,
            max_name_len,
        } => {
            ingest_audio_paths_worker(&paths, max_name_len, event_tx);
        }
        UiEffect::DecodeAndAudition { path, seek_ratio } => {
            match ensure_decoded_cached(&path, decoded_cache) {
                Ok(audio) => {
                    if !audio.samples.is_empty() && !audio.samples[0].is_empty() {
                        match seek_ratio {
                            Some(ratio) => preview_player.play_at(audio, ratio),
                            None => preview_player.play(audio),
                        }
                    }
                }
                Err(e) => {
                    let _ = event_tx.send(WorkerEvent::Log {
                        level: LogLevel::Error,
                        message: format!("Failed to decode {}: {e}", path.display()),
                    });
                }
            }
        }
        UiEffect::ComputeSlices {
            request_id,
            path,
            slice_count,
            even_grid,
            sensitivity,
        } => match ensure_decoded_cached(&path, decoded_cache) {
            Ok(decoded) => {
                let mode = if even_grid {
                    ChopMode::EvenGrid
                } else {
                    ChopMode::Transient { sensitivity }
                };
                let slice_frames = compute_slice_frames(&decoded, slice_count, mode);
                let slice_ratios = slice_frames_to_ratios(&decoded, &slice_frames);
                let _ = event_tx.send(WorkerEvent::SlicesComputed {
                    request_id,
                    path,
                    slice_frames,
                    slice_ratios,
                });
            }
            Err(e) => {
                let _ = event_tx.send(WorkerEvent::Log {
                    level: LogLevel::Error,
                    message: format!("Failed to slice {}: {e}", path.display()),
                });
            }
        },
        UiEffect::ExportChoppedSlices {
            path,
            base_name,
            dest_dir,
            slice_count,
            even_grid,
            sensitivity,
            options,
        } => {
            let decoded = match ensure_decoded_cached(&path, decoded_cache) {
                Ok(audio) => audio,
                Err(e) => {
                    let _ = event_tx.send(WorkerEvent::Log {
                        level: LogLevel::Error,
                        message: format!("Failed to decode {base_name} for slicing: {e}"),
                    });
                    return;
                }
            };
            let mode = if even_grid {
                ChopMode::EvenGrid
            } else {
                ChopMode::Transient { sensitivity }
            };
            let slice_frames = compute_slice_frames(&decoded, slice_count, mode);
            match export_chopped_slices(&decoded, &slice_frames, &base_name, &dest_dir, &options) {
                Ok(written) => {
                    let _ = event_tx.send(WorkerEvent::Log {
                        level: LogLevel::Success,
                        message: format!(
                            "Exported {} slices to {}",
                            written.len(),
                            dest_dir.display()
                        ),
                    });
                }
                Err(e) => {
                    let _ = event_tx.send(WorkerEvent::Log {
                        level: LogLevel::Error,
                        message: format!("Auto-chop export error: {e}"),
                    });
                }
            }
        }
        UiEffect::LoadOledFile(path) => {
            load_oled_path_worker(&path, event_tx);
        }
        UiEffect::PasteOledClipboard => {
            paste_oled_clipboard_worker(event_tx);
        }
        UiEffect::SyncOledToSd {
            frames,
            picture_dir,
            target,
            project_name,
        } => match export_oled_pack_to_dir(&frames, &picture_dir, target) {
            Ok(files) => {
                let _ = event_tx.send(WorkerEvent::OledSyncFinished {
                    message: format!("Synced {} BMPs to {project_name}/PICTURE/", files.len()),
                    is_err: false,
                    show_guide: true,
                });
            }
            Err(e) => {
                let _ = event_tx.send(WorkerEvent::OledSyncFinished {
                    message: format!("SD Sync error: {e}"),
                    is_err: true,
                    show_guide: false,
                });
            }
        },
        UiEffect::ExportOledToDir {
            frames,
            dir,
            target,
        } => match export_oled_pack_to_dir(&frames, &dir, target) {
            Ok(files) => {
                let _ = event_tx.send(WorkerEvent::OledSyncFinished {
                    message: format!("Exported {} BMPs to {}", files.len(), dir.display()),
                    is_err: false,
                    show_guide: false,
                });
            }
            Err(e) => {
                let _ = event_tx.send(WorkerEvent::OledSyncFinished {
                    message: format!("Export error: {e}"),
                    is_err: true,
                    show_guide: false,
                });
            }
        },
        UiEffect::PickNativeAudioFiles {
            start_dir,
            max_name_len,
        } => match pick_native_paths(&start_dir, NativePickMode::AudioFiles) {
            Ok(paths) if !paths.is_empty() => {
                ingest_audio_paths_worker(&paths, max_name_len, event_tx);
            }
            Ok(_) => {}
            Err(msg) => {
                let _ = event_tx.send(WorkerEvent::Log {
                    level: LogLevel::Warn,
                    message: msg,
                });
            }
        },
        UiEffect::PickNativeAudioFolder {
            start_dir,
            max_name_len,
        } => match pick_native_paths(&start_dir, NativePickMode::Directory) {
            Ok(paths) if !paths.is_empty() => {
                ingest_audio_paths_worker(&paths, max_name_len, event_tx);
            }
            Ok(_) => {}
            Err(msg) => {
                let _ = event_tx.send(WorkerEvent::Log {
                    level: LogLevel::Warn,
                    message: msg,
                });
            }
        },
    }
}

fn ensure_decoded_cached(
    path: &Path,
    cache: &Arc<RwLock<HashMap<PathBuf, DecodedAudio>>>,
) -> Result<DecodedAudio, ConformerError> {
    if let Some(cached) = cache.read().get(path).cloned() {
        return Ok(cached);
    }
    match decode_audio_file(path) {
        Ok(decoded) => {
            cache.write().insert(path.to_path_buf(), decoded.clone());
            Ok(decoded)
        }
        Err(e) => {
            error!("Failed to decode sample {}: {e}", path.display());
            Err(e)
        }
    }
}

fn collect_audio_files_recursive(dir: &Path, out: &mut Vec<PathBuf>) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                collect_audio_files_recursive(&p, out);
            } else if is_supported_audio_extension(&p) {
                out.push(p);
            }
        }
    }
}

fn ingest_audio_paths_worker(
    paths: &[PathBuf],
    max_name_len: usize,
    event_tx: &Sender<WorkerEvent>,
) {
    let mut expanded: Vec<(PathBuf, Option<String>)> = Vec::new();
    for path in paths {
        if path.is_dir() {
            let suggested_kit = path
                .file_name()
                .and_then(|n| n.to_str())
                .map(ToString::to_string);
            let mut dir_files = Vec::new();
            collect_audio_files_recursive(path, &mut dir_files);
            dir_files.sort();
            for (idx, f) in dir_files.into_iter().enumerate() {
                let kit_hint = if idx == 0 {
                    suggested_kit.clone()
                } else {
                    None
                };
                expanded.push((f, kit_hint));
            }
        } else if is_supported_audio_extension(path) {
            expanded.push((path.clone(), None));
        }
    }

    if expanded.is_empty() {
        return;
    }

    let _ = event_tx.send(WorkerEvent::AudioIngestStarted(expanded.len()));
    let mut added = 0usize;
    for (file_path, suggested_kit) in expanded {
        match stage_audio_file(&file_path, max_name_len) {
            Ok(sample) => {
                added += 1;
                let _ = event_tx.send(WorkerEvent::SampleStaged {
                    sample,
                    suggested_kit,
                });
            }
            Err(e) => {
                warn!("Failed to stage {}: {e}", file_path.display());
                let _ = event_tx.send(WorkerEvent::Log {
                    level: LogLevel::Warn,
                    message: format!("Skipped {}: {e}", file_path.display()),
                });
            }
        }
    }
    let _ = event_tx.send(WorkerEvent::AudioIngestFinished { added });
}

fn load_oled_path_worker(path: &Path, event_tx: &Sender<WorkerEvent>) {
    match load_frames_from_path(path) {
        Ok(frames) => {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("image")
                .to_string();
            let count = frames.len();
            let _ = event_tx.send(WorkerEvent::OledLoaded {
                source_label: name.clone(),
                gray_frames: frames,
            });
            let _ = event_tx.send(WorkerEvent::Log {
                level: LogLevel::Success,
                message: format!("Loaded OLED source {name} ({count} frames)"),
            });
        }
        Err(e) => {
            let _ = event_tx.send(WorkerEvent::OledSyncFinished {
                message: format!("Failed to decode image: {e}"),
                is_err: true,
                show_guide: false,
            });
        }
    }
}

fn paste_oled_clipboard_worker(event_tx: &Sender<WorkerEvent>) {
    let Ok(mut clipboard) = arboard::Clipboard::new() else {
        let _ = event_tx.send(WorkerEvent::OledSyncFinished {
            message: "Clipboard unavailable on this session".to_string(),
            is_err: true,
            show_guide: false,
        });
        return;
    };

    if let Ok(img_data) = clipboard.get_image()
        && let Some(rgba) = image::RgbaImage::from_raw(
            img_data.width as u32,
            img_data.height as u32,
            img_data.bytes.into_owned(),
        )
    {
        let dyn_img = image::DynamicImage::ImageRgba8(rgba);
        let frame = image_to_gray_frame(&dyn_img);
        let _ = event_tx.send(WorkerEvent::OledLoaded {
            source_label: "Clipboard Image".to_string(),
            gray_frames: vec![frame; MAX_SCREENSAVER_FRAMES],
        });
        let _ = event_tx.send(WorkerEvent::Log {
            level: LogLevel::Success,
            message: "Loaded image from clipboard (128×64)".to_string(),
        });
        return;
    }

    if let Ok(text) = clipboard.get_text() {
        let trimmed = text.trim().trim_start_matches("file://");
        let path = PathBuf::from(trimmed);
        if path.is_file() {
            load_oled_path_worker(&path, event_tx);
            return;
        }
    }

    let _ = event_tx.send(WorkerEvent::OledSyncFinished {
        message: "No image or valid file path found in clipboard".to_string(),
        is_err: true,
        show_guide: false,
    });
}

const AUDIO_EXTENSIONS: &[&str] = &[
    "wav", "mp3", "flac", "aif", "aiff", "ogg", "opus", "m4a", "aac",
];

pub fn is_supported_audio_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            AUDIO_EXTENSIONS
                .iter()
                .any(|allowed| ext.eq_ignore_ascii_case(allowed))
        })
}

#[derive(Debug, Clone, Copy)]
enum NativePickMode {
    AudioFiles,
    Directory,
}

fn pick_native_paths(start_dir: &Path, mode: NativePickMode) -> Result<Vec<PathBuf>, String> {
    let start_arg = format!("{}/", start_dir.display());
    let mut zenity = std::process::Command::new("zenity");
    zenity
        .arg("--file-selection")
        .arg("--filename")
        .arg(&start_arg);
    match mode {
        NativePickMode::AudioFiles => {
            zenity
                .args(["--title=Select Audio Samples", "--multiple", "--separator=\n"])
                .arg("--file-filter=Audio | *.wav *.mp3 *.flac *.aif *.aiff *.ogg *.opus *.m4a *.aac");
        }
        NativePickMode::Directory => {
            zenity.args(["--title=Select Folder", "--directory"]);
        }
    }

    if let Ok(output) = zenity.output() {
        if !output.status.success() {
            return Ok(Vec::new());
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Ok(stdout
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .collect());
    }

    let mut kdialog = std::process::Command::new("kdialog");
    match mode {
        NativePickMode::AudioFiles => {
            kdialog
                .args(["--getopenfilename", &start_arg])
                .arg("*.wav *.mp3 *.flac *.aif *.aiff *.ogg *.opus *.m4a *.aac | Audio")
                .args(["--multiple", "--separate-output"]);
        }
        NativePickMode::Directory => {
            kdialog.args(["--getexistingdirectory", &start_arg]);
        }
    }

    match kdialog.output() {
        Ok(output) => {
            if !output.status.success() {
                return Ok(Vec::new());
            }
            let stdout = String::from_utf8_lossy(&output.stdout);
            Ok(stdout
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .collect())
        }
        Err(_) => Err("Neither zenity nor kdialog found; use the built-in TUI browser".to_string()),
    }
}
