//! Commit-level CapSec carrier enforcers (`Ibex design record 0013.000` §3.5):
//! - [`ExactHttpCarrier`]: manual redirect loop with Gate-3 re-admission on every hop,
//!   connect-time resolved-IP SSRF / cloud-metadata check, cross-origin credential header
//!   stripping, and pre-buffer `maxResponseBytes` + `max_heap_bytes` reservation.
//! - [`ExactFsCarrier`]: dual spelt + symlink-realized admission at commit time without
//!   leaking denied filesystem existence.
//! - [`ExactEnvCarrier`]: Gate-3 live `env.get(name)` admission against `app ∧ package ∧ session`.
//! - [`ExactNativeModuleCarrier`]: Gate-3 `native.module` op admission + revocation check.

use crate::capsec::{
    cap_denied_js, sanitize_summary, BudgetDebit, BudgetLease, CapSecSession, DenialReason,
    DenialRecord,
};
use exact_grants::{
    is_cloud_metadata, is_local_network, origin_of, Grant, HttpMethod, Operation, Origin,
};
use ibex_value::Value as JsValue;
use ibex_vm::Vm;
use std::collections::BTreeMap;
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use url::Url;

const MAX_REDIRECT_HOPS: usize = 10;

/// Error returned by CapSec carriers (either structured capability denial or transport/bounds error).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CarrierError {
    Denied(DenialRecord),
    InvalidInput(String),
    HeapBudgetExceeded(String),
    Transport(String),
}

impl CarrierError {
    /// Convert into a frozen guest JS exception (`CAP_DENIED` on capability denial, never
    /// leaking denied filesystem existence).
    pub fn into_js_error(self, vm: &mut Vm) -> JsValue {
        match self {
            Self::Denied(denial) => cap_denied_js(vm, &denial),
            Self::InvalidInput(msg) => vm.make_type_error(&msg),
            Self::HeapBudgetExceeded(msg) => vm.make_range_error(&msg),
            Self::Transport(msg) => vm.make_type_error(&msg),
        }
    }
}

/// Outbound HTTP request passed to [`HttpTransport`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub url: String,
    pub origin: Origin,
    pub method: HttpMethod,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// Raw HTTP response returned by [`HttpTransport`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse<B = Vec<u8>> {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: B,
}

/// Host HTTP transport abstraction with explicit connect-time DNS resolution hook so
/// [`ExactHttpCarrier`] enforces resolved-IP SSRF checks before any bytes are sent.
pub trait HttpTransport: Send + Sync {
    /// Resolve `host` to the IP addresses the transport will connect to.
    fn resolve_ips(&self, host: &str) -> Result<Vec<IpAddr>, String>;

    /// Perform ONE non-redirecting HTTP hop (redirects MUST NOT be followed internally).
    fn send_hop(
        &self,
        req: &HttpRequest,
        resolved_ip: IpAddr,
    ) -> Result<HttpResponse<Box<dyn Read>>, String>;
}

/// Commit-level HTTP carrier enforcing Gate 3 on every hop, connect-time resolved-IP SSRF
/// blocking, cross-origin credential stripping, and pre-buffer size reservation.
pub struct ExactHttpCarrier {
    session: CapSecSession,
    transport: Arc<dyn HttpTransport>,
}

impl ExactHttpCarrier {
    pub fn new(session: CapSecSession, transport: Arc<dyn HttpTransport>) -> Self {
        Self { session, transport }
    }

