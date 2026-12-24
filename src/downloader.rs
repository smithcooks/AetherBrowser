//! Plexo-inspired multi-stream HTTP/HTTPS segmented downloader.
//!
//! Splits range-capable downloads into concurrent byte-range chunks with
//! idle-stream tail-splitting (hedging), direct offset writes, pause/resume,
//! proxy routing (HTTP / SOCKS5 / Tor), and zero-trace Shred cleanup.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use ureq::{Agent, Proxy, ResponseExt};

use crate::store::DownloadStatus;

pub const DEFAULT_DOWNLOAD_STREAMS: usize = 8;
pub const MAX_DOWNLOAD_STREAMS: usize = 16;
pub const MIN_SPLIT_SIZE_BYTES: u64 = 256 * 1024;
const MIN_CHUNK_SIZE_BYTES: u64 = 256 * 1024;
const TELEMETRY_BAR_COUNT: usize = 16;
const READ_BUFFER_BYTES: usize = 32 * 1024;
const STEAL_MIN_REMAINING_BYTES: u64 = 256 * 1024;
const MAX_CHUNKS_PER_FILE: usize = 24;
const RETRY_LIMIT: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum DownloadProxy {
    #[default]
    Direct,
    Http {
        host: String,
        port: u16,
    },
    Socks5 {
        host: String,
        port: u16,
    },
}

impl DownloadProxy {
    pub fn to_ureq_proxy(&self) -> Option<Proxy> {
        let uri = match self {
            Self::Direct => return None,
            Self::Http { host, port } => {
                let clean = host.trim();
                if clean.is_empty() || *port == 0 {
                    return None;
                }
                format!("http://{clean}:{port}")
            }
            Self::Socks5 { host, port } => {
                let clean = host.trim();
                if clean.is_empty() || *port == 0 {
                    return None;
                }
                format!("socks5h://{clean}:{port}")
            }
        };
        Proxy::new(&uri).ok()
    }
}

