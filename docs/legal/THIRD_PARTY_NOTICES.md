# Third-Party Notices

ClashEdge itself is licensed under GPL-3.0 (see `LICENSE` in the source tree;
the portable package carries the same text as `Other/Licenses/GPL-3.0.txt`). The
following third-party components are bundled in the portable distribution
and/or referenced by the source tree. Each component retains its own license
and copyright. This notice does not change or relicense any third-party
component.

| Component | Role | License | Upstream |
| --- | --- | --- | --- |
| mihomo (`App/ClashEdge/sidecar/mihomo-win64.exe`) | Proxy core (Windows, separate process) | GPL-3.0 | https://github.com/MetaCubeX/mihomo |
| wintun.dll | TUN driver | Wintun prebuilt-binaries license (signed by WireGuard LLC) | https://www.wintun.net/ |
| GeoIP.dat / GeoSite.dat | Rule-set GeoData | See meta-rules-dat notices | https://github.com/MetaCubeX/meta-rules-dat |
| Country.mmdb | MaxMind GeoLite2 mirror | GeoLite2 EULA / CC BY-SA 4.0 | https://www.maxmind.com/en/geolite2/eula |
| Built-in rule sets (direct/proxy/media/ai/ad) | Default rules | Derived from rule-set projects; see data file notices | e.g. Loyalsoldier/clash-rules |
| Tauri 2 (Rust + JS) | App shell framework (Windows) | MIT / Apache-2.0 (dual) | https://github.com/tauri-apps/tauri |
| Vue 3, Pinia, Vue Router, Vite, vue-i18n | Frontend libraries (Windows) | MIT (each project's own license) | https://vuejs.org/ etc. |
| JetBrains Mono (Regular/Medium, latin woff2) | Monospace UI font, bundled in `shared/ui/src/assets/fonts/` | SIL OFL 1.1 (`OFL-JetBrainsMono.txt` alongside) | https://github.com/JetBrains/JetBrainsMono |
| Mihomo Android core (AAR / JNI) | Proxy core + TUN adapter (Android, linked in-process) | GPL-3.0 | https://github.com/MetaCubeX/mihomo |
| Mihomo iOS core (static archive in `PacketTunnel.appex`) | Proxy core + TUN adapter (iOS, linked in-process) | GPL-3.0 | https://github.com/MetaCubeX/mihomo |
| Kotlin, AndroidX | Android runtime (Android) | Apache-2.0 (each project's own license) | https://developer.android.com/ |

## GPL-3.0 component: mihomo

Mihomo is GPL-3.0 and ClashEdge uses it in **two different ways**:

- **Windows**: the portable package contains the unmodified official mihomo
  release binary (version and download URL pinned in `scripts/assets.lock.json` and
  recorded as `Other/Licenses/MIHOMO-SOURCE.txt`). It runs as a separate
  process and is not linked into ClashEdge.
- **Android / iOS**: mihomo is compiled into the application (`libgojni.so`
  through the AAR on Android, a static archive linked into the PacketTunnel
  app extension on iOS). The thin ClashEdge wrapper source is in this
  repository (`packaging/android/mihomo-wrapper`,
  `packaging/ios/mihomo-wrapper`); the mihomo source itself is fetched from
  upstream at the pinned tag during the build and is never vendored here.

The complete corresponding source code of the exact mihomo version is
available at `https://github.com/MetaCubeX/mihomo/tree/v<version>` (the tag
named in `MIHOMO-SOURCE.txt` / the wrapper `go.mod`) and on request from the
ClashEdge maintainers for at least three years after the release. The full
GPL-3.0 text is in `Other/Licenses/GPL-3.0.txt`.

ClashEdge itself is now GPL-3.0, the same license as mihomo, so the linked
Android/iOS binaries and the Windows sidecar package are distributed under
GPL-3.0 with complete corresponding source available from this repository and
from the pinned mihomo tag. App Store distribution terms are a separate legal
question and do not block the other platforms.

## Notes

- The frontend npm packages ship their own licenses inside `node_modules`
  (not committed to this repository).
- GeoData files are generated rule/geolocation data with per-data licenses.
  Refer to the respective upstream repositories for full license texts.
- `Country.mmdb` is a GeoLite2 mirror: keep the attribution above, and re-check the
  current GeoLite2 EULA redistribution terms before each release.
