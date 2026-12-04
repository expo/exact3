use crate::build::io;
use crate::modules::AndroidModuleHook;
use crate::sdk::{run, Sdk};
use crate::{Product, Result, MIN_SDK, TARGET_SDK};
use std::collections::BTreeSet;
use std::{fs, path::Path};

pub fn render_manifest(package: &str, reached_modules: &[AndroidModuleHook]) -> String {
    let mut perms = String::new();
    let mut seen = BTreeSet::new();
    for hook in reached_modules {
        for &perm in hook.permissions {
            if seen.insert(perm) {
                perms.push_str(&format!(
                    r#"    <uses-permission android:name="{perm}" />
"#
                ));
            }
        }
    }
    format!(
        r#"<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="{package}" android:versionCode="1" android:versionName="1">
    <uses-sdk android:minSdkVersion="{MIN_SDK}" android:targetSdkVersion="{TARGET_SDK}" />
{perms}    <application android:label="@string/app_name" android:extractNativeLibs="false">
        <activity android:name=".MainActivity" android:exported="true">
            <intent-filter>
                <action android:name="android.intent.action.MAIN" />
                <category android:name="android.intent.category.LAUNCHER" />
            </intent-filter>
        </activity>
    </application>
</manifest>
"#
    )
}

pub fn render_main_activity(
    package: &str,
    body: &str,
    reached_modules: &[AndroidModuleHook],
) -> String {
    if reached_modules.is_empty() {
        return format!(
            "package {package};
public final class MainActivity extends android.app.Activity {{
    @Override public void onCreate(android.os.Bundle state) {{
        super.onCreate(state);
        {body}
    }}
}}
"
        );
    }
    let mut registers = String::new();
    for hook in reached_modules {
        for adapter in hook.adapters {
            registers.push_str(&format!(
                "        exactModules.register(new {adapter}());
"
            ));
        }
    }
    let mut hooks = String::new();
    if reached_modules.iter().any(|h| h.needs_activity_result) {
        hooks.push_str(
            "    @Override protected void onActivityResult(int requestCode, int resultCode, android.content.Intent data) {
        if (!exactModules.handleActivityResult(requestCode, resultCode, data)) {
            super.onActivityResult(requestCode, resultCode, data);
        }
    }
",
        );
    }
    if reached_modules.iter().any(|h| h.needs_permission_result) {
        hooks.push_str(
            "    @Override public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        if (!exactModules.handleRequestPermissionsResult(requestCode, permissions, grantResults)) {
            super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        }
    }
",
        );
    }
    if reached_modules.iter().any(|h| h.needs_new_intent) {
        hooks.push_str(
            "    @Override protected void onNewIntent(android.content.Intent intent) {
        super.onNewIntent(intent);
        exactModules.handleNewIntent(intent);
    }
",
        );
    }
    format!(
        "package {package};
public final class MainActivity extends android.app.Activity {{
    private dev.exact.modules.ExactModules.SessionRegistry exactModules;
    @Override public void onCreate(android.os.Bundle state) {{
        super.onCreate(state);
        exactModules = new dev.exact.modules.ExactModules.SessionRegistry(1L, dev.exact.modules.ExactModules.HostActivityBridge.fromActivity(this));
{registers}        {body}
    }}
{hooks}    @Override protected void onResume() {{
        super.onResume();
        exactModules.handleResume();
    }}
    @Override protected void onPause() {{
        exactModules.handlePause();
        super.onPause();
    }}
    @Override protected void onDestroy() {{
        exactModules.destroy();
        super.onDestroy();
    }}
}}
"
    )
}

pub(crate) fn compile_activity(sdk: &Sdk, stage: &Path, product: Product) -> Result<()> {
    let package = product.package();
    let (label, body) = match product {
        Product::Hello => ("Hello", r#"System.loadLibrary("hello_android");"#),
        Product::Reference => (
            "Reference",
            r#"android.widget.TextView text = new android.widget.TextView(this);
        text.setText("Hello world");
        setContentView(text);"#,
        ),
    };
    let manifest = render_manifest(package, &[]);
    let activity = render_main_activity(package, body, &[]);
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
    io(
        fs::write(stage.join("MainActivity.java"), activity),
        "write Android Activity",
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
    run(
        sdk.command(&sdk.javac)
            .current_dir(stage)
            .args(["--release", "8", "-classpath"])
            .arg(&sdk.jar)
            .arg("MainActivity.java"),
        "compile the Java Activity",
    )?;
    run(
        sdk.command(&sdk.d8)
            .current_dir(stage)
            .args(["--release", "--min-api", &MIN_SDK.to_string(), "--lib"])
            .arg(&sdk.jar)
            .args(["--output", ".", "MainActivity.class"]),
        "compile classes.dex",
    )?;
    Ok(())
}
