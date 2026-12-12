//! Strict fixed UTF-8 line-record parser and serializer for `trust/` roles.
use crate::{
    hex_decode, hex_encode, key_id, FreshnessPolicy, PublicKeyEntry, RoleKeys, RootMetadata,
    TargetsMetadata, TimestampMetadata, TrustError, DEFAULT_AUTOMATED_MAX_AGE, MAX_ROLE_KEYS,
    MAX_SIGNED_HEAD_AGE, ROOT_LIMIT, TARGETS_LIMIT, TIMESTAMP_LIMIT,
};
use std::fmt::Write;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignatureEntry {
    pub key_id: String,
    pub signature: [u8; 64],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Envelope<'a> {
    pub payload: &'a str,
    pub signatures: Vec<SignatureEntry>,
}

fn malformed(role: &'static str, detail: &'static str) -> TrustError {
    TrustError::Malformed { role, detail }
}

fn valid_ident(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'/' | b':'))
}

pub fn parse_envelope<'a>(
    bytes: &'a [u8],
    role: &'static str,
    limit: usize,
) -> Result<Envelope<'a>, TrustError> {
    if bytes.len() > limit {
        return Err(TrustError::Oversized { role, limit });
    }
    let text = std::str::from_utf8(bytes).map_err(|_| malformed(role, "invalid UTF-8"))?;
    if text.contains('\r') {
        return Err(malformed(role, "CR is forbidden; use LF"));
    }
    let (payload, sig_block) = text
        .split_once("\n---\n")
        .ok_or_else(|| malformed(role, "missing signature separator"))?;
    let mut signatures = Vec::new();
    for line in sig_block.lines() {
        let rest = line
            .strip_prefix("sig ")
            .ok_or_else(|| malformed(role, "malformed signature line"))?;
        let (kid, sig_hex) = rest
            .split_once(' ')
            .ok_or_else(|| malformed(role, "signature missing fields"))?;
        if hex_decode::<32>(kid).is_none() {
            return Err(malformed(role, "invalid key_id hex"));
        }
        let sig = hex_decode::<64>(sig_hex).ok_or_else(|| malformed(role, "invalid sig hex"))?;
        if signatures.len() >= MAX_ROLE_KEYS * 2 {
            return Err(malformed(role, "too many signature entries"));
        }
        // Retain all signature copies up to the cap so a bogus earlier copy for a
        // key_id cannot shadow a valid later copy; threshold verification deduplicates
        // verified key_ids so no key ever counts twice.
        signatures.push(SignatureEntry {
            key_id: kid.to_string(),
            signature: sig,
        });
    }
    if signatures.is_empty() {
        return Err(malformed(role, "no signatures present"));
    }
    Ok(Envelope {
        payload,
        signatures,
    })
}

pub fn encode_envelope(payload: &str, signatures: &[SignatureEntry]) -> String {
    let mut out = String::with_capacity(payload.len() + signatures.len() * 200 + 8);
    out.push_str(payload);
    out.push_str("\n---\n");
    for sig in signatures {
        let _ = writeln!(out, "sig {} {}", sig.key_id, hex_encode(&sig.signature));
    }
    out
}

struct Lines<'a> {
    role: &'static str,
    iter: std::str::Lines<'a>,
}

impl<'a> Lines<'a> {
    fn new(role: &'static str, payload: &'a str) -> Self {
        Self {
            role,
            iter: payload.lines(),
        }
    }

    fn exact(&mut self, expected: &str) -> Result<(), TrustError> {
        match self.iter.next() {
            Some(line) if line == expected => Ok(()),
            _ => Err(malformed(self.role, "header mismatch")),
        }
    }

