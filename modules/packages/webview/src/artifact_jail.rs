//! Tier 2b Hardened `@exact/webview` Artifact Container (`LLP 1020`, `LLP 1210.000` D7, S5).
//!
//! Enforces:
//! - Mobile preview-card -> `.medium()`/`.large()` detent sheet (0 live WebViews in chat rows).
//! - Per-host zero-egress security jails across Web (`<iframe>` dedicated sandbox origin),
//!   iOS (`WKWebView` nonPersistent + null origin + `<meta>` CSP + `WKContentRuleList` +
//!   `WKContentWorld` `isMainFrame` + crash quarantine), and Android (`RENDERER_PRIORITY_BOUND` +
//!   `WebViewAssetLoader` synthetic origin + `403` interceptor + scoped `WebMessageListener`).
//! - Typed `<= 4 KiB` gesture-gated, rate-limited `WidgetEvent` bridge, `--forma-*` token-only
//!   CSS injection, `<= 60%` viewport height cap, and debounced resize-loop suppression.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_ARTIFACT_EVENT_BYTES: usize = 4_096;
pub const MAX_VIEWPORT_HEIGHT_FRACTION: f32 = 0.60;
pub const MIN_RESIZE_INTERVAL_MS: u64 = 100;
pub const MAX_EVENTS_PER_WINDOW: u32 = 10;

/// Strict zero-egress CSP shared by Web sandbox origin, iOS `<meta>`, and Android synthetic origin.
/// Explicitly omits `data:image/svg+xml` from `img-src`.
pub const ARTIFACT_SANDBOX_CSP: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:image/png data:image/jpeg data:image/webp data:image/gif; font-src data:; connect-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'";

/// Compiled `WKContentRuleList` JSON blocking every outbound network load on iOS.
pub const IOS_WK_BLOCK_ALL_RULE_LIST_JSON: &str =
    r#"[{"trigger":{"url-filter":".*"},"action":{"type":"block"}}]"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SheetDetent {
    Medium,
    Large,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArtifactJailError {
    InvalidSandboxOrigin,
    SameOriginRefused,
    ForbiddenSandboxToken(String),
    NavigationRefused(String),
    NetworkEgressBlocked(String),
    NonMainFrameRefused,
    SpoofedMessageSource,
    MissingUserGesture,
    PayloadTooLarge,
    RateLimited,
    DisallowedAction(String),
    UnsafeFormaCssVar(String),
    ResizeLoopSuppressed,
    QuarantinedAfterCrash,
    InlineRowWebViewForbidden,
    AndroidUnsafeApiEnabled(&'static str),
}

/// Web `<iframe>` jail verifier (`LLP 1020` §2, `LLP 1210.000` D7.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebIframeJailConfig {
    pub parent_origin: String,
    pub sandbox_origin: String,
    pub sandbox_attr: String,
    pub referrer_policy: String,
    pub allow_attr: String,
    pub csp: String,
}

