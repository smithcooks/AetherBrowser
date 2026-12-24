use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use tokio::sync::mpsc::UnboundedSender;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    AcceleratorKeyPressedEventHandler, AddScriptToExecuteOnDocumentCreatedCompletedHandler,
    BytesReceivedChangedEventHandler, DocumentTitleChangedEventHandler,
    DownloadStartingEventHandler, ExecuteScriptCompletedHandler,
    FindActiveMatchIndexChangedEventHandler, FindMatchCountChangedEventHandler,
    FindStartCompletedHandler, FocusChangedEventHandler, GetCookiesCompletedHandler,
    NavigationCompletedEventHandler, NavigationStartingEventHandler,
    NewWindowRequestedEventHandler, StateChangedEventHandler, TrySuspendCompletedHandler,
    WebResourceRequestedEventHandler, WindowCloseRequestedEventHandler, take_pwstr,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_CONTROL, VK_ESCAPE, VK_F2, VK_F11, VK_F12, VK_LEFT, VK_MENU, VK_OEM_5,
    VK_RIGHT, VK_SHIFT,
};
use windows::Win32::UI::Shell::{SHCreateMemStream, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows_core::{BOOL, HSTRING, Interface, PCWSTR, PWSTR, w};
use wry::WebViewExtWindows;

use aether_browser::downloader::{
    DownloadProxy, DownloadRequestSpec, SegmentedDownloadManager, dangerous_extension_warning,
};
use aether_browser::shields::{RequestVerdict, ShieldsEngine, SiteShieldsPolicy, ThreatVerdict};
use aether_browser::store::{DownloadRecord, DownloadStatus, ReaderArticle, new_id};
use aether_browser::util::{extract_host, is_same_site, strip_tracking_params};

const MAX_LOG_SIZE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_PENDING_UPGRADE_TARGETS: usize = 32;

const LINK_PEEK_INIT_SCRIPT: &str = r#"(function() {
  'use strict';
  if (window.__aetherLinkPeekInstalled) return;
  window.__aetherLinkPeekInstalled = true;
  document.addEventListener('click', function(e) {
    if (e.altKey && !e.ctrlKey && !e.shiftKey && !e.metaKey) {
      var target = e.target;
      var anchor = target && target.closest ? target.closest('a[href]') : null;
      if (anchor && anchor.href && window.ipc && typeof window.ipc.postMessage === 'function') {
        e.preventDefault();
        e.stopPropagation();
        window.ipc.postMessage(JSON.stringify({
          type: 'link_peek',
          url: String(anchor.href)
        }));
      }
    }
  }, true);
})();
"#;

const READER_EXTRACTOR_SCRIPT: &str = r#"(function() {
  'use strict';
  try {
    var titleEl = document.querySelector('article h1, main h1, h1');
    var title = (titleEl && titleEl.innerText ? titleEl.innerText : document.title || '').trim();
    if (!title) { title = location.hostname || 'Reader View'; }

    var byline = null;
    var bylineSel = document.querySelector('[rel="author"], .byline, .author, [itemprop="author"]');
    if (bylineSel && bylineSel.innerText) {
      var bt = bylineSel.innerText.trim();
      if (bt.length > 0 && bt.length < 180) { byline = bt; }
    } else {
      var metaAuthor = document.querySelector('meta[name="author"]');
      if (metaAuthor && metaAuthor.content) {
        var mc = metaAuthor.content.trim();
        if (mc.length > 0 && mc.length < 180) { byline = mc; }
      }
    }

    var root = document.querySelector('article') || document.querySelector('main');
    if (!root) {
      var best = null;
      var bestScore = 0;
      var candidates = document.querySelectorAll('div, section');
      for (var i = 0; i < candidates.length; i++) {
        var el = candidates[i];
        var ps = el.querySelectorAll(':scope > p');
        var score = 0;
        for (var j = 0; j < ps.length; j++) {
          var len = (ps[j].innerText || '').trim().length;
          if (len > 40) score += len;
        }
        if (score > bestScore) {
          bestScore = score;
          best = el;
        }
      }
      root = best || document.body;
    }

    var paragraphs = [];
    if (root) {
      var nodes = root.querySelectorAll('p, h2, h3, h4, blockquote, li');
      var seen = new Set();
      for (var k = 0; k < nodes.length; k++) {
        var node = nodes[k];
        if (node.closest('nav, header, footer, aside')) continue;
        var text = (node.innerText || '').replace(/\s+/g, ' ').trim();
        if (text.length < 25) continue;
        if (seen.has(text)) continue;
        seen.add(text);
        paragraphs.push(text);
        if (paragraphs.length >= 400) break;
      }
    }

    if (window.ipc && typeof window.ipc.postMessage === 'function') {
      window.ipc.postMessage(JSON.stringify({
        type: 'reader_extracted',
        title: title,
        byline: byline,
        paragraphs: paragraphs
      }));
    }
  } catch (_) {}
})();
"#;

struct DiagnosticsState {
    log_path: PathBuf,
    debug_enabled: bool,
    lock: Mutex<()>,
}

static DIAGNOSTICS: OnceLock<DiagnosticsState> = OnceLock::new();

pub fn init_diagnostics(data_dir: &Path, debug_enabled: bool) {
    let _ = fs::create_dir_all(data_dir);
    let log_path = data_dir.join("aether.log");

    if let Ok(meta) = fs::metadata(&log_path)
        && meta.len() > MAX_LOG_SIZE_BYTES
    {
        let _ = fs::write(&log_path, b"");
    }

    let state = DIAGNOSTICS.get_or_init(|| DiagnosticsState {
        log_path: log_path.clone(),
        debug_enabled,
        lock: Mutex::new(()),
    });

    append_log_line(
        state,
        &format!(
            "=== AetherBrowser session start (pid={}, ts_ms={}, debug={}) ===",
            std::process::id(),
            now_millis(),
            debug_enabled
        ),
    );

    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let thread_name = thread.name().unwrap_or("unnamed");
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".to_string());
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "non-string panic payload".to_string()
        };

        let line = format!("[PANIC] thread={thread_name} location={location} payload={payload}");
        diag_error(&line);
        prev_hook(info);
    }));
}

pub fn diag_log(msg: &str) {
    if let Some(state) = DIAGNOSTICS.get()
        && state.debug_enabled
    {
        append_log_line(state, &format!("[DEBUG] {msg}"));
    }
}

pub fn diag_error(msg: &str) {
    if let Some(state) = DIAGNOSTICS.get() {
        append_log_line(state, &format!("[ERROR] {msg}"));
    }
}

