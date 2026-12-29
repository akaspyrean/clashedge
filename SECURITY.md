# Security Policy

## Reporting a Vulnerability

Please **do not** open a public Issue for security vulnerabilities.

Use GitHub's private vulnerability reporting instead:

**Security tab → Report a vulnerability**

Or email: security@clashedge.local (replace with your actual address)

## Response Time

| Step | Target |
|------|--------|
| Acknowledge report | 48 hours |
| Initial assessment | 5 business days |
| Fix or mitigation | 30 days (severity dependent) |

## Scope

- ClashEdge application code (`apps/`, `scripts/`, `packaging/`)
- CI/CD pipeline (`.github/workflows/`)
- Bundled rule sets and configuration (`external/` repo)

## Out of scope

- Mihomo core vulnerabilities (report to [MetaCubeX/mihomo](https://github.com/MetaCubeX/mihomo))
- Third-party dependency CVEs (handled via Dependabot + `cargo audit`)

## Build provenance

Every release publishes one `SHA256SUMS` covering **all** final artifacts. It is
generated after every build and optional signing step, so its hashes describe
the exact files uploaded. SHA256 is an integrity checksum: it is **not** a
digital signature and does not prove publisher identity.

Optional, configured independently of release maturity:

- Minisign signature (`portable-manifest.json.minisig`) — only when a trusted
  update key exists. Without it no update manifest is published; clients refuse
  unverified manifests and users update by manual download.
- Authenticode signature (Windows binaries) — skipped without a certificate.
- macOS Ad-hoc signing — applied as required by the platform toolchain.
- Android signing — only with a persistent release keystore; unsigned APKs keep
  the `-unsigned` name and claim no overwrite-upgrade capability.
- Build provenance attestation (GitHub `attest-build-provenance`).

Verify a downloaded release:

```powershell
# Compute the hash and compare with the matching line in SHA256SUMS
Get-FileHash ClashEdge-desktop-<version>-win64.zip -Algorithm SHA256
Get-Content SHA256SUMS
```