    fn field(&mut self, key: &str) -> Result<&'a str, TrustError> {
        let line = self
            .iter
            .next()
            .ok_or_else(|| malformed(self.role, "truncated payload"))?;
        let (k, v) = line
            .split_once(' ')
            .ok_or_else(|| malformed(self.role, "missing field separator"))?;
        if k != key || v.is_empty() {
            return Err(malformed(self.role, "unexpected or empty field"));
        }
        Ok(v)
    }

    fn u64_field(&mut self, key: &str) -> Result<u64, TrustError> {
        self.field(key)?
            .parse::<u64>()
            .map_err(|_| malformed(self.role, "invalid u64"))
    }

    fn u8_field(&mut self, key: &str) -> Result<u8, TrustError> {
        self.field(key)?
            .parse::<u8>()
            .map_err(|_| malformed(self.role, "invalid u8"))
    }

    fn hex32_field(&mut self, key: &str) -> Result<[u8; 32], TrustError> {
        hex_decode::<32>(self.field(key)?).ok_or_else(|| malformed(self.role, "invalid sha256 hex"))
    }

    fn finish(mut self) -> Result<(), TrustError> {
        if self.iter.next().is_some() {
            return Err(malformed(self.role, "unexpected trailing field"));
        }
        Ok(())
    }

    fn role_keys(
        &mut self,
        threshold_key: &str,
        keys_key: &str,
        allow_empty: bool,
    ) -> Result<RoleKeys, TrustError> {
        let threshold = self.u8_field(threshold_key)?;
        let count = self.u64_field(keys_key)?;
        if count > MAX_ROLE_KEYS as u64 {
            return Err(malformed(self.role, "key count exceeds MAX_ROLE_KEYS"));
        }
        let min = if allow_empty && count == 0 { 0 } else { 1 };
        if !(min..=count).contains(&u64::from(threshold)) {
            return Err(TrustError::InvalidPolicy {
                detail: if allow_empty {
                    "inconsistent optional role threshold"
                } else {
                    "invalid role threshold or empty key set"
                },
            });
        }
        let mut keys = Vec::<PublicKeyEntry>::with_capacity(count as usize);
        for _ in 0..count {
            let line = self
                .iter
                .next()
                .ok_or_else(|| malformed(self.role, "truncated key list"))?;
            let (kid, pub_hex) = line
                .split_once(' ')
                .ok_or_else(|| malformed(self.role, "malformed key entry"))?;
            let public_key = hex_decode::<32>(pub_hex)
                .ok_or_else(|| malformed(self.role, "invalid pubkey hex"))?;
            let derived = key_id(&public_key);
            if kid != derived {
                return Err(malformed(self.role, "key_id does not match sha256(pubkey)"));
            }
            if keys.last().is_some_and(|prev| prev.key_id >= derived) {
                return Err(malformed(
                    self.role,
                    "keys must be strictly sorted and unique",
                ));
            }
            keys.push(PublicKeyEntry {
                key_id: derived,
                public_key,
            });
        }
        Ok(RoleKeys { threshold, keys })
    }
}

pub fn parse_root(bytes: &[u8]) -> Result<(Envelope<'_>, RootMetadata), TrustError> {
    let env = parse_envelope(bytes, "root", ROOT_LIMIT)?;
    let mut lines = Lines::new("root", env.payload);
    lines.exact("exact-trust-v1:root")?;
    let domain = lines.field("domain")?.to_string();
    let channel = lines.field("channel")?.to_string();
    if !valid_ident(&domain) || !valid_ident(&channel) {
        return Err(malformed("root", "invalid domain or channel"));
    }
    let version = lines.u64_field("version")?;
    if version == 0 {
        return Err(malformed("root", "root version must be >= 1"));
    }
    let issued_at = lines.u64_field("issued_at")?;
    let expires_at = lines.u64_field("expires_at")?;
    if expires_at <= issued_at {
        return Err(malformed("root", "expires_at must exceed issued_at"));
    }
    let freshness_raw = lines.field("freshness")?;
    let freshness = if let Some(secs) = freshness_raw.strip_prefix("automated:") {
        let max_age_secs = secs
            .parse::<u64>()
            .map_err(|_| malformed("root", "invalid automated max_age"))?;
        if max_age_secs == 0 || max_age_secs > DEFAULT_AUTOMATED_MAX_AGE {
            return Err(TrustError::InvalidPolicy {
                detail: "automated freshness max_age must be 1..=86400 seconds",
            });
        }
        FreshnessPolicy::Automated { max_age_secs }
    } else if let Some(secs) = freshness_raw.strip_prefix("signed-head:") {
        let max_age_secs = secs
            .parse::<u64>()
            .map_err(|_| malformed("root", "invalid signed-head max_age"))?;
        if max_age_secs == 0 || max_age_secs > MAX_SIGNED_HEAD_AGE {
            return Err(TrustError::InvalidPolicy {
                detail: "signed-head max_age must be 1..=90 days",
            });
        }
        FreshnessPolicy::SignedHead { max_age_secs }
    } else {
        return Err(malformed("root", "unknown freshness policy"));
    };
    let max_targets_validity = lines.u64_field("max_targets_validity")?;
    if max_targets_validity == 0 || max_targets_validity > MAX_SIGNED_HEAD_AGE {
        return Err(TrustError::InvalidPolicy {
            detail: "max_targets_validity must be 1..=90 days",
        });
    }
    let root = lines.role_keys("root_threshold", "root_keys", false)?;
    let targets = lines.role_keys("targets_threshold", "targets_keys", false)?;
    let allow_empty_ts = matches!(freshness, FreshnessPolicy::SignedHead { .. });
    let timestamp = lines.role_keys("timestamp_threshold", "timestamp_keys", allow_empty_ts)?;
    lines.finish()?;
    Ok((
        env,
        RootMetadata {
            domain,
            channel,
            version,
            issued_at,
            expires_at,
            freshness,
            max_targets_validity,
            root,
            targets,
            timestamp,
        },
    ))
}

