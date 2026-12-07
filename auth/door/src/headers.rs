//! A declared header's credential (LLP 1172.009 E5). The engine's account source gives each
//! `{secret:name}` the store does not hold as a sealed handle: `\u{1}`, the source's seal, the
//! name, `\u{1}`. Only here is a handle replaced, by a granted name's credential, read at the
//! moment the request leaves. A handle that is not granted, absent, unreadable or not this
//! source's refuses the whole request before anything is sent. A refusal names the secret and
//! the header, never a value.
use exact_auth_oauth::AuthError;

/// Fill each sealed handle in `headers`, or say why nothing may be sent. `seal` is the
/// engine's source's; `granted` answers whether the app keeps a name (`secret.keep`, or the
/// manifest's `auth.secret`); `read` reads a granted credential.
pub fn fill(
    mut headers: Vec<(String, String)>,
    seal: &str,
    granted: impl Fn(&str) -> bool,
    mut read: impl FnMut(&str) -> Result<Option<String>, AuthError>,
) -> Result<Vec<(String, String)>, String> {
    let open = format!("\u{1}{seal}");
    for (header, value) in &mut headers {
        if !value.contains('\u{1}') {
            continue;
        }
        let mut filled = String::with_capacity(value.len());
        let mut rest = value.as_str();
        while let Some(at) = rest.find('\u{1}') {
            filled.push_str(&rest[..at]);
            let sealed = &rest[at..];
            let named = (!seal.is_empty())
                .then(|| sealed.strip_prefix(open.as_str()))
                .flatten()
                .and_then(|tail| tail.split_once('\u{1}'));
            let Some((name, after)) = named.filter(|(name, _)| !name.is_empty()) else {
                return Err(format!(
                    "the header `{header}` carries a credential handle this session did not seal, so nothing was sent"
                ));
            };
            if !granted(name) {
                return Err(format!(
                    "the kept secret `{name}` its header `{header}` names is not granted, so nothing was sent"
                ));
            }
            match read(name) {
                Ok(Some(secret)) if !secret.contains(['\r', '\n', '\0', '\u{1}']) => {
                    filled.push_str(&secret)
                }
                Ok(Some(_)) => {
                    return Err(format!(
                        "the kept secret `{name}` its header `{header}` names cannot be a header value, so nothing was sent"
                    ))
                }
                Ok(None) => {
                    return Err(format!(
                        "the kept secret `{name}` its header `{header}` names is absent, so nothing was sent"
                    ))
                }
                Err(error) => {
                    return Err(format!(
                        "the kept secret `{name}` its header `{header}` names is unavailable ({error}), so nothing was sent"
                    ))
                }
            }
            rest = after;
        }
        filled.push_str(rest);
        *value = filled;
    }
    Ok(headers)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEAL: &str = "0123456789abcdef0123456789abcdef";

    fn sealed(name: &str) -> String {
        format!("\u{1}{SEAL}{name}\u{1}")
    }

    fn header(value: String) -> Vec<(String, String)> {
        vec![("Authorization".into(), value)]
    }

    #[test]
    fn a_granted_handle_takes_its_credential_and_nothing_else_changes() {
        let read = |name: &str| Ok(Some(format!("token-of-{name}")));
        let headers = vec![
            ("Accept".into(), "application/json".into()),
            (
                "Authorization".into(),
                format!("Bearer {}", sealed("auth.access_token")),
            ),
        ];
        let filled = fill(headers, SEAL, |n| n == "auth.access_token", read).unwrap();
        assert_eq!(filled[0].1, "application/json");
        assert_eq!(filled[1].1, "Bearer token-of-auth.access_token");
    }

    #[test]
    fn a_handle_that_cannot_be_filled_refuses_without_its_value() {
        let cases: [(&str, String, Result<Option<String>, AuthError>, &str); 5] = [
            (
                "other",
                sealed("other"),
                Ok(Some("v".into())),
                "is not granted",
            ),
            (
                "auth.access_token",
                sealed("auth.access_token"),
                Ok(None),
                "is absent",
            ),
            (
                "auth.access_token",
                sealed("auth.access_token"),
                Err(AuthError::Locked),
                "unavailable (locked.",
            ),
            (
                "auth.access_token",
                sealed("auth.access_token"),
                Ok(Some("a\nb".into())),
                "cannot be a header value",
            ),
            (
                "auth.access_token",
                format!("\u{1}{}auth.access_token\u{1}", "f".repeat(32)),
                Ok(Some("v".into())),
                "did not seal",
            ),
        ];
        for (name, value, answer, expected) in cases {
            let refused = fill(
                header(value),
                SEAL,
                |n| n == "auth.access_token",
                |_| answer.clone(),
            )
            .unwrap_err();
            assert!(refused.contains(expected), "{name}: {refused}");
            assert!(
                !refused.contains("a\nb") && !refused.contains("v,"),
                "{refused}"
            );
        }
        let unsealed = fill(
            header(sealed("auth.access_token")),
            "",
            |_| true,
            |_| Ok(Some("v".into())),
        );
        assert!(unsealed.unwrap_err().contains("did not seal"));
    }
}
