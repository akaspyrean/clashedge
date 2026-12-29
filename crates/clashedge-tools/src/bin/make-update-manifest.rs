use anyhow::{bail, Result};
use clashedge_tools::{sha256_file, unix_now, Args};
use serde::Serialize;
use std::path::PathBuf;

#[derive(Serialize)]
struct Manifest {
    version: String,
    url: String,
    sha256: String,
    notes: String,
    released_at: u64,
}

fn main() -> Result<()> {
    let args = Args::parse()?;
    let version = args.required("version")?;
    let tag = args.required("tag")?;
    let repo = args.required("repo")?;
    let dist = PathBuf::from(args.required("dist")?);
    let out = PathBuf::from(args.get("out").unwrap_or("portable-manifest.json"));
    let notes = args.get("notes").unwrap_or("");

    let asset = clashedge_tools::portable_zip_name(version)?;
    let artifact = dist.join(&asset);
    if !artifact.is_file() {
        bail!(
            "{asset} not found in {} - refusing to write a manifest",
            dist.display()
        );
    }

    let manifest = Manifest {
        version: version.to_string(),
        url: format!("https://github.com/{repo}/releases/download/{tag}/{asset}"),
        sha256: sha256_file(&artifact)?,
        notes: notes.to_string(),
        released_at: unix_now(),
    };
    std::fs::write(&out, serde_json::to_string_pretty(&manifest)? + "\n")?;
    println!(
        "wrote {} ({asset}, sha256={}...)",
        out.display(),
        &manifest.sha256[..16.min(manifest.sha256.len())]
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emitted_manifest_matches_the_shared_fixture() {
        let asset = clashedge_tools::portable_zip_name("9.9.9").unwrap();
        let manifest = Manifest {
            version: "9.9.9".to_string(),
            url: format!(
                "https://github.com/akaspyrean/clashedge/releases/download/v9.9.9/{asset}"
            ),
            sha256: "0".repeat(64),
            notes: "shared fixture".to_string(),
            released_at: 1_700_000_000,
        };
        let fixtures = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("tests")
            .join("fixtures")
            .join("update");
        let expected: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(fixtures.join("manifest.json")).unwrap())
                .unwrap();
        assert_eq!(serde_json::to_value(&manifest).unwrap(), expected);
    }
}