pub fn serialize_root(meta: &RootMetadata) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "exact-trust-v1:root");
    let _ = writeln!(out, "domain {}", meta.domain);
    let _ = writeln!(out, "channel {}", meta.channel);
    let _ = writeln!(out, "version {}", meta.version);
    let _ = writeln!(out, "issued_at {}", meta.issued_at);
    let _ = writeln!(out, "expires_at {}", meta.expires_at);
    match meta.freshness {
        FreshnessPolicy::Automated { max_age_secs } => {
            let _ = writeln!(out, "freshness automated:{max_age_secs}");
        }
        FreshnessPolicy::SignedHead { max_age_secs } => {
            let _ = writeln!(out, "freshness signed-head:{max_age_secs}");
        }
    }
    let _ = writeln!(out, "max_targets_validity {}", meta.max_targets_validity);
    write_role_keys(&mut out, "root_threshold", "root_keys", &meta.root);
    write_role_keys(&mut out, "targets_threshold", "targets_keys", &meta.targets);
    write_role_keys(
        &mut out,
        "timestamp_threshold",
        "timestamp_keys",
        &meta.timestamp,
    );
    out.pop();
    out
}

fn write_role_keys(out: &mut String, t_key: &str, k_key: &str, role: &RoleKeys) {
    let _ = writeln!(out, "{t_key} {}", role.threshold);
    let _ = writeln!(out, "{k_key} {}", role.keys.len());
    for entry in &role.keys {
        let _ = writeln!(out, "{} {}", entry.key_id, hex_encode(&entry.public_key));
    }
}

pub fn parse_targets(bytes: &[u8]) -> Result<(Envelope<'_>, TargetsMetadata), TrustError> {
    let env = parse_envelope(bytes, "targets", TARGETS_LIMIT)?;
    let mut lines = Lines::new("targets", env.payload);
    lines.exact("exact-trust-v1:targets")?;
    let domain = lines.field("domain")?.to_string();
    let channel = lines.field("channel")?.to_string();
    if !valid_ident(&domain) || !valid_ident(&channel) {
        return Err(malformed("targets", "invalid domain or channel"));
    }
    let sequence = lines.u64_field("sequence")?;
    let issued_at = lines.u64_field("issued_at")?;
    let expires_at = lines.u64_field("expires_at")?;
    if expires_at <= issued_at {
        return Err(malformed("targets", "expires_at must exceed issued_at"));
    }
    let target = lines.field("target")?.to_string();
    let commit = lines.field("commit")?.to_string();
    if !valid_ident(&target) || !valid_ident(&commit) {
        return Err(malformed("targets", "invalid target or commit"));
    }
    let manifest_sha256 = lines.hex32_field("manifest_sha256")?;
    let manifest_bytes = lines.u64_field("manifest_bytes")?;
    let mut core_sha256 = None;
    let mut qualification_sha256 = None;
    for extra in lines.iter {
        if let Some(val) = extra.strip_prefix("core_sha256 ") {
            if core_sha256.is_some() || qualification_sha256.is_some() {
                return Err(malformed("targets", "duplicate or misordered core_sha256"));
            }
            core_sha256 =
                Some(hex_decode::<32>(val).ok_or_else(|| malformed("targets", "bad core_sha256"))?);
        } else if let Some(val) = extra.strip_prefix("qualification_sha256 ") {
            if qualification_sha256.is_some() {
                return Err(malformed("targets", "duplicate qualification_sha256"));
            }
            qualification_sha256 = Some(
                hex_decode::<32>(val)
                    .ok_or_else(|| malformed("targets", "bad qualification_sha256"))?,
            );
        } else {
            return Err(malformed("targets", "unknown critical field in targets"));
        }
    }
    Ok((
        env,
        TargetsMetadata {
            domain,
            channel,
            sequence,
            issued_at,
            expires_at,
            target,
            commit,
            manifest_sha256,
            manifest_bytes,
            core_sha256,
            qualification_sha256,
        },
    ))
}

