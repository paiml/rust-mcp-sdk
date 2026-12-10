//! Finding and launching Chrome for the visual driver (D-01, D-09).
//!
//! Chrome is found through chromiumoxide's detection (the `CHROME`
//! environment variable, `PATH`, the usual install locations). When that
//! fails and downloading is allowed, a pinned Chromium is fetched into the
//! user cache directory under `pmcp/chromium`. When both fail, the error names
//! every way out.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, Context};
use chromiumoxide::detection::{default_executable, DetectionOptions};
use chromiumoxide::fetcher::{BrowserFetcher, BrowserFetcherOptions, BrowserVersion, Revision};
use chromiumoxide::{Browser, BrowserConfig};
use futures::StreamExt;
use tokio::task::JoinHandle;

use super::ChromeOptions;

/// Chrome command-line arguments, as `(key, value)` tuples.
///
/// chromiumoxide 0.9 prefixes every key with `--`, so a key must never start
/// with `-`: the string form `"--disable-features=X"` is emitted as
/// `----disable-features=X`, which Chrome ignores without a word.
///
/// `IsolateSandboxedIframes` is disabled so that a `sandbox="allow-scripts"`
/// widget frame stays in the page's own process, where `page.frames()` and
/// `evaluate_on_new_document` reach it (spike 019).
pub const CHROME_ARGS: &[(&str, &str)] = &[("disable-features", "IsolateSandboxedIframes")];

/// The Chromium revision the fallback download fetches.
///
/// Copied from `BrowserVersion::current(BrowserKind::Chromium)` in
/// chromiumoxide_fetcher 0.9.1 (`src/version/mod.rs:52`,
/// `Self::Revision(Revision::new(1585606))`, inside `current` at `:33`).
/// It is passed explicitly through [`fetch_options`], so upgrading the fetcher
/// can never move the downloaded browser silently.
pub const PINNED_CHROMIUM: u32 = 1_585_606;

/// The window size every launch uses, in CSS pixels.
const WINDOW: (u32, u32) = (1280, 900);

/// A Chrome profile directory that is removed when dropped.
#[derive(Debug)]
pub struct ProfileDir(PathBuf);

impl ProfileDir {
    /// The directory path.
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ProfileDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A fresh profile directory path under `base`, unique per call.
///
/// The name carries the process id, a nanosecond timestamp and a
/// process-wide counter, so two launches never share a `SingletonLock`.
pub fn unique_profile_dir(base: &Path) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let n = NEXT.fetch_add(1, Ordering::SeqCst);
    base.join(format!("pmcp-visual-{}-{nanos}-{n}", std::process::id()))
}

/// The cache directory the fallback Chromium is downloaded into.
pub fn chromium_cache_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("pmcp")
        .join("chromium")
}

/// The error shown when no Chrome can be found or fetched (D-09).
pub fn chrome_unavailable_message(
    detect_error: &str,
    cache_dir: &Path,
    fetch_error: &str,
) -> String {
    format!(
        "no Chrome available for visual scenarios.\n  \
         detection: {detect_error}\n  \
         download into {}: {fetch_error}\n\
         Fix: set CHROME=/path/to/chrome, or install Google Chrome or Chromium; \
         the pinned Chromium {PINNED_CHROMIUM} is cached in {}",
        cache_dir.display(),
        cache_dir.display()
    )
}

/// The pinned fallback version.
pub fn pinned_version() -> BrowserVersion {
    BrowserVersion::Revision(Revision::from(PINNED_CHROMIUM))
}

/// Fetcher options for the pinned Chromium in `cache`.
pub fn fetch_options(cache: &Path) -> anyhow::Result<BrowserFetcherOptions> {
    BrowserFetcherOptions::builder()
        .with_path(cache)
        .with_version(pinned_version())
        .build()
        .map_err(|e| anyhow!("Chromium fetcher options: {e}"))
}

/// Find a Chrome executable: detection first, then the pinned download when
/// `allow_download` is set.
pub async fn find_chrome(allow_download: bool) -> anyhow::Result<PathBuf> {
    let detect_error = match default_executable(DetectionOptions::default()) {
        Ok(path) => return Ok(path),
        Err(e) => e,
    };
    let cache = chromium_cache_dir();
    if !allow_download {
        let why = "download disabled (CI is set; PMCP_VISUAL_ALLOW_DOWNLOAD=1 enables it)";
        return Err(anyhow!(chrome_unavailable_message(
            &detect_error,
            &cache,
            why
        )));
    }
    let fetched = async {
        tokio::fs::create_dir_all(&cache).await?;
        let fetcher = BrowserFetcher::new(fetch_options(&cache)?);
        let installed = fetcher.fetch().await?;
        anyhow::Ok(installed.executable_path)
    }
    .await;
    fetched.map_err(|e| {
        anyhow!(chrome_unavailable_message(
            &detect_error,
            &cache,
            &e.to_string()
        ))
    })
}

/// A launched Chrome: the browser, its profile directory and the CDP handler
/// task.
pub struct Launched {
    /// The browser
    pub browser: Browser,
    /// Removed on drop
    pub profile: ProfileDir,
    /// Drives the CDP connection until the browser closes
    pub handler: JoinHandle<()>,
}

