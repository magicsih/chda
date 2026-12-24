//! Launch the HTTPS handler on macOS, independent of the configured source editor.
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HtmlFile {
    pub path: PathBuf,
    modified: std::time::SystemTime,
    size: u64,
    #[cfg(unix)]
    identity: (u64, u64),
}

impl HtmlFile {
    pub fn inspect(path: &Path) -> Option<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        let meta = path.symlink_metadata().ok()?;
        if !meta.is_file() {
            return None;
        }
        #[cfg(unix)]
        if meta.mode() & 0o111 != 0 {
            return None;
        }
        Some(Self {
            path: path.canonicalize().ok()?,
            modified: meta.modified().ok()?,
            size: meta.len(),
            #[cfg(unix)]
            identity: (meta.dev(), meta.ino()),
        })
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn open_html(file: &HtmlFile) -> io::Result<()> {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSArray, NSNumber, NSString, NSURL, NSURLIsAliasFileKey};
    let unavailable = || io::Error::other("No browser or file available");
    let https = NSURL::URLWithString(&NSString::from_str("https://example.com/"))
        .ok_or_else(unavailable)?;
    let browser = NSWorkspace::sharedWorkspace()
        .URLForApplicationToOpenURL(&https)
        .and_then(|url| url.path())
        .ok_or_else(unavailable)?;
    let url = NSURL::fileURLWithPath_isDirectory(
        &NSString::from_str(file.path.to_str().ok_or_else(unavailable)?),
        false,
    );
    // SAFETY: Foundation owns this immutable framework key for the lifetime of the process.
    let key = unsafe { NSURLIsAliasFileKey };
    let alias = url
        .resourceValuesForKeys_error(&NSArray::from_slice(&[key]))
        .ok()
        .and_then(|d| d.objectForKey(key))
        .and_then(|n| n.downcast::<NSNumber>().ok())
        .is_none_or(|n| n.boolValue());
    if alias || HtmlFile::inspect(&file.path).as_ref() != Some(file) {
        return Err(unavailable());
    }
    let address = url.absoluteString().ok_or_else(unavailable)?;
    let status = std::process::Command::new("/usr/bin/open")
        .args(["-a", &browser.to_string(), "--", &address.to_string()])
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(unavailable())
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn open_html(file: &HtmlFile) -> io::Result<()> {
    let mut child = std::process::Command::new("xdg-open")
        .arg(&file.path)
        .spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn open_html(_file: &HtmlFile) -> io::Result<()> {
    Err(io::Error::other("Unsupported desktop"))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };
    #[test]
    fn refuses_executable_symlink_and_replaced_files() {
        let dir = std::env::temp_dir().join(format!("chda-html-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("safe.html");
        let link = dir.join("alias.html");
        fs::write(&path, "test").unwrap();
        let original = HtmlFile::inspect(&path).unwrap();
        symlink(&path, &link).unwrap();
        assert!(HtmlFile::inspect(&link).is_none());
        fs::rename(&path, dir.join("old")).unwrap();
        fs::write(&path, "test").unwrap();
        assert_ne!(HtmlFile::inspect(&path), Some(original));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(HtmlFile::inspect(&path).is_none());
        fs::remove_dir_all(dir).unwrap();
    }
}