impl WebIframeJailConfig {
    pub fn hardened(parent_origin: &str, sandbox_origin: &str) -> Result<Self, ArtifactJailError> {
        let cfg = Self {
            parent_origin: parent_origin.to_owned(),
            sandbox_origin: sandbox_origin.to_owned(),
            sandbox_attr: "allow-scripts".into(),
            referrer_policy: "no-referrer".into(),
            allow_attr: String::new(),
            csp: ARTIFACT_SANDBOX_CSP.into(),
        };
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn validate(&self) -> Result<(), ArtifactJailError> {
        let sandbox = parse_canonical_https_origin(&self.sandbox_origin)
            .ok_or(ArtifactJailError::InvalidSandboxOrigin)?;
        let parent = parse_canonical_origin(&self.parent_origin)
            .ok_or(ArtifactJailError::InvalidSandboxOrigin)?;
        if sandbox == parent {
            return Err(ArtifactJailError::SameOriginRefused);
        }
        let tokens: Vec<&str> = self.sandbox_attr.split_whitespace().collect();
        if tokens != ["allow-scripts"] {
            return Err(ArtifactJailError::ForbiddenSandboxToken(
                self.sandbox_attr.clone(),
            ));
        }
        if self.referrer_policy != "no-referrer" || !self.allow_attr.is_empty() {
            return Err(ArtifactJailError::ForbiddenSandboxToken(
                "referrerpolicy/allow".into(),
            ));
        }
        validate_zero_egress_csp(&self.csp)?;
        Ok(())
    }

    /// Authenticate inbound Web `postMessage` strictly by `source_matches_content_window`.
    pub fn verify_post_message(
        &self,
        source_matches_content_window: bool,
    ) -> Result<(), ArtifactJailError> {
        if !source_matches_content_window {
            return Err(ArtifactJailError::SpoofedMessageSource);
        }
        Ok(())
    }
}

/// iOS `WKWebView` jail policy (`LLP 1020` §2, `LLP 1210.000` D7.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IosWkWebViewJail {
    pub non_persistent_data_store: bool,
    pub base_url_is_nil: bool,
    pub injected_meta_csp: String,
    pub content_rule_list_json: String,
    pub js_can_open_windows: bool,
    pub allows_link_preview: bool,
    pub inline_media_enabled: bool,
    pub quarantined: bool,
}

impl IosWkWebViewJail {
    pub fn hardened() -> Self {
        Self {
            non_persistent_data_store: true,
            base_url_is_nil: true,
            injected_meta_csp: ARTIFACT_SANDBOX_CSP.into(),
            content_rule_list_json: IOS_WK_BLOCK_ALL_RULE_LIST_JSON.into(),
            js_can_open_windows: false,
            allows_link_preview: false,
            inline_media_enabled: false,
            quarantined: false,
        }
    }

    /// `decidePolicyFor navigationAction`: allow strictly `about:blank` initial HTML load.
    pub fn decide_policy_for_navigation(&self, url: &str) -> Result<(), ArtifactJailError> {
        if self.quarantined {
            return Err(ArtifactJailError::QuarantinedAfterCrash);
        }
        if url == "about:blank" {
            Ok(())
        } else {
            Err(ArtifactJailError::NavigationRefused(url.to_owned()))
        }
    }

    /// `WKContentRuleList` + CSP check for any subresource request (`fetch`, `<img>`, `svg+xml`).
    pub fn allow_subresource(&self, url: &str) -> Result<(), ArtifactJailError> {
        if self.quarantined {
            return Err(ArtifactJailError::QuarantinedAfterCrash);
        }
        if is_allowed_raster_data_uri(url) {
            return Ok(());
        }
        Err(ArtifactJailError::NetworkEgressBlocked(url.to_owned()))
    }

    /// `WKScriptMessageHandler` inside a dedicated `WKContentWorld`: refuse non-main frames.
    pub fn verify_script_message(&self, is_main_frame: bool) -> Result<(), ArtifactJailError> {
        if self.quarantined {
            return Err(ArtifactJailError::QuarantinedAfterCrash);
        }
        if !is_main_frame {
            return Err(ArtifactJailError::NonMainFrameRefused);
        }
        Ok(())
    }

    /// `webViewWebContentProcessDidTerminate`: permanently quarantine instance to fallback card.
    pub fn on_web_content_process_terminated(&mut self) {
        self.quarantined = true;
    }
}

/// Android `WebView` jail policy (`LLP 1020` §2, `LLP 1210.000` D7.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AndroidWebViewJail {
    pub synthetic_origin: String,
    pub document_url: String,
    pub renderer_priority_bound: bool,
    pub allow_file_access: bool,
    pub allow_content_access: bool,
    pub dom_storage_enabled: bool,
    pub database_enabled: bool,
    pub geolocation_enabled: bool,
    pub support_multiple_windows: bool,
    pub javascript_interface_count: usize,
    pub web_message_allowed_origins: Vec<String>,
    pub quarantined: bool,
}