fn append_log_line(state: &DiagnosticsState, line: &str) {
    let _guard = state.lock.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(parent) = state.log_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&state.log_path)
    {
        let _ = writeln!(file, "[{}] {line}", now_millis());
        let _ = file.flush();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserShortcut {
    NewTab,
    NewShredTab,
    CloseTab,
    ReopenClosedTab,
    FocusOmnibox,
    CommandPalette,
    FindInPage,
    Reload,
    ToggleShields,
    SplitPane,
    Back,
    Forward,
    Fullscreen,
    DevTools,
    Escape,
    Quit,
}

#[derive(Debug, Clone)]
pub enum WebViewEvent {
    NavigationStarted {
        tab_id: String,
        url: String,
        is_user_initiated: bool,
    },
    NavigationRedirectRequested {
        tab_id: String,
        target_url: String,
        was_https_upgrade: bool,
        from_url: String,
    },
    NavigationCompleted {
        tab_id: String,
        url: String,
        title: String,
        success: bool,
        web_error_status: i32,
    },
    TitleChanged {
        tab_id: String,
        title: String,
    },
    PaneFocused {
        tab_id: String,
    },
    BlockedRequest {
        tab_id: String,
        url: String,
        is_tracker: bool,
        bytes_saved: u64,
    },
    HttpsUpgraded {
        tab_id: String,
        from_url: String,
        to_url: String,
    },
    OpenNewTabRequested {
        workspace_id: String,
        url: String,
        peek: bool,
        shred: bool,
    },
    WindowCloseRequested {
        tab_id: String,
    },
    CosmeticScanRequested {
        tab_id: String,
        url: String,
        classes: Vec<String>,
        ids: Vec<String>,
    },
    DownloadStarted {
        download: DownloadRecord,
    },
    DownloadProbed {
        id: String,
        filename: String,
        save_path: String,
        total_bytes: Option<u64>,
        supports_range: bool,
        dangerous_warning: Option<String>,
    },
    DownloadProgress {
        id: String,
        received_bytes: u64,
        total_bytes: Option<u64>,
        speed_bps: u64,
        eta_secs: Option<u64>,
        streams_active: u8,
        supports_range: bool,
        segments: Vec<u8>,
    },
    DownloadStateChanged {
        id: String,
        status: DownloadStatus,
        received_bytes: Option<u64>,
        total_bytes: Option<u64>,
        error_message: Option<String>,
    },
    ThreatBlocked {
        tab_id: String,
        url: String,
        verdict: ThreatVerdict,
    },
    FindMatchesUpdated {
        tab_id: String,
        active_index: i32,
        match_count: i32,
    },
    ShortcutPressed {
        shortcut: BrowserShortcut,
    },
    ReaderExtracted {
        tab_id: String,
        article: ReaderArticle,
    },
}

#[derive(Debug, Clone)]
pub struct DownloadRuntimeConfig {
    pub streams: u8,
    pub segmented_enabled: bool,
    pub warn_dangerous: bool,
    pub proxy: DownloadProxy,
}

impl Default for DownloadRuntimeConfig {
    fn default() -> Self {
        Self {
            streams: 8,
            segmented_enabled: true,
            warn_dangerous: true,
            proxy: DownloadProxy::Direct,
        }
    }
}

#[derive(Clone)]
pub struct TabHookContext {
    pub tab_id: String,
    pub workspace_id: String,
    pub is_shred: bool,
    pub current_url: Arc<RwLock<String>>,
    pub policy: Arc<RwLock<SiteShieldsPolicy>>,
    pub pending_https_upgrades: Arc<Mutex<HashMap<u64, String>>>,
    pending_upgrade_targets: Arc<Mutex<HashMap<String, String>>>,
    pub shields: Arc<ShieldsEngine>,
    pub downloads_dir: Arc<RwLock<Option<PathBuf>>>,
    pub download_cfg: Arc<RwLock<DownloadRuntimeConfig>>,
    pub segmented_downloads: Option<SegmentedDownloadManager>,
}

impl TabHookContext {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        tab_id: String,
        workspace_id: String,
        is_shred: bool,
        initial_url: String,
        policy: SiteShieldsPolicy,
        shields: Arc<ShieldsEngine>,
        downloads_dir: Arc<RwLock<Option<PathBuf>>>,
        download_cfg: Arc<RwLock<DownloadRuntimeConfig>>,
        segmented_downloads: Option<SegmentedDownloadManager>,
    ) -> Self {
        Self {
            tab_id,
            workspace_id,
            is_shred,
            current_url: Arc::new(RwLock::new(initial_url)),
            policy: Arc::new(RwLock::new(policy)),
            pending_https_upgrades: Arc::new(Mutex::new(HashMap::new())),
            pending_upgrade_targets: Arc::new(Mutex::new(HashMap::new())),
            shields,
            downloads_dir,
            download_cfg,
            segmented_downloads,
        }
    }
}

#[derive(Clone, Default)]
pub struct DownloadRegistry {
    operations: Rc<RefCell<HashMap<String, ICoreWebView2DownloadOperation>>>,
}

impl DownloadRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&self, id: String, operation: ICoreWebView2DownloadOperation) {
        self.operations.borrow_mut().insert(id, operation);
    }

    pub fn remove(&self, id: &str) {
        self.operations.borrow_mut().remove(id);
    }

    pub fn pause(&self, id: &str) -> bool {
        let ops = self.operations.borrow();
        let Some(op) = ops.get(id) else {
            return false;
        };
        unsafe { op.Pause() }.is_ok()
    }

    pub fn resume(&self, id: &str) -> bool {
        let ops = self.operations.borrow();
        let Some(op) = ops.get(id) else {
            return false;
        };
        let mut can_resume = BOOL::default();
        if unsafe { op.CanResume(&mut can_resume) }.is_ok() && !can_resume.as_bool() {
            return false;
        }
        unsafe { op.Resume() }.is_ok()
    }

    pub fn cancel(&self, id: &str) -> bool {
        let op = self.operations.borrow().get(id).cloned();
        let Some(op) = op else {
            return false;
        };
        let ok = unsafe { op.Cancel() }.is_ok();
        if ok {
            self.operations.borrow_mut().remove(id);
        }
        ok
    }

    pub fn open_file(path: &Path) -> bool {
        if !path.exists() {
            return false;
        }
        let file = HSTRING::from(path.as_os_str());
        let hinst = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                &file,
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        (hinst.0 as isize) > 32
    }

    pub fn reveal_in_folder(path: &Path) -> bool {
        let target = if path.exists() {
            format!("/select,\"{}\"", path.display())
        } else if let Some(parent) = path.parent() {
            format!("\"{}\"", parent.display())
        } else {
            return false;
        };
        let params = HSTRING::from(target);
        let hinst = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                w!("explorer.exe"),
                &params,
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        (hinst.0 as isize) > 32
    }

    pub fn default_downloads_dir() -> PathBuf {
        if let Some(profile) = std::env::var_os("USERPROFILE")
            && !profile.is_empty()
        {
            return PathBuf::from(profile).join("Downloads");
        }
        if let Some(home) = std::env::var_os("HOME")
            && !home.is_empty()
        {
            return PathBuf::from(home).join("Downloads");
        }
        PathBuf::from("Downloads")
    }

    pub fn clear(&self) {
        self.operations.borrow_mut().clear();
    }
}

#[derive(Default)]
pub struct FindController {
    find: Option<ICoreWebView2Find>,
    active_token: i64,
    count_token: i64,
    using_fallback: bool,
}

