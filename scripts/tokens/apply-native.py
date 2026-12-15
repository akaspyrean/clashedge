#!/usr/bin/env python3
"""Apply the generated design tokens to the native mobile projects.

`tauri ios init` / `tauri android init` create the native projects (gitignored),
so their launch visuals are patched in CI from the single token source instead
of being hand-maintained per platform. Input is the generated
`design/generated/native-tokens.json`; this script never reads the raw
tokens.json and never invents a colour.

Usage:
  apply-native.py --platform ios     --project-dir gen/apple
  apply-native.py --platform android --project-dir gen/android
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path


def fail(message: str) -> "NoReturn":  # type: ignore[name-defined]
    print(f"apply-native: {message}", file=sys.stderr)
    raise SystemExit(1)


def load_tokens(path: Path) -> dict:
    try:
        tokens = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as error:
        fail(f"cannot read generated tokens {path}: {error}")
    for theme in ("light", "dark"):
        if theme not in tokens or "page-background" not in tokens[theme]:
            fail(f"{path} is missing {theme}.page-background")
    return tokens


def srgb_components(hex_color: str) -> dict[str, str]:
    match = re.fullmatch(r"#([0-9A-Fa-f]{6})", hex_color.strip())
    if not match:
        fail(f"expected #RRGGBB, got {hex_color!r}")
    digits = match.group(1)
    return {
        "red": f"0x{digits[0:2].upper()}",
        "green": f"0x{digits[2:4].upper()}",
        "blue": f"0x{digits[4:6].upper()}",
        "alpha": "1.000",
    }


# ---- iOS -----------------------------------------------------------------


def patch_ios(project_dir: Path, tokens: dict) -> None:
    storyboard = project_dir / "LaunchScreen.storyboard"
    text = storyboard.read_text(encoding="utf-8")
    new, count = re.subn(
        r'<color key="backgroundColor"[^>]*/>',
        '<color key="backgroundColor" name="LaunchBackground"/>',
        text,
        count=1,
    )
    if count != 1:
        fail(f"{storyboard}: expected exactly one background color, found {count}")
    # The system color resource is unused once the named color is referenced.
    new = re.sub(r"\s*<resources>.*?</resources>", "", new, flags=re.S)
    storyboard.write_text(new, encoding="utf-8", newline="\n")

    colorset = project_dir / "Assets.xcassets" / "LaunchBackground.colorset"
    colorset.mkdir(parents=True, exist_ok=True)
    contents = {
        "colors": [
            {
                "color": {
                    "color-space": "srgb",
                    "components": srgb_components(tokens["light"]["page-background"]),
                },
                "idiom": "universal",
            },
            {
                "appearances": [{"appearance": "luminosity", "value": "dark"}],
                "color": {
                    "color-space": "srgb",
                    "components": srgb_components(tokens["dark"]["page-background"]),
                },
                "idiom": "universal",
            },
        ],
        "info": {"author": "xcode", "version": 1},
    }
    (colorset / "Contents.json").write_text(
        json.dumps(contents, indent=2) + "\n", encoding="utf-8", newline="\n"
    )
    print(f"apply-native: iOS launch background -> {tokens['light']['page-background']} / {tokens['dark']['page-background']}")


# ---- Android -------------------------------------------------------------


def upsert_color(xml: str, name: str, value: str) -> str:
    pattern = re.compile(rf'(<color name="{re.escape(name)}">)[^<]*(</color>)')
    if pattern.search(xml):
        return pattern.sub(rf"\g<1>{value}\g<2>", xml, count=1)
    return xml.replace(
        "</resources>", f'    <color name="{name}">{value}</color>\n</resources>', 1
    )


def ensure_theme_item(xml: str, item: str) -> str:
    name = re.match(r'<item name="([^"]+)"', item).group(1)
    pattern = re.compile(rf'<item name="{re.escape(name)}">[^<]*</item>')
    if pattern.search(xml):
        return pattern.sub(item, xml, count=1)
    if "</style>" not in xml:
        fail("themes.xml has no </style> to insert into")
    return xml.replace("</style>", f"    {item}\n    </style>", 1)


def patch_android(project_dir: Path, tokens: dict) -> None:
    res = project_dir / "app" / "src" / "main" / "res"
    colors = res / "values" / "colors.xml"
    text = colors.read_text(encoding="utf-8")
    colors.write_text(
        upsert_color(text, "ce_launch_background", tokens["light"]["page-background"]),
        encoding="utf-8",
        newline="\n",
    )
    night = res / "values-night" / "colors.xml"
    night.parent.mkdir(parents=True, exist_ok=True)
    night_text = (
        night.read_text(encoding="utf-8")
        if night.exists()
        else '<?xml version="1.0" encoding="utf-8"?>\n<resources>\n</resources>\n'
    )
    night.write_text(
        upsert_color(night_text, "ce_launch_background", tokens["dark"]["page-background"]),
        encoding="utf-8",
        newline="\n",
    )

    themes = res / "values" / "themes.xml"
    theme_text = themes.read_text(encoding="utf-8")
    theme_text = ensure_theme_item(
        theme_text,
        '<item name="android:windowBackground">@color/ce_launch_background</item>',
    )
    theme_text = ensure_theme_item(
        theme_text,
        '<item name="android:windowSplashScreenBackground">@color/ce_launch_background</item>',
    )
    themes.write_text(theme_text, encoding="utf-8", newline="\n")
    print(f"apply-native: Android launch background -> {tokens['light']['page-background']} / {tokens['dark']['page-background']}")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--platform", required=True, choices=["ios", "android"])
    parser.add_argument("--project-dir", required=True)
    parser.add_argument(
        "--tokens",
        default=str(Path(__file__).resolve().parent.parent.parent / "design" / "generated" / "native-tokens.json"),
    )
    args = parser.parse_args(argv)
    project_dir = Path(args.project_dir)
    if not project_dir.is_dir():
        fail(f"project directory not found: {project_dir}")
    tokens = load_tokens(Path(args.tokens))
    if args.platform == "ios":
        patch_ios(project_dir, tokens)
    else:
        patch_android(project_dir, tokens)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