pub fn serialize_targets(meta: &TargetsMetadata) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "exact-trust-v1:targets");
    let _ = writeln!(out, "domain {}", meta.domain);
    let _ = writeln!(out, "channel {}", meta.channel);
    let _ = writeln!(out, "sequence {}", meta.sequence);
    let _ = writeln!(out, "issued_at {}", meta.issued_at);
    let _ = writeln!(out, "expires_at {}", meta.expires_at);
    let _ = writeln!(out, "target {}", meta.target);
    let _ = writeln!(out, "commit {}", meta.commit);
    let _ = writeln!(out, "manifest_sha256 {}", hex_encode(&meta.manifest_sha256));
    let _ = writeln!(out, "manifest_bytes {}", meta.manifest_bytes);
    if let Some(core) = meta.core_sha256 {
        let _ = writeln!(out, "core_sha256 {}", hex_encode(&core));
    }
    if let Some(qual) = meta.qualification_sha256 {
        let _ = writeln!(out, "qualification_sha256 {}", hex_encode(&qual));
    }
    out.pop();
    out
}

pub fn parse_timestamp(bytes: &[u8]) -> Result<(Envelope<'_>, TimestampMetadata), TrustError> {
    let env = parse_envelope(bytes, "timestamp", TIMESTAMP_LIMIT)?;
    let mut lines = Lines::new("timestamp", env.payload);
    lines.exact("exact-trust-v1:timestamp")?;
    let domain = lines.field("domain")?.to_string();
    let channel = lines.field("channel")?.to_string();
    if !valid_ident(&domain) || !valid_ident(&channel) {
        return Err(malformed("timestamp", "invalid domain or channel"));
    }
    let timestamp_seq = lines.u64_field("timestamp_seq")?;
    let issued_at = lines.u64_field("issued_at")?;
    let expires_at = lines.u64_field("expires_at")?;
    if expires_at <= issued_at {
        return Err(malformed("timestamp", "expires_at must exceed issued_at"));
    }
    let targets_sequence = lines.u64_field("targets_sequence")?;
    let targets_sha256 = lines.hex32_field("targets_sha256")?;
    lines.finish()?;
    Ok((
        env,
        TimestampMetadata {
            domain,
            channel,
            timestamp_seq,
            issued_at,
            expires_at,
            targets_sequence,
            targets_sha256,
        },
    ))
}

pub fn serialize_timestamp(meta: &TimestampMetadata) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "exact-trust-v1:timestamp");
    let _ = writeln!(out, "domain {}", meta.domain);
    let _ = writeln!(out, "channel {}", meta.channel);
    let _ = writeln!(out, "timestamp_seq {}", meta.timestamp_seq);
    let _ = writeln!(out, "issued_at {}", meta.issued_at);
    let _ = writeln!(out, "expires_at {}", meta.expires_at);
    let _ = writeln!(out, "targets_sequence {}", meta.targets_sequence);
    let _ = writeln!(out, "targets_sha256 {}", hex_encode(&meta.targets_sha256));
    out.pop();
    out
}
