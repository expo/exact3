//! Android application manifest assembly from the contributions of the slices an app
//! links (LLP 1172.008 E10): each `AndroidPermission` becomes a `<uses-permission>`, and
//! the `<application>` children of each `AndroidManifestFragment` join the application
//! element.

use crate::BundleContribution;
use std::collections::BTreeSet;

/// `base` with the permissions and manifest fragments `contributions` declare. A
/// permission `base` already requests is skipped, and so is a fragment whose path and text
/// both equal one already merged. Fragment paths are package-relative, so two packages may
/// ship different fragments under the same path; both are merged.
pub fn assemble_android_manifest<'a>(
    base: &str,
    contributions: impl IntoIterator<Item = &'a BundleContribution>,
) -> Result<String, String> {
    let open = base
        .find("<application")
        .ok_or("the base manifest has no <application> element")?;
    let close = base
        .rfind("</application>")
        .ok_or("the base manifest's <application> element has no closing tag")?;
    let mut permissions = BTreeSet::new();
    let mut merged = BTreeSet::new();
    let mut components = String::new();
    for contribution in contributions {
        match contribution {
            BundleContribution::AndroidPermission { name }
                if !base.contains(&format!("<uses-permission android:name=\"{name}\"")) =>
            {
                permissions.insert(name.as_str());
            }
            BundleContribution::AndroidManifestFragment { path, xml }
                if merged.insert((path.as_str(), xml.as_str())) =>
            {
                for line in application_children(path, xml)?.lines() {
                    if !line.trim().is_empty() {
                        components.push_str(line);
                        components.push('\n');
                    }
                }
            }
            _ => {}
        }
    }
    let mut out = String::with_capacity(base.len() + components.len());
    out.push_str(&base[..open]);
    for name in permissions {
        out.push_str(&format!(
            "<uses-permission android:name=\"{name}\" />\n    "
        ));
    }
    out.push_str(&base[open..close]);
    out.push_str(&components);
    out.push_str(&base[close..]);
    Ok(out)
}

/// The text inside a fragment's `<application>` element; empty for `<application/>`.
fn application_children<'a>(path: &str, xml: &'a str) -> Result<&'a str, String> {
    let open = xml
        .find("<application")
        .ok_or_else(|| format!("{path} has no <application> element"))?;
    let end = open
        + xml[open..]
            .find('>')
            .ok_or_else(|| format!("{path}: unterminated <application> tag"))?;
    if xml[..end].ends_with('/') {
        return Ok("");
    }
    let close = xml
        .rfind("</application>")
        .filter(|&close| close > end)
        .ok_or_else(|| format!("{path}: <application> has no closing tag"))?;
    Ok(&xml[end + 1..close])
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = r#"<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="app.example">
    <uses-permission android:name="android.permission.INTERNET" />
    <application android:label="App">
        <activity android:name=".MainActivity" android:exported="true" />
    </application>
</manifest>
"#;

    fn fragment(path: &str, body: &str) -> BundleContribution {
        BundleContribution::AndroidManifestFragment {
            path: path.into(),
            xml: format!(
                "<manifest xmlns:android=\"http://schemas.android.com/apk/res/android\">\n    <application>\n{body}    </application>\n</manifest>\n"
            ),
        }
    }

    #[test]
    fn fragments_join_the_application_and_permissions_precede_it() {
        let receiver = "        <receiver android:name=\"a.B\" android:exported=\"false\" />\n";
        let contributions = [
            BundleContribution::AndroidPermission {
                name: "android.permission.INTERNET".into(),
            },
            BundleContribution::AndroidPermission {
                name: "android.permission.POST_NOTIFICATIONS".into(),
            },
            fragment("android/AndroidManifest.xml", receiver),
            fragment("android/AndroidManifest.xml", receiver),
        ];
        let out = assemble_android_manifest(BASE, &contributions).unwrap();
        assert_eq!(out.matches("android.permission.INTERNET").count(), 1);
        let permission = out.find("android.permission.POST_NOTIFICATIONS").unwrap();
        let application = out.find("<application").unwrap();
        let activity = out.find(".MainActivity").unwrap();
        let component = out.find("android:name=\"a.B\"").unwrap();
        let close = out.find("</application>").unwrap();
        assert!(permission < application && activity < component && component < close);
        assert_eq!(out.matches("a.B").count(), 1);

        let empty = BundleContribution::AndroidManifestFragment {
            path: "x.xml".into(),
            xml: "<manifest><application/></manifest>".into(),
        };
        assert_eq!(assemble_android_manifest(BASE, &[empty]).unwrap(), BASE);
        let broken = BundleContribution::AndroidManifestFragment {
            path: "broken.xml".into(),
            xml: "<manifest><application></manifest>".into(),
        };
        assert!(assemble_android_manifest(BASE, &[broken]).is_err());
        assert!(assemble_android_manifest("<manifest/>", []).is_err());
    }

    #[test]
    fn distinct_fragments_sharing_a_path_both_merge_and_duplicates_merge_once() {
        let path = "android/AndroidManifest.xml";
        let receiver =
            "        <receiver android:name=\"a.Receiver\" android:exported=\"false\" />\n";
        let service = "        <service android:name=\"b.Service\" android:exported=\"false\" />\n";
        let contributions = [
            fragment(path, receiver),
            fragment(path, service),
            fragment(path, receiver),
        ];
        let out = assemble_android_manifest(BASE, &contributions).unwrap();
        assert_eq!(
            out.matches("android:name=\"a.Receiver\"").count(),
            1,
            "{out}"
        );
        assert_eq!(
            out.matches("android:name=\"b.Service\"").count(),
            1,
            "{out}"
        );
        let close = out.find("</application>").unwrap();
        assert!(out.find("b.Service").unwrap() < close);
    }
}
