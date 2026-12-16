//! Inject the ClashEdge PacketTunnel app extension into Tauri's XcodeGen spec.
//!
//! `tauri ios init` generates apps/client/src-tauri/gen/apple/project.yml (the
//! project itself is gitignored). This tool adds the Network Extension target
//! that hosts the embedded Mihomo core, links the MihomoCore XCFramework,
//! embeds the extension in the main app and wires the App Group entitlements.
//!
//! It is structural (YAML) and idempotent: running it twice produces the same
//! spec. It never invents signing credentials - a missing team is left to
//! WAITING_EXTERNAL.
//!
//! Usage:
//!   inject-packet-tunnel --project-yml gen/apple/project.yml \
//!       --xcframework apps/client/ios/Frameworks/MihomoCore.xcframework

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clashedge_tools::Args;
use serde_norway::{Mapping, Value};

const EXTENSION_NAME: &str = "PacketTunnel";
const EXTENSION_POINT: &str = "com.apple.networkextension.packet-tunnel";
const MIN_EXTENSION_IOS: f64 = 14.0;

fn main() -> Result<()> {
    let args = Args::parse()?;
    inject(&args)
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Path relative to `base`, always with `/` separators (XcodeGen on macOS).
/// Falls back to an absolute POSIX path when there is no common root.
fn relative(path: &Path, base: &Path) -> String {
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let base = base.canonicalize().unwrap_or_else(|_| base.to_path_buf());
    let path_parts: Vec<_> = path.components().collect();
    let base_parts: Vec<_> = base.components().collect();
    let common = path_parts
        .iter()
        .zip(base_parts.iter())
        .take_while(|(a, b)| a == b)
        .count();
    if common == 0 {
        return path.to_string_lossy().replace('\\', "/");
    }
    let mut parts: Vec<String> = Vec::new();
    for _ in common..base_parts.len() {
        parts.push("..".to_string());
    }
    for component in &path_parts[common..] {
        parts.push(component.as_os_str().to_string_lossy().to_string());
    }
    parts.join("/")
}

fn string(value: impl Into<String>) -> Value {
    Value::String(value.into())
}

fn map(entries: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    let mut mapping = Mapping::new();
    for (key, value) in entries {
        mapping.insert(Value::from(key), value);
    }
    Value::Mapping(mapping)
}

fn sequence(values: Vec<Value>) -> Value {
    Value::Sequence(values)
}

fn value_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        other => serde_norway::to_string(other)
            .unwrap_or_default()
            .trim()
            .to_string(),
    }
}

fn format_g(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

fn find_repo_root(project_dir: &Path) -> Result<PathBuf> {
    for candidate in project_dir.ancestors() {
        if candidate.join("apps/client/ios/PacketTunnel").is_dir() {
            return Ok(candidate.to_path_buf());
        }
    }
    bail!("cannot locate the repository root; pass --repo-root")
}

fn find_app_target(spec: &Mapping) -> Result<String> {
    let empty = Mapping::new();
    let targets = spec
        .get("targets")
        .and_then(Value::as_mapping)
        .unwrap_or(&empty);
    let matches: Vec<String> = targets
        .iter()
        .filter_map(|(name, target)| {
            let name = name.as_str()?;
            let target = target.as_mapping()?;
            (target.get("type").and_then(Value::as_str) == Some("application")
                && target.get("platform").and_then(Value::as_str) == Some("iOS"))
            .then(|| name.to_string())
        })
        .collect();
    if matches.len() != 1 {
        bail!("expected exactly one iOS application target, found {matches:?}");
    }
    Ok(matches.into_iter().next().unwrap())
}

fn target<'a>(spec: &'a Mapping, name: &str) -> Result<&'a Mapping> {
    spec.get("targets")
        .and_then(Value::as_mapping)
        .and_then(|targets| targets.get(name))
        .and_then(Value::as_mapping)
        .with_context(|| format!("target '{name}' is not a mapping"))
}

