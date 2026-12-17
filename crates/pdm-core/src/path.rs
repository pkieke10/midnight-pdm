use std::fmt;
use std::path::{Component, Path, PathBuf};

/// Vault-relative path, always stored with forward slashes.
/// e.g. `Assemblies/Chassis/UpperArm.sldasm`
#[derive(
    Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(transparent)]
pub struct RelPath(String);

#[derive(Debug, thiserror::Error)]
pub enum PathError {
    #[error("empty path")]
    Empty,
    #[error("path escapes vault root: {0}")]
    Escapes(String),
    #[error("invalid path component: {0}")]
    InvalidComponent(String),
    #[error("path is absolute: {0}")]
    Absolute(String),
}

impl RelPath {
    /// Normalize a user/OS-supplied path into a vault-relative forward-slash path.
    /// Rejects absolute paths and `..` traversal.
    pub fn new(input: &str) -> Result<Self, PathError> {
        let input = input.trim();
        if input.is_empty() {
            return Err(PathError::Empty);
        }
        let bytes = input.as_bytes();
        // Windows drive-absolute or UNC paths.
        if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
            return Err(PathError::Absolute(input.to_string()));
        }
        let p = Path::new(input);
        if p.is_absolute() || input.starts_with('/') || input.starts_with('\\') {
            return Err(PathError::Absolute(input.to_string()));
        }
        let mut parts: Vec<String> = Vec::new();
        for comp in p.components() {
            match comp {
                Component::Normal(s) => {
                    let s = s.to_string_lossy().replace('\\', "/");
                    if s.is_empty() || s == "." {
                        continue;
                    }
                    if s == ".." {
                        return Err(PathError::Escapes(input.to_string()));
                    }
                    parts.push(s);
                }
                Component::CurDir => {}
                Component::ParentDir => return Err(PathError::Escapes(input.to_string())),
                Component::RootDir | Component::Prefix(_) => {
                    return Err(PathError::Absolute(input.to_string()))
                }
            }
        }
        if parts.is_empty() {
            return Err(PathError::Empty);
        }
        Ok(RelPath(parts.join("/")))
    }

    /// Build a RelPath from a path already known to be relative to the vault root.
    /// Strips the root prefix and normalizes separators. Returns None if outside.
    pub fn from_fs_path(root: &Path, abs: &Path) -> Option<Self> {
        let rel = abs.strip_prefix(root).ok()?;
        let s = rel.to_string_lossy().replace('\\', "/");
        Self::new(&s).ok()
    }

    /// Join onto a filesystem root, producing an absolute path inside the vault.
    /// Safe because RelPath cannot contain `..` or be absolute.
    pub fn to_fs_path(&self, root: &Path) -> PathBuf {
        let mut out = root.to_path_buf();
        for part in self.0.split('/') {
            out.push(part);
        }
        out
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn parent(&self) -> Option<Self> {
        self.0.rsplit_once('/').map(|(p, _)| RelPath(p.to_string()))
    }

    pub fn file_name(&self) -> &str {
        self.0.rsplit('/').next().unwrap_or(&self.0)
    }

    pub fn extension(&self) -> Option<&str> {
        self.file_name().rsplit_once('.').map(|(_, e)| e)
    }

    /// Insert a suffix before the extension: `a/b.sldprt` + `.conflict-x` -> `a/b.conflict-x.sldprt`
    pub fn with_inserted_suffix(&self, suffix: &str) -> Self {
        let last_slash = self.0.rfind('/').map(|i| i + 1).unwrap_or(0);
        match self.0.rfind('.') {
            Some(dot) if dot > last_slash => {
                RelPath(format!("{}{}{}", &self.0[..dot], suffix, &self.0[dot..]))
            }
            _ => RelPath(format!("{}{}", self.0, suffix)),
        }
    }
}

impl fmt::Display for RelPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for RelPath {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl std::str::FromStr for RelPath {
    type Err = PathError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::new(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_backslashes() {
        let p = RelPath::new("Assemblies\\Chassis/Upper.sldasm").unwrap();
        assert_eq!(p.as_str(), "Assemblies/Chassis/Upper.sldasm");
    }

    #[test]
    fn rejects_traversal_and_absolute() {
        assert!(RelPath::new("../etc/passwd").is_err());
        assert!(RelPath::new("a/../../b").is_err());
        assert!(RelPath::new("/abs/path").is_err());
        assert!(RelPath::new("C:\\win\\path").is_err());
    }

    #[test]
    fn fs_roundtrip() {
        let root = Path::new("/vault");
        let p = RelPath::new("Parts/a.sldprt").unwrap();
        let abs = p.to_fs_path(root);
        assert_eq!(abs, PathBuf::from("/vault/Parts/a.sldprt"));
        assert_eq!(RelPath::from_fs_path(root, &abs).unwrap(), p);
        assert!(RelPath::from_fs_path(root, Path::new("/other/x")).is_none());
    }

    #[test]
    fn suffix_insert() {
        let p = RelPath::new("a/b.sldprt").unwrap();
        assert_eq!(
            p.with_inserted_suffix(".conflict-u-1").as_str(),
            "a/b.conflict-u-1.sldprt"
        );
        let noext = RelPath::new("a/README").unwrap();
        assert_eq!(noext.with_inserted_suffix(".bak").as_str(), "a/README.bak");
    }
}