impl AndroidWebViewJail {
    pub fn hardened(instance_nonce: &str) -> Result<Self, ArtifactJailError> {
        if instance_nonce.is_empty()
            || !instance_nonce
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(ArtifactJailError::InvalidSandboxOrigin);
        }
        let synthetic_origin = format!("https://w-{instance_nonce}.exact.invalid");
        let document_url = format!("{synthetic_origin}/index.html");
        Ok(Self {
            web_message_allowed_origins: vec![synthetic_origin.clone()],
            synthetic_origin,
            document_url,
            renderer_priority_bound: true,
            allow_file_access: false,
            allow_content_access: false,
            dom_storage_enabled: false,
            database_enabled: false,
            geolocation_enabled: false,
            support_multiple_windows: false,
            javascript_interface_count: 0,
            quarantined: false,
        })
    }

    pub fn validate_settings(&self) -> Result<(), ArtifactJailError> {
        if !self.renderer_priority_bound {
            return Err(ArtifactJailError::AndroidUnsafeApiEnabled(
                "renderer_priority_bound",
            ));
        }
        if self.allow_file_access {
            return Err(ArtifactJailError::AndroidUnsafeApiEnabled(
                "allowFileAccess",
            ));
        }
        if self.allow_content_access {
            return Err(ArtifactJailError::AndroidUnsafeApiEnabled(
                "allowContentAccess",
            ));
        }
        if self.dom_storage_enabled {
            return Err(ArtifactJailError::AndroidUnsafeApiEnabled(
                "domStorageEnabled",
            ));
        }
        if self.database_enabled {
            return Err(ArtifactJailError::AndroidUnsafeApiEnabled(
                "databaseEnabled",
            ));
        }
        if self.geolocation_enabled {
            return Err(ArtifactJailError::AndroidUnsafeApiEnabled(
                "geolocationEnabled",
            ));
        }
        if self.support_multiple_windows {
            return Err(ArtifactJailError::AndroidUnsafeApiEnabled(
                "supportMultipleWindows",
            ));
        }
        if self.javascript_interface_count != 0 {
            return Err(ArtifactJailError::AndroidUnsafeApiEnabled(
                "@JavascriptInterface",
            ));
        }
        if self.web_message_allowed_origins != [self.synthetic_origin.as_str()] {
            return Err(ArtifactJailError::InvalidSandboxOrigin);
        }
        Ok(())
    }

    /// `shouldInterceptRequest`: serve ONLY the exact synthetic document (HTTP 200); return 403 for all others.
    pub fn should_intercept_request(&self, url: &str) -> u16 {
        if !self.quarantined && url == self.document_url {
            200
        } else {
            403
        }
    }

    /// `shouldOverrideUrlLoading`: unconditionally block all guest-initiated navigations.
    pub fn should_override_url_loading(&self, _url: &str) -> bool {
        true
    }

    /// `WebViewCompat.addWebMessageListener`: strictly require exact synthetic origin match.
    pub fn verify_web_message_origin(&self, origin: &str) -> Result<(), ArtifactJailError> {
        if self.quarantined {
            return Err(ArtifactJailError::QuarantinedAfterCrash);
        }
        if origin == self.synthetic_origin {
            Ok(())
        } else {
            Err(ArtifactJailError::SpoofedMessageSource)
        }
    }

    pub fn on_render_process_gone(&mut self) {
        self.quarantined = true;
    }
}

/// Shared Tier 2b artifact bridge & mobile sheet lifecycle controller (`LLP 1020` §1, §3).
#[derive(Clone, Debug)]
pub struct ArtifactSessionController {
    pub allowed_actions: BTreeSet<String>,
    pub active_sheet_artifact_id: Option<String>,
    pub active_detent: Option<SheetDetent>,
    pub viewport_height_px: f32,
    pub last_resize_ms: Option<u64>,
    pub clamped_height_px: f32,
    pub events_in_window: u32,
    pub forma_vars: BTreeMap<String, String>,
    pub attribution_label: String,
}