fn group_setting(spec: &Mapping, group_name: &str, key: &str) -> Option<String> {
    spec.get("settingGroups")
        .and_then(Value::as_mapping)
        .and_then(|groups| groups.get(group_name))
        .and_then(Value::as_mapping)
        .and_then(|group| group.get("base"))
        .and_then(Value::as_mapping)
        .and_then(|base| base.get(key))
        .map(value_text)
}

fn settings_from(spec: &Mapping, settings: &Mapping, key: &str) -> Option<String> {
    if let Some(value) = settings
        .get("base")
        .and_then(Value::as_mapping)
        .and_then(|base| base.get(key))
    {
        return Some(value_text(value));
    }
    if let Some(groups) = settings.get("groups").and_then(Value::as_sequence) {
        for group_name in groups.iter().filter_map(Value::as_str) {
            if let Some(value) = group_setting(spec, group_name, key) {
                return Some(value);
            }
        }
    }
    if let Some(configs) = settings.get("configs").and_then(Value::as_mapping) {
        for config in configs.values().filter_map(Value::as_mapping) {
            if let Some(value) = config.get(key) {
                return Some(value_text(value));
            }
        }
    }
    None
}

/// Resolve a build setting the way XcodeGen does: base, groups, configs, templates.
fn setting_from_target(spec: &Mapping, target: &Mapping, key: &str) -> Option<String> {
    if let Some(settings) = target.get("settings").and_then(Value::as_mapping) {
        if let Some(value) = settings_from(spec, settings, key) {
            return Some(value);
        }
    }
    if let Some(templates) = target.get("templates").and_then(Value::as_sequence) {
        for template_name in templates.iter().filter_map(Value::as_str) {
            let Some(template) = spec
                .get("targetTemplates")
                .and_then(Value::as_mapping)
                .and_then(|templates| templates.get(template_name))
                .and_then(Value::as_mapping)
            else {
                continue;
            };
            if let Some(settings) = template.get("settings").and_then(Value::as_mapping) {
                if let Some(value) = settings_from(spec, settings, key) {
                    return Some(value);
                }
            }
        }
    }
    None
}

fn deployment_target(spec: &Mapping, target: &Mapping) -> Result<f64> {
    let value = target.get("deploymentTarget").or_else(|| {
        spec.get("options")
            .and_then(Value::as_mapping)
            .and_then(|options| options.get("deploymentTarget"))
            .and_then(Value::as_mapping)
            .and_then(|targets| targets.get("iOS"))
    });
    let parsed = match value {
        Some(Value::Number(number)) => number.as_f64(),
        Some(Value::String(text)) => text.trim().parse::<f64>().ok(),
        _ => None,
    };
    parsed.with_context(|| format!("cannot read the iOS deployment target (found {value:?})"))
}

