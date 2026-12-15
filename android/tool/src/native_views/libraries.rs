use super::{
    gradle,
    resources::{Archive, Resources},
};
use crate::Result;
use exact_module_schema::{local, ModuleSchema};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Deserialize)]
struct Pin {
    module: String,
    version: String,
    digest: String,
    via: String,
}

#[derive(Deserialize)]
struct Contribution {
    names: Vec<String>,
    pins: Vec<Pin>,
    archives: Vec<Archive>,
}

#[derive(Default)]
pub(super) struct Libraries {
    pins: BTreeMap<String, Pin>,
    pub(super) resources: Resources,
}

impl Libraries {
    fn merge(&mut self, package: &str, mut pin: Pin) -> Result<()> {
        pin.via = format!("{package} -> {}", pin.via);
        if let Some(first) = self.pins.get(&pin.module) {
            if first.version != pin.version || first.digest != pin.digest {
                return Err(format!(
                    "conflicting Android SDK pins for {}: {} ({} sha256 {}) and {} ({} sha256 {})",
                    pin.module,
                    first.via,
                    first.version,
                    first.digest,
                    pin.via,
                    pin.version,
                    pin.digest
                ));
            }
        } else {
            self.pins.insert(pin.module.clone(), pin);
        }
        Ok(())
    }