#[derive(Debug, Clone)]
pub struct DownloadRequestSpec {
    pub id: String,
    pub tab_id: Option<String>,
    pub url: String,
    pub suggested_filename: String,
    pub downloads_dir: PathBuf,
    pub streams: usize,
    pub segmented_enabled: bool,
    pub warn_dangerous: bool,
    pub cookie_header: Option<String>,
    pub user_agent: Option<String>,
    pub referer: Option<String>,
    pub proxy: DownloadProxy,
    pub is_shred: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadTelemetry {
    pub id: String,
    pub received_bytes: u64,
    pub total_bytes: Option<u64>,
    pub speed_bps: u64,
    pub eta_secs: Option<u64>,
    pub streams_active: u8,
    pub supports_range: bool,
    pub segments: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadEngineEvent {
    Probed {
        id: String,
        filename: String,
        save_path: String,
        final_url: String,
        total_bytes: Option<u64>,
        supports_range: bool,
        dangerous_warning: Option<String>,
    },
    Progress(DownloadTelemetry),
    StateChanged {
        id: String,
        status: DownloadStatus,
        received_bytes: u64,
        total_bytes: Option<u64>,
        error_message: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChunkStatus {
    Pending,
    Active,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkState {
    pub id: usize,
    pub start: u64,
    pub cursor: u64,
    pub end: u64,
    status: ChunkStatus,
}

impl ChunkState {
    pub fn downloaded(&self) -> u64 {
        self.cursor.saturating_sub(self.start)
    }

    pub fn remaining(&self) -> u64 {
        self.end.saturating_sub(self.cursor)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeOutcome {
    pub final_url: String,
    pub total_bytes: Option<u64>,
    pub supports_range: bool,
    pub server_filename: Option<String>,
    pub etag: Option<String>,
}

struct SharedTransfer {
    chunks: Vec<ChunkState>,
    next_chunk_id: usize,
    active_workers: usize,
    unknown_received: u64,
    error: Option<String>,
}

struct TransferControl {
    paused: AtomicBool,
    cancelled: AtomicBool,
}

impl TransferControl {
    fn new() -> Self {
        Self {
            paused: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
        }
    }

    fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

struct ActiveTransfer {
    spec: DownloadRequestSpec,
    final_url: Mutex<String>,
    save_path: Mutex<PathBuf>,
    part_path: Mutex<PathBuf>,
    total_bytes: Mutex<Option<u64>>,
    supports_range: Mutex<bool>,
    ctrl: Arc<TransferControl>,
    shared: Arc<Mutex<SharedTransfer>>,
    running: Arc<AtomicBool>,
}

type EventSink = Arc<dyn Fn(DownloadEngineEvent) + Send + Sync>;

#[derive(Clone)]
pub struct SegmentedDownloadManager {
    transfers: Arc<Mutex<HashMap<String, Arc<ActiveTransfer>>>>,
    shred_paths: Arc<Mutex<HashMap<String, Vec<PathBuf>>>>,
    on_event: EventSink,
}

impl SegmentedDownloadManager {
    pub fn new<F>(on_event: F) -> Self
    where
        F: Fn(DownloadEngineEvent) + Send + Sync + 'static,
    {
        Self {
            transfers: Arc::new(Mutex::new(HashMap::new())),
            shred_paths: Arc::new(Mutex::new(HashMap::new())),
            on_event: Arc::new(on_event),
        }
    }

    pub fn enqueue(&self, spec: DownloadRequestSpec) -> PathBuf {
        let initial_name = sanitize_filename(&spec.suggested_filename);
        let save_path = resolve_unique_path(&spec.downloads_dir, &initial_name);
        let part_path = part_path_for(&save_path);

        if spec.is_shred
            && let Some(tab_id) = spec.tab_id.as_deref()
        {
            let mut sp = self
                .shred_paths
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let list = sp.entry(tab_id.to_string()).or_default();
            list.push(save_path.clone());
            list.push(part_path.clone());
        }

        let transfer = Arc::new(ActiveTransfer {
            final_url: Mutex::new(spec.url.clone()),
            save_path: Mutex::new(save_path.clone()),
            part_path: Mutex::new(part_path),
            total_bytes: Mutex::new(None),
            supports_range: Mutex::new(false),
            ctrl: Arc::new(TransferControl::new()),
            shared: Arc::new(Mutex::new(SharedTransfer {
                chunks: Vec::new(),
                next_chunk_id: 0,
                active_workers: 0,
                unknown_received: 0,
                error: None,
            })),
            running: Arc::new(AtomicBool::new(false)),
            spec,
        });

        self.transfers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(transfer.spec.id.clone(), Arc::clone(&transfer));

        self.spawn_transfer_runner(transfer, false);
        save_path
    }

    pub fn pause(&self, id: &str) -> bool {
        let guard = self
            .transfers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(t) = guard.get(id) else {
            return false;
        };
        t.ctrl.paused.store(true, Ordering::Release);
        true
    }

    pub fn resume(&self, id: &str) -> bool {
        let transfer = self
            .transfers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(id)
            .cloned();
        let Some(transfer) = transfer else {
            return false;
        };
        if transfer.ctrl.is_cancelled() || transfer.running.load(Ordering::Acquire) {
            return false;
        }
        transfer.ctrl.paused.store(false, Ordering::Release);
        {
            let mut shared = transfer
                .shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            shared.error = None;
            for chunk in &mut shared.chunks {
                if chunk.status == ChunkStatus::Active {
                    chunk.status = if chunk.cursor >= chunk.end {
                        ChunkStatus::Done
                    } else {
                        ChunkStatus::Pending
                    };
                }
            }
        }
        self.spawn_transfer_runner(transfer, true);
        true
    }

    pub fn cancel(&self, id: &str) -> bool {
        self.cancel_internal(id, false)
    }

    /// Immediately cancels any active/paused downloads initiated from `tab_id`
    /// and removes partial + optional completed files on disk for zero-trace Shred mode.
    pub fn shred_tab_downloads(&self, tab_id: &str, delete_completed_files: bool) {
        let matching_ids: Vec<String> = {
            let guard = self
                .transfers
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard
                .values()
                .filter(|t| t.spec.is_shred && t.spec.tab_id.as_deref() == Some(tab_id))
                .map(|t| t.spec.id.clone())
                .collect()
        };
        for id in matching_ids {
            self.cancel_internal(&id, delete_completed_files);
        }
        if delete_completed_files
            && let Some(paths) = self
                .shred_paths
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(tab_id)
        {
            for p in paths {
                cleanup_part_files(&p);
                let _ = fs::remove_file(&p);
            }
        }
    }

    /// Cancels all active transfers (called during browser shutdown).
    pub fn cancel_all(&self) {
        let ids: Vec<String> = self
            .transfers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .keys()
            .cloned()
            .collect();
        for id in ids {
            let _ = self.cancel_internal(&id, false);
        }
    }

    fn cancel_internal(&self, id: &str, delete_final_if_shred: bool) -> bool {
        let transfer = self
            .transfers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(id)
            .cloned();
        let Some(transfer) = transfer else {
            return false;
        };
        transfer.ctrl.cancelled.store(true, Ordering::Release);
        transfer.ctrl.paused.store(false, Ordering::Release);

        let part_path = transfer
            .part_path
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let save_path = transfer
            .save_path
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let is_running = transfer.running.load(Ordering::Acquire);
        let received = current_received(&transfer);
        let total = *transfer
            .total_bytes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        if !is_running {
            cleanup_part_files(&part_path);
            if delete_final_if_shred && transfer.spec.is_shred {
                let _ = fs::remove_file(&save_path);
            }
            (self.on_event)(DownloadEngineEvent::StateChanged {
                id: id.to_string(),
                status: DownloadStatus::Cancelled,
                received_bytes: received,
                total_bytes: total,
                error_message: None,
            });
            self.transfers
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(id);
        } else if delete_final_if_shred && transfer.spec.is_shred {
            thread::spawn(move || {
                for _ in 0..20 {
                    if !part_path.exists() && !save_path.exists() {
                        break;
                    }
                    cleanup_part_files(&part_path);
                    let _ = fs::remove_file(&save_path);
                    thread::sleep(Duration::from_millis(120));
                }
            });
        }
        true
    }

    fn spawn_transfer_runner(&self, transfer: Arc<ActiveTransfer>, is_resume: bool) {
        if transfer.running.swap(true, Ordering::AcqRel) {
            return;
        }
        let sink = Arc::clone(&self.on_event);
        let map = Arc::clone(&self.transfers);
        let shred_map = Arc::clone(&self.shred_paths);

        thread::Builder::new()
            .name(format!("aether-dl-{}", &transfer.spec.id[..transfer.spec.id.len().min(8)]))
            .spawn(move || {
                let final_event = run_transfer_lifecycle(&transfer, &sink, &shred_map, is_resume);
                transfer.running.store(false, Ordering::Release);
                if transfer.ctrl.is_cancelled() {
                    let part = transfer
                        .part_path
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .clone();
                    cleanup_part_files(&part);
                    if transfer.spec.is_shred {
                        let save = transfer
                            .save_path
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .clone();
                        let _ = fs::remove_file(&save);
                    }
                    map.lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .remove(&transfer.spec.id);
                } else {
                    let finished = {
                        let guard = transfer
                            .shared
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        guard.error.is_none()
                            && !transfer.ctrl.is_paused()
                            && (!guard.chunks.is_empty()
                                && guard.chunks.iter().all(|c| c.status == ChunkStatus::Done)
                                || guard.chunks.is_empty())
                    };
                    if finished {
                        map.lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .remove(&transfer.spec.id);
                    }
                }
                if let Some(ev) = final_event {
                    sink(ev);
                }
            })
            .ok();
    }
}

fn run_transfer_lifecycle(
    transfer: &Arc<ActiveTransfer>,
    sink: &EventSink,
    shred_map: &Arc<Mutex<HashMap<String, Vec<PathBuf>>>>,
    is_resume: bool,
) -> Option<DownloadEngineEvent> {
    let spec = &transfer.spec;
    let agent = build_agent(&spec.proxy);

    if let Err(err) = fs::create_dir_all(&spec.downloads_dir) {
        return Some(DownloadEngineEvent::StateChanged {
            id: spec.id.clone(),
            status: DownloadStatus::Failed,
            received_bytes: 0,
            total_bytes: None,
            error_message: Some(format!("Failed to create download folder: {err}")),
        });
    }

    if !is_resume {
        match probe_url(&agent, spec) {
            Ok(probe) => {
                let resolved_name = probe
                    .server_filename
                    .as_deref()
                    .map(sanitize_filename)
                    .filter(|s| !s.is_empty() && s != "download")
                    .unwrap_or_else(|| sanitize_filename(&spec.suggested_filename));

                let final_save = resolve_unique_path(&spec.downloads_dir, &resolved_name);
                let part = part_path_for(&final_save);
                if spec.is_shred
                    && let Some(tab_id) = spec.tab_id.as_deref()
                {
                    let mut sp = shred_map
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let list = sp.entry(tab_id.to_string()).or_default();
                    list.push(final_save.clone());
                    list.push(part.clone());
                }
                let supports_range = spec.segmented_enabled
                    && probe.supports_range
                    && probe.total_bytes.is_some_and(|len| len >= MIN_SPLIT_SIZE_BYTES);

                *transfer
                    .final_url
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = probe.final_url.clone();
                *transfer
                    .save_path
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = final_save.clone();
                *transfer
                    .part_path
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = part;
                *transfer
                    .total_bytes
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = probe.total_bytes;
                *transfer
                    .supports_range
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = supports_range;

                if let Some(total) = probe.total_bytes {
                    let streams = spec.streams.clamp(1, MAX_DOWNLOAD_STREAMS);
                    let chunks = plan_segments(total, if supports_range { streams } else { 1 });
                    let mut shared = transfer
                        .shared
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    shared.next_chunk_id = chunks.len();
                    shared.chunks = chunks;
                }

                let dangerous_warning = if spec.warn_dangerous {
                    dangerous_extension_warning(&resolved_name)
                } else {
                    None
                };

                sink(DownloadEngineEvent::Probed {
                    id: spec.id.clone(),
                    filename: resolved_name,
                    save_path: final_save.to_string_lossy().to_string(),
                    final_url: probe.final_url,
                    total_bytes: probe.total_bytes,
                    supports_range,
                    dangerous_warning,
                });
            }
            Err(err) => {
                return Some(DownloadEngineEvent::StateChanged {
                    id: spec.id.clone(),
                    status: DownloadStatus::Failed,
                    received_bytes: 0,
                    total_bytes: None,
                    error_message: Some(err),
                });
            }
        }
    }

    if transfer.ctrl.is_cancelled() {
        return Some(DownloadEngineEvent::StateChanged {
            id: spec.id.clone(),
            status: DownloadStatus::Cancelled,
            received_bytes: 0,
            total_bytes: *transfer
                .total_bytes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            error_message: None,
        });
    }

    let part_path = transfer
        .part_path
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    let save_path = transfer
        .save_path
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    let target_url = transfer
        .final_url
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    let total_bytes = *transfer
        .total_bytes
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let supports_range = *transfer
        .supports_range
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    if let Some(total) = total_bytes {
        if let Err(err) = ensure_part_file(&part_path, total, !is_resume) {
            return Some(DownloadEngineEvent::StateChanged {
                id: spec.id.clone(),
                status: DownloadStatus::Failed,
                received_bytes: current_received(transfer),
                total_bytes: Some(total),
                error_message: Some(err),
            });
        }

        if total == 0 {
            let finalize_err = finalize_part_file(&part_path, &save_path).err();
            let status = if finalize_err.is_some() {
                DownloadStatus::Failed
            } else {
                DownloadStatus::Completed
            };
            return Some(DownloadEngineEvent::StateChanged {
                id: spec.id.clone(),
                status,
                received_bytes: 0,
                total_bytes: Some(0),
                error_message: finalize_err,
            });
        }

        let desired = if supports_range {
            spec.streams.clamp(1, MAX_DOWNLOAD_STREAMS)
        } else {
            1
        };
        let chunk_count = transfer
            .shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .chunks
            .iter()
            .filter(|c| c.status != ChunkStatus::Done)
            .count()
            .max(1);
        let worker_count = if supports_range {
            desired.min((chunk_count * 2).max(1)).max(1)
        } else {
            1
        };

        let done_signal = Arc::new(AtomicBool::new(false));
        let mut handles = Vec::with_capacity(worker_count);

        for worker_idx in 0..worker_count {
            let tr = Arc::clone(transfer);
            let ag = agent.clone();
            let url = target_url.clone();
            let part = part_path.clone();
            let h = thread::Builder::new()
                .name(format!("aether-dl-w{worker_idx}"))
                .spawn(move || {
                    worker_loop(&tr, &ag, &url, &part, supports_range);
                })
                .ok();
            if let Some(handle) = h {
                handles.push(handle);
            }
        }

        emit_telemetry_until_done(transfer, sink, &done_signal, &handles);
        done_signal.store(true, Ordering::Release);
        for handle in handles {
            let _ = handle.join();
        }
    } else {
        // Fallback single-stream for chunked/unknown Content-Length responses
        let done_signal = Arc::new(AtomicBool::new(false));
        let tr = Arc::clone(transfer);
        let ag = agent.clone();
        let url = target_url.clone();
        let part = part_path.clone();
        let h = thread::Builder::new()
            .name("aether-dl-single".to_string())
            .spawn(move || {
                unknown_length_stream(&tr, &ag, &url, &part);
            })
            .ok();
        let handles: Vec<_> = h.into_iter().collect();
        emit_telemetry_until_done(transfer, sink, &done_signal, &handles);
        done_signal.store(true, Ordering::Release);
        for handle in handles {
            let _ = handle.join();
        }
    }

    let final_received = current_received(transfer);
    let err_msg = transfer
        .shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .error
        .clone();

    if transfer.ctrl.is_cancelled() {
        cleanup_part_files(&part_path);
        Some(DownloadEngineEvent::StateChanged {
            id: spec.id.clone(),
            status: DownloadStatus::Cancelled,
            received_bytes: final_received,
            total_bytes,
            error_message: None,
        })
    } else if transfer.ctrl.is_paused() {
        Some(DownloadEngineEvent::StateChanged {
            id: spec.id.clone(),
            status: DownloadStatus::Paused,
            received_bytes: final_received,
            total_bytes,
            error_message: None,
        })
    } else if let Some(err) = err_msg {
        Some(DownloadEngineEvent::StateChanged {
            id: spec.id.clone(),
            status: DownloadStatus::Failed,
            received_bytes: final_received,
            total_bytes,
            error_message: Some(err),
        })
    } else {
        let all_done = total_bytes.is_none()
            || transfer
                .shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .chunks
                .iter()
                .all(|c| c.status == ChunkStatus::Done);
        if all_done {
            if let Err(err) = finalize_part_file(&part_path, &save_path) {
                Some(DownloadEngineEvent::StateChanged {
                    id: spec.id.clone(),
                    status: DownloadStatus::Failed,
                    received_bytes: final_received,
                    total_bytes,
                    error_message: Some(err),
                })
            } else {
                let final_total = total_bytes.or(Some(final_received));
                sink(DownloadEngineEvent::Progress(DownloadTelemetry {
                    id: spec.id.clone(),
                    received_bytes: final_total.unwrap_or(final_received),
                    total_bytes: final_total,
                    speed_bps: 0,
                    eta_secs: Some(0),
                    streams_active: 0,
                    supports_range,
                    segments: vec![100; TELEMETRY_BAR_COUNT],
                }));
                Some(DownloadEngineEvent::StateChanged {
                    id: spec.id.clone(),
                    status: DownloadStatus::Completed,
                    received_bytes: final_total.unwrap_or(final_received),
                    total_bytes: final_total,
                    error_message: None,
                })
            }
        } else {
            Some(DownloadEngineEvent::StateChanged {
                id: spec.id.clone(),
                status: DownloadStatus::Failed,
                received_bytes: final_received,
                total_bytes,
                error_message: Some("Transfer stopped before completion".to_string()),
            })
        }
    }
}

fn emit_telemetry_until_done(
    transfer: &Arc<ActiveTransfer>,
    sink: &EventSink,
    _done_signal: &Arc<AtomicBool>,
    handles: &[thread::JoinHandle<()>],
) {
    let mut last_bytes = current_received(transfer);
    let mut last_tick = Instant::now();
    let mut smoothed_bps: f64 = 0.0;

    loop {
        if handles.iter().all(thread::JoinHandle::is_finished) {
            break;
        }
        thread::sleep(Duration::from_millis(120));

        let now = Instant::now();
        let dt = now.duration_since(last_tick).as_secs_f64().max(0.05);
        let received = current_received(transfer);
        let delta = received.saturating_sub(last_bytes);
        let instant_bps = delta as f64 / dt;
        smoothed_bps = if smoothed_bps == 0.0 {
            instant_bps
        } else {
            smoothed_bps * 0.65 + instant_bps * 0.35
        };
        last_bytes = received;
        last_tick = now;

        let total = *transfer
            .total_bytes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let supports_range = *transfer
            .supports_range
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let speed_bps = smoothed_bps.round().max(0.0) as u64;
        let eta_secs = total.and_then(|tot| tot.saturating_sub(received).checked_div(speed_bps));

        let (active, segments) = {
            let guard = transfer
                .shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let segs = compute_segment_bars(total, &guard.chunks);
            (guard.active_workers.min(255) as u8, segs)
        };

        sink(DownloadEngineEvent::Progress(DownloadTelemetry {
            id: transfer.spec.id.clone(),
            received_bytes: received,
            total_bytes: total,
            speed_bps,
            eta_secs,
            streams_active: active,
            supports_range,
            segments,
        }));
    }
}

fn worker_loop(
    transfer: &Arc<ActiveTransfer>,
    agent: &Agent,
    url: &str,
    part_path: &Path,
    supports_range: bool,
) {
    let Ok(file) = OpenOptions::new().write(true).open(part_path) else {
        record_transfer_error(transfer, "Cannot open partial download file for writing");
        return;
    };

    loop {
        if transfer.ctrl.is_paused() || transfer.ctrl.is_cancelled() {
            return;
        }
        if transfer
            .shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .error
            .is_some()
        {
            return;
        }

        let next_job = acquire_next_chunk(transfer, supports_range);
        let Some((chunk_id, start_offset, initial_end)) = next_job else {
            return;
        };

        let result = download_chunk_with_retries(
            transfer,
            agent,
            url,
            &file,
            chunk_id,
            start_offset,
            initial_end,
            supports_range,
        );

        let mut shared = transfer
            .shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        shared.active_workers = shared.active_workers.saturating_sub(1);

        match result {
            Ok(ChunkOutcome::Completed) => {
                if let Some(c) = shared.chunks.iter_mut().find(|c| c.id == chunk_id)
                    && c.cursor >= c.end
                {
                    c.status = ChunkStatus::Done;
                }
            }
            Ok(ChunkOutcome::Stopped) => {
                if let Some(c) = shared.chunks.iter_mut().find(|c| c.id == chunk_id) {
                    c.status = if c.cursor >= c.end {
                        ChunkStatus::Done
                    } else {
                        ChunkStatus::Pending
                    };
                }
                return;
            }
            Err(err) => {
                if let Some(c) = shared.chunks.iter_mut().find(|c| c.id == chunk_id) {
                    c.status = ChunkStatus::Pending;
                }
                if shared.error.is_none() {
                    shared.error = Some(err);
                }
                return;
            }
        }
    }
}

enum ChunkOutcome {
    Completed,
    Stopped,
}

#[allow(clippy::too_many_arguments)]
fn download_chunk_with_retries(
    transfer: &Arc<ActiveTransfer>,
    agent: &Agent,
    url: &str,
    file: &File,
    chunk_id: usize,
    mut req_start: u64,
    mut req_end: u64,
    supports_range: bool,
) -> Result<ChunkOutcome, String> {
    let mut attempts = 0usize;
    loop {
        if transfer.ctrl.is_paused() || transfer.ctrl.is_cancelled() {
            return Ok(ChunkOutcome::Stopped);
        }

        let outcome = stream_single_range(
            transfer,
            agent,
            url,
            file,
            chunk_id,
            req_start,
            req_end,
            supports_range,
        );
        match outcome {
            Ok(v) => return Ok(v),
            Err(err) => {
                attempts += 1;
                if attempts > RETRY_LIMIT
                    || transfer.ctrl.is_paused()
                    || transfer.ctrl.is_cancelled()
                {
                    return Err(err);
                }
                let shared = transfer
                    .shared
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if let Some(c) = shared.chunks.iter().find(|c| c.id == chunk_id) {
                    req_start = c.cursor;
                    req_end = c.end;
                }
                if req_start >= req_end {
                    return Ok(ChunkOutcome::Completed);
                }
                drop(shared);
                thread::sleep(Duration::from_millis(250 * attempts as u64));
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn stream_single_range(
    transfer: &Arc<ActiveTransfer>,
    agent: &Agent,
    url: &str,
    file: &File,
    chunk_id: usize,
    req_start: u64,
    req_end: u64,
    supports_range: bool,
) -> Result<ChunkOutcome, String> {
    if req_start >= req_end {
        return Ok(ChunkOutcome::Completed);
    }

    let mut req = agent.get(url);
    req = apply_spec_headers(req, &transfer.spec);
    if supports_range {
        let range_hdr = format!("bytes={req_start}-{}", req_end - 1);
        req = req.header("Range", &range_hdr);
    }

    let mut resp = req.call().map_err(|e| format!("Network error: {e}"))?;
    let status = resp.status().as_u16();
    if status >= 400 {
        return Err(format!("HTTP {status} while fetching segment"));
    }
    if req_start > 0 && status == 200 {
        return Err("Server ignored HTTP Range header on segment".to_string());
    }

    let mut reader = resp.body_mut().as_reader();
    let mut buf = [0u8; READ_BUFFER_BYTES];

    loop {
        if transfer.ctrl.is_paused() || transfer.ctrl.is_cancelled() {
            return Ok(ChunkOutcome::Stopped);
        }

        let current_rem = {
            let shared = transfer
                .shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if shared.error.is_some() {
                return Ok(ChunkOutcome::Stopped);
            }
            shared
                .chunks
                .iter()
                .find(|c| c.id == chunk_id)
                .map_or(0, ChunkState::remaining)
        };
        if current_rem == 0 {
            return Ok(ChunkOutcome::Completed);
        }

        let max_to_read = (current_rem as usize).min(buf.len());
        let n = match reader.read(&mut buf[..max_to_read]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("Read error: {e}")),
        };

        let (write_offset, write_len, completed_now) = {
            let mut shared = transfer
                .shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(c) = shared.chunks.iter_mut().find(|c| c.id == chunk_id) else {
                return Ok(ChunkOutcome::Stopped);
            };
            let rem = c.end.saturating_sub(c.cursor);
            if rem == 0 {
                return Ok(ChunkOutcome::Completed);
            }
            let take = n.min(rem as usize);
            let off = c.cursor;
            c.cursor += take as u64;
            let done = c.cursor >= c.end;
            (off, take, done)
        };

        write_all_at(file, &buf[..write_len], write_offset)
            .map_err(|e| format!("Disk write error: {e}"))?;

        if completed_now {
            return Ok(ChunkOutcome::Completed);
        }
    }

    let left = transfer
        .shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .chunks
        .iter()
        .find(|c| c.id == chunk_id)
        .map_or(0, ChunkState::remaining);
    if left == 0 {
        Ok(ChunkOutcome::Completed)
    } else {
        Err(format!("Unexpected EOF with {left} bytes remaining in segment"))
    }
}

fn unknown_length_stream(
    transfer: &Arc<ActiveTransfer>,
    agent: &Agent,
    url: &str,
    part_path: &Path,
) {
    let mut attempts = 0usize;
    loop {
        if transfer.ctrl.is_paused() || transfer.ctrl.is_cancelled() {
            return;
        }
        let Ok(mut file) = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(part_path)
        else {
            record_transfer_error(transfer, "Cannot create partial download file");
            return;
        };

        {
            let mut shared = transfer
                .shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            shared.active_workers = 1;
            shared.unknown_received = 0;
        }

        let mut req = agent.get(url);
        req = apply_spec_headers(req, &transfer.spec);
        let mut resp = match req.call() {
            Ok(r) => r,
            Err(e) => {
                attempts += 1;
                if attempts <= RETRY_LIMIT && !transfer.ctrl.is_cancelled() {
                    thread::sleep(Duration::from_millis(150 * attempts as u64));
                    continue;
                }
                let mut shared = transfer
                    .shared
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                shared.active_workers = 0;
                shared.error = Some(format!("Network error: {e}"));
                return;
            }
        };
        if resp.status().as_u16() >= 400 {
            let mut shared = transfer
                .shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            shared.active_workers = 0;
            shared.error = Some(format!("HTTP {} while downloading", resp.status().as_u16()));
            return;
        }

        let mut reader = resp.body_mut().as_reader();
        let mut buf = [0u8; READ_BUFFER_BYTES];
        let mut stream_err: Option<String> = None;
        loop {
            if transfer.ctrl.is_paused() || transfer.ctrl.is_cancelled() {
                break;
            }
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if let Err(e) = file.write_all(&buf[..n]) {
                        stream_err = Some(format!("Disk write error: {e}"));
                        break;
                    }
                    let mut shared = transfer
                        .shared
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    shared.unknown_received = shared.unknown_received.saturating_add(n as u64);
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    stream_err = Some(format!("Read error: {e}"));
                    break;
                }
            }
        }

        let _ = file.flush();
        if let Some(err) = stream_err {
            attempts += 1;
            if attempts <= RETRY_LIMIT
                && !transfer.ctrl.is_paused()
                && !transfer.ctrl.is_cancelled()
            {
                thread::sleep(Duration::from_millis(150 * attempts as u64));
                continue;
            }
            let mut shared = transfer
                .shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            shared.active_workers = 0;
            shared.error = Some(err);
            return;
        }

        let mut shared = transfer
            .shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        shared.active_workers = 0;
        return;
    }
}

fn acquire_next_chunk(
    transfer: &Arc<ActiveTransfer>,
    supports_range: bool,
) -> Option<(usize, u64, u64)> {
    let mut shared = transfer
        .shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    if let Some(chunk) = shared
        .chunks
        .iter_mut()
        .find(|c| c.status == ChunkStatus::Pending && c.cursor < c.end)
    {
        chunk.status = ChunkStatus::Active;
        let job = (chunk.id, chunk.cursor, chunk.end);
        shared.active_workers += 1;
        return Some(job);
    }

    if !supports_range {
        return None;
    }

    // Tail-splitting (hedging): idle worker splits the largest active chunk in half.
    let best_idx = shared
        .chunks
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            c.status == ChunkStatus::Active && c.remaining() >= STEAL_MIN_REMAINING_BYTES
        })
        .max_by_key(|(_, c)| c.remaining())
        .map(|(idx, _)| idx)?;

    let new_id = shared.next_chunk_id;
    shared.next_chunk_id += 1;

    let (mid, old_end) = {
        let target = &mut shared.chunks[best_idx];
        let rem = target.remaining();
        let half = (rem / 2).max(READ_BUFFER_BYTES as u64 * 4);
        let split_at = target.cursor + half;
        if split_at >= target.end {
            return None;
        }
        let end = target.end;
        target.end = split_at;
        (split_at, end)
    };

    shared.chunks.push(ChunkState {
        id: new_id,
        start: mid,
        cursor: mid,
        end: old_end,
        status: ChunkStatus::Active,
    });
    shared.active_workers += 1;
    Some((new_id, mid, old_end))
}

fn record_transfer_error(transfer: &Arc<ActiveTransfer>, msg: &str) {
    let mut shared = transfer
        .shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if shared.error.is_none() {
        shared.error = Some(msg.to_string());
    }
}

fn current_received(transfer: &Arc<ActiveTransfer>) -> u64 {
    let shared = transfer
        .shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if shared.chunks.is_empty() {
        shared.unknown_received
    } else {
        shared.chunks.iter().map(ChunkState::downloaded).sum()
    }
}

pub fn build_agent(proxy: &DownloadProxy) -> Agent {
    let mut builder = Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_recv_body(Some(Duration::from_secs(60)))
        .max_redirects(8)
        .http_status_as_error(false);

    if let Some(p) = proxy.to_ureq_proxy() {
        builder = builder.proxy(Some(p));
    }

    Agent::new_with_config(builder.build())
}

fn apply_spec_headers<B>(
    mut req: ureq::RequestBuilder<B>,
    spec: &DownloadRequestSpec,
) -> ureq::RequestBuilder<B> {
    let ua = spec
        .user_agent
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) AetherBrowser/0.1 Safari/537.36");
    req = req.header("User-Agent", ua);
    if let Some(cookie) = spec.cookie_header.as_deref().filter(|s| !s.is_empty()) {
        req = req.header("Cookie", cookie);
    }
    if let Some(referer) = spec.referer.as_deref().filter(|s| !s.is_empty()) {
        req = req.header("Referer", referer);
    }
    req
}

pub fn probe_url(agent: &Agent, spec: &DownloadRequestSpec) -> Result<ProbeOutcome, String> {
    let head_res = apply_spec_headers(agent.head(&spec.url), spec)
        .header("Connection", "close")
        .call();
    if let Ok(resp) = head_res {
        let code = resp.status().as_u16();
        let final_url = resp.get_uri().to_string();
        if (200..400).contains(&code) {
            let content_length = header_u64(resp.headers(), "content-length");
            let accept_ranges = header_str(resp.headers(), "accept-ranges")
                .is_some_and(|v| v.eq_ignore_ascii_case("bytes"));
            let server_filename = header_str(resp.headers(), "content-disposition")
                .and_then(|cd| parse_content_disposition(&cd));
            let etag = header_str(resp.headers(), "etag");

            if accept_ranges && content_length.is_some() {
                return Ok(ProbeOutcome {
                    final_url,
                    total_bytes: content_length,
                    supports_range: true,
                    server_filename,
                    etag,
                });
            }

            // Confirm via 1-byte Range GET when HEAD omitted Accept-Ranges or size
            if let Ok(range_probe) = probe_range_zero(agent, spec, &final_url) {
                return Ok(ProbeOutcome {
                    final_url: range_probe.final_url,
                    total_bytes: range_probe.total_bytes.or(content_length),
                    supports_range: range_probe.supports_range,
                    server_filename: range_probe.server_filename.or(server_filename),
                    etag: range_probe.etag.or(etag),
                });
            }

            return Ok(ProbeOutcome {
                final_url,
                total_bytes: content_length,
                supports_range: false,
                server_filename,
                etag,
            });
        }
    }

    probe_range_zero(agent, spec, &spec.url)
}

fn probe_range_zero(
    agent: &Agent,
    spec: &DownloadRequestSpec,
    url: &str,
) -> Result<ProbeOutcome, String> {
    let req = apply_spec_headers(agent.get(url), spec)
        .header("Range", "bytes=0-0")
        .header("Connection", "close");
    let resp = req.call().map_err(|e| format!("Probe failed: {e}"))?;
    let status = resp.status().as_u16();
    if status >= 400 {
        return Err(format!("Server returned HTTP {status}"));
    }

    let final_url = resp.get_uri().to_string();
    let server_filename = header_str(resp.headers(), "content-disposition")
        .and_then(|cd| parse_content_disposition(&cd));
    let etag = header_str(resp.headers(), "etag");

    if status == 206 {
        let total = header_str(resp.headers(), "content-range")
            .and_then(|cr| parse_content_range_total(&cr))
            .or_else(|| header_u64(resp.headers(), "content-length"));
        return Ok(ProbeOutcome {
            final_url,
            total_bytes: total,
            supports_range: true,
            server_filename,
            etag,
        });
    }

    let total = header_u64(resp.headers(), "content-length");
    Ok(ProbeOutcome {
        final_url,
        total_bytes: total,
        supports_range: false,
        server_filename,
        etag,
    })
}

pub fn plan_segments(total_bytes: u64, streams: usize) -> Vec<ChunkState> {
    if total_bytes == 0 || streams <= 1 || total_bytes < MIN_SPLIT_SIZE_BYTES {
        return vec![ChunkState {
            id: 0,
            start: 0,
            cursor: 0,
            end: total_bytes,
            status: ChunkStatus::Pending,
        }];
    }

    let target_chunks = (streams * 2).clamp(2, MAX_CHUNKS_PER_FILE);
    let max_chunks_by_size = (total_bytes / MIN_CHUNK_SIZE_BYTES).max(1) as usize;
    let count = target_chunks.min(max_chunks_by_size).max(1);
    let chunk_size = total_bytes / count as u64;

    let mut chunks = Vec::with_capacity(count);
    let mut start = 0u64;
    for id in 0..count {
        let end = if id + 1 == count {
            total_bytes
        } else {
            start + chunk_size
        };
        chunks.push(ChunkState {
            id,
            start,
            cursor: start,
            end,
            status: ChunkStatus::Pending,
        });
        start = end;
    }
    chunks
}

pub fn compute_segment_bars(total_bytes: Option<u64>, chunks: &[ChunkState]) -> Vec<u8> {
    let Some(total) = total_bytes.filter(|&t| t > 0) else {
        return Vec::new();
    };
    let mut bars = Vec::with_capacity(TELEMETRY_BAR_COUNT);
    for i in 0..TELEMETRY_BAR_COUNT {
        let b_start = (i as u64 * total) / TELEMETRY_BAR_COUNT as u64;
        let b_end = ((i as u64 + 1) * total) / TELEMETRY_BAR_COUNT as u64;
        let b_len = b_end.saturating_sub(b_start);
        if b_len == 0 {
            bars.push(100);
            continue;
        }
        let mut covered = 0u64;
        for c in chunks {
            if c.cursor <= b_start || c.start >= b_end {
                continue;
            }
            let ov_start = b_start.max(c.start);
            let ov_end = b_end.min(c.cursor);
            covered += ov_end.saturating_sub(ov_start);
        }
        let pct = ((covered * 100) / b_len).min(100) as u8;
        bars.push(pct);
    }
    bars
}

pub fn parse_content_range_total(header_val: &str) -> Option<u64> {
    let (_, rest) = header_val.trim().split_once('/')?;
    let total = rest.trim();
    if total == "*" {
        return None;
    }
    total.parse::<u64>().ok()
}

pub fn parse_content_disposition(header_val: &str) -> Option<String> {
    for part in header_val.split(';') {
        let trimmed = part.trim();
        if let Some(rest) = trimmed.strip_prefix("filename*=") {
            let val = rest.split("''").nth(1).unwrap_or(rest).trim_matches('"');
            let clean = percent_decode_basic(val);
            if !clean.is_empty() {
                return Some(clean);
            }
        }
    }
    for part in header_val.split(';') {
        let trimmed = part.trim();
        if let Some(rest) = trimmed.strip_prefix("filename=") {
            let clean = rest.trim().trim_matches('"').trim();
            if !clean.is_empty() {
                return Some(clean.to_string());
            }
        }
    }
    None
}

fn percent_decode_basic(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

pub fn dangerous_extension_warning(filename: &str) -> Option<String> {
    let ext = Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)?;
    let desc = match ext.as_str() {
        "exe" | "msi" | "com" | "scr" => "Executable installer",
        "bat" | "cmd" | "ps1" | "vbs" | "vbe" | "wsf" | "hta" => "Script file",
        "reg" => "Windows Registry patch",
        "jar" => "Executable Java archive",
        _ => return None,
    };
    Some(format!("{desc} (.{ext}) — verify source before opening"))
}

pub fn sanitize_filename(raw: &str) -> String {
    let leaf = Path::new(raw.trim())
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(raw.trim());
    let mut cleaned: String = leaf
        .chars()
        .map(|ch| {
            if matches!(ch, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
                || ch.is_control()
            {
                '_'
            } else {
                ch
            }
        })
        .collect();
    cleaned = cleaned.trim_matches([' ', '.']).to_string();
    if cleaned.is_empty() {
        "download".to_string()
    } else {
        cleaned
    }
}

pub fn resolve_unique_path(dir: &Path, filename: &str) -> PathBuf {
    let safe_name = sanitize_filename(filename);
    let candidate = dir.join(&safe_name);
    if !candidate.exists() && !part_path_for(&candidate).exists() {
        return candidate;
    }

    let stem = Path::new(&safe_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("download");
    let ext = Path::new(&safe_name)
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| !e.is_empty());

    for n in 1..10_000 {
        let numbered = match ext {
            Some(ext) => format!("{stem} ({n}).{ext}"),
            None => format!("{stem} ({n})"),
        };
        let next = dir.join(numbered);
        if !next.exists() && !part_path_for(&next).exists() {
            return next;
        }
    }
    dir.join(format!("{safe_name}.dl"))
}

fn part_path_for(save_path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.aetherpart", save_path.display()))
}

fn cleanup_part_files(part_path: &Path) {
    let _ = fs::remove_file(part_path);
}

fn ensure_part_file(part_path: &Path, total_bytes: u64, create_fresh: bool) -> Result<(), String> {
    if create_fresh || !part_path.exists() {
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(part_path)
            .map_err(|e| format!("Cannot create .aetherpart file: {e}"))?;
        file.set_len(total_bytes)
            .map_err(|e| format!("Cannot preallocate {total_bytes} bytes: {e}"))?;
    }
    Ok(())
}

fn finalize_part_file(part_path: &Path, final_path: &Path) -> Result<(), String> {
    if final_path.exists() {
        let _ = fs::remove_file(final_path);
    }
    fs::rename(part_path, final_path)
        .map_err(|e| format!("Failed to finalize download file: {e}"))
}

fn write_all_at(file: &File, mut buf: &[u8], mut offset: u64) -> std::io::Result<()> {
    while !buf.is_empty() {
        let written = file.seek_write(buf, offset)?;
        if written == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "seek_write wrote 0 bytes",
            ));
        }
        buf = &buf[written..];
        offset += written as u64;
    }
    Ok(())
}

fn header_str(headers: &ureq::http::HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

fn header_u64(headers: &ureq::http::HeaderMap, name: &str) -> Option<u64> {
    header_str(headers, name).and_then(|v| v.parse::<u64>().ok())
}
