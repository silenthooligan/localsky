//! What this installation is, known to a page before it is drawn.
//!
//! The server reads it once per page and writes it on `<html>`; the app in the
//! browser reads it back from there. The menu, the demo and dry-run bars and
//! every page about zones are then right in the first frame, and the server's
//! frame and the browser's agree. Once it runs, the page still asks
//! `/api/v1/info`, which corrects a page the service worker had kept.

/// Installation facts a page needs in its first frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstallFacts {
    /// Somebody finished the setup here.
    pub configured: bool,
    /// At least one controller or zone is configured.
    pub has_irrigation: bool,
    /// The morning run is logged and never sent to a valve.
    pub dry_run: bool,
    /// Synthetic data, nothing connected.
    pub demo: bool,
}

/// What a page assumes when nobody told it: a full installation with nothing
/// to warn about.
impl Default for InstallFacts {
    fn default() -> Self {
        Self {
            configured: true,
            has_irrigation: true,
            dry_run: false,
            demo: false,
        }
    }
}

#[cfg(feature = "ssr")]
impl InstallFacts {
    /// From the configuration file and the environment. Without a
    /// configuration there is no irrigation.
    pub fn read(cfg: Option<&crate::config::Config>) -> Self {
        let on = |name: &str| std::env::var(name).is_ok_and(|v| v == "1");
        Self {
            configured: cfg.is_some(),
            has_irrigation: cfg.is_some_and(crate::config::Config::has_irrigation),
            dry_run: on("LOCALSKY_SMART_DRY_RUN"),
            demo: on("LOCALSKY_DEMO"),
        }
    }

    /// The facts provided for the page being rendered.
    pub fn current() -> Self {
        leptos::prelude::use_context().unwrap_or_default()
    }
}

#[cfg(all(feature = "hydrate", not(feature = "ssr")))]
impl InstallFacts {
    /// The facts the server wrote on `<html>` (`app::shell`).
    pub fn current() -> Self {
        let html = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.document_element());
        let on = |name: &str| {
            html.as_ref()
                .is_some_and(|h| h.get_attribute(name).as_deref() == Some("true"))
        };
        Self {
            configured: !on("data-not-set-up"),
            has_irrigation: !on("data-no-irrigation"),
            dry_run: on("data-dry-run"),
            demo: on("data-demo"),
        }
    }

    /// Write newer facts over the ones the page came with.
    pub fn write_to(self, html: &web_sys::Element) {
        for (name, on) in [
            ("data-not-set-up", !self.configured),
            ("data-no-irrigation", !self.has_irrigation),
            ("data-dry-run", self.dry_run),
            ("data-demo", self.demo),
        ] {
            let _ = if on {
                html.set_attribute(name, "true")
            } else {
                html.remove_attribute(name)
            };
        }
    }
}

#[cfg(not(any(feature = "ssr", feature = "hydrate")))]
impl InstallFacts {
    /// A build with neither a request nor a document knows nothing.
    pub fn current() -> Self {
        Self::default()
    }
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::*;

    #[test]
    fn irrigation_is_a_controller_or_a_zone() {
        assert!(!InstallFacts::read(None).has_irrigation);
        assert!(!InstallFacts::read(None).configured);
        let mut cfg: crate::config::Config = toml::from_str("").unwrap();
        assert!(!InstallFacts::read(Some(&cfg)).has_irrigation);
        cfg = toml::from_str(
            r#"
            [[controllers]]
            id = "dry"
            kind = "dry_run"
            [controllers.config]
            "#,
        )
        .unwrap();
        assert!(InstallFacts::read(Some(&cfg)).has_irrigation);
    }

    #[test]
    fn a_page_nobody_told_hides_nothing_and_warns_of_nothing() {
        let owner = leptos::prelude::Owner::new();
        owner.with(|| {
            assert_eq!(InstallFacts::current(), InstallFacts::default());
            let told = InstallFacts {
                configured: false,
                has_irrigation: false,
                dry_run: true,
                demo: true,
            };
            leptos::prelude::provide_context(told);
            assert_eq!(InstallFacts::current(), told);
        });
    }
}