    /// Execute an HTTP request with manual redirect re-admission and SSRF protection.
    pub fn fetch(
        &self,
        principal: &str,
        url: &str,
        method_str: &str,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
        vm_heap_headroom: usize,
    ) -> Result<HttpResponse, CarrierError> {
        let mut current_url = url.to_string();
        let mut current_method = HttpMethod::parse(method_str).ok_or_else(|| {
            CarrierError::InvalidInput(format!("unsupported HTTP method `{method_str}`"))
        })?;
        let mut current_headers = headers;
        let mut current_body = body;
        let mut prev_origin: Option<Origin> = None;

        let epoch = self.session.session_epoch();
        for hop in 0..=MAX_REDIRECT_HOPS {
            let current_origin = parse_http_origin(&current_url)?;
            if let Some(ref prev) = prev_origin {
                if prev != &current_origin {
                    strip_cross_origin_credentials(&mut current_headers);
                }
            }

            let req_bytes = current_body.len() as u64;
            let op = Operation::FetchMethod {
                origin: current_origin.clone(),
                method: current_method,
            };
            let debit = BudgetDebit {
                calls: 1,
                request_bytes: req_bytes,
                response_bytes: 0,
                bytes_out: req_bytes,
                hold_concurrency: true,
            };
            let lease = self
                .session
                .authorize_at_epoch(principal, &op, debit, Some(epoch))
                .map_err(CarrierError::Denied)?;

            // Connect-time resolved-IP validation: blocks cloud metadata ALWAYS and blocks DNS
            // rebinding to private/link-local/loopback IPs unless admitted for that class.
            let ips = self.transport.resolve_ips(&current_origin.host);
            self.session
                .debit_response_bytes(&lease, 0)
                .map_err(CarrierError::Denied)?;
            let ips = ips.map_err(CarrierError::Transport)?;
            if ips.is_empty() {
                return Err(CarrierError::Transport(
                    "DNS resolution returned no addresses".into(),
                ));
            }
            let mut chosen_ip = None;
            for ip in ips {
                if !self.is_resolved_ip_permitted(principal, &current_origin, current_method, ip) {
                    let denial = DenialRecord {
                        turn_id: self.session.turn_id(),
                        principal: principal.to_string(),
                        cap: "net.fetch".into(),
                        operation_summary: sanitize_summary(&format!(
                            "resolved-ip blocked {} -> {ip}",
                            current_origin.host
                        )),
                        reason: DenialReason::OutsideGrant,
                        untrusted: true,
                        suggested_minimal_grant: None,
                    };
                    self.session.emit_denial(&denial);
                    return Err(CarrierError::Denied(denial));
                }
                if chosen_ip.is_none() {
                    chosen_ip = Some(ip);
                }
            }

            let req = HttpRequest {
                url: current_url.clone(),
                origin: current_origin.clone(),
                method: current_method,
                headers: current_headers.clone(),
                body: current_body.clone(),
            };
            self.session
                .debit_response_bytes(&lease, 0)
                .map_err(CarrierError::Denied)?;
            let resp = self.transport.send_hop(&req, chosen_ip.unwrap());
            self.session
                .debit_response_bytes(&lease, 0)
                .map_err(CarrierError::Denied)?;
            let resp = resp.map_err(CarrierError::Transport)?;

            let body = read_response(&self.session, &lease, resp.body, vm_heap_headroom)?;
            let resp = HttpResponse {
                status: resp.status,
                headers: resp.headers,
                body,
            };

            if is_redirect_status(resp.status) {
                if hop == MAX_REDIRECT_HOPS {
                    return Err(CarrierError::Transport("too many HTTP redirects".into()));
                }
                let Some(location) = find_header(&resp.headers, "location") else {
                    return Ok(resp);
                };
                let next_url = resolve_redirect_url(&current_url, location)?;
                if resp.status == 303
                    || ((resp.status == 301 || resp.status == 302)
                        && current_method == HttpMethod::Post)
                {
                    current_method = HttpMethod::Get;
                    current_body.clear();
                }
                prev_origin = Some(current_origin);
                current_url = next_url;
                continue;
            }
            return Ok(resp);
        }
        Err(CarrierError::Transport("too many HTTP redirects".into()))
    }

    /// Convenience helper used by Gate 2 `exact:http.fetch`.
    pub fn fetch_simple(
        &self,
        principal: &str,
        url: &str,
        method: &str,
        body: Vec<u8>,
        vm_heap_headroom: usize,
    ) -> Result<HttpResponse, CarrierError> {
        self.fetch(principal, url, method, Vec::new(), body, vm_heap_headroom)
    }

