#!/usr/bin/env python3
"""Inject the ClashEdge PacketTunnel app extension into Tauri's XcodeGen spec.

`tauri ios init` generates apps/windows/src-tauri/gen/apple/project.yml (the
project itself is gitignored). This script adds the Network Extension target
that hosts the embedded Mihomo core, links the MihomoCore XCFramework, embeds
the extension in the main app and wires the App Group entitlements.

It is structural (PyYAML) and idempotent: running it twice produces the same
spec. It never invents signing credentials - a missing team is left to
WAITING_EXTERNAL.

Usage:
  inject_packet_tunnel.py --project-yml gen/apple/project.yml \
      --xcframework apps/ios/Frameworks/MihomoCore.xcframework
"""

from __future__ import annotations

import argparse
import os
import plistlib
import re
import sys
from pathlib import Path
from typing import NoReturn

import yaml

EXTENSION_NAME = "PacketTunnel"
EXTENSION_POINT = "com.apple.networkextension.packet-tunnel"
MIN_EXTENSION_IOS = 14.0


def fail(message: str) -> NoReturn:
    print(f"error: {message}", file=sys.stderr)
    raise SystemExit(1)


def relative(path: Path, base: Path) -> str:
    path = path.resolve()
    base = base.resolve()
    try:
        rel = os.path.relpath(path, base)
    except ValueError:
        # Different Windows drives: XcodeGen also accepts absolute paths.
        return path.as_posix()
    return Path(rel).as_posix()


def find_app_target(spec: dict) -> tuple[str, dict]:
    targets = spec.get("targets") or {}
    matches = [
        (name, target)
        for name, target in targets.items()
        if isinstance(target, dict)
        and target.get("type") == "application"
        and target.get("platform") == "iOS"
    ]
    if len(matches) != 1:
        fail(f"expected exactly one iOS application target, found {[m[0] for m in matches]}")
    return matches[0]


def setting_from_target(spec: dict, target: dict, key: str):
    """Resolve a build setting the way XcodeGen does: base, groups, templates."""
    settings = target.get("settings") or {}
    base = settings.get("base") or {}
    if key in base:
        return base[key]
    for group_name in settings.get("groups") or []:
        group = (spec.get("settingGroups") or {}).get(group_name) or {}
        group_base = group.get("base") or {}
        if key in group_base:
            return group_base[key]
    for config_name, config in (settings.get("configs") or {}).items():
        del config_name
        if isinstance(config, dict) and key in config:
            return config[key]
    for template_name in target.get("templates") or []:
        template = (spec.get("targetTemplates") or {}).get(template_name) or {}
        template_settings = template.get("settings") or {}
        template_base = template_settings.get("base") or {}
        if key in template_base:
            return template_base[key]
        for group_name in template_settings.get("groups") or []:
            group = (spec.get("settingGroups") or {}).get(group_name) or {}
            group_base = group.get("base") or {}
            if key in group_base:
                return group_base[key]
    return None


def deployment_target(spec: dict, target: dict) -> float:
    value = target.get("deploymentTarget")
    if value is None:
        value = ((spec.get("options") or {}).get("deploymentTarget") or {}).get("iOS")
    try:
        return float(str(value))
    except (TypeError, ValueError):
        fail(f"cannot read the iOS deployment target (found {value!r})")


def app_group_from_swift(shared_dir: Path) -> str:
    source = (shared_dir / "AppGroup.swift").read_text(encoding="utf-8")
    match = re.search(r'"(group\.[A-Za-z0-9._-]+)"', source)
    if not match:
        fail(f"no App Group identifier found in {shared_dir / 'AppGroup.swift'}")
    return match.group(1)


def entitlements_path(project_dir: Path, app: dict) -> Path | None:
    entitlements = app.get("entitlements")
    if isinstance(entitlements, dict):
        path = entitlements.get("path")
    else:
        path = entitlements
    if not path:
        return None
    return (project_dir / path).resolve()


def ensure_app_group(path: Path | None, group: str) -> Path:
    """Merge the App Group into the app entitlements, preserving existing keys."""
    if path is None:
        fail("the iOS app target has no entitlements file")
    if path.exists():
        with path.open("rb") as handle:
            data = plistlib.load(handle)
    else:
        path.parent.mkdir(parents=True, exist_ok=True)
        data = {}
    groups = list(data.get("com.apple.security.application-groups") or [])
    if group not in groups:
        groups.append(group)
        data["com.apple.security.application-groups"] = groups
        with path.open("wb") as handle:
            plistlib.dump(data, handle)