impl FindController {
    pub fn start_find(
        &mut self,
        webview: &ICoreWebView2,
        env: &ICoreWebView2Environment,
        tab_id: &str,
        query: &str,
        case_sensitive: bool,
        event_tx: &UnboundedSender<WebViewEvent>,
    ) {
        let trimmed = query;
        if trimmed.is_empty() {
            self.stop_find(webview, tab_id, event_tx);
            return;
        }

        if let (Ok(wv28), Ok(env15)) = (
            webview.cast::<ICoreWebView2_28>(),
            env.cast::<ICoreWebView2Environment15>(),
        ) && let Ok(find) = unsafe { wv28.Find() }
            && let Ok(opts) = unsafe { env15.CreateFindOptions() }
        {
            if self.find.is_none() {
                self.attach_find_listeners(&find, tab_id, event_tx);
            }
            let _ = unsafe { opts.SetFindTerm(&HSTRING::from(trimmed)) };
            let _ = unsafe { opts.SetIsCaseSensitive(case_sensitive) };
            let _ = unsafe { opts.SetShouldHighlightAllMatches(true) };
            let _ = unsafe { opts.SetSuppressDefaultFindDialog(true) };

            let start_handler = FindStartCompletedHandler::create(Box::new(|_| Ok(())));
            if unsafe { find.Start(&opts, &start_handler) }.is_ok() {
                self.find = Some(find);
                self.using_fallback = false;
                return;
            }
        }

        self.using_fallback = true;
        let query_json = serde_json::to_string(trimmed).unwrap_or_else(|_| "\"\"".to_string());
        let case_flag = if case_sensitive { "true" } else { "false" };
        let script = format!(
            r#"(function() {{
  'use strict';
  try {{
    var clearOld = function() {{
      var old = document.querySelectorAll('mark[data-aether-find="1"]');
      for (var i = 0; i < old.length; i++) {{
        var m = old[i];
        var p = m.parentNode;
        if (p) {{
          p.replaceChild(document.createTextNode(m.textContent || ''), m);
          p.normalize();
        }}
      }}
    }};
    clearOld();
    var q = {query_json};
    var cs = {case_flag};
    if (!q || !document.body) {{
      window.__aetherFind = {{ marks: [], index: 0 }};
      if (window.ipc) window.ipc.postMessage(JSON.stringify({{ type: 'find_fallback_count', activeIndex: 0, matchCount: 0 }}));
      return;
    }}
    var needle = cs ? q : q.toLowerCase();
    var walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT, {{
      acceptNode: function(node) {{
        var p = node.parentElement;
        if (!p) return NodeFilter.FILTER_REJECT;
        var tag = p.tagName;
        if (tag === 'SCRIPT' || tag === 'STYLE' || tag === 'NOSCRIPT' || tag === 'TEXTAREA' || tag === 'INPUT') {{
          return NodeFilter.FILTER_REJECT;
        }}
        return (node.nodeValue && node.nodeValue.length > 0) ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_REJECT;
      }}
    }});
    var textNodes = [];
    while (walker.nextNode()) {{ textNodes.push(walker.currentNode); }}
    var marks = [];
    for (var i = 0; i < textNodes.length; i++) {{
      var tn = textNodes[i];
      var val = tn.nodeValue || '';
      var hay = cs ? val : val.toLowerCase();
      var pos = 0;
      var matches = [];
      while (true) {{
        var idx = hay.indexOf(needle, pos);
        if (idx === -1) break;
        matches.push(idx);
        pos = idx + needle.length;
        if (marks.length + matches.length > 2000) break;
      }}
      if (matches.length === 0) continue;
      var frag = document.createDocumentFragment();
      var last = 0;
      for (var j = 0; j < matches.length; j++) {{
        var start = matches[j];
        if (start > last) {{
          frag.appendChild(document.createTextNode(val.slice(last, start)));
        }}
        var mark = document.createElement('mark');
        mark.setAttribute('data-aether-find', '1');
        mark.style.background = '#FDE047';
        mark.style.color = '#0F172A';
        mark.style.borderRadius = '2px';
        mark.textContent = val.slice(start, start + needle.length);
        frag.appendChild(mark);
        marks.push(mark);
        last = start + needle.length;
      }}
      if (last < val.length) {{
        frag.appendChild(document.createTextNode(val.slice(last)));
      }}
      if (tn.parentNode) tn.parentNode.replaceChild(frag, tn);
    }}
    var activeIndex = marks.length > 0 ? 1 : 0;
    if (marks.length > 0) {{
      marks[0].style.background = '#FB923C';
      marks[0].scrollIntoView({{ block: 'center', behavior: 'smooth' }});
    }}
    window.__aetherFind = {{ marks: marks, index: activeIndex }};
    if (window.ipc) {{
      window.ipc.postMessage(JSON.stringify({{
        type: 'find_fallback_count',
        activeIndex: activeIndex,
        matchCount: marks.length
      }}));
    }}
  }} catch (_) {{}}
}})();"#
        );
        execute_fire_and_forget(webview, &script);
    }

    pub fn find_next(&self, webview: &ICoreWebView2) {
        if !self.using_fallback
            && let Some(find) = &self.find
        {
            let _ = unsafe { find.FindNext() };
            return;
        }
        self.step_fallback(webview, true);
    }

    pub fn find_previous(&self, webview: &ICoreWebView2) {
        if !self.using_fallback
            && let Some(find) = &self.find
        {
            let _ = unsafe { find.FindPrevious() };
            return;
        }
        self.step_fallback(webview, false);
    }

    pub fn stop_find(
        &mut self,
        webview: &ICoreWebView2,
        tab_id: &str,
        event_tx: &UnboundedSender<WebViewEvent>,
    ) {
        if let Some(find) = &self.find {
            let _ = unsafe { find.Stop() };
        }
        if self.using_fallback {
            let script = r#"(function() {
  try {
    var old = document.querySelectorAll('mark[data-aether-find="1"]');
    for (var i = 0; i < old.length; i++) {
      var m = old[i];
      var p = m.parentNode;
      if (p) {
        p.replaceChild(document.createTextNode(m.textContent || ''), m);
        p.normalize();
      }
    }
    window.__aetherFind = null;
  } catch (_) {}
})();"#;
            execute_fire_and_forget(webview, script);
        }
        self.using_fallback = false;
        let _ = event_tx.send(WebViewEvent::FindMatchesUpdated {
            tab_id: tab_id.to_string(),
            active_index: 0,
            match_count: 0,
        });
    }

    pub fn cleanup(&mut self) {
        if let Some(find) = self.find.take() {
            if self.active_token != 0 {
                let _ = unsafe { find.remove_ActiveMatchIndexChanged(self.active_token) };
                self.active_token = 0;
            }
            if self.count_token != 0 {
                let _ = unsafe { find.remove_MatchCountChanged(self.count_token) };
                self.count_token = 0;
            }
            let _ = unsafe { find.Stop() };
        }
    }

    fn step_fallback(&self, webview: &ICoreWebView2, forward: bool) {
        let delta = if forward { "1" } else { "-1" };
        let script = format!(
            r#"(function() {{
  try {{
    var st = window.__aetherFind;
    if (!st || !st.marks || st.marks.length === 0) return;
    var n = st.marks.length;
    var prev = st.index >= 1 ? st.index - 1 : 0;
    if (st.marks[prev]) st.marks[prev].style.background = '#FDE047';
    var next = (prev + ({delta}) + n) % n;
    st.index = next + 1;
    st.marks[next].style.background = '#FB923C';
    st.marks[next].scrollIntoView({{ block: 'center', behavior: 'smooth' }});
    if (window.ipc) {{
      window.ipc.postMessage(JSON.stringify({{
        type: 'find_fallback_count',
        activeIndex: st.index,
        matchCount: n
      }}));
    }}
  }} catch (_) {{}}
}})();"#
        );
        execute_fire_and_forget(webview, &script);
    }

    fn attach_find_listeners(
        &mut self,
        find: &ICoreWebView2Find,
        tab_id: &str,
        event_tx: &UnboundedSender<WebViewEvent>,
    ) {
        let emit_state = |find_ref: &ICoreWebView2Find, tab: &str, tx: &UnboundedSender<WebViewEvent>| {
            let mut active = 0i32;
            let mut count = 0i32;
            let _ = unsafe { find_ref.ActiveMatchIndex(&mut active) };
            let _ = unsafe { find_ref.MatchCount(&mut count) };
            let _ = tx.send(WebViewEvent::FindMatchesUpdated {
                tab_id: tab.to_string(),
                active_index: active.max(0),
                match_count: count.max(0),
            });
        };

        let tab_a = tab_id.to_string();
        let tx_a = event_tx.clone();
        let active_handler = FindActiveMatchIndexChangedEventHandler::create(Box::new(
            move |sender, _| {
                if let Some(find_ref) = sender {
                    emit_state(&find_ref, &tab_a, &tx_a);
                }
                Ok(())
            },
        ));
        let mut active_token = 0i64;
        if unsafe { find.add_ActiveMatchIndexChanged(&active_handler, &mut active_token) }.is_ok() {
            self.active_token = active_token;
        }

        let tab_c = tab_id.to_string();
        let tx_c = event_tx.clone();
        let count_handler = FindMatchCountChangedEventHandler::create(Box::new(
            move |sender, _| {
                if let Some(find_ref) = sender {
                    emit_state(&find_ref, &tab_c, &tx_c);
                }
                Ok(())
            },
        ));
        let mut count_token = 0i64;
        if unsafe { find.add_MatchCountChanged(&count_handler, &mut count_token) }.is_ok() {
            self.count_token = count_token;
        }
    }
}