fn app_group_from_swift(shared_dir: &Path) -> Result<String> {
    let source_path = shared_dir.join("AppGroup.swift");
    let source = std::fs::read_to_string(&source_path)
        .with_context(|| format!("read {}", source_path.display()))?;
    let pattern = regex::Regex::new(r#""(group\.[A-Za-z0-9._-]+)""#).expect("static regex");
    pattern
        .captures(&source)
        .map(|captures| captures[1].to_string())
        .with_context(|| format!("no App Group identifier found in {}", source_path.display()))
}

fn entitlements_path(project_dir: &Path, app: &Mapping) -> Option<PathBuf> {
    let path = match app.get("entitlements") {
        Some(Value::Mapping(entitlements)) => entitlements
            .get("path")
            .and_then(Value::as_str)
            .map(str::to_string),
        Some(Value::String(text)) => Some(text.clone()),
        _ => None,
    }?;
    Some(absolute(&project_dir.join(path)))
}

/// Merge the App Group into the app entitlements, preserving existing keys.
fn ensure_app_group(path: Option<&Path>, group: &str) -> Result<()> {
    const KEY: &str = "com.apple.security.application-groups";
    let path = path.context("the iOS app target has no entitlements file")?;
    let mut data = if path.exists() {
        plist::Value::from_file(path).with_context(|| format!("read {}", path.display()))?
    } else {
        plist::Value::Dictionary(plist::Dictionary::new())
    };
    let dictionary = data
        .as_dictionary_mut()
        .context("entitlements file is not a dictionary")?;
    if !dictionary.contains_key(KEY) {
        dictionary.insert(KEY.to_string(), plist::Value::Array(Vec::new()));
    }
    let groups = dictionary
        .get_mut(KEY)
        .and_then(plist::Value::as_array_mut)
        .context("application-groups entitlement is not an array")?;
    if groups.iter().any(|value| value.as_string() == Some(group)) {
        return Ok(());
    }
    groups.push(plist::Value::String(group.to_string()));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    plist::to_file_xml(path, &data).with_context(|| format!("write {}", path.display()))
}

fn inject(args: &Args) -> Result<()> {
    let project_yml = absolute(Path::new(args.required("project-yml")?));
    let project_dir = project_yml
        .parent()
        .context("project.yml has no parent directory")?
        .to_path_buf();
    let repo_root = match args.get("repo-root") {
        Some(raw) => absolute(Path::new(raw)),
        None => find_repo_root(&project_dir)?,
    };

    let ios_dir = repo_root.join("apps").join("client").join("ios");
    let packet_dir = ios_dir.join("PacketTunnel");
    let shared_dir = ios_dir.join("Shared");
    let entitlements_dir = ios_dir.join("Entitlements");
    let xcframework = absolute(Path::new(args.required("xcframework")?));
    if !packet_dir.is_dir() || !shared_dir.is_dir() {
        bail!("missing iOS sources under {}", ios_dir.display());
    }
    if !xcframework.exists() {
        bail!("Mihomo XCFramework not found: {}", xcframework.display());
    }

    let text = std::fs::read_to_string(&project_yml)
        .with_context(|| format!("read {}", project_yml.display()))?;
    let mut spec: Value = serde_norway::from_str(&text)
        .with_context(|| format!("parse {}", project_yml.display()))?;
    let spec_map = spec
        .as_mapping()
        .with_context(|| format!("{} is not a mapping", project_yml.display()))?;

    let app_name = find_app_target(spec_map)?;
    let app = target(spec_map, &app_name)?;
    let app_bundle_id = match setting_from_target(spec_map, app, "PRODUCT_BUNDLE_IDENTIFIER") {
        Some(value) => value,
        None => {
            let prefix = spec_map
                .get("options")
                .and_then(Value::as_mapping)
                .and_then(|options| options.get("bundleIdPrefix"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if prefix.is_empty() {
                bail!("cannot determine the app bundle identifier");
            }
            format!("{prefix}.{app_name}")
        }
    };
    let app_group = app_group_from_swift(&shared_dir)?;
    let app_ios = deployment_target(spec_map, app)?;
    let extension_ios = app_ios.max(MIN_EXTENSION_IOS);
    let info_properties = app
        .get("info")
        .and_then(Value::as_mapping)
        .and_then(|info| info.get("properties"))
        .and_then(Value::as_mapping);
    let version_short = info_properties
        .and_then(|properties| properties.get("CFBundleShortVersionString"))
        .map(value_text)
        .unwrap_or_else(|| "1.0.0".to_string());
    let version_build = info_properties
        .and_then(|properties| properties.get("CFBundleVersion"))
        .map(value_text)
        .unwrap_or_else(|| "1".to_string());
    let extension_entitlements = entitlements_dir.join("PacketTunnel.entitlements");
    if !extension_entitlements.exists() {
        bail!(
            "missing entitlements template: {}",
            extension_entitlements.display()
        );
    }

    let extension = map([
        ("type", string("app-extension")),
        ("platform", string("iOS")),
        ("deploymentTarget", string(format_g(extension_ios))),
        (
            "sources",
            sequence(vec![
                map([("path", string(relative(&packet_dir, &project_dir)))]),
                map([("path", string(relative(&shared_dir, &project_dir)))]),
            ]),
        ),
        (
            "info",
            map([
                ("path", string(format!("{EXTENSION_NAME}/Info.plist"))),
                (
                    "properties",
                    map([
                        ("CFBundleDisplayName", string("ClashEdge")),
                        ("CFBundleShortVersionString", string(version_short)),
                        ("CFBundleVersion", string(version_build)),
                        (
                            "NSExtension",
                            map([
                                ("NSExtensionPointIdentifier", string(EXTENSION_POINT)),
                                (
                                    "NSExtensionPrincipalClass",
                                    string("$(PRODUCT_MODULE_NAME).PacketTunnelProvider"),
                                ),
                            ]),
                        ),
                    ]),
                ),
            ]),
        ),
        (
            "settings",
            map([(
                "base",
                map([
                    ("PRODUCT_NAME", string(EXTENSION_NAME)),
                    (
                        "PRODUCT_BUNDLE_IDENTIFIER",
                        string(format!("{app_bundle_id}.{EXTENSION_NAME}")),
                    ),
                    ("SKIP_INSTALL", string("YES")),
                    ("APPLICATION_EXTENSION_API_ONLY", string("YES")),
                    ("ENABLE_BITCODE", string("NO")),
                    ("GENERATE_INFOPLIST_FILE", string("NO")),
                    ("SWIFT_VERSION", string("5.0")),
                    ("TARGETED_DEVICE_FAMILY", string("1,2")),
                    ("CODE_SIGN_STYLE", string("Automatic")),
                    ("EXCLUDED_ARCHS[sdk=iphonesimulator*]", string("x86_64")),
                    ("EXCLUDED_ARCHS[sdk=iphoneos*]", string("x86_64")),
                ]),
            )]),
        ),
        (
            "dependencies",
            sequence(vec![
                map([
                    ("framework", string(relative(&xcframework, &project_dir))),
                    ("embed", Value::Bool(false)),
                ]),
                map([("sdk", string("NetworkExtension.framework"))]),
                map([("sdk", string("Security.framework"))]),
                map([("sdk", string("libresolv.tbd"))]),
            ]),
        ),
        (
            "entitlements",
            map([(
                "path",
                string(relative(&extension_entitlements, &project_dir)),
            )]),
        ),
    ]);

    let spec_map = spec.as_mapping_mut().expect("checked above");
    if !spec_map.contains_key("targets") {
        spec_map.insert(Value::from("targets"), Value::Mapping(Mapping::new()));
    }
    spec_map
        .get_mut("targets")
        .and_then(Value::as_mapping_mut)
        .expect("targets is a mapping")
        .insert(Value::from(EXTENSION_NAME), extension);

    let app = spec_map
        .get_mut("targets")
        .and_then(Value::as_mapping_mut)
        .and_then(|targets| targets.get_mut(app_name.as_str()))
        .and_then(Value::as_mapping_mut)
        .context("app target disappeared while injecting")?;
    let mut dependencies: Vec<Value> = app
        .get("dependencies")
        .and_then(Value::as_sequence)
        .cloned()
        .unwrap_or_default();
    dependencies.retain(|dependency| {
        !(dependency
            .as_mapping()
            .and_then(|dependency| dependency.get("target"))
            .and_then(Value::as_str)
            == Some(EXTENSION_NAME))
    });
    dependencies.push(map([
        ("target", string(EXTENSION_NAME)),
        ("embed", Value::Bool(true)),
    ]));
    app.insert(Value::from("dependencies"), Value::Sequence(dependencies));
    let app_entitlements = entitlements_path(&project_dir, app);
    ensure_app_group(app_entitlements.as_deref(), &app_group)?;

    let yaml = serde_norway::to_string(&spec)?;
    std::fs::write(&project_yml, yaml)
        .with_context(|| format!("write {}", project_yml.display()))?;

    println!(
        "injected {EXTENSION_NAME} into {}: bundle={}.{} app-group={} ios={} xcframework={}",
        project_yml.display(),
        app_bundle_id,
        EXTENSION_NAME,
        app_group,
        format_g(extension_ios),
        relative(&xcframework, &project_dir)
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        root: PathBuf,
        project_yml: PathBuf,
        xcframework: PathBuf,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn write(path: &Path, content: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, content).unwrap();
    }

    fn fixture(tag: &str) -> Fixture {
        let root =
            std::env::temp_dir().join(format!("clashedge-inject-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let ios = root.join("apps/client/ios");
        write(
            &ios.join("Shared/AppGroup.swift"),
            "enum AppGroup {\n    static let identifier = \"group.com.clashedge.ios\"\n}\n",
        );
        write(
            &ios.join("PacketTunnel/PacketTunnelProvider.swift"),
            "// host\n",
        );
        write(
            &ios.join("Entitlements/PacketTunnel.entitlements"),
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict/></plist>\n",
        );
        let project_dir = root.join("gen/apple");
        let project_yml = project_dir.join("project.yml");
        write(
            &project_yml,
            r#"name: ClashEdge
options:
  bundleIdPrefix: com.clashedge
  deploymentTarget:
    iOS: "13.0"
settingGroups:
  common:
    base:
      SWIFT_VERSION: "5.0"
targets:
  ClashEdge:
    type: application
    platform: iOS
    entitlements:
      path: ClashEdge.entitlements
    info:
      properties:
        CFBundleShortVersionString: "1.4.0"
        CFBundleVersion: 7
    settings:
      base:
        PRODUCT_BUNDLE_IDENTIFIER: com.clashedge.desktop
        TARGETED_DEVICE_FAMILY: "1,2"
      groups:
        - common
    dependencies:
      - target: Other
        embed: false
  Other:
    type: framework
    platform: iOS
"#,
        );
        write(
            &project_dir.join("ClashEdge.entitlements"),
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\">\n<dict>\n\t<key>aps-environment</key>\n\t<string>development</string>\n\t<key>com.apple.security.application-groups</key>\n\t<array>\n\t\t<string>group.existing</string>\n\t</array>\n</dict>\n</plist>\n",
        );
        let xcframework = root.join("apps/client/ios/Frameworks/MihomoCore.xcframework");
        std::fs::create_dir_all(&xcframework).unwrap();
        Fixture {
            root,
            project_yml,
            xcframework,
        }
    }

    fn run(fixture: &Fixture) -> Value {
        let args = Args::parse_from(vec![
            "--project-yml".to_string(),
            fixture.project_yml.display().to_string(),
            "--xcframework".to_string(),
            fixture.xcframework.display().to_string(),
            "--repo-root".to_string(),
            fixture.root.display().to_string(),
        ])
        .unwrap();
        inject(&args).unwrap();
        let text = std::fs::read_to_string(&fixture.project_yml).unwrap();
        serde_norway::from_str(&text).unwrap()
    }

    #[test]
    fn injects_the_extension_and_merges_the_app_group() {
        let fixture = fixture("basic");
        let spec = run(&fixture);
        let targets = spec.get("targets").and_then(Value::as_mapping).unwrap();
        let extension = targets
            .get(EXTENSION_NAME)
            .and_then(Value::as_mapping)
            .unwrap();
        assert_eq!(
            extension.get("type").and_then(Value::as_str),
            Some("app-extension")
        );
        assert_eq!(
            extension.get("deploymentTarget").and_then(Value::as_str),
            Some("14")
        );
        let base = extension
            .get("settings")
            .and_then(|settings| settings.get("base"))
            .and_then(Value::as_mapping)
            .unwrap();
        assert_eq!(
            base.get("PRODUCT_BUNDLE_IDENTIFIER")
                .and_then(Value::as_str),
            Some("com.clashedge.desktop.PacketTunnel")
        );
        assert_eq!(
            base.get("SKIP_INSTALL").and_then(Value::as_str),
            Some("YES")
        );
        let dependencies = extension
            .get("dependencies")
            .and_then(Value::as_sequence)
            .unwrap();
        assert!(dependencies
            .iter()
            .any(|dependency| dependency.get("sdk").and_then(Value::as_str)
                == Some("NetworkExtension.framework")));
        assert_eq!(
            extension
                .get("info")
                .and_then(|info| info.get("properties"))
                .and_then(|properties| properties.get("CFBundleVersion"))
                .map(value_text)
                .as_deref(),
            Some("7")
        );

        let app = targets
            .get("ClashEdge")
            .and_then(Value::as_mapping)
            .unwrap();
        let app_dependencies = app
            .get("dependencies")
            .and_then(Value::as_sequence)
            .unwrap();
        assert_eq!(app_dependencies.len(), 2, "existing dependency is kept");
        assert!(app_dependencies.iter().any(|dependency| dependency
            .get("target")
            .and_then(Value::as_str)
            == Some(EXTENSION_NAME)
            && dependency.get("embed").and_then(Value::as_bool) == Some(true)));
        assert!(
            app_dependencies
                .iter()
                .any(
                    |dependency| dependency.get("target").and_then(Value::as_str) == Some("Other")
                ),
            "unrelated dependencies are preserved"
        );

        let entitlements =
            plist::Value::from_file(fixture.root.join("gen/apple/ClashEdge.entitlements")).unwrap();
        let dictionary = entitlements.as_dictionary().unwrap();
        let groups: Vec<&str> = dictionary
            .get("com.apple.security.application-groups")
            .and_then(plist::Value::as_array)
            .unwrap()
            .iter()
            .filter_map(plist::Value::as_string)
            .collect();
        assert_eq!(groups, vec!["group.existing", "group.com.clashedge.ios"]);
        assert_eq!(
            dictionary
                .get("aps-environment")
                .and_then(plist::Value::as_string),
            Some("development"),
            "other entitlements are preserved"
        );
    }

    #[test]
    fn second_run_is_idempotent() {
        let fixture = fixture("idempotent");
        let first = run(&fixture);
        let second = run(&fixture);
        assert_eq!(first, second);
        let targets = second.get("targets").and_then(Value::as_mapping).unwrap();
        let app = targets
            .get("ClashEdge")
            .and_then(Value::as_mapping)
            .unwrap();
        let dependencies = app
            .get("dependencies")
            .and_then(Value::as_sequence)
            .unwrap();
        assert_eq!(
            dependencies
                .iter()
                .filter(
                    |dependency| dependency.get("target").and_then(Value::as_str)
                        == Some(EXTENSION_NAME)
                )
                .count(),
            1,
            "the extension dependency must not be duplicated"
        );
    }

    #[test]
    fn falls_back_to_the_bundle_prefix_and_minimum_ios() {
        let fixture = fixture("fallback");
        let text = std::fs::read_to_string(&fixture.project_yml)
            .unwrap()
            .replace(
                "        PRODUCT_BUNDLE_IDENTIFIER: com.clashedge.desktop\n",
                "",
            )
            .replace(
                "    entitlements:\n      path: ClashEdge.entitlements\n",
                "    entitlements: ClashEdge.entitlements\n",
            );
        std::fs::write(&fixture.project_yml, text).unwrap();
        let spec = run(&fixture);
        let targets = spec.get("targets").and_then(Value::as_mapping).unwrap();
        let extension = targets
            .get(EXTENSION_NAME)
            .and_then(Value::as_mapping)
            .unwrap();
        assert_eq!(
            extension
                .get("settings")
                .and_then(|settings| settings.get("base"))
                .and_then(|base| base.get("PRODUCT_BUNDLE_IDENTIFIER"))
                .and_then(Value::as_str),
            Some("com.clashedge.ClashEdge.PacketTunnel")
        );
    }

    #[test]
    fn missing_xcframework_fails_before_touching_the_project() {
        let fixture = fixture("missing");
        std::fs::remove_dir_all(&fixture.xcframework).unwrap();
        let before = std::fs::read_to_string(&fixture.project_yml).unwrap();
        let args = Args::parse_from(vec![
            "--project-yml".to_string(),
            fixture.project_yml.display().to_string(),
            "--xcframework".to_string(),
            fixture.xcframework.display().to_string(),
            "--repo-root".to_string(),
            fixture.root.display().to_string(),
        ])
        .unwrap();
        assert!(inject(&args).is_err());
        assert_eq!(
            std::fs::read_to_string(&fixture.project_yml).unwrap(),
            before
        );
    }

    #[test]
    fn relative_paths_use_posix_separators() {
        let base = std::env::temp_dir().join("rel-base");
        let target = base.join("a").join("b");
        std::fs::create_dir_all(&target).unwrap();
        assert_eq!(relative(&target, &base), "a/b");
        assert_eq!(relative(&base.join("a"), &base), "a");
        let _ = std::fs::remove_dir_all(&base);
    }
}