def inject(args: argparse.Namespace) -> None:
    project_yml = Path(args.project_yml).resolve()
    project_dir = project_yml.parent
    repo_root = Path(args.repo_root).resolve() if args.repo_root else project_yml
    if args.repo_root is None:
        # Walk up from the project spec until the ClashEdge sources are found.
        for candidate in [project_dir, *project_dir.parents]:
            if (candidate / "apps" / "ios" / "PacketTunnel").is_dir():
                repo_root = candidate
                break
        else:
            fail("cannot locate the repository root; pass --repo-root")

    ios_dir = repo_root / "apps" / "ios"
    packet_dir = ios_dir / "PacketTunnel"
    shared_dir = ios_dir / "Shared"
    entitlements_dir = ios_dir / "Entitlements"
    xcframework = Path(args.xcframework).resolve()
    if not packet_dir.is_dir() or not shared_dir.is_dir():
        fail(f"missing iOS sources under {ios_dir}")
    if not xcframework.exists():
        fail(f"Mihomo XCFramework not found: {xcframework}")

    with project_yml.open(encoding="utf-8") as handle:
        spec = yaml.safe_load(handle)
    if not isinstance(spec, dict):
        fail(f"{project_yml} is not a mapping")

    app_name, app = find_app_target(spec)
    app_bundle_id = setting_from_target(spec, app, "PRODUCT_BUNDLE_IDENTIFIER")
    if not app_bundle_id:
        prefix = (spec.get("options") or {}).get("bundleIdPrefix") or ""
        app_bundle_id = f"{prefix}.{app_name}" if prefix else None
    if not app_bundle_id:
        fail("cannot determine the app bundle identifier")
    app_group = app_group_from_swift(shared_dir)

    app_ios = deployment_target(spec, app)
    extension_ios = max(app_ios, MIN_EXTENSION_IOS)

    version_short = str(
        ((app.get("info") or {}).get("properties") or {}).get("CFBundleShortVersionString")
        or "1.0.0"
    )
    version_build = str(
        ((app.get("info") or {}).get("properties") or {}).get("CFBundleVersion") or "1"
    )

    extension = {
        "type": "app-extension",
        "platform": "iOS",
        "deploymentTarget": f"{extension_ios:g}",
        "sources": [
            {"path": relative(packet_dir, project_dir)},
            {"path": relative(shared_dir, project_dir)},
        ],
        "info": {
            "path": f"{EXTENSION_NAME}/Info.plist",
            "properties": {
                "CFBundleDisplayName": "ClashEdge",
                "CFBundleShortVersionString": version_short,
                "CFBundleVersion": version_build,
                "NSExtension": {
                    "NSExtensionPointIdentifier": EXTENSION_POINT,
                    "NSExtensionPrincipalClass": "$(PRODUCT_MODULE_NAME).PacketTunnelProvider",
                },
            },
        },
        "settings": {
            "base": {
                "PRODUCT_NAME": EXTENSION_NAME,
                "PRODUCT_BUNDLE_IDENTIFIER": f"{app_bundle_id}.{EXTENSION_NAME}",
                "SKIP_INSTALL": "YES",
                "APPLICATION_EXTENSION_API_ONLY": "YES",
                "ENABLE_BITCODE": "NO",
                "GENERATE_INFOPLIST_FILE": "NO",
                "SWIFT_VERSION": "5.0",
                "TARGETED_DEVICE_FAMILY": "1,2",
                "CODE_SIGN_STYLE": "Automatic",
                "EXCLUDED_ARCHS[sdk=iphonesimulator*]": "x86_64",
                "EXCLUDED_ARCHS[sdk=iphoneos*]": "x86_64",
            }
        },
        "dependencies": [
            {"framework": relative(xcframework, project_dir), "embed": False},
            {"sdk": "NetworkExtension.framework"},
            {"sdk": "Security.framework"},
            {"sdk": "libresolv.tbd"},
        ],
    }

    targets = spec.setdefault("targets", {})
    targets[EXTENSION_NAME] = extension

    dependencies = app.setdefault("dependencies", [])
    dependencies[:] = [
        dependency
        for dependency in dependencies
        if not (isinstance(dependency, dict) and dependency.get("target") == EXTENSION_NAME)
    ]
    dependencies.append({"target": EXTENSION_NAME, "embed": True})

    # The extension owns its entitlements template. The app's generated
    # entitlements file only gains the App Group (other Tauri keys survive).
    extension_entitlements = entitlements_dir / "PacketTunnel.entitlements"
    if not extension_entitlements.exists():
        fail(f"missing entitlements template: {extension_entitlements}")
    extension["entitlements"] = {
        "path": relative(extension_entitlements, project_dir)
    }
    ensure_app_group(entitlements_path(project_dir, app), app_group)

    with project_yml.open("w", encoding="utf-8") as handle:
        yaml.safe_dump(spec, handle, sort_keys=False, allow_unicode=True)

    print(
        f"injected {EXTENSION_NAME} into {project_yml}: "
        f"bundle={app_bundle_id}.{EXTENSION_NAME} app-group={app_group} "
        f"ios={extension_ios:g} xcframework={relative(xcframework, project_dir)}"
    )


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--project-yml", required=True)
    parser.add_argument("--xcframework", required=True)
    parser.add_argument("--repo-root", default=None)
    inject(parser.parse_args(argv))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
