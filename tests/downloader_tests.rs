use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aether_browser::downloader::{
    DownloadEngineEvent, DownloadProxy, DownloadRequestSpec, SegmentedDownloadManager,
    dangerous_extension_warning, plan_segments,
};
use aether_browser::store::DownloadStatus;

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "aether_dl_{label}_{}_{}",
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn make_payload(size: usize) -> Vec<u8> {
    (0..size)
        .map(|i| ((i.wrapping_mul(31) ^ (i >> 7) ^ 0xA5) & 0xFF) as u8)
        .collect()
}

fn spawn_range_server(
    payload: Arc<Vec<u8>>,
    support_ranges: bool,
    omit_length_on_full_get: bool,
    slow_first_chunk: bool,
) -> (String, Arc<AtomicUsize>, Arc<AtomicBool>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock http");
    let addr = listener.local_addr().expect("local addr");
    listener.set_nonblocking(true).expect("nonblocking");
    let range_requests = Arc::new(AtomicUsize::new(0));
    let shutdown = Arc::new(AtomicBool::new(false));

    let req_counter = Arc::clone(&range_requests);
    let stop = Arc::clone(&shutdown);

    let handle = thread::spawn(move || {
        while !stop.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let data = Arc::clone(&payload);
                    let cnt = Arc::clone(&req_counter);
                    thread::spawn(move || {
                        handle_http_client(
                            stream,
                            &data,
                            support_ranges,
                            omit_length_on_full_get,
                            slow_first_chunk,
                            &cnt,
                        );
                    });
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    (
        format!("http://127.0.0.1:{}/package.bin", addr.port()),
        range_requests,
        shutdown,
        handle,
    )
}

fn handle_http_client(
    mut stream: TcpStream,
    payload: &[u8],
    support_ranges: bool,
    omit_length_on_full_get: bool,
    slow_first_chunk: bool,
    range_counter: &AtomicUsize,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut raw = Vec::new();
    let mut buf = [0u8; 2048];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
                if raw.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            Err(_) => return,
        }
    }
    let req_str = String::from_utf8_lossy(&raw);
    let mut lines = req_str.lines();
    let first_line = lines.next().unwrap_or("");
    let method = first_line.split_whitespace().next().unwrap_or("GET");

    let mut range_hdr: Option<String> = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("range")
        {
            range_hdr = Some(v.trim().to_string());
        }
    }

    let total = payload.len();
    if method == "HEAD" {
        let mut resp = if support_ranges {
            format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nAccept-Ranges: bytes\r\nContent-Disposition: attachment; filename=\"bundle.tar.gz\"\r\nConnection: close\r\n\r\n"
            )
        } else if omit_length_on_full_get {
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_string()
        } else {
            format!("HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n")
        };
        let _ = stream.write_all(resp.as_bytes());
        let _ = std::mem::take(&mut resp);
        return;
    }

    if support_ranges
        && let Some(rng) = range_hdr
        && let Some(spec) = rng.strip_prefix("bytes=")
        && let Some((s_str, e_str)) = spec.split_once('-')
        && let (Ok(start), Ok(end)) = (s_str.parse::<usize>(), e_str.parse::<usize>())
        && start < total
    {
        let clamped_end = end.min(total - 1);
        let slice = &payload[start..=clamped_end];
        if slice.len() > 1 {
            range_counter.fetch_add(1, Ordering::AcqRel);
        }
        let hdr = format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{clamped_end}/{total}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
            slice.len()
        );
        let _ = stream.write_all(hdr.as_bytes());
        if slow_first_chunk && start == 0 && slice.len() > 1024 {
            for chunk in slice.chunks(16 * 1024) {
                if stream.write_all(chunk).is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(8));
            }
        } else {
            let _ = stream.write_all(slice);
        }
        return;
    }

    let hdr = if omit_length_on_full_get {
        "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_string()
    } else {
        format!("HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n")
    };
    let _ = stream.write_all(hdr.as_bytes());
    let _ = stream.write_all(payload);
    let _ = stream.flush();
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