    fn is_resolved_ip_permitted(
        &self,
        principal: &str,
        req_origin: &Origin,
        method: HttpMethod,
        ip: IpAddr,
    ) -> bool {
        // Cloud instance metadata endpoints (including CGNAT metadata 100.100.100.200)
        // are NEVER permitted under any grant.
        if is_disallowed_metadata_ip(ip) {
            return false;
        }
        if is_globally_routable_ip(ip) {
            return true;
        }
        let ip_host = match ip {
            IpAddr::V4(v4) => v4.to_string(),
            IpAddr::V6(v6) => format!("[{v6}]"),
        };
        // Non-global resolved IP (unspecified, loopback, private, link-local, CGNAT,
        // multicast, broadcast, documentation/reserved, or IPv4-compatible IPv6): require
        // explicit matching grant across app, package, and session grants.
        let ip_origin = Origin::new(&req_origin.scheme, &ip_host, req_origin.port);
        let session_grant = self.session.session_grant_snapshot();
        let app_grants = &self.session.policy().policy().app;
        let pkg_grants = self.session.policy().grants_for_principal(principal);
        let all_admit_ip = |grants: &exact_grants::GrantSet| {
            grants.iter().any(|g| match g {
                Grant::Fetch(o) => o == &ip_origin,
                Grant::FetchLocalNetwork { loopback } => {
                    matches!(ip_origin.scheme.as_str(), "http" | "https")
                        && is_local_network(&ip_host, *loopback)
                }
                Grant::FetchMethods { target, methods } if methods.contains(&method) => {
                    match target {
                        exact_grants::FetchTarget::Origin(o) => o == &ip_origin,
                        exact_grants::FetchTarget::LocalNetwork { loopback } => {
                            matches!(ip_origin.scheme.as_str(), "http" | "https")
                                && is_local_network(&ip_host, *loopback)
                        }
                        _ => false,
                    }
                }
                _ => false,
            })
        };
        all_admit_ip(app_grants) && all_admit_ip(pkg_grants) && all_admit_ip(&session_grant)
    }
}

fn is_disallowed_metadata_ip(ip: IpAddr) -> bool {
    const CGNAT_METADATA: Ipv4Addr = Ipv4Addr::new(100, 100, 100, 200);
    let ip_host = match ip {
        IpAddr::V4(v4) => {
            if v4 == CGNAT_METADATA {
                return true;
            }
            v4.to_string()
        }
        IpAddr::V6(v6) => {
            if v6.to_ipv4_mapped() == Some(CGNAT_METADATA)
                || ipv4_compatible_v6(v6) == Some(CGNAT_METADATA)
            {
                return true;
            }
            if let Some(v4) = ipv4_compatible_v6(v6) {
                if is_cloud_metadata(&v4.to_string()) {
                    return true;
                }
            }
            format!("[{v6}]")
        }
    };
    is_cloud_metadata(&ip_host)
}

/// Deprecated RFC 4291 IPv4-compatible IPv6 (`::a.b.c.d`, excluding `::` and `::1`).
fn ipv4_compatible_v6(v6: Ipv6Addr) -> Option<Ipv4Addr> {
    let segs = v6.segments();
    if segs[0..6] == [0, 0, 0, 0, 0, 0] && (segs[6] != 0 || segs[7] > 1) {
        Some(Ipv4Addr::new(
            (segs[6] >> 8) as u8,
            segs[6] as u8,
            (segs[7] >> 8) as u8,
            segs[7] as u8,
        ))
    } else {
        None
    }
}

/// True only for globally routable unicast IPv4/IPv6 addresses per RFC 6890.
fn is_globally_routable_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_globally_routable_v4(v4),
        IpAddr::V6(v6) => is_globally_routable_v6(v6),
    }
}

fn is_globally_routable_v4(v4: Ipv4Addr) -> bool {
    let [a, b, c, _] = v4.octets();
    // 0.0.0.0/8 ("this network", RFC 1122 / RFC 6890)
    if a == 0 {
        return false;
    }
    // RFC 1918 private, 127.0.0.0/8 loopback, 169.254.0.0/16 link-local,
    // 224.0.0.0/4 multicast, 255.255.255.255 broadcast, documentation ranges.
    if v4.is_private()
        || v4.is_loopback()
        || v4.is_link_local()
        || v4.is_multicast()
        || v4.is_broadcast()
        || v4.is_documentation()
        || v4.is_unspecified()
    {
        return false;
    }
    // 100.64.0.0/10 Shared Address Space / CGNAT (RFC 6598)
    if a == 100 && (64..=127).contains(&b) {
        return false;
    }
    // 192.0.0.0/24 IETF protocol assignments (RFC 6890)
    if a == 192 && b == 0 && c == 0 {
        return false;
    }
    // 192.88.99.0/24 6to4 relay anycast (deprecated, RFC 7526)
    if a == 192 && b == 88 && c == 99 {
        return false;
    }
    // 198.18.0.0/15 benchmarking (RFC 2544)
    if a == 198 && matches!(b, 18 | 19) {
        return false;
    }
    // 240.0.0.0/4 reserved for future use (RFC 1112)
    if a >= 240 {
        return false;
    }
    true
}

