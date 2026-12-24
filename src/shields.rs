use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Write;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use adblock::FilterSet;
use adblock::lists::ParseOptions;
use adblock::request::Request;
use adblock::resources::{MimeType, PermissionMask, Resource, ResourceType};
use base64::{Engine as _, prelude::BASE64_STANDARD};
use serde::{Deserialize, Serialize};

use crate::util::{extract_host, is_same_site};

const MAX_LIST_BODY_BYTES: u64 = 25 * 1024 * 1024;
const LIST_FETCH_TIMEOUT: Duration = Duration::from_secs(20);
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ShieldsMode {
    #[default]
    Standard,
    Aggressive,
    Disabled,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SiteShieldsPolicy {
    pub mode: ShieldsMode,
    pub block_scripts: bool,
    pub https_first: bool,
    pub strip_tracking: bool,
    pub anti_fingerprint: bool,
    pub block_annoyances: bool,
    pub malware_phishing_shield: bool,
    pub webrtc_protection: bool,
}

impl Default for SiteShieldsPolicy {
    fn default() -> Self {
        Self {
            mode: ShieldsMode::Standard,
            block_scripts: false,
            https_first: true,
            strip_tracking: true,
            anti_fingerprint: true,
            block_annoyances: true,
            malware_phishing_shield: true,
            webrtc_protection: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreatKind {
    MalwareHost,
    PhishingDomain,
    DeceptiveCredentialUrl,
}

impl ThreatKind {
    pub fn label(&self) -> &'static str {
        match self {
            Self::MalwareHost => "Malware & Unwanted Software",
            Self::PhishingDomain => "Phishing / Deceptive Site",
            Self::DeceptiveCredentialUrl => "Deceptive URL Authority Spoof",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreatVerdict {
    pub kind: ThreatKind,
    pub host: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FilterListSpec {
    pub id: String,
    pub name: String,
    pub url: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestVerdict {
    Allow,
    Block {
        estimated_bytes: u64,
        rule_hint: Option<String>,
    },
    Redirect {
        content: String,
        mime_type: String,
        estimated_bytes: u64,
    },
}

#[derive(Debug, Clone, Default)]
pub struct CosmeticPayload {
    pub css_selectors: Vec<String>,
    pub injected_script: String,
    pub exceptions: HashSet<String>,
    pub generichide: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct ShieldsCacheMeta {
    last_refreshed_ms: u64,
    etags: HashMap<String, String>,
}

pub fn default_filter_lists() -> Vec<FilterListSpec> {
    ShieldsEngine::default_filter_lists()
}

#[derive(Clone)]
pub struct ShieldsEngine {
    engine: Arc<RwLock<Arc<adblock::Engine>>>,
    https_fallback_hosts: Arc<RwLock<HashSet<String>>>,
    bypassed_threat_hosts: Arc<RwLock<HashSet<String>>>,
}

impl ShieldsEngine {
    pub fn default_filter_lists() -> Vec<FilterListSpec> {
        vec![
            FilterListSpec {
                id: "easylist".to_string(),
                name: "EasyList".to_string(),
                url: "https://easylist.to/easylist/easylist.txt".to_string(),
                enabled: true,
            },
            FilterListSpec {
                id: "easyprivacy".to_string(),
                name: "EasyPrivacy".to_string(),
                url: "https://easylist.to/easylist/easyprivacy.txt".to_string(),
                enabled: true,
            },
            FilterListSpec {
                id: "ublock-filters".to_string(),
                name: "uBlock Filters".to_string(),
                url: "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/filters.txt"
                    .to_string(),
                enabled: true,
            },
            FilterListSpec {
                id: "peter-lowe".to_string(),
                name: "Peter Lowe's Ad & Tracker Server List".to_string(),
                url: "https://pgl.yoyo.org/adservers/serverlist.php?hostformat=adblockplus&showintro=0&mimetype=plaintext"
                    .to_string(),
                enabled: true,
            },
            FilterListSpec {
                id: "easylist-cookie".to_string(),
                name: "EasyList Cookie (Consent Banner Shield)".to_string(),
                url: "https://secure.fanboy.co.nz/fanboy-cookiemonster.txt".to_string(),
                enabled: true,
            },
            FilterListSpec {
                id: "ublock-annoyances".to_string(),
                name: "uBlock Annoyances & Overlays".to_string(),
                url: "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/annoyances-others.txt"
                    .to_string(),
                enabled: true,
            },
            FilterListSpec {
                id: "urlhaus-malware".to_string(),
                name: "Malicious URL Threat Blocklist".to_string(),
                url: "https://malware-filter.gitlab.io/malware-filter/urlhaus-filter-ag.txt"
                    .to_string(),
                enabled: true,
            },
        ]
    }

    pub fn bootstrap_rules() -> &'static str {
        concat!(
            "! AetherBrowser built-in zero-latency bootstrap rules\n",
            "||doubleclick.net^\n",
            "||googlesyndication.com^\n",
            "||pagead2.googlesyndication.com^\n",
            "||googleadservices.com^\n",
            "||google-analytics.com^\n",
            "||googletagmanager.com^\n",
            "||connect.facebook.net^\n",
            "||pixel.facebook.com^\n",
            "||adservice.google.com^\n",
            "||ads.youtube.com^\n",
            "||scorecardresearch.com^\n",
            "||criteo.com^\n",
            "||taboola.com^\n",
            "||outbrain.com^\n",
            "||quantserve.com^\n",
            "||amazon-adsystem.com^\n",
            "||ads-twitter.com^\n",
            "||analytics.tiktok.com^\n",
            "||bat.bing.com^\n",
            "||hotjar.com^\n",
            "||mixpanel.com^\n",
            "||amplitude.com^\n",
            "||doubleclick.net/instream/ad_status.js$script,redirect=noopjs\n",
            "##.ad-banner\n",
            "##.advertisement\n",
            "###ad-slot\n",
            "##div[data-ad-slot]\n",
            "##ins.adsbygoogle\n",
            "##ytd-ad-slot-renderer\n",
            "##.ytp-ad-module\n",
            "###onetrust-consent-sdk\n",
            "###CybotCookiebotDialog\n",
            "example.com##.sponsored-box\n",
        )
    }

    pub fn bootstrap_resources() -> Vec<Resource> {
        const GIF_1X1: &[u8] = &[
            0x47, 0x49, 0x46, 0x38, 0x39, 0x61, 0x01, 0x00, 0x01, 0x00, 0x80, 0x00, 0x00, 0xff,
            0xff, 0xff, 0x00, 0x00, 0x00, 0x21, 0xf9, 0x04, 0x01, 0x00, 0x00, 0x00, 0x00, 0x2c,
            0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x02, 0x02, 0x44, 0x01, 0x00,
            0x3b,
        ];
        const PNG_2X2: &[u8] = &[
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x02, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x72, 0xb6, 0x0d, 0x24, 0x00, 0x00, 0x00, 0x0b, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0x60, 0x00, 0x02, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4,
            0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];

        vec![
            Resource {
                name: "noopjs".to_string(),
                aliases: vec!["noop.js".to_string()],
                kind: ResourceType::Mime(MimeType::ApplicationJavascript),
                content: BASE64_STANDARD.encode("(function(){})();\n"),
                dependencies: Vec::new(),
                permission: PermissionMask::default(),
            },
            Resource {
                name: "noop.txt".to_string(),
                aliases: vec!["nooptext".to_string()],
                kind: ResourceType::Mime(MimeType::TextPlain),
                content: BASE64_STANDARD.encode(""),
                dependencies: Vec::new(),
                permission: PermissionMask::default(),
            },
            Resource {
                name: "noop.css".to_string(),
                aliases: vec!["noopcss".to_string()],
                kind: ResourceType::Mime(MimeType::TextCss),
                content: BASE64_STANDARD.encode("/* noop */\n"),
                dependencies: Vec::new(),
                permission: PermissionMask::default(),
            },
            Resource {
                name: "1x1-transparent.gif".to_string(),
                aliases: vec!["1x1.gif".to_string()],
                kind: ResourceType::Mime(MimeType::ImageGif),
                content: BASE64_STANDARD.encode(GIF_1X1),
                dependencies: Vec::new(),
                permission: PermissionMask::default(),
            },
            Resource {
                name: "2x2-transparent.png".to_string(),
                aliases: vec!["2x2.png".to_string()],
                kind: ResourceType::Mime(MimeType::ImagePng),
                content: BASE64_STANDARD.encode(PNG_2X2),
                dependencies: Vec::new(),
                permission: PermissionMask::default(),
            },
        ]
    }

    pub fn compute_cache_key(enabled_lists: &[FilterListSpec], custom_rules: &[String]) -> String {
        let mut list_ids: Vec<&str> = enabled_lists
            .iter()
            .filter(|l| l.enabled)
            .map(|l| l.id.as_str())
            .collect();
        list_ids.sort_unstable();

        // Deterministic 128-bit FNV-1a over sorted enabled list IDs and custom rules.
        let mut h1: u64 = 0xcbf29ce484222325;
        let mut h2: u64 = 0xaf63bd4c8601b7df;

        let mut feed = |bytes: &[u8]| {
            for &b in bytes {
                h1 ^= u64::from(b);
                h1 = h1.wrapping_mul(0x100000001b3);
                h2 ^= u64::from(b).wrapping_add(0x9e);
                h2 = h2.wrapping_mul(0x100000001b3);
            }
        };

        feed(b"lists:");
        for id in list_ids {
            feed(&(id.len() as u64).to_le_bytes());
            feed(id.as_bytes());
        }
        feed(b"custom:");
        for rule in custom_rules {
            feed(&(rule.len() as u64).to_le_bytes());
            feed(rule.as_bytes());
        }

        format!("{h1:016x}{h2:016x}")
    }

    pub fn new_bootstrap(custom_rules: &[String]) -> Self {
        let engine = Self::compile_from_lists(
            &[(Self::bootstrap_rules(), ParseOptions::default())],
            custom_rules,
            Self::bootstrap_resources(),
        );
        Self {
            engine: Arc::new(RwLock::new(Arc::new(engine))),
            https_fallback_hosts: Arc::new(RwLock::new(HashSet::new())),
            bypassed_threat_hosts: Arc::new(RwLock::new(HashSet::new())),
        }
    }

    pub fn compile_from_lists(
        lists: &[(&str, ParseOptions)],
        custom_rules: &[String],
        resources: Vec<Resource>,
    ) -> adblock::Engine {
        let mut filter_set = FilterSet::new(false);
        for (list_text, opts) in lists {
            if !list_text.is_empty() {
                filter_set.add_filter_list((*list_text).to_string(), *opts);
            }
        }
        if !custom_rules.is_empty() {
            let joined = custom_rules.join("\n");
            filter_set.add_filter_list(joined, ParseOptions::default());
        }
        let mut engine = adblock::Engine::new_with_filter_set(filter_set);
        engine.use_resources(resources);
        engine
    }

    pub fn load_or_init(
        cache_dir: &Path,
        enabled_lists: &[FilterListSpec],
        custom_rules: &[String],
    ) -> Self {
        let cache_key = Self::compute_cache_key(enabled_lists, custom_rules);
        let dat_path = shields_dir(cache_dir).join(format!("{cache_key}.dat"));

        if let Ok(bytes) = fs::read(&dat_path) {
            let mut engine = adblock::Engine::default();
            if engine.deserialize(&bytes).is_ok() {
                engine.use_resources(Self::bootstrap_resources());
                return Self {
                    engine: Arc::new(RwLock::new(Arc::new(engine))),
                    https_fallback_hosts: Arc::new(RwLock::new(HashSet::new())),
                    bypassed_threat_hosts: Arc::new(RwLock::new(HashSet::new())),
                };
            }
        }

        Self::new_bootstrap(custom_rules)
    }

    pub fn swap_engine(&self, new_engine: Arc<adblock::Engine>) {
        let mut guard = self
            .engine
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = new_engine;
    }

    pub fn save_dat_cache(
        engine: &adblock::Engine,
        cache_dir: &Path,
        cache_key: &str,
    ) -> std::io::Result<()> {
        let dest = shields_dir(cache_dir).join(format!("{cache_key}.dat"));
        let bytes = engine.serialize();
        write_bytes_atomic(&dest, &bytes)
    }

    pub fn refresh_lists_blocking(
        cache_dir: &Path,
        lists: &[FilterListSpec],
        custom_rules: &[String],
    ) -> Result<Arc<adblock::Engine>, String> {
        let dir = shields_dir(cache_dir);
        let raw_dir = dir.join("raw");
        fs::create_dir_all(&raw_dir)
            .map_err(|e| format!("failed to create shields raw dir: {e}"))?;

        let meta_path = dir.join("meta.json");
        let mut meta = fs::read_to_string(&meta_path)
            .ok()
            .and_then(|s| serde_json::from_str::<ShieldsCacheMeta>(&s).ok())
            .unwrap_or_default();

        let agent: ureq::Agent = ureq::Agent::config_builder()
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .provider(ureq::tls::TlsProvider::NativeTls)
                    .build(),
            )
            .http_status_as_error(false)
            .timeout_global(Some(LIST_FETCH_TIMEOUT))
            .build()
            .into();

        let enabled_lists: Vec<&FilterListSpec> = lists.iter().filter(|l| l.enabled).collect();
        let mut loaded_texts: Vec<String> = Vec::with_capacity(enabled_lists.len());
        let mut errors: Vec<String> = Vec::new();

        for spec in &enabled_lists {
            let safe_id = sanitize_list_id(&spec.id);
            let raw_path = raw_dir.join(format!("{safe_id}.txt"));
            let mut req = agent
                .get(&spec.url)
                .header("User-Agent", "AetherBrowser/0.1");
            if let Some(etag) = meta.etags.get(&spec.id) {
                req = req.header("If-None-Match", etag);
            }

            match req.call() {
                Ok(mut resp) => {
                    let status = resp.status().as_u16();
                    if status == 304 {
                        if let Ok(cached) = fs::read_to_string(&raw_path) {
                            loaded_texts.push(cached);
                        } else {
                            errors.push(format!("{}: 304 without local raw cache", spec.id));
                        }
                    } else if (200..300).contains(&status) {
                        if let Some(new_etag) = resp
                            .headers()
                            .get("etag")
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_string)
                        {
                            meta.etags.insert(spec.id.clone(), new_etag);
                        }

                        match resp
                            .body_mut()
                            .with_config()
                            .limit(MAX_LIST_BODY_BYTES)
                            .lossy_utf8(true)
                            .read_to_string()
                        {
                            Ok(body) => {
                                let _ = write_bytes_atomic(&raw_path, body.as_bytes());
                                loaded_texts.push(body);
                            }
                            Err(e) => {
                                errors.push(format!("{}: body read failed: {e}", spec.id));
                                if let Ok(cached) = fs::read_to_string(&raw_path) {
                                    loaded_texts.push(cached);
                                }
                            }
                        }
                    } else {
                        errors.push(format!("{}: HTTP {status}", spec.id));
                        if let Ok(cached) = fs::read_to_string(&raw_path) {
                            loaded_texts.push(cached);
                        }
                    }
                }
                Err(e) => {
                    errors.push(format!("{}: request failed: {e}", spec.id));
                    if let Ok(cached) = fs::read_to_string(&raw_path) {
                        loaded_texts.push(cached);
                    }
                }
            }
        }

        if !enabled_lists.is_empty() && loaded_texts.is_empty() {
            return Err(format!(
                "no filter lists could be fetched or loaded from cache: {}",
                errors.join("; ")
            ));
        }

        let mut list_refs: Vec<(&str, ParseOptions)> = Vec::with_capacity(loaded_texts.len() + 1);
        list_refs.push((Self::bootstrap_rules(), ParseOptions::default()));
        for text in &loaded_texts {
            list_refs.push((text.as_str(), ParseOptions::default()));
        }

        let compiled =
            Self::compile_from_lists(&list_refs, custom_rules, Self::bootstrap_resources());
        let cache_key = Self::compute_cache_key(lists, custom_rules);
        Self::save_dat_cache(&compiled, cache_dir, &cache_key)
            .map_err(|e| format!("failed to write dat cache: {e}"))?;

        meta.last_refreshed_ms = now_millis();
        if let Ok(meta_json) = serde_json::to_string_pretty(&meta) {
            let _ = write_bytes_atomic(&meta_path, meta_json.as_bytes());
        }

        Ok(Arc::new(compiled))
    }

    pub fn check_request(
        &self,
        url: &str,
        source_url: &str,
        resource_type: &str,
        policy: &SiteShieldsPolicy,
    ) -> RequestVerdict {
        if policy.mode == ShieldsMode::Disabled || !is_filterable_scheme(url) {
            return RequestVerdict::Allow;
        }

        if policy.block_scripts && resource_type.eq_ignore_ascii_case("script") {
            let should_block_script = match policy.mode {
                ShieldsMode::Standard => !is_same_site(url, source_url),
                ShieldsMode::Aggressive => true,
                ShieldsMode::Disabled => false,
            };
            if should_block_script {
                return RequestVerdict::Block {
                    estimated_bytes: estimate_bytes_for_type(resource_type),
                    rule_hint: Some("block_scripts".to_string()),
                };
            }
        }

        let Ok(req) = Request::new(url, source_url, resource_type, "get") else {
            return RequestVerdict::Allow;
        };

        let engine = Arc::clone(
            &self
                .engine
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        let result = engine.check_network_request(&req);

        let enforced = match policy.mode {
            ShieldsMode::Aggressive => result.should_block(),
            ShieldsMode::Standard => result.should_block() && (req.is_third_party || result.important),
            ShieldsMode::Disabled => false,
        };

        if let Some(raw_redirect) = result.redirect.as_deref()
            && result.exception.is_none()
            && (enforced
                || policy.mode == ShieldsMode::Aggressive
                || req.is_third_party
                || result.important)
        {
            let (content, mime_type) = decode_redirect_payload(raw_redirect, resource_type);
            return RequestVerdict::Redirect {
                content,
                mime_type,
                estimated_bytes: estimate_bytes_for_type(resource_type),
            };
        }

        if enforced {
            return RequestVerdict::Block {
                estimated_bytes: estimate_bytes_for_type(resource_type),
                rule_hint: result.filter.and_then(|f| f.raw_line),
            };
        }

        RequestVerdict::Allow
    }

    pub fn cosmetic_payload(&self, url: &str, policy: &SiteShieldsPolicy) -> CosmeticPayload {
        if policy.mode == ShieldsMode::Disabled || !is_filterable_scheme(url) {
            return CosmeticPayload::default();
        }

        let engine = Arc::clone(
            &self
                .engine
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        let res = engine.url_cosmetic_resources(url);
        let mut css_selectors: Vec<String> = res.hide_selectors.into_iter().collect();
        css_selectors.sort_unstable();

        CosmeticPayload {
            css_selectors,
            injected_script: res.injected_script,
            exceptions: res.exceptions,
            generichide: res.generichide,
        }
    }

    pub fn hidden_class_id_selectors(
        &self,
        classes: &[String],
        ids: &[String],
        exceptions: &HashSet<String>,
    ) -> Vec<String> {
        let engine = Arc::clone(
            &self
                .engine
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        engine.hidden_class_id_selectors(classes, ids, exceptions)
    }

    pub fn cosmetic_script(&self, url: &str, policy: &SiteShieldsPolicy) -> String {
        if policy.mode == ShieldsMode::Disabled || !is_filterable_scheme(url) {
            return String::new();
        }

        let payload = self.cosmetic_payload(url, policy);
        let css_rule = if payload.css_selectors.is_empty() {
            String::new()
        } else {
            format!(
                "{} {{ display: none !important; }}",
                payload.css_selectors.join(", ")
            )
        };
        let css_literal = serde_json::to_string(&css_rule)
            .unwrap_or_else(|_| "\"\"".to_string())
            .replace("</", "<\\/");

        let mut js = String::from("(function() {\n  'use strict';\n");

        if !css_rule.is_empty() {
            js.push_str("  try {\n");
            js.push_str("    var css = ");
            js.push_str(&css_literal);
            js.push_str(";\n");
            js.push_str(
                "    var el = document.getElementById('aether-cosmetic');\n\
                 if (!el) {\n\
                   el = document.createElement('style');\n\
                   el.id = 'aether-cosmetic';\n\
                   (document.head || document.documentElement).appendChild(el);\n\
                 }\n\
                 if (el.textContent !== css) { el.textContent = css; }\n",
            );
            js.push_str("  } catch (_) {}\n");
        }

        if !payload.injected_script.is_empty() {
            js.push_str("  try {\n");
            js.push_str(&payload.injected_script);
            js.push_str("\n  } catch (_) {}\n");
        }

        if !payload.generichide {
            js.push_str(
                "  try {\n\
                 if (!window.__aetherCosmeticScanInstalled && window.ipc && typeof window.ipc.postMessage === 'function') {\n\
                   window.__aetherCosmeticScanInstalled = true;\n\
                   var seenClasses = new Set();\n\
                   var seenIds = new Set();\n\
                   var pending = null;\n\
                   var flushScan = function() {\n\
                     pending = null;\n\
                     var newClasses = [];\n\
                     var newIds = [];\n\
                     var nodes = document.querySelectorAll('[class],[id]');\n\
                     for (var i = 0; i < nodes.length; i++) {\n\
                       var n = nodes[i];\n\
                       if (n.id && !seenIds.has(n.id)) { seenIds.add(n.id); newIds.push(n.id); }\n\
                       if (n.classList) {\n\
                         for (var j = 0; j < n.classList.length; j++) {\n\
                           var c = n.classList[j];\n\
                           if (c && !seenClasses.has(c)) { seenClasses.add(c); newClasses.push(c); }\n\
                         }\n\
                       }\n\
                     }\n\
                     if (newClasses.length > 0 || newIds.length > 0) {\n\
                       window.ipc.postMessage(JSON.stringify({\n\
                         type: 'cosmetic_scan',\n\
                         url: String(location.href || ''),\n\
                         classes: newClasses,\n\
                         ids: newIds\n\
                       }));\n\
                     }\n\
                   };\n\
                   var scheduleScan = function() {\n\
                     if (!pending) { pending = setTimeout(flushScan, 120); }\n\
                   };\n\
                   if (document.documentElement) {\n\
                     new MutationObserver(scheduleScan).observe(document.documentElement, { childList: true, subtree: true, attributes: true, attributeFilter: ['class', 'id'] });\n\
                   }\n\
                   if (document.readyState === 'loading') {\n\
                     document.addEventListener('DOMContentLoaded', scheduleScan, { once: true });\n\
                   } else {\n\
                     scheduleScan();\n\
                   }\n\
                 }\n\
               } catch (_) {}\n",
            );
        }

        if policy.anti_fingerprint {
            js.push_str(
                "  try {\n\
                 if (!window.__aetherAntiFpInstalled) {\n\
                   window.__aetherAntiFpInstalled = true;\n\
                   try { Object.defineProperty(navigator, 'doNotTrack', { get: function() { return '1'; }, configurable: true }); } catch (_) {}\n\
                   try {\n\
                     var hc = Number(navigator.hardwareConcurrency || 4);\n\
                     var clampedHc = hc > 4 ? 4 : hc;\n\
                     Object.defineProperty(navigator, 'hardwareConcurrency', { get: function() { return clampedHc; }, configurable: true });\n\
                   } catch (_) {}\n\
                   try {\n\
                     if ('deviceMemory' in navigator) {\n\
                       var dm = Number(navigator.deviceMemory || 4);\n\
                       var clampedDm = dm > 4 ? 4 : dm;\n\
                       Object.defineProperty(navigator, 'deviceMemory', { get: function() { return clampedDm; }, configurable: true });\n\
                     }\n\
                   } catch (_) {}\n\
                   try {\n\
                     var origGetImageData = CanvasRenderingContext2D.prototype.getImageData;\n\
                     CanvasRenderingContext2D.prototype.getImageData = function(sx, sy, sw, sh) {\n\
                       var img = origGetImageData.apply(this, arguments);\n\
                       if (img && img.data && img.data.length >= 4) {\n\
                         img.data[0] = img.data[0] ^ 1;\n\
                       }\n\
                       return img;\n\
                     };\n\
                   } catch (_) {}\n\
                 }\n\
               } catch (_) {}\n",
            );
        }

        if policy.webrtc_protection {
            js.push_str(
                "  try {\n\
                 if (!window.__aetherWebRtcProtected) {\n\
                   window.__aetherWebRtcProtected = true;\n\
                   var wrapRtc = function(Orig) {\n\
                     if (!Orig) return Orig;\n\
                     return function(config) {\n\
                       var c = config ? Object.assign({}, config) : {};\n\
                       c.iceTransportPolicy = 'relay';\n\
                       return new Orig(c);\n\
                     };\n\
                   };\n\
                   if (window.RTCPeerConnection) { window.RTCPeerConnection = wrapRtc(window.RTCPeerConnection); }\n\
                   if (window.webkitRTCPeerConnection) { window.webkitRTCPeerConnection = wrapRtc(window.webkitRTCPeerConnection); }\n\
                 }\n\
               } catch (_) {}\n",
            );
        }

        if policy.block_annoyances {
            js.push_str(
                "  try {\n\
                 if (!document.getElementById('aether-annoyance-cosmetic')) {\n\
                   var st = document.createElement('style');\n\
                   st.id = 'aether-annoyance-cosmetic';\n\
                   st.textContent = '#onetrust-consent-sdk,#CybotCookiebotDialog,.osano-cm-window,.fc-consent-root,.qc-cmp2-container{display:none!important;}';\n\
                   (document.head || document.documentElement).appendChild(st);\n\
                 }\n\
               } catch (_) {}\n",
            );
        }

        js.push_str("})();\n");
        js
    }

    pub fn maybe_upgrade_https(&self, url: &str, policy: &SiteShieldsPolicy) -> Option<String> {
        if !policy.https_first {
            return None;
        }
        let prefix = url.get(..7)?;
        if !prefix.eq_ignore_ascii_case("http://") {
            return None;
        }
        let host = extract_host(url)?;
        if is_local_or_private_host(&host) {
            return None;
        }
        let guard = self
            .https_fallback_hosts
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.contains(&host) {
            return None;
        }
        Some(format!("https://{}", &url[7..]))
    }

    pub fn mark_https_fallback(&self, host: &str) {
        let normalized = extract_host(host).unwrap_or_else(|| host.trim().to_ascii_lowercase());
        if normalized.is_empty() {
            return;
        }
        let mut guard = self
            .https_fallback_hosts
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.insert(normalized);
    }

    pub fn bypass_threat_host(&self, host: &str) {
        let normalized = extract_host(host).unwrap_or_else(|| host.trim().to_ascii_lowercase());
        if normalized.is_empty() {
            return;
        }
        self.bypassed_threat_hosts
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(normalized);
    }

    pub fn check_threat_url(&self, url: &str, policy: &SiteShieldsPolicy) -> Option<ThreatVerdict> {
        if !policy.malware_phishing_shield || !is_filterable_scheme(url) {
            return None;
        }
        let host = extract_host(url)?;
        if self
            .bypassed_threat_hosts
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&host)
        {
            return None;
        }

        if let Some((_, rest)) = url.split_once("://") {
            let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
            if authority.contains('@') {
                return Some(ThreatVerdict {
                    kind: ThreatKind::DeceptiveCredentialUrl,
                    host,
                    reason: "URL embeds an '@' credential trap attempting to disguise the true host."
                        .to_string(),
                });
            }
        }

        const KNOWN_THREAT_MARKERS: &[&str] = &[
            "malware.testing.google.test",
            "phishing.testing.google.test",
            "testsafebrowsing.appspot.com",
            "ianfette.org",
        ];
        if KNOWN_THREAT_MARKERS
            .iter()
            .any(|m| host == *m || host.ends_with(&format!(".{m}")))
        {
            return Some(ThreatVerdict {
                kind: ThreatKind::MalwareHost,
                host,
                reason: "Matched AetherBrowser known malware/phishing threat domain database."
                    .to_string(),
            });
        }

        if host.contains("xn--")
            && [
                "paypal", "apple", "google", "microsoft", "github", "binance", "coinbase",
            ]
            .iter()
            .any(|brand| host.contains(brand))
        {
            return Some(ThreatVerdict {
                kind: ThreatKind::PhishingDomain,
                host,
                reason: "Suspicious punycode IDN domain resembling a sensitive brand."
                    .to_string(),
            });
        }

        None
    }
}

fn shields_dir(cache_dir: &Path) -> PathBuf {
    cache_dir.join("shields")
}

fn sanitize_list_id(id: &str) -> String {
    let cleaned: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "list".to_string()
    } else {
        cleaned
    }
}

fn write_bytes_atomic(dest: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let file_name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("cache");
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = dest.with_file_name(format!("{file_name}.{}.{seq}.tmp", std::process::id()));

    let res = (|| -> std::io::Result<()> {
        let mut file = File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        let mut last_err = None;
        for _ in 0..8 {
            match fs::rename(&tmp, dest) {
                Ok(()) => return Ok(()),
                Err(err)
                    if err.kind() == std::io::ErrorKind::PermissionDenied
                        || err.raw_os_error() == Some(32) =>
                {
                    last_err = Some(err);
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(err) => return Err(err),
            }
        }
        Err(last_err.unwrap_or_else(|| std::io::Error::other("rename failed")))
    })();

    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn is_filterable_scheme(url: &str) -> bool {
    let Some(colon) = url.find("://") else {
        return false;
    };
    let scheme = &url[..colon];
    scheme.eq_ignore_ascii_case("http")
        || scheme.eq_ignore_ascii_case("https")
        || scheme.eq_ignore_ascii_case("ws")
        || scheme.eq_ignore_ascii_case("wss")
}

fn estimate_bytes_for_type(resource_type: &str) -> u64 {
    if resource_type.eq_ignore_ascii_case("script") {
        28_000
    } else if resource_type.eq_ignore_ascii_case("image")
        || resource_type.eq_ignore_ascii_case("imageset")
    {
        18_000
    } else if resource_type.eq_ignore_ascii_case("subdocument")
        || resource_type.eq_ignore_ascii_case("sub_frame")
        || resource_type.eq_ignore_ascii_case("document")
    {
        45_000
    } else {
        8_000
    }
}

fn infer_mime_type(resource_type: &str) -> &'static str {
    if resource_type.eq_ignore_ascii_case("script") {
        "application/javascript"
    } else if resource_type.eq_ignore_ascii_case("stylesheet") {
        "text/css"
    } else if resource_type.eq_ignore_ascii_case("image")
        || resource_type.eq_ignore_ascii_case("imageset")
    {
        "image/gif"
    } else {
        "text/plain"
    }
}

fn decode_redirect_payload(raw_redirect: &str, resource_type: &str) -> (String, String) {
    if let Some(after_data) = raw_redirect.strip_prefix("data:")
        && let Some((mime_part, b64)) = after_data.split_once(";base64,")
    {
        let mime = if mime_part.trim().is_empty() {
            infer_mime_type(resource_type).to_string()
        } else {
            mime_part.trim().to_string()
        };
        if let Ok(decoded_bytes) = BASE64_STANDARD.decode(b64.trim())
            && let Ok(text) = String::from_utf8(decoded_bytes)
        {
            return (text, mime);
        }
        return (raw_redirect.to_string(), mime);
    }

    (
        raw_redirect.to_string(),
        infer_mime_type(resource_type).to_string(),
    )
}

fn is_local_or_private_host(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost") || host.ends_with(".localhost") {
        return true;
    }
    if let Ok(v4) = host.parse::<Ipv4Addr>() {
        let oct = v4.octets();
        return v4.is_loopback()
            || v4.is_private()
            || v4.is_link_local()
            || oct == [0, 0, 0, 0];
    }
    if let Ok(v6) = host.parse::<Ipv6Addr>() {
        return v6.is_loopback() || v6.is_unspecified() || is_private_v6(v6);
    }
    false
}

fn is_private_v6(v6: Ipv6Addr) -> bool {
    let segs = v6.segments();
    // Unique local fc00::/7 or link-local fe80::/10
    (segs[0] & 0xfe00) == 0xfc00 || (segs[0] & 0xffc0) == 0xfe80
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_cache_dir(suffix: &str) -> PathBuf {
        let mut dir = std::env::temp_dir();
        let pid = std::process::id();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        dir.push(format!("aether_shields_test_{pid}_{nanos}_{suffix}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

    #[test]
    fn network_blocking_standard_vs_aggressive_and_exceptions() {
        let custom = vec![
            "||example.com/first-party-ad.js$script".to_string(),
            "@@||good-tracker.doubleclick.net^".to_string(),
        ];
        let shields = ShieldsEngine::new_bootstrap(&custom);
        let std_policy = SiteShieldsPolicy::default();
        let agg_policy = SiteShieldsPolicy {
            mode: ShieldsMode::Aggressive,
            ..SiteShieldsPolicy::default()
        };

        // Known third-party tracker blocked in Standard.
        let verdict = shields.check_request(
            "https://www.google-analytics.com/analytics.js",
            "https://example.com/article",
            "script",
            &std_policy,
        );
        assert!(matches!(
            verdict,
            RequestVerdict::Block {
                estimated_bytes: 28_000,
                ..
            }
        ));

        // Redirect surrogate rule returns Redirect with decoded JS and MIME.
        let redirect_verdict = shields.check_request(
            "https://securepubads.g.doubleclick.net/instream/ad_status.js",
            "https://example.com/",
            "script",
            &std_policy,
        );
        match redirect_verdict {
            RequestVerdict::Redirect {
                content,
                mime_type,
                estimated_bytes,
            } => {
                assert_eq!(mime_type, "application/javascript");
                assert_eq!(estimated_bytes, 28_000);
                assert!(content.contains("function"));
            }
            other => panic!("expected Redirect verdict, got {other:?}"),
        }

        // First-party non-important rule allowed in Standard, blocked in Aggressive.
        let first_party_std = shields.check_request(
            "https://example.com/first-party-ad.js",
            "https://example.com/home",
            "script",
            &std_policy,
        );
        assert_eq!(first_party_std, RequestVerdict::Allow);

        let first_party_agg = shields.check_request(
            "https://example.com/first-party-ad.js",
            "https://example.com/home",
            "script",
            &agg_policy,
        );
        assert!(matches!(first_party_agg, RequestVerdict::Block { .. }));

        // @@ exception overrides blocking in both modes.
        let excepted = shields.check_request(
            "https://good-tracker.doubleclick.net/pixel.js",
            "https://example.com/",
            "script",
            &agg_policy,
        );
        assert_eq!(excepted, RequestVerdict::Allow);
    }

    #[test]
    fn disabled_mode_non_http_and_block_scripts_policy() {
        let shields = ShieldsEngine::new_bootstrap(&[]);
        let disabled = SiteShieldsPolicy {
            mode: ShieldsMode::Disabled,
            block_scripts: true,
            ..SiteShieldsPolicy::default()
        };
        assert_eq!(
            shields.check_request(
                "https://doubleclick.net/ad.js",
                "https://example.com/",
                "script",
                &disabled,
            ),
            RequestVerdict::Allow
        );

        let std_policy = SiteShieldsPolicy::default();
        assert_eq!(
            shields.check_request(
                "aether://newtab",
                "aether://newtab",
                "document",
                &std_policy,
            ),
            RequestVerdict::Allow
        );

        let block_scripts_std = SiteShieldsPolicy {
            mode: ShieldsMode::Standard,
            block_scripts: true,
            ..SiteShieldsPolicy::default()
        };
        // First-party script still allowed in Standard.
        assert_eq!(
            shields.check_request(
                "https://cdn.example.com/app.js",
                "https://www.example.com/index.html",
                "script",
                &block_scripts_std,
            ),
            RequestVerdict::Allow
        );
        // Third-party benign script blocked when block_scripts is enabled.
        assert!(matches!(
            shields.check_request(
                "https://cdn.other.org/lib.js",
                "https://www.example.com/index.html",
                "script",
                &block_scripts_std,
            ),
            RequestVerdict::Block { .. }
        ));

        // Aggressive + block_scripts blocks first-party scripts too.
        let block_scripts_agg = SiteShieldsPolicy {
            mode: ShieldsMode::Aggressive,
            block_scripts: true,
            ..SiteShieldsPolicy::default()
        };
        assert!(matches!(
            shields.check_request(
                "https://www.example.com/app.js",
                "https://www.example.com/index.html",
                "script",
                &block_scripts_agg,
            ),
            RequestVerdict::Block { .. }
        ));
    }

    #[test]
    fn cosmetic_payload_generic_selectors_and_script_generation() {
        let shields = ShieldsEngine::new_bootstrap(&[]);
        let policy = SiteShieldsPolicy::default();

        let payload = shields.cosmetic_payload("https://example.com/news", &policy);
        assert!(payload.css_selectors.iter().any(|s| s == ".sponsored-box"));
        assert!(
            payload
                .css_selectors
                .iter()
                .any(|s| s == "div[data-ad-slot]")
        );
        assert!(payload.css_selectors.iter().any(|s| s == "ins.adsbygoogle"));
        assert!(!payload.generichide);

        let generic = shields.hidden_class_id_selectors(
            &["ad-banner".to_string(), "content".to_string()],
            &["ad-slot".to_string()],
            &payload.exceptions,
        );
        assert!(generic.iter().any(|s| s == ".ad-banner"));
        assert!(generic.iter().any(|s| s == "#ad-slot"));
        assert!(!generic.iter().any(|s| s == ".content"));

        let script = shields.cosmetic_script("https://example.com/news", &policy);
        assert!(script.contains("aether-cosmetic"));
        assert!(script.contains("display: none !important"));
        assert!(script.contains("cosmetic_scan"));
        assert!(script.contains("hardwareConcurrency"));

        let disabled = SiteShieldsPolicy {
            mode: ShieldsMode::Disabled,
            ..SiteShieldsPolicy::default()
        };
        assert!(
            shields
                .cosmetic_payload("https://example.com/", &disabled)
                .css_selectors
                .is_empty()
        );
        assert!(
            shields
                .cosmetic_script("https://example.com/", &disabled)
                .is_empty()
        );
    }

    #[test]
    fn dat_cache_key_and_serialize_round_trip() {
        let lists = ShieldsEngine::default_filter_lists();
        let mut reversed = lists.clone();
        reversed.reverse();

        let custom = vec!["||ads.custom.test^".to_string()];
        let k1 = ShieldsEngine::compute_cache_key(&lists, &custom);
        let k2 = ShieldsEngine::compute_cache_key(&reversed, &custom);
        assert_eq!(k1, k2);

        let k_other = ShieldsEngine::compute_cache_key(&lists, &["||other.test^".to_string()]);
        assert_ne!(k1, k_other);

        let dir = temp_cache_dir("dat_roundtrip");
        let engine = ShieldsEngine::compile_from_lists(
            &[(ShieldsEngine::bootstrap_rules(), ParseOptions::default())],
            &custom,
            ShieldsEngine::bootstrap_resources(),
        );
        ShieldsEngine::save_dat_cache(&engine, &dir, &k1).expect("save dat cache");

        let loaded = ShieldsEngine::load_or_init(&dir, &lists, &custom);
        let policy = SiteShieldsPolicy::default();
        assert!(matches!(
            loaded.check_request(
                "https://ads.custom.test/banner.js",
                "https://example.com/",
                "script",
                &policy,
            ),
            RequestVerdict::Block { .. }
        ));
        assert!(matches!(
            loaded.check_request(
                "https://securepubads.g.doubleclick.net/instream/ad_status.js",
                "https://example.com/",
                "script",
                &policy,
            ),
            RequestVerdict::Redirect { .. }
        ));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn https_first_upgrade_skips_private_and_respects_fallback() {
        let shields = ShieldsEngine::new_bootstrap(&[]);
        let policy = SiteShieldsPolicy::default();

        assert_eq!(
            shields.maybe_upgrade_https("http://example.com/path?q=1", &policy),
            Some("https://example.com/path?q=1".to_string())
        );
        assert_eq!(
            shields.maybe_upgrade_https("https://example.com/path", &policy),
            None
        );
        assert_eq!(
            shields.maybe_upgrade_https("http://localhost:3000/api", &policy),
            None
        );
        assert_eq!(
            shields.maybe_upgrade_https("http://127.0.0.1:8080/health", &policy),
            None
        );
        assert_eq!(
            shields.maybe_upgrade_https("http://[::1]:8000/", &policy),
            None
        );
        assert_eq!(
            shields.maybe_upgrade_https("http://10.0.0.1/admin", &policy),
            None
        );
        assert_eq!(
            shields.maybe_upgrade_https("http://192.168.1.50/", &policy),
            None
        );
        assert_eq!(
            shields.maybe_upgrade_https("http://172.16.5.4/", &policy),
            None
        );
        assert_eq!(
            shields.maybe_upgrade_https("http://172.31.255.1/", &policy),
            None
        );
        // 172.32.0.1 is public, so it SHOULD upgrade.
        assert_eq!(
            shields.maybe_upgrade_https("http://172.32.0.1/", &policy),
            Some("https://172.32.0.1/".to_string())
        );

        shields.mark_https_fallback("HTTP://Example.COM:8080/foo");
        assert_eq!(
            shields.maybe_upgrade_https("http://example.com/other", &policy),
            None
        );

        let no_https_first = SiteShieldsPolicy {
            https_first: false,
            ..SiteShieldsPolicy::default()
        };
        assert_eq!(
            shields.maybe_upgrade_https("http://another-site.org/", &no_https_first),
            None
        );
    }
}
