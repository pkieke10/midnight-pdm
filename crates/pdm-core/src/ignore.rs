use globset::{Glob, GlobSet, GlobSetBuilder};

/// Default patterns that should never be tracked as vault content.
pub fn default_ignore_patterns() -> Vec<&'static str> {
    vec![
        // SolidWorks temp/lock files
        "~$*",
        // Editor/OS temp files
        "*.tmp",
        "*.swp",
        "*.swo",
        "*.bak",
        "*.orig",
        "*~",
        // PDM internals & daemon temp files
        ".pdm/**",
        "*.pdm-tmp*",
        // VCS / build noise commonly found in project folders
        ".git/**",
        ".svn/**",
        ".hg/**",
        "target/**",
        "node_modules/**",
        // OS metadata
        ".DS_Store",
        "Thumbs.db",
        "desktop.ini",
    ]
}

/// Matches vault-relative paths (forward slashes) against ignore globs.
#[derive(Debug, Clone)]
pub struct IgnoreMatcher {
    set: GlobSet,
}

impl IgnoreMatcher {
    pub fn new<I, S>(patterns: I) -> Result<Self, globset::Error>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut builder = GlobSetBuilder::new();
        for pat in patterns {
            let pat = pat.as_ref();
            // Match both the raw path and basename-style patterns.
            builder.add(Glob::new(pat)?);
            if !pat.contains('/') {
                builder.add(Glob::new(&format!("**/{pat}"))?);
            }
        }
        Ok(Self {
            set: builder.build()?,
        })
    }

    pub fn with_defaults() -> Self {
        Self::new(default_ignore_patterns()).expect("default ignore patterns are valid globs")
    }

    /// True if the vault-relative path should be ignored.
    pub fn is_ignored(&self, rel_path: &str) -> bool {
        self.set.is_match(rel_path)
    }
}

impl Default for IgnoreMatcher {
    fn default() -> Self {
        Self::with_defaults()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_solidworks_temp() {
        let m = IgnoreMatcher::with_defaults();
        assert!(m.is_ignored("Parts/~$Bracket.sldprt"));
        assert!(m.is_ignored("~$Top.sldasm"));
        assert!(!m.is_ignored("Parts/Bracket.sldprt"));
    }

    #[test]
    fn ignores_nested_and_basename() {
        let m = IgnoreMatcher::with_defaults();
        assert!(m.is_ignored("a/b/c/file.tmp"));
        assert!(m.is_ignored(".git/config"));
        assert!(m.is_ignored("x/.DS_Store"));
        assert!(!m.is_ignored("src/main.rs"));
    }

    #[test]
    fn custom_patterns() {
        let m = IgnoreMatcher::new(["*.log", "build/**"]).unwrap();
        assert!(m.is_ignored("logs/debug.log"));
        assert!(m.is_ignored("build/out.o"));
        assert!(!m.is_ignored("src/lib.rs"));
    }
}