fn is_globally_routable_v6(v6: Ipv6Addr) -> bool {
    if v6.is_unspecified() || v6.is_loopback() || v6.is_multicast() {
        return false;
    }
    if let Some(v4) = v6.to_ipv4_mapped() {
        return is_globally_routable_v4(v4);
    }
    if ipv4_compatible_v6(v6).is_some() {
        return false;
    }
    let s = v6.segments();
    // NAT64 well-known prefix 64:ff9b::/96 and local-use 64:ff9b:1::/48
    if s[0] == 0x0064 && s[1] == 0xff9b {
        if s[2..6] == [0, 0, 0, 0] {
            let v4 = Ipv4Addr::new((s[6] >> 8) as u8, s[6] as u8, (s[7] >> 8) as u8, s[7] as u8);
            return is_globally_routable_v4(v4);
        }
        if s[2] == 1 {
            return false;
        }
    }
    // Discard-only 100::/64 (RFC 6666)
    if s[0] == 0x0100 && s[1] == 0 && s[2] == 0 && s[3] == 0 {
        return false;
    }
    // 2001::/23 IETF protocol assignments (except Teredo/PCP/etc. non-global),
    // 2001:db8::/32 documentation (RFC 3849), 2001:2::/48 benchmarking (RFC 5180),
    // 2002::/16 6to4 (deprecated), 3fff::/20 documentation (RFC 9637)
    if s[0] == 0x2001 && (s[1] == 0x0db8 || (s[1] == 0x0002 && s[2] == 0) || s[1] < 0x0020) {
        return false;
    }
    if s[0] == 0x2002 {
        return false;
    }
    if s[0] == 0x3fff && s[1] < 0x1000 {
        return false;
    }
    // Unique local fc00::/7, link-local fe80::/10, site-local fec0::/10
    if (s[0] & 0xfe00) == 0xfc00 || (s[0] & 0xffc0) == 0xfe80 || (s[0] & 0xffc0) == 0xfec0 {
        return false;
    }
    // Only 2000::/3 is IANA global unicast space.
    (s[0] & 0xe000) == 0x2000
}

/// Retain only admitted bytes. EOF is also a completion under the initiating lease.
fn read_response(
    session: &CapSecSession,
    lease: &BudgetLease,
    mut reader: Box<dyn Read>,
    headroom: usize,
) -> Result<Vec<u8>, CarrierError> {
    let mut body = Vec::new();
    let mut chunk = [0; 8192];
    loop {
        let read = reader.read(&mut chunk);
        match read {
            Ok(count) => {
                session
                    .debit_response_bytes(lease, count as u64)
                    .map_err(CarrierError::Denied)?;
                if count == 0 {
                    return Ok(body);
                }
                if count > headroom.saturating_sub(body.len()) {
                    return Err(CarrierError::HeapBudgetExceeded(
                        "response exceeds VM heap headroom".into(),
                    ));
                }
                body.try_reserve_exact(count).map_err(|_| {
                    CarrierError::HeapBudgetExceeded("response allocation failed".into())
                })?;
                body.extend_from_slice(&chunk[..count]);
            }
            Err(error) => {
                session
                    .debit_response_bytes(lease, 0)
                    .map_err(CarrierError::Denied)?;
                if error.kind() != std::io::ErrorKind::Interrupted {
                    return Err(CarrierError::Transport(error.to_string()));
                }
            }
        }
    }
}

fn parse_http_origin(url: &str) -> Result<Origin, CarrierError> {
    let parsed_url =
        Url::parse(url).map_err(|e| CarrierError::InvalidInput(format!("bad URL: {e}")))?;
    if !parsed_url.username().is_empty() || parsed_url.password().is_some() {
        return Err(CarrierError::InvalidInput(
            "URL must not contain userinfo".into(),
        ));
    }
    let parsed = origin_of(url).map_err(|e| CarrierError::InvalidInput(format!("bad URL: {e}")))?;
    if !matches!(parsed.scheme.as_str(), "http" | "https") {
        return Err(CarrierError::InvalidInput(
            "HTTP fetch requires http or https URL".into(),
        ));
    }
    Ok(parsed)
}

