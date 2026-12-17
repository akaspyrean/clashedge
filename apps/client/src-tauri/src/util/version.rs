//! One semantic-version implementation for update checks, integrity pins and
//! rules-manifest minimum versions.
//!
//! [`Version`] follows SemVer 2.0 precedence: `1.2.3-beta.1 < 1.2.3-rc.1 <
//! 1.2.3`, and build metadata (`+sha`) is ignored. Inputs are lenient about a
//! leading `v` and a missing patch (`1.2` == `1.2.0`), and strict about a
//! fourth core segment (`1.2.3.4` is rejected) and non-numeric core fields.

use std::cmp::Ordering;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    major: u64,
    minor: u64,
    patch: u64,
    pre: Vec<Identifier>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Identifier {
    Numeric(u64),
    Alpha(String),
}

impl Version {
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        let raw = raw.strip_prefix('v').unwrap_or(raw);
        if raw.is_empty() {
            return None;
        }
        // Build metadata never affects precedence.
        let without_build = raw.split('+').next().unwrap_or(raw);
        let (core, pre) = match without_build.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (without_build, None),
        };

        let mut parts = core.split('.');
        let major = parse_number(parts.next()?)?;
        let minor = parse_number(parts.next()?)?;
        let patch = match parts.next() {
            Some(part) => parse_number(part)?,
            None => 0,
        };
        if parts.next().is_some() {
            return None;
        }

        let pre = match pre {
            None => Vec::new(),
            Some(text) => {
                let mut identifiers = Vec::new();
                for identifier in text.split('.') {
                    if identifier.is_empty()
                        || !identifier
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '-')
                    {
                        return None;
                    }
                    identifiers.push(match identifier.parse::<u64>() {
                        Ok(number) => Identifier::Numeric(number),
                        Err(_) => Identifier::Alpha(identifier.to_string()),
                    });
                }
                identifiers
            }
        };

        Some(Self {
            major,
            minor,
            patch,
            pre,
        })
    }
}

fn parse_number(part: &str) -> Option<u64> {
    if part.is_empty() || !part.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    part.parse().ok()
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.major
            .cmp(&other.major)
            .then(self.minor.cmp(&other.minor))
            .then(self.patch.cmp(&other.patch))
            .then_with(|| compare_prerelease(&self.pre, &other.pre))
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn compare_prerelease(a: &[Identifier], b: &[Identifier]) -> Ordering {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => Ordering::Equal,
        // A release outranks any of its pre-releases.
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => {
            for (left, right) in a.iter().zip(b.iter()) {
                let ordering = compare_identifier(left, right);
                if ordering != Ordering::Equal {
                    return ordering;
                }
            }
            a.len().cmp(&b.len())
        }
    }
}

fn compare_identifier(a: &Identifier, b: &Identifier) -> Ordering {
    match (a, b) {
        (Identifier::Numeric(x), Identifier::Numeric(y)) => x.cmp(y),
        // Numeric identifiers always have lower precedence than alphanumeric.
        (Identifier::Numeric(_), Identifier::Alpha(_)) => Ordering::Less,
        (Identifier::Alpha(_), Identifier::Numeric(_)) => Ordering::Greater,
        (Identifier::Alpha(x), Identifier::Alpha(y)) => x.cmp(y),
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if !self.pre.is_empty() {
            let pre: Vec<String> = self
                .pre
                .iter()
                .map(|identifier| match identifier {
                    Identifier::Numeric(number) => number.to_string(),
                    Identifier::Alpha(text) => text.clone(),
                })
                .collect();
            write!(f, "-{}", pre.join("."))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(raw: &str) -> Version {
        Version::parse(raw).unwrap_or_else(|| panic!("expected {raw} to parse"))
    }

    #[test]
    fn parses_releases_with_optional_v_and_patch() {
        assert_eq!(parse("v1.2.3").to_string(), "1.2.3");
        assert_eq!(parse(" 1.2 ").to_string(), "1.2.0");
        assert_eq!(parse("0.1.5+build.7").to_string(), "0.1.5");
    }

    #[test]
    fn parses_prerelease_identifiers() {
        assert_eq!(parse("0.1.5-rc1").to_string(), "0.1.5-rc1");
        assert_eq!(parse("0.1.6-beta.2").to_string(), "0.1.6-beta.2");
        assert_eq!(parse("1.0.0-alpha-1.2").to_string(), "1.0.0-alpha-1.2");
        assert_eq!(
            parse("1.0.0-beta+exp.sha.5114f85").to_string(),
            "1.0.0-beta"
        );
    }

    #[test]
    fn rejects_invalid_versions() {
        for raw in [
            "",
            "dev",
            "1",
            "1.x",
            "1.2.3.4",
            "v",
            "1.2.-3",
            "1.2.3-",
            "1.2.3-beta..1",
            "1.2.3-beta!",
        ] {
            assert_eq!(Version::parse(raw), None, "{raw}");
        }
    }

    #[test]
    fn semver_precedence() {
        let ordered = [
            "1.0.0-alpha",
            "1.0.0-alpha.1",
            "1.0.0-alpha.beta",
            "1.0.0-beta",
            "1.0.0-beta.2",
            "1.0.0-beta.11",
            "1.0.0-rc.1",
            "1.0.0",
            "1.0.1",
            "1.1.0",
            "2.0.0",
        ];
        for pair in ordered.windows(2) {
            assert!(parse(pair[0]) < parse(pair[1]), "{} < {}", pair[0], pair[1]);
        }
    }

    #[test]
    fn beta_channel_updates_are_detected() {
        assert!(parse("0.1.6-beta.2") > parse("0.1.6-beta.1"));
        assert!(parse("0.1.6") > parse("0.1.6-beta.2"));
        assert!(parse("0.1.5-rc1") > parse("0.1.4"));
        assert!(parse("0.1.6-beta.1") < parse("0.1.6"));
    }
}