/// Build the browser configuration for `opts` with `executable` and `profile`.
fn browser_config(
    opts: &ChromeOptions,
    executable: &Path,
    profile: &Path,
) -> anyhow::Result<BrowserConfig> {
    let mut b = BrowserConfig::builder()
        .chrome_executable(executable)
        .user_data_dir(profile)
        .window_size(WINDOW.0, WINDOW.1)
        .viewport(None);
    for arg in CHROME_ARGS {
        b = b.arg(*arg);
    }
    b = if opts.headed {
        b.with_head()
    } else {
        b.new_headless_mode()
    };
    if opts.chrome_no_sandbox {
        b = b.no_sandbox();
    }
    b.build().map_err(|e| anyhow!("Chrome configuration: {e}"))
}

/// Launch Chrome for `opts` with a unique profile directory.
pub async fn launch(opts: &ChromeOptions) -> anyhow::Result<Launched> {
    let executable = match &opts.chrome_executable {
        Some(path) => path.clone(),
        None => find_chrome(opts.allow_download).await?,
    };
    let profile = ProfileDir(unique_profile_dir(&std::env::temp_dir()));
    let config = browser_config(opts, &executable, profile.path())?;
    let (browser, mut handler) = Browser::launch(config)
        .await
        .with_context(|| format!("launch Chrome at {}", executable.display()))?;
    let handler = tokio::spawn(async move { while handler.next().await.is_some() {} });
    Ok(Launched {
        browser,
        profile,
        handler,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Serializes the tests that mutate the process environment.
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    /// Sets or removes variables and restores their old values on drop.
    struct EnvGuard {
        saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
        _lock: std::sync::MutexGuard<'static, ()>,
    }

    impl EnvGuard {
        fn new(changes: &[(&'static str, Option<&str>)]) -> Self {
            let lock = ENV_LOCK
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut saved = Vec::new();
            for (key, value) in changes {
                saved.push((*key, std::env::var_os(key)));
                match value {
                    Some(v) => std::env::set_var(key, v),
                    None => std::env::remove_var(key),
                }
            }
            Self { saved, _lock: lock }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            for (key, value) in self.saved.drain(..) {
                match value {
                    Some(v) => std::env::set_var(key, v),
                    None => std::env::remove_var(key),
                }
            }
        }
    }

    #[test]
    fn visual_browser_args_are_tuples() {
        assert!(CHROME_ARGS.contains(&("disable-features", "IsolateSandboxedIframes")));
        for (key, _) in CHROME_ARGS {
            assert!(!key.is_empty(), "empty Chrome argument key");
            assert!(
                !key.starts_with('-'),
                "{key}: chromiumoxide adds the leading --, so a key starting with - is emitted as ----"
            );
        }
    }

    #[test]
    fn visual_browser_profile_dirs_unique() {
        let base = std::env::temp_dir();
        let a = unique_profile_dir(&base);
        let b = unique_profile_dir(&base);
        assert_ne!(a, b);
        assert!(a.starts_with(&base) && b.starts_with(&base));
        let dir = ProfileDir(unique_profile_dir(&base));
        std::fs::create_dir_all(dir.path()).unwrap();
        let path = dir.path().to_path_buf();
        drop(dir);
        assert!(
            !path.exists(),
            "ProfileDir must remove its directory on drop"
        );
    }

    #[test]
    fn visual_browser_unavailable_message_names_both() {
        let cache = Path::new("/tmp/cache-dir-x/pmcp/chromium");
        let msg = chrome_unavailable_message("detect failed: E1", cache, "fetch failed: E2");
        assert!(msg.contains("CHROME="), "{msg}");
        assert!(msg.contains("install Google Chrome or Chromium"), "{msg}");
        assert!(msg.contains("/tmp/cache-dir-x/pmcp/chromium"), "{msg}");
        assert!(msg.contains("detect failed: E1"), "{msg}");
        assert!(msg.contains("fetch failed: E2"), "{msg}");
    }

    #[test]
    fn visual_browser_fetch_version_pinned() {
        assert_ne!(PINNED_CHROMIUM, 0);
        let version = format!("{:?}", pinned_version());
        assert!(version.contains("Revision"), "{version}");
        assert!(version.contains(&PINNED_CHROMIUM.to_string()), "{version}");
        let dir = std::env::temp_dir().join("pmcp-visual-fetch-options-test");
        assert!(fetch_options(&dir).is_ok());
        assert!(chromium_cache_dir().ends_with(Path::new("pmcp").join("chromium")));
    }

    #[test]
    fn visual_browser_ci_disables_download() {
        {
            let _env = EnvGuard::new(&[("CI", Some("1")), ("PMCP_VISUAL_ALLOW_DOWNLOAD", None)]);
            assert!(!ChromeOptions::from_env().allow_download);
        }
        {
            let _env =
                EnvGuard::new(&[("CI", Some("1")), ("PMCP_VISUAL_ALLOW_DOWNLOAD", Some("1"))]);
            assert!(ChromeOptions::from_env().allow_download);
        }
        {
            let _env = EnvGuard::new(&[("CI", None), ("PMCP_VISUAL_ALLOW_DOWNLOAD", None)]);
            assert!(ChromeOptions::from_env().allow_download);
        }
        let sandbox_off =
            ChromeOptions::from_lookup(|k| (k == "PMCP_CHROME_NO_SANDBOX").then(|| "1".into()));
        assert!(sandbox_off.chrome_no_sandbox);
        let not_one =
            ChromeOptions::from_lookup(|k| (k == "PMCP_CHROME_NO_SANDBOX").then(|| "true".into()));
        assert!(!not_one.chrome_no_sandbox);
        assert!(!ChromeOptions::from_lookup(|_| None).headed);
    }
}