    /// Keep XML and ZIP inspection on the same Python runtime as the Android builder.
    /// Only validated library files reach the resource compiler and DEX graph.
    pub(super) fn stage(
        &mut self,
        app: &Path,
        module: &Path,
        out: &Path,
        schema: &mut ModuleSchema,
    ) -> Result<Vec<String>> {
        let id = &schema.package_id;
        let android = module.join("android");
        let sdk = android.join("SDK");
        let inputs = local::inputs(app, id)?;
        let artifacts: Vec<_> = inputs
            .iter()
            .filter(|p| {
                p.parent() == Some(android.as_path()) && p.extension().is_some_and(|s| s != "kt")
            })
            .collect();
        let has_sdk = inputs.iter().any(|p| p.starts_with(&sdk));
        if artifacts.is_empty() && !has_sdk {
            return Ok(Vec::new());
        }
        let scratch = tempfile::tempdir_in(out).map_err(|e| e.to_string())?;
        if has_sdk {
            gradle::resolve(&sdk, &inputs, scratch.path()).map_err(|e| format!("{id}: {e}"))?;
        }
        let output = std::process::Command::new("python3")
        .args([
            "-I",
            "-c",
            r#"
from pathlib import Path
import hashlib, io, json, os, re, sys, zipfile
import xml.etree.ElementTree as ET

out = Path(sys.argv[1])
scratch = Path(sys.argv[2])
names = set()
pins = []
archives = []
android = '{http://schemas.android.com/apk/res/android}'

def manifest(data):
    root = ET.fromstring(data)
    if root.tag != 'manifest':
        raise ValueError('expected Android manifest')
    unsupported = set(root.attrib) - {'package', android+'versionCode', android+'versionName'}
    if unsupported:
        raise ValueError('unsupported Android manifest attributes: ' + str(sorted(unsupported)))
    for node in root:
        if len(node):
            raise ValueError('unsupported Android contribution: ' + node.tag)
        if node.tag == 'uses-permission' and set(node.attrib) == {android+'name'}:
            name = node.get(android+'name')
            if not re.fullmatch('[a-zA-Z_][a-zA-Z_0-9.]+', name):
                raise ValueError('expected a literal permission name')
            names.add(name)
        elif node.tag == 'uses-sdk' and set(node.attrib) <= {android+'minSdkVersion'} and int(node.get(android+'minSdkVersion','1')) <= 29:
            continue
        elif node.tag != 'application' or node.attrib:
            raise ValueError('unsupported Android contribution: ' + node.tag)

def resources(z, path, data):
    entries = [e for e in z.infolist() if e.filename.startswith('res/') and not e.is_dir()]
    if not entries:
        return
    namespace = ET.fromstring(z.read('AndroidManifest.xml')).get('package','')
    if not re.fullmatch(r'[a-zA-Z_][a-zA-Z0-9_]*(?:[.][a-zA-Z_][a-zA-Z0-9_]*)+',namespace):
        raise ValueError('expected an Android library package in ' + path.name)
    digest = hashlib.sha256(data).hexdigest()
    archives.append(dict(namespace=namespace,digest=digest,archive=path.name))
    base = out / '.resources' / digest
    if base.exists():
        return
    for e in entries:
        name = e.filename
        if not re.fullmatch(r'res/(?:values|anim|animator|color|drawable|font|interpolator|layout|menu|mipmap|navigation|raw|transition|xml)(?:-[a-zA-Z0-9_+-]+)?/[a-zA-Z0-9_+-]+(?:[.]9)?[.](?:xml|png|jpg|jpeg|webp|gif|ttf|otf|json|txt|ogg|wav|mp3)', name):
            raise ValueError('unsupported Android resource path: ' + name)
        target = base / name
        target.parent.mkdir(parents=True, exist_ok=True)
        with target.open('xb') as f:
            f.write(z.read(e))

def jar(data, product=False):
    with zipfile.ZipFile(io.BytesIO(data)) as z:
        if not any(n.endswith('.class') for n in z.namelist()):
            if product and all(n.startswith('META-INF/') for n in z.namelist()):
                return
            raise ValueError('expected a compiled Android library')
    target = out / (hashlib.sha256(data).hexdigest()+'.jar')
    if not target.exists():
        target.write_bytes(data)

def stage(path, data, product=False):
    if path.name == 'AndroidManifest.xml':
        manifest(data)
    elif path.suffix == '.jar':
        jar(data, product)
    elif path.suffix == '.aar':
        with zipfile.ZipFile(io.BytesIO(data)) as z:
            if len(z.namelist()) != len(set(z.namelist())) or 'AndroidManifest.xml' not in z.namelist():
                raise ValueError('expected unique Android library entries and manifest in ' + path.name)
            manifest(z.read('AndroidManifest.xml'))
            resources(z, path, data)
            for entry in z.infolist():
                n = entry.filename
                if entry.is_dir() or n.startswith('META-INF/') or entry.file_size == 0:
                    continue
                if n == 'AndroidManifest.xml' or n.startswith('res/'):
                    continue
                elif n == 'classes.jar' or n.startswith('libs/') and n.endswith('.jar'):
                    jar(z.read(entry))
                elif n not in ('R.txt', 'public.txt', 'lint.jar', 'annotations.zip'):
                    raise ValueError('unsupported Android library contribution: ' + n)
    else:
        raise ValueError('unsupported Android runtime artifact: ' + path.name)

def locked(graph):
    root = ET.parse(scratch/'SDK/gradle/verification-metadata.xml')
    if root.findtext('{*}configuration/{*}verify-metadata') != 'true' or root.find('{*}configuration/{*}trusted-artifacts/{*}trust') is not None:
        raise ValueError('enable verification of all Android SDK dependency metadata')
    hashes = {}
    manifests = set()
    for c in root.findall('{*}components/{*}component'):
        key = (c.get('group') + ':' + c.get('name'), c.get('version'))
        for artifact in c.findall('{*}artifact'):
            name = artifact.get('name')
            digest = artifact.find('{*}sha256')
            if digest is None:
                continue
            hashes[key, name] = digest.get('value')
            if name.endswith(('.module','.pom')):
                manifests.add(key)
    for dep in graph['dependencies']:
        path = Path(dep['file'])
        data = path.read_bytes()
        digest = hashlib.sha256(data).hexdigest()
        key = (dep['module'], dep['version'])
        if key not in manifests or hashes.get((key, path.name)) != digest:
            raise ValueError('expected locked SHA-256 for metadata and binary of ' + dep['via'])
        pins.append(dict(dep, digest=digest))
        if dep['module'] == 'org.jetbrains.kotlin:kotlin-stdlib':
            runtime = os.environ.get('KOTLIN_STDLIB')
            if not runtime or Path(runtime).read_bytes() != data:
                raise ValueError(dep['via'] + ' conflicts with the app Kotlin runtime. Use compileOnly.')
        else:
            stage(path, data)
    product = Path(graph['product'])
    stage(product, product.read_bytes(), True)

for path in map(Path,sys.argv[3:]):
    stage(path, path.read_bytes())
if (scratch/'graph.json').is_file():
    locked(json.loads((scratch/'graph.json').read_text()))
print(json.dumps(dict(names=sorted(names), pins=pins, archives=archives)))
"#,
        ])
        .arg(out)
        .arg(scratch.path())
        .args(artifacts)
        .output()
        .map_err(|e| e.to_string())?;
        if !output.status.success() {
            return Err(format!(
                "{}: {}",
                schema.package_id,
                String::from_utf8_lossy(&output.stderr)
            ));
        }
        let Contribution {
            names,
            pins,
            archives,
        } = serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
        for pin in pins {
            self.merge(id, pin)?;
        }
        for archive in archives {
            self.resources.add(id, archive)?;
        }
        local::android_permissions(app, schema, &names)?;
        Ok(names)
    }
}

#[test]
fn seeded_shared_maven_pins_name_both_import_chains_on_conflict() {
    let mut graph = Libraries::default();
    let pin = |version: &str, digest: &str| Pin {
        module: "example:Leaf".into(),
        version: version.into(),
        digest: digest.into(),
        via: format!("example:Scan:1 -> example:Leaf:{version}"),
    };
    graph.merge("local/one", pin("1", "a")).unwrap();
    graph.merge("local/two", pin("1", "a")).unwrap();
    assert_eq!(graph.pins.len(), 1);
    for conflicting in [pin("2", "a"), pin("1", "b")] {
        let err = graph.merge("local/two", conflicting).unwrap_err();
        assert!(
            err.contains("local/one -> example:Scan:1 -> example:Leaf:1")
                && err.contains("local/two -> example:Scan:1 -> example:Leaf:"),
            "{err}"
        );
    }
}