pub fn link_peek_init_script() -> &'static str {
    LINK_PEEK_INIT_SCRIPT
}

pub fn attach_hooks(
    webview: &ICoreWebView2,
    controller: &ICoreWebView2Controller,
    env: &ICoreWebView2Environment,
    ctx: &TabHookContext,
    downloads: &DownloadRegistry,
    event_tx: &UnboundedSender<WebViewEvent>,
) -> windows_core::Result<()> {
    attach_document_start_script(webview);
    attach_web_resource_requested(webview, env, ctx, event_tx)?;
    attach_navigation_starting(webview, ctx, event_tx)?;
    attach_navigation_completed(webview, ctx, event_tx)?;
    attach_document_title_changed(webview, ctx, event_tx)?;
    attach_new_window_requested(webview, ctx, event_tx)?;
    attach_download_starting(webview, ctx, downloads, event_tx);
    attach_accelerator_key_pressed(controller, event_tx)?;
    attach_got_focus(controller, ctx, event_tx)?;
    Ok(())
}

pub fn handle_ipc_message(
    tab_id: &str,
    workspace_id: &str,
    body: &str,
    event_tx: &UnboundedSender<WebViewEvent>,
) {
    #[derive(Deserialize)]
    #[serde(tag = "type")]
    enum IpcEnvelope {
        #[serde(rename = "link_peek")]
        LinkPeek { url: String },
        #[serde(rename = "cosmetic_scan")]
        CosmeticScan {
            url: String,
            #[serde(default)]
            classes: Vec<String>,
            #[serde(default)]
            ids: Vec<String>,
        },
        #[serde(rename = "find_fallback_count")]
        FindFallbackCount {
            #[serde(rename = "activeIndex")]
            active_index: i32,
            #[serde(rename = "matchCount")]
            match_count: i32,
        },
        #[serde(rename = "reader_extracted")]
        ReaderExtracted {
            title: String,
            #[serde(default)]
            byline: Option<String>,
            #[serde(default)]
            paragraphs: Vec<String>,
        },
    }

    let Ok(msg) = serde_json::from_str::<IpcEnvelope>(body) else {
        diag_log(&format!("ignored malformed IPC message on tab={tab_id}"));
        return;
    };

    match msg {
        IpcEnvelope::LinkPeek { url } => {
            if !url.trim().is_empty() {
                let _ = event_tx.send(WebViewEvent::OpenNewTabRequested {
                    workspace_id: workspace_id.to_string(),
                    url,
                    peek: true,
                    shred: false,
                });
            }
        }
        IpcEnvelope::CosmeticScan { url, classes, ids } => {
            if !classes.is_empty() || !ids.is_empty() {
                let _ = event_tx.send(WebViewEvent::CosmeticScanRequested {
                    tab_id: tab_id.to_string(),
                    url,
                    classes,
                    ids,
                });
            }
        }
        IpcEnvelope::FindFallbackCount {
            active_index,
            match_count,
        } => {
            let _ = event_tx.send(WebViewEvent::FindMatchesUpdated {
                tab_id: tab_id.to_string(),
                active_index,
                match_count,
            });
        }
        IpcEnvelope::ReaderExtracted {
            title,
            byline,
            paragraphs,
        } => {
            let _ = event_tx.send(WebViewEvent::ReaderExtracted {
                tab_id: tab_id.to_string(),
                article: ReaderArticle {
                    title,
                    byline,
                    paragraphs,
                },
            });
        }
    }
}

pub fn inject_dynamic_cosmetics(
    webview: &ICoreWebView2,
    shields: &ShieldsEngine,
    url: &str,
    policy: &SiteShieldsPolicy,
    classes: &[String],
    ids: &[String],
) {
    if policy.mode == aether_browser::shields::ShieldsMode::Disabled {
        return;
    }
    let payload = shields.cosmetic_payload(url, policy);
    if payload.generichide {
        return;
    }
    let selectors = shields.hidden_class_id_selectors(classes, ids, &payload.exceptions);
    if selectors.is_empty() {
        return;
    }

    let css = format!("{} {{ display: none !important; }}", selectors.join(", "));
    let css_literal = serde_json::to_string(&css)
        .unwrap_or_else(|_| "\"\"".to_string())
        .replace("</", "<\\/");

    let js = format!(
        r#"(function() {{
  try {{
    var css = {css_literal};
    var el = document.getElementById('aether-cosmetic-dyn');
    if (!el) {{
      el = document.createElement('style');
      el.id = 'aether-cosmetic-dyn';
      (document.head || document.documentElement).appendChild(el);
    }}
    if (el.textContent.indexOf(css) === -1) {{
      el.textContent = el.textContent ? (el.textContent + '\n' + css) : css;
    }}
  }} catch (_) {{}}
}})();"#
    );
    execute_fire_and_forget(webview, &js);
}

pub fn extract_reader_content(webview: &ICoreWebView2) {
    execute_fire_and_forget(webview, READER_EXTRACTOR_SCRIPT);
}

pub fn try_suspend(webview: &wry::WebView, on_done: impl FnOnce(bool) + 'static) {
    let _ = webview.set_memory_usage_level(wry::MemoryUsageLevel::Low);
    let Ok(wv3) = webview.webview().cast::<ICoreWebView2_3>() else {
        on_done(false);
        return;
    };

    let cb = Rc::new(RefCell::new(Some(on_done)));
    let cb_done = Rc::clone(&cb);
    let handler = TrySuspendCompletedHandler::create(Box::new(move |err, succeeded| {
        if let Some(done) = cb_done.borrow_mut().take() {
            done(err.is_ok() && succeeded);
        }
        Ok(())
    }));

    if unsafe { wv3.TrySuspend(&handler) }.is_err()
        && let Some(done) = cb.borrow_mut().take()
    {
        done(false);
    }
}

