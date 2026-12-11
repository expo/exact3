//! What an account product launches with (LLP 1172.026.006 §8): the account envelope the build
//! emitted, the manifest's sign-in record, the app's support directory under which each
//! account's partition lives (`Accounts/<key>/Origin`), and the engine its build selected.
use exact_auth_door::{Directories, DoorConfig, Product};
use exact_auth_oauth::AuthConfig;
use exact_engine_api::{Metrics, Platform, Viewport};
use exact_plan::collection::{Admission, CollectionPlan};
use exact_store_api::StoreDirectory;
use exact_store_file_host::NativeDirectory;
use std::{path::PathBuf, rc::Rc, sync::Arc, time::Duration};

/// The session number every engine of an account product opens on.
pub const SESSION: u64 = 1;
/// How long a partition's writer may stay silent before its start is refused.
pub const SILENT: Duration = Duration::from_secs(2);

/// The fields of the sign-in record, in order. The build writes the record from the manifest's
/// validated `auth` block: one field per line, the scopes separated by spaces, then one granted
/// secret per line.
pub const RECORD: [&str; 7] = [
    "issuer",
    "authorizationEndpoint",
    "tokenEndpoint",
    "clientId",
    "callback",
    "secret",
    "scopes",
];

/// The sign-in configuration and the app's granted secrets a record holds, refused with the
/// field it lacks.
pub fn read_record(record: &str) -> Result<(AuthConfig, Vec<String>), String> {
    if record.contains('\r') || record.contains('\0') {
        return Err("the sign-in record contains forbidden control bytes; rebuild the app from its manifest".into());
    }
    let mut lines = record.split('\n');
    let mut field = |name: &str| {
        lines
            .next()
            .filter(|line| !line.is_empty() || name == "scopes")
            .filter(|line| !line.chars().any(char::is_control))
            .map(str::to_owned)
            .ok_or_else(|| {
                format!("the sign-in record has no `{name}`; rebuild the app from its manifest")
            })
    };
    let [issuer, authorization_endpoint, token_endpoint, client_id, callback_uri, access_secret, scopes] =
        RECORD.map(&mut field);
    let config = AuthConfig {
        issuer: issuer?,
        authorization_endpoint: authorization_endpoint?,
        token_endpoint: token_endpoint?,
        client_id: client_id?,
        callback_uri: callback_uri?,
        access_secret: access_secret?,
        scopes: scopes?
            .split(' ')
            .filter(|s| !s.is_empty())
            .map(Into::into)
            .collect(),
    };
    config.validate().map_err(|error| error.to_string())?;
    let mut grants = Vec::new();
    for line in lines {
        if line.is_empty() {
            return Err("the sign-in record contains an empty grant line; rebuild the app from its manifest".into());
        }
        if exact_secrets::check_app_name(line).is_err() {
            return Err(format!(
                "the sign-in record contains invalid grant `{line}`; rebuild the app from its manifest"
            ));
        }
        if !grants.iter().any(|g| g == line) {
            grants.push(line.to_owned());
        }
    }
    if !grants.contains(&config.access_secret) {
        grants.push(config.access_secret.clone());
    }
    Ok((config, grants))
}

/// The record [`read_record`] reads, for `config` and `grants`.
pub fn write_record(config: &AuthConfig, grants: &[String]) -> String {
    let scopes = config.scopes.join(" ");
    let fields = [
        &config.issuer,
        &config.authorization_endpoint,
        &config.token_endpoint,
        &config.client_id,
        &config.callback_uri,
        &config.access_secret,
        &scopes,
    ];
    let mut record = fields.map(String::as_str).join("\n");
    for grant in grants {
        record.push('\n');
        record.push_str(grant);
    }
    record
}

/// Everything the door opens with, kept until the origin begins.
pub struct Launch<D: StoreDirectory = NativeDirectory> {
    pub config: DoorConfig,
    pub product: Product,
    pub directories: Directories<D>,
}

/// The host's text measure: the C entry the session view lends.
pub type Measure = unsafe extern "C" fn(*const u8, usize, f32, f32, *mut Metrics);

struct Lent(Measure);