fn is_redirect_status(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

fn find_header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

fn strip_cross_origin_credentials(headers: &mut Vec<(String, String)>) {
    headers.retain(|(k, _)| {
        !k.eq_ignore_ascii_case("authorization")
            && !k.eq_ignore_ascii_case("cookie")
            && !k.eq_ignore_ascii_case("proxy-authorization")
    });
}

fn resolve_redirect_url(current_url: &str, location: &str) -> Result<String, CarrierError> {
    let base = Url::parse(current_url)
        .map_err(|e| CarrierError::InvalidInput(format!("bad base URL: {e}")))?;
    let resolved = base
        .join(location)
        .map_err(|e| CarrierError::InvalidInput(format!("bad redirect location: {e}")))?;
    Ok(resolved.into())
}

/// Host filesystem backend with explicit symlink realization hook for dual commit checks.
pub trait FsBackend: Send + Sync {
    /// Resolve symlinks / real path for commit-time dual check (`exact-fs` `realize` contract).
    fn realize_path(&self, spelt_path: &str) -> Result<String, String>;

    fn open_read(&self, realized_path: &str) -> Result<Box<dyn Read>, String>;

    fn write_string(&self, realized_path: &str, text: &str) -> Result<(), String>;
}

/// Commit-level filesystem carrier performing dual spelt + symlink-realized admission
/// (`Ibex design record 0013.000` §3.5).
pub struct ExactFsCarrier {
    session: CapSecSession,
    backend: Arc<dyn FsBackend>,
}

impl ExactFsCarrier {
    pub fn new(session: CapSecSession, backend: Arc<dyn FsBackend>) -> Self {
        Self { session, backend }
    }

    pub fn read_text(
        &self,
        principal: &str,
        spelt_path: &str,
        vm_heap_headroom: usize,
    ) -> Result<String, CarrierError> {
        let spelt_op = Operation::FsRead {
            path: spelt_path.to_string(),
        };
        let lease = self
            .session
            .authorize_op(principal, &spelt_op, BudgetDebit::one_call())
            .map_err(CarrierError::Denied)?;

        let realized = self.backend.realize_path(spelt_path).map_err(|_| {
            let denial = self.fs_escape_denial(principal, "fs.read");
            self.session.emit_denial(&denial);
            CarrierError::Denied(denial)
        })?;
        if !self.admits_realized(
            principal,
            &Operation::FsRead {
                path: realized.clone(),
            },
        ) {
            let denial = self.fs_escape_denial(principal, "fs.read");
            self.session.emit_denial(&denial);
            return Err(CarrierError::Denied(denial));
        }

        self.session
            .debit_response_bytes(&lease, 0)
            .map_err(CarrierError::Denied)?;
        let reader = self.backend.open_read(&realized);
        self.session
            .debit_response_bytes(&lease, 0)
            .map_err(CarrierError::Denied)?;
        let bytes = read_response(
            &self.session,
            &lease,
            reader.map_err(CarrierError::Transport)?,
            vm_heap_headroom,
        )?;
        String::from_utf8(bytes).map_err(|err| CarrierError::Transport(err.to_string()))
    }

    pub fn write_text(
        &self,
        principal: &str,
        spelt_path: &str,
        text: &str,
    ) -> Result<(), CarrierError> {
        let spelt_op = Operation::FsWrite {
            path: spelt_path.to_string(),
        };
        let debit = BudgetDebit {
            calls: 1,
            request_bytes: text.len() as u64,
            response_bytes: 0,
            bytes_out: text.len() as u64,
            hold_concurrency: true,
        };
        let lease = self
            .session
            .authorize_op(principal, &spelt_op, debit)
            .map_err(CarrierError::Denied)?;

        let realized = self.backend.realize_path(spelt_path).map_err(|_| {
            let denial = self.fs_escape_denial(principal, "fs.write");
            self.session.emit_denial(&denial);
            CarrierError::Denied(denial)
        })?;
        if !self.admits_realized(
            principal,
            &Operation::FsWrite {
                path: realized.clone(),
            },
        ) {
            let denial = self.fs_escape_denial(principal, "fs.write");
            self.session.emit_denial(&denial);
            return Err(CarrierError::Denied(denial));
        }

        self.session
            .debit_response_bytes(&lease, 0)
            .map_err(CarrierError::Denied)?;
        let written = self.backend.write_string(&realized, text);
        self.session
            .debit_response_bytes(&lease, 0)
            .map_err(CarrierError::Denied)?;
        written.map_err(CarrierError::Transport)
    }

    fn admits_realized(&self, principal: &str, realized_op: &Operation) -> bool {
        let realize = |p: &str| {
            self.backend
                .realize_path(p)
                .unwrap_or_else(|_| p.to_string())
        };
        let app_real = self.session.policy().policy().app.map_fs(realize);
        let pkg_real = self
            .session
            .policy()
            .grants_for_principal(principal)
            .map_fs(realize);
        let session_real = self.session.session_grant_snapshot().map_fs(realize);
        app_real.permits(realized_op)
            && pkg_real.permits(realized_op)
            && session_real.permits(realized_op)
    }

    fn fs_escape_denial(&self, principal: &str, cap: &str) -> DenialRecord {
        DenialRecord {
            turn_id: self.session.turn_id(),
            principal: principal.to_string(),
            cap: cap.to_string(),
            operation_summary: format!("{cap} realized path outside grant"),
            reason: DenialReason::OutsideGrant,
            untrusted: true,
            suggested_minimal_grant: None,
        }
    }
}

/// Gate-3 live environment variable carrier (`Ibex design record 0013.000` §3.5: never a static bind-time
/// snapshot; narrowing `session_grant` immediately denies subsequent `env.get(name)` calls).
pub struct ExactEnvCarrier {
    session: CapSecSession,
    vars: BTreeMap<String, String>,
}

impl ExactEnvCarrier {
    pub fn new(session: CapSecSession, vars: BTreeMap<String, String>) -> Self {
        Self { session, vars }
    }

    pub fn get(&self, principal: &str, name: &str) -> Result<Option<String>, DenialRecord> {
        let op = Operation::EnvRead {
            name: name.to_string(),
        };
        let lease = self
            .session
            .authorize_op(principal, &op, BudgetDebit::one_call())?;
        let value = self.vars.get(name);
        self.session
            .debit_response_bytes(&lease, value.map_or(0, |text| text.len() as u64))?;
        Ok(value.cloned())
    }
}

/// Host backend for `exact:mod/<name>` native module operations.
pub trait NativeModuleDispatcher: Send + Sync {
    fn invoke(&self, module: &str, op: &str, payload: &str) -> Result<Box<dyn Read>, String>;
}

/// Gate-3 native module carrier enforcing `Operation::NativeModule { module, op }` and
/// coordinated session revocation.
pub struct ExactNativeModuleCarrier {
    session: CapSecSession,
    dispatcher: Arc<dyn NativeModuleDispatcher>,
}

impl ExactNativeModuleCarrier {
    pub fn new(session: CapSecSession, dispatcher: Arc<dyn NativeModuleDispatcher>) -> Self {
        Self {
            session,
            dispatcher,
        }
    }

    pub fn invoke(
        &self,
        principal: &str,
        module: &str,
        op_name: &str,
        payload: &str,
        vm_heap_headroom: usize,
    ) -> Result<String, CarrierError> {
        let op = Operation::NativeModule {
            module: module.to_string(),
            op: op_name.to_string(),
        };
        let debit = BudgetDebit {
            request_bytes: payload.len() as u64,
            bytes_out: payload.len() as u64,
            ..BudgetDebit::one_call()
        };
        let lease = self
            .session
            .authorize_op(principal, &op, debit)
            .map_err(CarrierError::Denied)?;
        let result = self.dispatcher.invoke(module, op_name, payload);
        self.session
            .debit_response_bytes(&lease, 0)
            .map_err(CarrierError::Denied)?;
        let bytes = read_response(
            &self.session,
            &lease,
            result.map_err(CarrierError::Transport)?,
            vm_heap_headroom,
        )?;
        String::from_utf8(bytes).map_err(|err| CarrierError::Transport(err.to_string()))
    }
}