pub fn resume(webview: &wry::WebView) -> bool {
    let _ = webview.set_memory_usage_level(wry::MemoryUsageLevel::Normal);
    let Ok(wv3) = webview.webview().cast::<ICoreWebView2_3>() else {
        return false;
    };
    unsafe { wv3.Resume() }.is_ok()
}

pub fn execute_fire_and_forget(webview: &ICoreWebView2, js: &str) {
    if js.is_empty() {
        return;
    }
    let script = HSTRING::from(js);
    let handler = ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(())));
    let _ = unsafe { webview.ExecuteScript(&script, &handler) };
}

fn attach_document_start_script(webview: &ICoreWebView2) {
    let script = HSTRING::from(LINK_PEEK_INIT_SCRIPT);
    let handler = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(|_, _| {
        Ok(())
    }));
    let _ = unsafe { webview.AddScriptToExecuteOnDocumentCreated(&script, &handler) };
}

fn attach_web_resource_requested(
    webview: &ICoreWebView2,
    env: &ICoreWebView2Environment,
    ctx: &TabHookContext,
    event_tx: &UnboundedSender<WebViewEvent>,
) -> windows_core::Result<()> {
    let filter = w!("*");
    if let Ok(wv22) = webview.cast::<ICoreWebView2_22>() {
        unsafe {
            wv22.AddWebResourceRequestedFilterWithRequestSourceKinds(
                filter,
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
            )?;
        }
    } else {
        unsafe {
            webview.AddWebResourceRequestedFilter(filter, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?;
        }
    }

    let env = env.clone();
    let ctx = ctx.clone();
    let tx = event_tx.clone();
    let mut token = 0i64;

    unsafe {
        webview.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else {
                    return Ok(());
                };
                let request = args.Request()?;
                let mut uri_pwstr = PWSTR::null();
                request.Uri(&mut uri_pwstr)?;
                let uri = take_pwstr(uri_pwstr);

                let mut res_ctx = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
                let _ = args.ResourceContext(&mut res_ctx);
                let resource_type = map_resource_context(res_ctx);

                let source_url = if res_ctx == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT {
                    uri.clone()
                } else {
                    read_referer_header(&request).unwrap_or_else(|| {
                        ctx.current_url
                            .read()
                            .unwrap_or_else(PoisonError::into_inner)
                            .clone()
                    })
                };

                let policy = ctx
                    .policy
                    .read()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();

                match ctx
                    .shields
                    .check_request(&uri, &source_url, resource_type, &policy)
                {
                    RequestVerdict::Allow => {}
                    RequestVerdict::Block {
                        estimated_bytes,
                        rule_hint,
                    } => {
                        let resp = env.CreateWebResourceResponse(
                            None,
                            403,
                            w!("Blocked"),
                            w!("Content-Type: text/plain\r\n"),
                        )?;
                        args.SetResponse(&resp)?;
                        let is_tracker = !is_same_site(&uri, &source_url)
                            || matches!(resource_type, "ping" | "csp_report");
                        diag_log(&format!(
                            "blocked tab={} type={} url={} rule={:?}",
                            ctx.tab_id, resource_type, uri, rule_hint
                        ));
                        let _ = tx.send(WebViewEvent::BlockedRequest {
                            tab_id: ctx.tab_id.clone(),
                            url: uri,
                            is_tracker,
                            bytes_saved: estimated_bytes,
                        });
                    }
                    RequestVerdict::Redirect {
                        content,
                        mime_type,
                        estimated_bytes,
                    } => {
                        let stream = if content.is_empty() {
                            None
                        } else {
                            SHCreateMemStream(Some(content.as_bytes()))
                        };
                        let headers = HSTRING::from(format!(
                            "Content-Type: {mime_type}\r\nCache-Control: no-store\r\n"
                        ));
                        let resp = env.CreateWebResourceResponse(
                            stream.as_ref(),
                            200,
                            w!("OK"),
                            &headers,
                        )?;
                        args.SetResponse(&resp)?;
                        let _ = tx.send(WebViewEvent::BlockedRequest {
                            tab_id: ctx.tab_id.clone(),
                            url: uri,
                            is_tracker: true,
                            bytes_saved: estimated_bytes,
                        });
                    }
                }

                Ok(())
            })),
            &mut token,
        )
    }
}

fn attach_navigation_starting(
    webview: &ICoreWebView2,
    ctx: &TabHookContext,
    event_tx: &UnboundedSender<WebViewEvent>,
) -> windows_core::Result<()> {
    let ctx = ctx.clone();
    let tx = event_tx.clone();
    let mut token = 0i64;

    unsafe {
        webview.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else {
                    return Ok(());
                };

                let mut uri_pwstr = PWSTR::null();
                args.Uri(&mut uri_pwstr)?;
                let uri = take_pwstr(uri_pwstr);

                let mut nav_id = 0u64;
                let _ = args.NavigationId(&mut nav_id);

                let mut user_init = BOOL::default();
                let _ = args.IsUserInitiated(&mut user_init);

                {
                    let mut cur = ctx
                        .current_url
                        .write()
                        .unwrap_or_else(PoisonError::into_inner);
                    *cur = uri.clone();
                }

                let policy = ctx
                    .policy
                    .read()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();

                let (stripped, _removed) = if policy.strip_tracking {
                    strip_tracking_params(&uri)
                } else {
                    (uri.clone(), 0)
                };

                if let Some(verdict) = ctx.shields.check_threat_url(&stripped, &policy) {
                    args.SetCancel(true)?;
                    let _ = tx.send(WebViewEvent::ThreatBlocked {
                        tab_id: ctx.tab_id.clone(),
                        url: stripped,
                        verdict,
                    });
                    return Ok(());
                }

                let upgraded = ctx.shields.maybe_upgrade_https(&stripped, &policy);
                let was_https_upgrade = upgraded.is_some();
                let target_url = upgraded.unwrap_or(stripped);

                if target_url != uri {
                    if was_https_upgrade {
                        let mut targets = ctx
                            .pending_upgrade_targets
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner);
                        if targets.len() >= MAX_PENDING_UPGRADE_TARGETS {
                            targets.clear();
                        }
                        targets.insert(target_url.clone(), uri.clone());

                        let _ = tx.send(WebViewEvent::HttpsUpgraded {
                            tab_id: ctx.tab_id.clone(),
                            from_url: uri.clone(),
                            to_url: target_url.clone(),
                        });
                    }

                    args.SetCancel(true)?;
                    let _ = tx.send(WebViewEvent::NavigationRedirectRequested {
                        tab_id: ctx.tab_id.clone(),
                        target_url,
                        was_https_upgrade,
                        from_url: uri,
                    });
                    return Ok(());
                }

                if let Some(original_http) = ctx
                    .pending_upgrade_targets
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&uri)
                {
                    let mut pending = ctx
                        .pending_https_upgrades
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    if pending.len() >= MAX_PENDING_UPGRADE_TARGETS {
                        pending.clear();
                    }
                    pending.insert(nav_id, original_http);
                }

                let _ = tx.send(WebViewEvent::NavigationStarted {
                    tab_id: ctx.tab_id.clone(),
                    url: uri,
                    is_user_initiated: user_init.as_bool(),
                });

                Ok(())
            })),
            &mut token,
        )
    }
}