#[test]
fn multi_stream_segmented_download_and_tail_split_integrity() {
    let temp = TempDir::new("multistream");
    let size = 1_500_000;
    let payload = Arc::new(make_payload(size));
    let (url, range_cnt, stop, srv) = spawn_range_server(Arc::clone(&payload), true, false, true);

    let (tx, rx) = mpsc::channel();
    let seen_probed = Arc::new(Mutex::new(None));
    let probed_ref = Arc::clone(&seen_probed);

    let mgr = SegmentedDownloadManager::new(move |ev| {
        if let DownloadEngineEvent::Probed {
            filename,
            supports_range,
            total_bytes,
            ..
        } = &ev
        {
            *probed_ref.lock().unwrap() = Some((filename.clone(), *supports_range, *total_bytes));
        }
        let _ = tx.send(ev);
    });

    let expected_path = mgr.enqueue(DownloadRequestSpec {
        id: "dl-multi".to_string(),
        tab_id: None,
        url,
        suggested_filename: "fallback.bin".to_string(),
        downloads_dir: temp.path.clone(),
        streams: 6,
        segmented_enabled: true,
        warn_dangerous: true,
        cookie_header: None,
        user_agent: None,
        referer: None,
        proxy: DownloadProxy::Direct,
        is_shred: false,
    });
    let _ = expected_path;

    let mut completed_path = temp.path.join("bundle.tar.gz");
    let mut final_status = None;
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while std::time::Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(DownloadEngineEvent::Probed { save_path, .. }) => {
                completed_path = PathBuf::from(save_path);
            }
            Ok(DownloadEngineEvent::StateChanged { status, .. }) => {
                if matches!(status, DownloadStatus::Completed | DownloadStatus::Failed) {
                    final_status = Some(status);
                    break;
                }
            }
            _ => {}
        }
    }

    stop.store(true, Ordering::Release);
    let _ = srv.join();

    assert_eq!(final_status, Some(DownloadStatus::Completed));
    assert!(
        range_cnt.load(Ordering::Acquire) >= 2,
        "expected concurrent multi-stream Range requests, got {}",
        range_cnt.load(Ordering::Acquire)
    );
    let probed = seen_probed.lock().unwrap().clone().expect("probed");
    assert_eq!(probed.0, "bundle.tar.gz");
    assert!(probed.1);
    assert_eq!(probed.2, Some(size as u64));

    let downloaded_bytes = fs::read(&completed_path).expect("read finished file");
    assert_eq!(downloaded_bytes.len(), payload.len());
    assert_eq!(downloaded_bytes, *payload);
}

#[test]
fn fallback_single_stream_without_ranges_or_content_length() {
    let temp = TempDir::new("fallback");
    let payload = Arc::new(make_payload(640_000));
    let (url, range_cnt, stop, srv) = spawn_range_server(Arc::clone(&payload), false, true, false);

    let (tx, rx) = mpsc::channel();
    let mgr = SegmentedDownloadManager::new(move |ev| {
        let _ = tx.send(ev);
    });

    let save_path = mgr.enqueue(DownloadRequestSpec {
        id: "dl-fallback".to_string(),
        tab_id: None,
        url,
        suggested_filename: "streamed.bin".to_string(),
        downloads_dir: temp.path.clone(),
        streams: 8,
        segmented_enabled: true,
        warn_dangerous: false,
        cookie_header: None,
        user_agent: None,
        referer: None,
        proxy: DownloadProxy::Direct,
        is_shred: false,
    });

    let mut final_status = None;
    let mut final_err = None;
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if let Ok(DownloadEngineEvent::StateChanged {
            status,
            error_message,
            ..
        }) = rx.recv_timeout(Duration::from_millis(250))
            && matches!(status, DownloadStatus::Completed | DownloadStatus::Failed)
        {
            final_status = Some(status);
            final_err = error_message;
            break;
        }
    }

    stop.store(true, Ordering::Release);
    let _ = srv.join();

    assert_eq!(
        final_status,
        Some(DownloadStatus::Completed),
        "err={final_err:?}"
    );
    assert_eq!(range_cnt.load(Ordering::Acquire), 0);
    assert_eq!(fs::read(&save_path).expect("read fallback file"), *payload);
}

