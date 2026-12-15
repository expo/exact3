//! Build the author's Gradle library from exactly the source tree included in its receipt.
use crate::Result;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub(super) fn resolve(sdk: &Path, inputs: &[PathBuf], scratch: &Path) -> Result<()> {
    let root = scratch.join("SDK");
    for source in inputs {
        let Ok(relative) = source.strip_prefix(sdk) else {
            continue;
        };
        let to = root.join(relative);
        fs::create_dir_all(to.parent().ok_or("invalid Android SDK input")?)
            .and_then(|_| fs::copy(source, to))
            .map_err(|e| format!("{}: {e}", source.display()))?;
    }
    for required in ["gradle.lockfile", "gradle/verification-metadata.xml"] {
        if !root.join(required).is_file() {
            return Err(format!(
                "android/SDK needs {required}. Run Gradle with --write-locks --write-verification-metadata sha256."
            ));
        }
    }
    if !["build.gradle", "build.gradle.kts"]
        .iter()
        .any(|p| root.join(p).is_file())
    {
        return Err("android/SDK needs a Gradle library build".into());
    }
    let init = scratch.join("export.gradle");
    fs::write(&init, EXPORT).map_err(|e| e.to_string())?;
    let output = Command::new("gradle")
        .current_dir(&root)
        .args([
            "--offline",
            "--build-cache",
            "--no-daemon",
            "--max-workers=2",
            "--console=plain",
            "--dependency-verification=strict",
            "--init-script",
        ])
        .arg(init)
        .arg(":exactExport")
        .output()
        .map_err(|e| format!("android/SDK requires Gradle on PATH: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "android/SDK offline Gradle build failed: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    if !scratch.join("graph.json").is_file() {
        return Err("Gradle did not export android/SDK's locked runtime classpath".into());
    }
    Ok(())
}

// Ask the native resolver for the artifacts and the dependency paths that selected them.
// Reading the lockfile alone would include unused variants and platform constraints.
const EXPORT: &str = r#"
import groovy.json.JsonOutput
import org.gradle.api.artifacts.component.ModuleComponentIdentifier
import org.gradle.api.artifacts.result.ResolvedDependencyResult
import org.gradle.api.artifacts.dsl.LockMode

gradle.projectsEvaluated {
    def p = gradle.rootProject
    def android = p.plugins.hasPlugin('com.android.library')
    def cp = p.configurations.getByName(android ? 'releaseRuntimeClasspath' : 'runtimeClasspath')
    p.dependencyLocking.lockMode.set(LockMode.STRICT)
    cp.resolutionStrategy.activateDependencyLocking()
    def product = p.tasks.named(android ? 'bundleReleaseAar' : 'jar')
    p.tasks.register('exactExport') {
        dependsOn product
        doLast {
            def routes = [:]
            def visit
            visit = { node, route ->
                node.dependencies.each { dep ->
                    if (dep instanceof ResolvedDependencyResult && !dep.constraint && !routes.containsKey(dep.selected.id)) {
                        def next = route + [dep.requested.displayName]
                        routes[dep.selected.id] = next.join(' -> ')
                        visit(dep.selected, next)
                    }
                }
            }
            visit(cp.incoming.resolutionResult.root, [])
            def dependencies = cp.incoming.artifacts.artifacts.collect { artifact ->
                def id = artifact.id.componentIdentifier
                if (!(id instanceof ModuleComponentIdentifier)) {
                    throw new GradleException("Expected a locked Maven dependency for $id. Put local binaries beside the Kotlin provider.")
                }
                [module: id.group + ':' + id.module, version: id.version,
                 via: routes[id] ?: id.displayName, file: artifact.file.path]
            }
            def files = product.get().outputs.files.files.findAll {
                it.name.endsWith(android ? '.aar' : '.jar')
            }
            if (files.size() != 1) throw new GradleException("Expected one SDK library product, got $files")
            new File(p.projectDir.parentFile, 'graph.json').text = JsonOutput.toJson(
                [product: files.first().path, dependencies: dependencies])
        }
    }
}
"#;