fn attach_navigation_completed(
    webview: &ICoreWebView2,
    ctx: &TabHookContext,
    event_tx: &UnboundedSender<WebViewEvent>,
) -> windows_core::Result<()> {
    let ctx = ctx.clone();
    let tx = event_tx.clone();
    let mut token = 0i64;

    unsafe {
        webview.add_NavigationCompleted(
            &NavigationCompletedEventHandler::create(Box::new(move |sender, args| {
                let Some(args) = args else {
                    return Ok(());
                };

                let mut is_success = BOOL::default();
                let _ = args.IsSuccess(&mut is_success);
                let success = is_success.as_bool();

                let mut status = COREWEBVIEW2_WEB_ERROR_STATUS::default();
                let _ = args.WebErrorStatus(&mut status);

                let mut nav_id = 0u64;
                let _ = args.NavigationId(&mut nav_id);

                let (url, title) = if let Some(wv) = sender.as_ref() {
                    let mut src_pwstr = PWSTR::null();
                    let src = if wv.Source(&mut src_pwstr).is_ok() {
                        take_pwstr(src_pwstr)
                    } else {
                        ctx.current_url
                            .read()
                            .unwrap_or_else(PoisonError::into_inner)
                            .clone()
                    };
                    let mut title_pwstr = PWSTR::null();
                    let doc_title = if wv.DocumentTitle(&mut title_pwstr).is_ok() {
                        take_pwstr(title_pwstr)
                    } else {
                        String::new()
                    };
                    (src, doc_title)
                } else {
                    (
                        ctx.current_url
                            .read()
                            .unwrap_or_else(PoisonError::into_inner)
                            .clone(),
                        String::new(),
                    )
                };

                {
                    let mut cur = ctx
                        .current_url
                        .write()
                        .unwrap_or_else(PoisonError::into_inner);
                    *cur = url.clone();
                }

                let upgraded_from = ctx
                    .pending_https_upgrades
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&nav_id);

                if !success {
                    if let Some(original_http) = upgraded_from
                        && is_tls_or_connection_error(status)
                    {
                        if let Some(host) = extract_host(&original_http) {
                            ctx.shields.mark_https_fallback(&host);
                        }
                        diag_log(&format!(
                            "HTTPS-First fallback tab={} err={} -> {}",
                            ctx.tab_id, status.0, original_http
                        ));
                        let _ = tx.send(WebViewEvent::NavigationRedirectRequested {
                            tab_id: ctx.tab_id.clone(),
                            target_url: original_http,
                            was_https_upgrade: false,
                            from_url: url.clone(),
                        });
                    }
                } else if let Some(wv) = sender.as_ref() {
                    let policy = ctx
                        .policy
                        .read()
                        .unwrap_or_else(PoisonError::into_inner)
                        .clone();
                    let script = ctx.shields.cosmetic_script(&url, &policy);
                    if !script.is_empty() {
                        execute_fire_and_forget(wv, &script);
                    }
                }

                let _ = tx.send(WebViewEvent::NavigationCompleted {
                    tab_id: ctx.tab_id.clone(),
                    url,
                    title,
                    success,
                    web_error_status: status.0,
                });

                Ok(())
            })),
            &mut token,
        )
    }
}

fn attach_document_title_changed(
    webview: &ICoreWebView2,
    ctx: &TabHookContext,
    event_tx: &UnboundedSender<WebViewEvent>,
) -> windows_core::Result<()> {
    let tab_id = ctx.tab_id.clone();
    let tx = event_tx.clone();
    let mut token = 0i64;

    unsafe {
        webview.add_DocumentTitleChanged(
            &DocumentTitleChangedEventHandler::create(Box::new(move |sender, _| {
                let Some(wv) = sender else {
                    return Ok(());
                };
                let mut title_pwstr = PWSTR::null();
                wv.DocumentTitle(&mut title_pwstr)?;
                let title = take_pwstr(title_pwstr);
                let _ = tx.send(WebViewEvent::TitleChanged {
                    tab_id: tab_id.clone(),
                    title,
                });
                Ok(())
            })),
            &mut token,
        )
    }
}

fn attach_new_window_requested(
    webview: &ICoreWebView2,
    ctx: &TabHookContext,
    event_tx: &UnboundedSender<WebViewEvent>,
) -> windows_core::Result<()> {
    let workspace_id = ctx.workspace_id.clone();
    let is_shred = ctx.is_shred;
    let tx = event_tx.clone();
    let mut token = 0i64;

    unsafe {
        webview.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else {
                    return Ok(());
                };
                let mut uri_pwstr = PWSTR::null();
                args.Uri(&mut uri_pwstr)?;
                let uri = take_pwstr(uri_pwstr);
                args.SetHandled(true)?;

                if !uri.is_empty() {
                    let _ = tx.send(WebViewEvent::OpenNewTabRequested {
                        workspace_id: workspace_id.clone(),
                        url: uri,
                        peek: false,
                        shred: is_shred,
                    });
                }

                Ok(())
            })),
            &mut token,
        )?;
    }

    let close_tab_id = ctx.tab_id.clone();
    let close_tx = event_tx.clone();
    let mut close_token = 0i64;
    unsafe {
        webview.add_WindowCloseRequested(
            &WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
                let _ = close_tx.send(WebViewEvent::WindowCloseRequested {
                    tab_id: close_tab_id.clone(),
                });
                Ok(())
            })),
            &mut close_token,
        )
    }
}

fn extract_webview_cookies_and_ua(
    webview: Option<ICoreWebView2>,
    url: &str,
    on_done: impl FnOnce(Option<String>, Option<String>) + 'static,
) {
    let Some(wv) = webview else {
        on_done(None, None);
        return;
    };

    let ua = unsafe { wv.Settings().ok() }
        .and_then(|s| s.cast::<ICoreWebView2Settings2>().ok())
        .and_then(|s2| {
            let mut ptr = PWSTR::null();
            unsafe { s2.UserAgent(&mut ptr) }.ok().map(|_| take_pwstr(ptr))
        })
        .filter(|s| !s.is_empty());

    let Ok(wv2) = wv.cast::<ICoreWebView2_2>() else {
        on_done(None, ua);
        return;
    };
    let Ok(cm) = (unsafe { wv2.CookieManager() }) else {
        on_done(None, ua);
        return;
    };

    let cb = Rc::new(RefCell::new(Some(on_done)));
    let cb_done = Rc::clone(&cb);
    let ua_clone = ua.clone();
    let handler = GetCookiesCompletedHandler::create(Box::new(move |err, list| {
        let cookie_hdr = if err.is_ok()
            && let Some(list) = list
        {
            let mut count = 0u32;
            let _ = unsafe { list.Count(&mut count) };
            let mut pairs = Vec::with_capacity(count as usize);
            for idx in 0..count {
                if let Ok(cookie) = unsafe { list.GetValueAtIndex(idx) } {
                    let mut n_pw = PWSTR::null();
                    let mut v_pw = PWSTR::null();
                    let _ = unsafe { cookie.Name(&mut n_pw) };
                    let _ = unsafe { cookie.Value(&mut v_pw) };
                    let n = take_pwstr(n_pw);
                    let v = take_pwstr(v_pw);
                    if !n.is_empty() {
                        pairs.push(format!("{n}={v}"));
                    }
                }
            }
            (!pairs.is_empty()).then(|| pairs.join("; "))
        } else {
            None
        };
        if let Some(done) = cb_done.borrow_mut().take() {
            done(cookie_hdr, ua_clone.clone());
        }
        Ok(())
    }));

    if unsafe { cm.GetCookies(&HSTRING::from(url), &handler) }.is_err()
        && let Some(done) = cb.borrow_mut().take()
    {
        done(None, ua);
    }
}