impl ArtifactSessionController {
    pub fn new(viewport_height_px: f32, allowed_actions: impl IntoIterator<Item = String>) -> Self {
        Self {
            allowed_actions: allowed_actions.into_iter().collect(),
            active_sheet_artifact_id: None,
            active_detent: None,
            viewport_height_px: viewport_height_px.max(100.0),
            last_resize_ms: None,
            clamped_height_px: (viewport_height_px * 0.4)
                .min(viewport_height_px * MAX_VIEWPORT_HEIGHT_FRACTION),
            events_in_window: 0,
            forma_vars: BTreeMap::new(),
            attribution_label: "Generated artifact".into(),
        }
    }

    /// Inline chat list rows NEVER host live WebViews (`LLP 1020` §1).
    pub fn live_in_row_webviews(&self) -> usize {
        0
    }

    /// Refuse any attempt to mount a live WebView inside a recycled chat list row.
    pub fn attempt_mount_in_chat_row(&self) -> Result<(), ArtifactJailError> {
        Err(ArtifactJailError::InlineRowWebViewForbidden)
    }

    /// Tapping an inline preview card opens at most ONE ephemeral jailed WebView in a detent sheet.
    pub fn open_detent_sheet(&mut self, artifact_id: impl Into<String>, detent: SheetDetent) {
        self.active_sheet_artifact_id = Some(artifact_id.into());
        self.active_detent = Some(detent);
        self.events_in_window = 0;
        self.last_resize_ms = None;
    }

    /// Dismissing the sheet tears down the single ephemeral WebView instance.
    pub fn dismiss_sheet(&mut self) {
        self.active_sheet_artifact_id = None;
        self.active_detent = None;
    }

    /// Inject a resolved Forma CSS custom property (`--forma-*` only; refuses `url(...)`,
    /// `image-set(...)`, CSS escapes, `@import`, HTML tag breaks, etc.).
    pub fn inject_forma_css_var(
        &mut self,
        name: &str,
        value: &str,
    ) -> Result<(), ArtifactJailError> {
        let valid_name = name.starts_with("--forma-")
            && name.len() <= 64
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        let lower = value.to_ascii_lowercase();
        let has_control = value.bytes().any(|b| b < 0x20 || b == 0x7f);
        let valid_val = !value.is_empty()
            && value.len() <= 128
            && !has_control
            && !value.contains('\\')
            && !value.contains('<')
            && !value.contains('>')
            && !value.contains("/*")
            && !value.contains("*/")
            && !lower.contains("url(")
            && !lower.contains("image-set(")
            && !lower.contains("cross-fade(")
            && !lower.contains("@import")
            && !lower.contains("expression(")
            && !value.contains([';', '{', '}', '\n', '\r']);
        if !valid_name || !valid_val {
            return Err(ArtifactJailError::UnsafeFormaCssVar(format!(
                "{name}: {value}"
            )));
        }
        self.forma_vars.insert(name.to_owned(), value.to_owned());
        Ok(())
    }

    /// Handle a guest resize request: clamp strictly to `<= 60%` viewport height and debounce loops.
    pub fn handle_resize_request(
        &mut self,
        requested_height_px: f32,
        now_ms: u64,
    ) -> Result<f32, ArtifactJailError> {
        if !requested_height_px.is_finite() || requested_height_px <= 0.0 {
            return Err(ArtifactJailError::ResizeLoopSuppressed);
        }
        if let Some(prev) = self.last_resize_ms {
            if now_ms.saturating_sub(prev) < MIN_RESIZE_INTERVAL_MS {
                return Err(ArtifactJailError::ResizeLoopSuppressed);
            }
        }
        let cap = self.viewport_height_px * MAX_VIEWPORT_HEIGHT_FRACTION;
        let clamped = requested_height_px.clamp(48.0, cap);
        self.clamped_height_px = clamped;
        self.last_resize_ms = Some(now_ms);
        Ok(clamped)
    }