#[test]
fn shred_tab_downloads_wipe_files_immediately_and_plan_splits_cleanly() {
    let chunks = plan_segments(10_000_000, 8);
    assert!(chunks.len() >= 8);
    assert_eq!(chunks.first().unwrap().start, 0);
    assert_eq!(chunks.last().unwrap().end, 10_000_000);
    for pair in chunks.windows(2) {
        assert_eq!(pair[0].end, pair[1].start);
    }

    assert!(dangerous_extension_warning("setup.exe").is_some());
    assert!(dangerous_extension_warning("script.ps1").is_some());
    assert!(dangerous_extension_warning("archive.tar.gz").is_none());

    let temp = TempDir::new("shred_dl");
    let payload = Arc::new(make_payload(128 * 1024));
    let (url, _, stop, srv) = spawn_range_server(Arc::clone(&payload), true, false, false);
    let (tx, rx) = mpsc::channel();
    let mgr = SegmentedDownloadManager::new(move |ev| {
        let _ = tx.send(ev);
    });
    let mut completed_path = mgr.enqueue(DownloadRequestSpec {
        id: "dl-shred".to_string(),
        tab_id: Some("tab-shred-1".to_string()),
        url,
        suggested_filename: "secret.bin".to_string(),
        downloads_dir: temp.path.clone(),
        streams: 4,
        segmented_enabled: true,
        warn_dangerous: false,
        cookie_header: None,
        user_agent: None,
        referer: None,
        proxy: DownloadProxy::Direct,
        is_shred: true,
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(DownloadEngineEvent::Probed { save_path, .. }) => {
                completed_path = PathBuf::from(save_path);
            }
            Ok(DownloadEngineEvent::StateChanged {
                status: DownloadStatus::Completed,
                ..
            }) => {
                break;
            }
            _ => {}
        }
    }
    assert!(completed_path.exists());

    // Emulate Shred Tab close removing all traces (including finished Shred downloads):
    mgr.shred_tab_downloads("tab-shred-1", true);
    assert!(!completed_path.exists());
    stop.store(true, Ordering::Release);
    let _ = srv.join();
}

#[test]
fn pause_and_resume_completes_range_download_without_corruption() {
    let temp = TempDir::new("pause_resume");
    let size = 1_200_000;
    let payload = Arc::new(make_payload(size));
    let (url, _, stop, srv) = spawn_range_server(Arc::clone(&payload), true, false, true);

    let (tx, rx) = mpsc::channel();
    let mgr = SegmentedDownloadManager::new(move |ev| {
        let _ = tx.send(ev);
    });

    let mut completed_path = mgr.enqueue(DownloadRequestSpec {
        id: "dl-pr".to_string(),
        tab_id: None,
        url,
        suggested_filename: "resumable.bin".to_string(),
        downloads_dir: temp.path.clone(),
        streams: 4,
        segmented_enabled: true,
        warn_dangerous: false,
        cookie_header: None,
        user_agent: None,
        referer: None,
        proxy: DownloadProxy::Direct,
        is_shred: false,
    });

    let mut did_pause = false;
    let mut final_status = None;
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(DownloadEngineEvent::Probed { save_path, .. }) => {
                completed_path = PathBuf::from(save_path);
            }
            Ok(DownloadEngineEvent::Progress(p)) if !did_pause && p.received_bytes > 0 => {
                did_pause = mgr.pause("dl-pr");
            }
            Ok(DownloadEngineEvent::StateChanged { status, .. }) => {
                if status == DownloadStatus::Paused {
                    assert!(mgr.resume("dl-pr"));
                } else if matches!(status, DownloadStatus::Completed | DownloadStatus::Failed) {
                    final_status = Some(status);
                    break;
                }
            }
            _ => {}
        }
    }

    stop.store(true, Ordering::Release);
    let _ = srv.join();

    assert_eq!(final_status, Some(DownloadStatus::Completed));
    assert_eq!(fs::read(&completed_path).expect("read resumed file"), *payload);
}