pub fn extract_environment_pids(env: &ICoreWebView2Environment) -> Vec<u32> {
    let Ok(env8) = env.cast::<ICoreWebView2Environment8>() else {
        return Vec::new();
    };
    let Ok(collection) = (unsafe { env8.GetProcessInfos() }) else {
        return Vec::new();
    };
    let mut count = 0u32;
    if unsafe { collection.Count(&mut count) }.is_err() {
        return Vec::new();
    }
    let mut pids = Vec::with_capacity(count as usize);
    for idx in 0..count {
        if let Ok(info) = unsafe { collection.GetValueAtIndex(idx) } {
            let mut pid = 0i32;
            if unsafe { info.ProcessId(&mut pid) }.is_ok() && pid > 0 {
                pids.push(pid as u32);
            }
        }
    }
    pids
}

fn attach_download_starting(
    webview: &ICoreWebView2,
    ctx: &TabHookContext,
    downloads: &DownloadRegistry,
    event_tx: &UnboundedSender<WebViewEvent>,
) {
    let Ok(wv4) = webview.cast::<ICoreWebView2_4>() else {
        return;
    };

    let downloads_dir_ref = ctx.downloads_dir.clone();
    let download_cfg_ref = ctx.download_cfg.clone();
    let segmented_mgr = ctx.segmented_downloads.clone();
    let current_url_ref = ctx.current_url.clone();
    let tab_id = ctx.tab_id.clone();
    let is_shred = ctx.is_shred;
    let registry = downloads.clone();
    let tx = event_tx.clone();
    let mut token = 0i64;

    let _ = unsafe {
        wv4.add_DownloadStarting(
            &DownloadStartingEventHandler::create(Box::new(move |sender, args| {
                let Some(args) = args else {
                    return Ok(());
                };

                let op = args.DownloadOperation()?;
                let mut uri_pwstr = PWSTR::null();
                op.Uri(&mut uri_pwstr)?;
                let url = take_pwstr(uri_pwstr);

                let mut suggested_pwstr = PWSTR::null();
                args.ResultFilePath(&mut suggested_pwstr)?;
                let suggested = take_pwstr(suggested_pwstr);

                let base_dir = downloads_dir_ref
                    .read()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone()
                    .unwrap_or_else(DownloadRegistry::default_downloads_dir);
                let _ = fs::create_dir_all(&base_dir);

                let raw_name = Path::new(&suggested)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("download");
                let filename = sanitize_download_filename(raw_name);
                let dest_path = unique_download_path(&base_dir, &filename);
                let final_name = dest_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(&filename)
                    .to_string();

                let dl_cfg = download_cfg_ref
                    .read()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                let is_http = url.starts_with("http://") || url.starts_with("https://");

                if is_http
                    && dl_cfg.segmented_enabled
                    && let Some(mgr) = segmented_mgr.clone()
                {
                    args.SetCancel(true)?;
                    args.SetHandled(true)?;

                    let download_id = new_id();
                    let mut total_bytes_i64 = 0i64;
                    let _ = op.TotalBytesToReceive(&mut total_bytes_i64);
                    let total_bytes = (total_bytes_i64 > 0).then_some(total_bytes_i64 as u64);
                    let dangerous_warning = if dl_cfg.warn_dangerous {
                        dangerous_extension_warning(&final_name)
                    } else {
                        None
                    };

                    let record = DownloadRecord {
                        id: download_id.clone(),
                        url: url.clone(),
                        filename: final_name.clone(),
                        save_path: dest_path.to_string_lossy().into_owned(),
                        received_bytes: 0,
                        total_bytes,
                        status: DownloadStatus::InProgress,
                        started_at_ms: now_millis(),
                        streams_active: dl_cfg.streams.clamp(1, 16),
                        supports_range: false,
                        dangerous_warning,
                        is_shred,
                        ..DownloadRecord::default()
                    };
                    let _ = tx.send(WebViewEvent::DownloadStarted { download: record });

                    let referer = Some(
                        current_url_ref
                            .read()
                            .unwrap_or_else(PoisonError::into_inner)
                            .clone(),
                    )
                    .filter(|r| r.starts_with("http"));
                    let dl_id = download_id;
                    let t_id = tab_id.clone();
                    let dir_clone = base_dir;
                    let url_clone = url;
                    let url_for_req = url_clone.clone();
                    let sugg_clone = final_name;

                    extract_webview_cookies_and_ua(sender.clone(), &url_clone, move |cookie_header, user_agent| {
                        mgr.enqueue(DownloadRequestSpec {
                            id: dl_id,
                            tab_id: Some(t_id),
                            url: url_for_req,
                            suggested_filename: sugg_clone,
                            downloads_dir: dir_clone,
                            streams: dl_cfg.streams as usize,
                            segmented_enabled: dl_cfg.segmented_enabled,
                            warn_dangerous: dl_cfg.warn_dangerous,
                            cookie_header,
                            user_agent,
                            referer,
                            proxy: dl_cfg.proxy,
                            is_shred,
                        });
                    });
                    return Ok(());
                }

                args.SetResultFilePath(&HSTRING::from(dest_path.as_os_str()))?;
                args.SetHandled(true)?;

                let download_id = new_id();
                registry.insert(download_id.clone(), op.clone());

                let mut total_bytes_i64 = 0i64;
                let _ = op.TotalBytesToReceive(&mut total_bytes_i64);
                let total_bytes = (total_bytes_i64 > 0).then_some(total_bytes_i64 as u64);
                let dangerous_warning = if dl_cfg.warn_dangerous {
                    dangerous_extension_warning(&final_name)
                } else {
                    None
                };

                let record = DownloadRecord {
                    id: download_id.clone(),
                    url,
                    filename: final_name,
                    save_path: dest_path.to_string_lossy().into_owned(),
                    received_bytes: 0,
                    total_bytes,
                    status: DownloadStatus::InProgress,
                    started_at_ms: now_millis(),
                    streams_active: 1,
                    supports_range: false,
                    dangerous_warning,
                    is_shred,
                    ..DownloadRecord::default()
                };
                let _ = tx.send(WebViewEvent::DownloadStarted { download: record });

                let id_prog = download_id.clone();
                let tx_prog = tx.clone();
                let mut bytes_token = 0i64;
                let _ = op.add_BytesReceivedChanged(
                    &BytesReceivedChangedEventHandler::create(Box::new(move |dl_op, _| {
                        let Some(dl_op) = dl_op else {
                            return Ok(());
                        };
                        let mut recv = 0i64;
                        let mut total = 0i64;
                        let _ = dl_op.BytesReceived(&mut recv);
                        let _ = dl_op.TotalBytesToReceive(&mut total);
                        let _ = tx_prog.send(WebViewEvent::DownloadProgress {
                            id: id_prog.clone(),
                            received_bytes: recv.max(0) as u64,
                            total_bytes: (total > 0).then_some(total as u64),
                            speed_bps: 0,
                            eta_secs: None,
                            streams_active: 1,
                            supports_range: false,
                            segments: Vec::new(),
                        });
                        Ok(())
                    })),
                    &mut bytes_token,
                );

                let id_state = download_id;
                let tx_state = tx.clone();
                let reg_state = registry.clone();
                let mut state_token = 0i64;
                let _ = op.add_StateChanged(
                    &StateChangedEventHandler::create(Box::new(move |dl_op, _| {
                        let Some(dl_op) = dl_op else {
                            return Ok(());
                        };
                        let mut state = COREWEBVIEW2_DOWNLOAD_STATE::default();
                        dl_op.State(&mut state)?;

                        let status = match state {
                            COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS => DownloadStatus::InProgress,
                            COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED => {
                                reg_state.remove(&id_state);
                                DownloadStatus::Completed
                            }
                            COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED => {
                                let mut reason = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON::default();
                                let _ = dl_op.InterruptReason(&mut reason);
                                if reason == COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_PAUSED {
                                    DownloadStatus::Paused
                                } else if reason
                                    == COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_CANCELED
                                {
                                    reg_state.remove(&id_state);
                                    DownloadStatus::Cancelled
                                } else {
                                    reg_state.remove(&id_state);
                                    DownloadStatus::Failed
                                }
                            }
                            _ => DownloadStatus::InProgress,
                        };

                        let _ = tx_state.send(WebViewEvent::DownloadStateChanged {
                            id: id_state.clone(),
                            status,
                            received_bytes: None,
                            total_bytes: None,
                            error_message: None,
                        });
                        Ok(())
                    })),
                    &mut state_token,
                );

                Ok(())
            })),
            &mut token,
        )
    };
}