    /// Validate an outbound typed `WidgetEvent` from the jailed artifact.
    pub fn receive_widget_event(
        &mut self,
        action: &str,
        payload_json: &str,
        user_gesture: bool,
    ) -> Result<(), ArtifactJailError> {
        if !user_gesture {
            return Err(ArtifactJailError::MissingUserGesture);
        }
        if payload_json.len() > MAX_ARTIFACT_EVENT_BYTES {
            return Err(ArtifactJailError::PayloadTooLarge);
        }
        if !self.allowed_actions.contains(action) {
            return Err(ArtifactJailError::DisallowedAction(action.to_owned()));
        }
        if self.events_in_window >= MAX_EVENTS_PER_WINDOW {
            return Err(ArtifactJailError::RateLimited);
        }
        self.events_in_window += 1;
        Ok(())
    }
}

fn parse_canonical_origin(raw: &str) -> Option<(String, String, u16)> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed
            .bytes()
            .any(|b| b < 0x20 || b == 0x7f || b == b'\\' || b.is_ascii_whitespace())
    {
        return None;
    }
    let (scheme, rest) = trimmed.split_once("://")?;
    let scheme_lc = scheme.to_ascii_lowercase();
    let default_port = match scheme_lc.as_str() {
        "https" => 443,
        "http" => 80,
        _ => return None,
    };
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    if rest.is_empty() || rest.contains(['/', '?', '#', '@']) {
        return None;
    }
    let (host, port) = if let Some(after_bracket) = rest.strip_prefix('[') {
        let (ipv6, tail) = after_bracket.split_once(']')?;
        if ipv6.is_empty() {
            return None;
        }
        let port = if tail.is_empty() {
            default_port
        } else {
            let digits = tail.strip_prefix(':')?;
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            digits.parse::<u16>().ok()?
        };
        (format!("[{}]", ipv6.to_ascii_lowercase()), port)
    } else if let Some((h, p)) = rest.rsplit_once(':') {
        if h.is_empty() || h.contains(':') || p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        (h.to_ascii_lowercase(), p.parse::<u16>().ok()?)
    } else {
        (rest.to_ascii_lowercase(), default_port)
    };
    Some((scheme_lc, host, port))
}

fn parse_canonical_https_origin(raw: &str) -> Option<(String, String, u16)> {
    let parsed = parse_canonical_origin(raw)?;
    (parsed.0 == "https").then_some(parsed)
}

fn validate_zero_egress_csp(csp: &str) -> Result<(), ArtifactJailError> {
    let lower = csp.to_ascii_lowercase();
    if lower.contains("svg+xml") {
        return Err(ArtifactJailError::NetworkEgressBlocked("weak csp".into()));
    }
    let mut directives: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for raw_dir in csp.split(';') {
        let mut parts = raw_dir.split_whitespace();
        let Some(name) = parts.next() else {
            continue;
        };
        let key = name.to_ascii_lowercase();
        // CSP ignores duplicate directive names (first wins); keep first to match browsers.
        directives
            .entry(key)
            .or_insert_with(|| parts.map(|p| p.to_ascii_lowercase()).collect());
    }
    let is_none = |name: &str| {
        directives
            .get(name)
            .is_some_and(|vals| vals.len() == 1 && vals[0] == "'none'")
    };
    if !is_none("default-src")
        || !is_none("connect-src")
        || !is_none("frame-src")
        || !is_none("object-src")
        || !is_none("base-uri")
        || !is_none("form-action")
    {
        return Err(ArtifactJailError::NetworkEgressBlocked("weak csp".into()));
    }
    Ok(())
}

fn is_allowed_raster_data_uri(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("data:image/png;base64,")
        || lower.starts_with("data:image/jpeg;base64,")
        || lower.starts_with("data:image/webp;base64,")
        || lower.starts_with("data:image/gif;base64,")
}
