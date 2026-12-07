use crate::build::io;
use crate::sdk::{run, Sdk};
use crate::{Product, Result, MIN_SDK, TARGET_SDK};
use exact_module_schema::{android::assemble_android_manifest, BundleContribution};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// The manifest `product` is linked with: its Activity, plus the permissions and
/// `<application>` components that `modules`, the contributions of the app's resolved module
/// slices, declare (LLP 1172.008 E10). With no contributions it is the Activity's alone.
pub(crate) fn manifest(product: Product, modules: &[BundleContribution]) -> Result<String> {
    let package = product.package();
    let base = format!(
        r#"<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="{package}" android:versionCode="1" android:versionName="1">
    <uses-sdk android:minSdkVersion="{MIN_SDK}" android:targetSdkVersion="{TARGET_SDK}" />
    <application android:label="@string/app_name" android:extractNativeLibs="false">
        <activity android:name=".MainActivity" android:exported="true">
            <intent-filter>
                <action android:name="android.intent.action.MAIN" />
                <category android:name="android.intent.category.LAUNCHER" />
            </intent-filter>
        </activity>
    </application>
</manifest>
"#
    );
    assemble_android_manifest(&base, modules)
}

/// Compiles the Activity and `java`, copied beside it, into `classes.dex`, and links its
/// resources with the manifest `modules` contribute to.
pub(crate) fn compile_activity(
    sdk: &Sdk,
    stage: &Path,
    product: Product,
    java: &[PathBuf],
    modules: &[BundleContribution],
) -> Result<()> {
    let package = product.package();
    let manifest = manifest(product, modules)?;
    let (label, body) = match product {
        Product::Hello => ("Hello", r#"System.loadLibrary("hello_android");"#),
        Product::Reference => (
            "Reference",
            r#"android.widget.TextView text = new android.widget.TextView(this);
        text.setText("Hello world");
        setContentView(text);"#,
        ),
    };
    let activity = format!(
        "package {package};
public final class MainActivity extends android.app.Activity {{
    @Override public void onCreate(android.os.Bundle state) {{
        super.onCreate(state);
        {body}
    }}
}}
"
    );
    io(
        fs::write(stage.join("MainActivity.java"), activity),
        "write Android Activity",
    )?;
    compile_classes(
        sdk,
        stage,
        label,
        &manifest,
        &["MainActivity.java"],
        java,
        MIN_SDK,
    )
}

/// Links `manifest`, with `label` as the app's name, into `unsigned.apk`, and compiles the
/// Java sources (`staged`, already in the stage, then `java`, copied beside them) into
/// `classes.dex` for `min_api`.
pub(crate) fn compile_classes(
    sdk: &Sdk,
    stage: &Path,
    label: &str,
    manifest: &str,
    staged: &[&str],
    java: &[PathBuf],
    min_api: u32,
) -> Result<()> {
    io(
        fs::create_dir_all(stage.join("res/values")),
        "create Android resources directory",
    )?;
    io(
        fs::write(
            stage.join("res/values/strings.xml"),
            format!(
                r#"<resources><string name="app_name">{label}</string></resources>
"#
            ),
        ),
        "write Android string resources",
    )?;
    io(
        fs::write(stage.join("AndroidManifest.xml"), manifest),
        "write Android manifest",
    )?;
    run(
        sdk.command(&sdk.aapt2).current_dir(stage).args([
            "compile",
            "--dir",
            "res",
            "-o",
            "resources.zip",
        ]),
        "compile Android resources",
    )?;
    run(
        sdk.command(&sdk.aapt2)
            .current_dir(stage)
            .args(["link", "-I"])
            .arg(&sdk.jar)
            .args([
                "--manifest",
                "AndroidManifest.xml",
                "-o",
                "unsigned.apk",
                "resources.zip",
            ]),
        "link Android resources and manifest",
    )?;
    let mut sources: Vec<String> = staged.iter().map(|source| source.to_string()).collect();
    for source in java {
        let name = source
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| format!("name the Java source {}", source.display()))?;
        io(fs::copy(source, stage.join(name)), "copy a Java source")?;
        sources.push(name.into());
    }
    // Without -d each class lands beside its source in the stage.
    let classes: Vec<_> = sources
        .iter()
        .map(|source| source.replace(".java", ".class"))
        .collect();
    run(
        sdk.command(&sdk.javac)
            .current_dir(stage)
            .args(["--release", "8", "-classpath"])
            .arg(&sdk.jar)
            .args(&sources),
        "compile the Java Activity",
    )?;
    run(
        sdk.command(&sdk.d8)
            .current_dir(stage)
            .args(["--release", "--min-api", &min_api.to_string(), "--lib"])
            .arg(&sdk.jar)
            .args(["--output", "."])
            .args(&classes),
        "compile classes.dex",
    )?;
    Ok(())
}