fn attach_accelerator_key_pressed(
    controller: &ICoreWebView2Controller,
    event_tx: &UnboundedSender<WebViewEvent>,
) -> windows_core::Result<()> {
    let tx = event_tx.clone();
    let mut token = 0i64;

    unsafe {
        controller.add_AcceleratorKeyPressed(
            &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else {
                    return Ok(());
                };

                let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
                args.KeyEventKind(&mut kind)?;
                if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                    && kind != COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN
                {
                    return Ok(());
                }

                let mut vk = 0u32;
                args.VirtualKey(&mut vk)?;

                let ctrl = GetKeyState(i32::from(VK_CONTROL.0)) < 0;
                let shift = GetKeyState(i32::from(VK_SHIFT.0)) < 0;
                let alt = GetKeyState(i32::from(VK_MENU.0)) < 0;

                if let Some(shortcut) = map_virtual_key_shortcut(vk, ctrl, shift, alt) {
                    args.SetHandled(true)?;
                    let _ = tx.send(WebViewEvent::ShortcutPressed { shortcut });
                }

                Ok(())
            })),
            &mut token,
        )
    }
}

fn attach_got_focus(
    controller: &ICoreWebView2Controller,
    ctx: &TabHookContext,
    event_tx: &UnboundedSender<WebViewEvent>,
) -> windows_core::Result<()> {
    let tab_id = ctx.tab_id.clone();
    let tx = event_tx.clone();
    let mut token = 0i64;

    unsafe {
        controller.add_GotFocus(
            &FocusChangedEventHandler::create(Box::new(move |_, _| {
                let _ = tx.send(WebViewEvent::PaneFocused {
                    tab_id: tab_id.clone(),
                });
                Ok(())
            })),
            &mut token,
        )
    }
}

fn map_virtual_key_shortcut(
    vk: u32,
    ctrl: bool,
    shift: bool,
    alt: bool,
) -> Option<BrowserShortcut> {
    if ctrl && !shift && !alt {
        match vk {
            0x54 => Some(BrowserShortcut::NewTab),          // 'T'
            0x57 => Some(BrowserShortcut::CloseTab),        // 'W'
            0x4C => Some(BrowserShortcut::FocusOmnibox),    // 'L'
            0x4B => Some(BrowserShortcut::CommandPalette),  // 'K'
            0x46 => Some(BrowserShortcut::FindInPage),      // 'F'
            0x52 => Some(BrowserShortcut::Reload),          // 'R'
            0x51 => Some(BrowserShortcut::Quit),            // 'Q'
            v if v == u32::from(VK_OEM_5.0) => Some(BrowserShortcut::SplitPane),
            _ => None,
        }
    } else if ctrl && shift && !alt {
        match vk {
            0x4E => Some(BrowserShortcut::NewShredTab),     // 'N'
            0x54 => Some(BrowserShortcut::ReopenClosedTab), // 'T'
            0x53 => Some(BrowserShortcut::ToggleShields),   // 'S'
            _ => None,
        }
    } else if !ctrl && !shift && !alt {
        match vk {
            v if v == u32::from(VK_F2.0) => Some(BrowserShortcut::CommandPalette),
            v if v == u32::from(VK_F11.0) => Some(BrowserShortcut::Fullscreen),
            v if v == u32::from(VK_F12.0) => Some(BrowserShortcut::DevTools),
            v if v == u32::from(VK_ESCAPE.0) => Some(BrowserShortcut::Escape),
            _ => None,
        }
    } else if !ctrl && !shift && alt {
        match vk {
            v if v == u32::from(VK_LEFT.0) => Some(BrowserShortcut::Back),
            v if v == u32::from(VK_RIGHT.0) => Some(BrowserShortcut::Forward),
            _ => None,
        }
    } else {
        None
    }
}

fn map_resource_context(ctx: COREWEBVIEW2_WEB_RESOURCE_CONTEXT) -> &'static str {
    match ctx {
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT => "document",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_STYLESHEET => "stylesheet",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE => "image",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA => "media",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FONT => "font",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT => "script",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST => "xhr",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH => "fetch",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_WEBSOCKET => "websocket",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING => "ping",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_CSP_VIOLATION_REPORT => "csp_report",
        _ => "other",
    }
}

fn read_referer_header(request: &ICoreWebView2WebResourceRequest) -> Option<String> {
    let headers = unsafe { request.Headers() }.ok()?;
    let mut val = PWSTR::null();
    unsafe { headers.GetHeader(w!("Referer"), &mut val) }.ok()?;
    let referer = take_pwstr(val);
    if referer.trim().is_empty() {
        None
    } else {
        Some(referer)
    }
}

fn is_tls_or_connection_error(status: COREWEBVIEW2_WEB_ERROR_STATUS) -> bool {
    matches!(
        status,
        COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_COMMON_NAME_IS_INCORRECT
            | COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_EXPIRED
            | COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_REVOKED
            | COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_IS_INVALID
            | COREWEBVIEW2_WEB_ERROR_STATUS_SERVER_UNREACHABLE
            | COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_ABORTED
            | COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_RESET
            | COREWEBVIEW2_WEB_ERROR_STATUS_CANNOT_CONNECT
            | COREWEBVIEW2_WEB_ERROR_STATUS_TIMEOUT
    )
}

fn sanitize_download_filename(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        "download".to_string()
    } else {
        trimmed.to_string()
    }
}

fn unique_download_path(dir: &Path, filename: &str) -> PathBuf {
    let candidate = dir.join(filename);
    if !candidate.exists() {
        return candidate;
    }

    let p = Path::new(filename);
    let stem = p
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("download");
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");

    for idx in 1..1000 {
        let numbered = if ext.is_empty() {
            format!("{stem} ({idx})")
        } else {
            format!("{stem} ({idx}).{ext}")
        };
        let next = dir.join(numbered);
        if !next.exists() {
            return next;
        }
    }

    dir.join(format!("{stem}_{}", new_id()))
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

#[allow(dead_code)]
fn _assert_send_sync_types() {
    fn assert_send<T: Send>() {}
    assert_send::<WebViewEvent>();
    assert_send::<BrowserShortcut>();
}