impl Platform for Lent {
    fn measure(&self, text: &str, size: f32, width: f32) -> Metrics {
        let mut metrics = Metrics {
            width: 0.,
            height: 0.,
            baseline: 0.,
        };
        // SAFETY: the host lends a measure that reads `text` for its length and writes one
        // `Metrics`, callable on the thread that pumps the origin.
        unsafe { (self.0)(text.as_ptr(), text.len(), size, width, &mut metrics) };
        metrics
    }
}

impl Launch<NativeDirectory> {
    /// The launch of the account envelope `envelope` with the sign-in record `record`, each
    /// account's partition under `base`, its engines measured by `measure` in `viewport`.
    pub fn native(
        envelope: Vec<u8>,
        record: &str,
        base: PathBuf,
        viewport: Viewport,
        measure: Measure,
    ) -> Result<Self, String> {
        let (auth, grants) = read_record(record)?;
        let read = CollectionPlan::decode_extended;
        let opened = CollectionPlan::decode_with_account(&envelope, Admission::Open, read)
            .map_err(|error| error.to_string())?;
        #[cfg(not(target_os = "android"))]
        let row_pairs = exact_apple_session::plan_has_list(opened.plan())
            .then(exact_apple_session::default_row_pairs);
        let product = Product {
            session: SESSION,
            viewport,
            platform: Rc::new(move || Box::new(Lent(measure))),
            draw: Rc::new(draw),
            #[cfg(not(target_os = "android"))]
            row_pairs,
        };
        let config = DoorConfig {
            auth,
            envelope,
            read,
            base,
            grants,
            url: "/".into(),
            silent: SILENT,
        };
        let directories = Arc::new(|partition| NativeDirectory::new(partition, Default::default()));
        Ok(Self {
            config,
            product,
            directories,
        })
    }
}

/// A fresh row key from the system's secure source.
fn draw() -> [u8; 16] {
    let mut key = [0; 16];
    getrandom::fill(&mut key).expect("the secure source refused a row key");
    key
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> AuthConfig {
        AuthConfig {
            issuer: "https://id.example".into(),
            authorization_endpoint: "https://id.example/authorize".into(),
            token_endpoint: "https://id.example/token".into(),
            client_id: "notebook-ios".into(),
            scopes: vec!["openid".into(), "profile".into()],
            callback_uri: "com.exact.notebook:/oauth".into(),
            access_secret: "auth.access_token".into(),
        }
    }

    #[test]
    fn a_record_reads_back_its_configuration_and_grants() {
        let record = write_record(&config(), &["notes.key".into()]);
        let (read, grants) = read_record(&record).unwrap();
        assert_eq!(format!("{read:?}"), format!("{:?}", config()));
        assert_eq!(grants, ["notes.key", "auth.access_token"]);
    }

    #[test]
    fn a_record_missing_a_field_or_with_a_bad_endpoint_is_refused() {
        let record = write_record(&config(), &[]);
        let short: Vec<_> = record.lines().take(4).collect();
        let refused = read_record(&short.join("\n")).unwrap_err();
        assert!(refused.contains("`callback`"), "{refused}");
        let bad = record.replace("https://id.example/token", "ftp://id.example/token");
        assert!(read_record(&bad).is_err());
    }

    #[test]
    fn record_refuses_newline_and_control_character_injection() {
        let mut injected = config();
        injected.client_id =
            "legit\ncom.hijack.example:/cb\nevil.secret\nopenid\nevil.grant".into();
        assert!(injected.validate().is_err());

        // Even if crafted directly into the record text, extra/injected lines fail validation.
        let crafted = write_record(&injected, &[]);
        assert!(read_record(&crafted).is_err());

        // CR and NUL bytes in records must also be refused fail-closed.
        let with_cr = write_record(&config(), &[]).replace('\n', "\r\n");
        assert!(read_record(&with_cr).is_err());
        let with_nul = format!("{}\0", write_record(&config(), &[]));
        assert!(read_record(&with_nul).is_err());

        // Malformed grant lines must be refused fail-closed.
        let bad_grant = write_record(&config(), &["../invalid grant".into()]);
        assert!(read_record(&bad_grant).is_err());
    }
}
