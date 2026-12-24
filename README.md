# AetherBrowser

A Windows desktop browser built in Rust with `iced` (`0.14.0`, `tiny-skia`), `iced_aw`, `lucide-icons`, `wry` + `webview2-com`, Brave's `adblock` engine, and `ureq`.

## Key Features

- **Multi-Stream Segmented Downloader (`src/downloader.rs`)**:
  - Intercepts HTTP/HTTPS downloads from WebView2 `DownloadStarting`, reuses WebView2 cookies and User-Agent, probes `Accept-Ranges` / `Content-Length`, and splits downloads into `1`–`16` concurrent streams with idle-worker tail-splitting.
  - Supports pause/resume/cancel, proxy routing, 16-bucket per-segment progress visualization, executable warnings, automatic fallback for unknown-length/non-range servers, and automatic cleanup for Shred tabs.
- **Liquid Glass UI (`src/ui/theme.rs`, `src/ui/chrome.rs`, `src/ui/popups.rs`, `src/ui/pages.rs`)**:
  - Dark & Light Liquid Glass palettes, Windows 11 DWM rounded corners (`DWMWCP_ROUND`), dark titlebar attribute (`DWMWA_USE_IMMERSIVE_DARK_MODE`), transparent Acrylic popups (`DWMSBT_TRANSIENTWINDOW`), workspaces, split views, vertical/horizontal tabs, Spotlight Command Palette (`Ctrl+K` / `F2`), and Reader Mode.
- **Low-RAM Engine & Live Memory Telemetry (`src/webview.rs`, `src/store.rs`)**:
  - Configurable WebView cap (`max_active_webviews`), automatic background tab discarding to 0 MB renderer RAM, Chromium low-memory flags (`--process-per-site`, `--renderer-process-limit=4`, `--disable-background-networking`), **Reclaim Memory Now**, and real Win32 `GetProcessMemoryInfo` reporting across the host process and active WebView2 child processes.
- **Ad Blocking, Safety & Encrypted Networking (`src/shields.rs`, `src/hooks.rs`)**:
  - Built-in `adblock-rust` filter lists (EasyList, EasyPrivacy, uBlock filters/annoyances, Peter Lowe, EasyList Cookie, URLHaus Malware) plus zero-latency bootstrap selectors, cosmetic cookie/banner hiding, WebRTC `iceTransportPolicy: 'relay'` IP-leak protection, and a URL Threat Shield interstitial for phishing/malware/credential-spoof/Punycode (`xn--`) URLs.
  - Configurable Encrypted DNS-over-HTTPS (`Cloudflare`, `Quad9`, `Mullvad`, `AdGuard`, `System`, `Custom`) and Proxy/Tor tunneling (`Direct`, `Http`, `Socks5`, `TorLocal`) synchronized across WebView2 and the segmented downloader.
- **Shred Mode — Zero-Trace Ephemeral Tabs (`Ctrl+Shift+N`)**:
  - Each Shred tab runs in an isolated `_shred_<id>` `WebContext` with `with_incognito(true)`, inherits Shred isolation across `window.open`, writes nothing to `session.json`, `history.json`, `closed_tabs`, or `downloads.json`, and terminates its isolated WebView2 child processes and wipes its profile directory and downloads immediately on tab close or browser exit.

## Building & Testing

### Prerequisites
- Windows 10/11 with Microsoft Edge WebView2 Runtime
- Rust toolchain (`stable-x86_64-pc-windows-gnu` or MSVC; `.cargo/config.toml` includes GNU linker flags for `iced_aw`)

### Commands
```powershell
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

The release executable is built at `target\release\aether.exe` (with `WebView2Loader.dll` copied next to it by `build.rs`).
