use org_studio::{recent_documents, settings};
use std::{process::Command, time::Duration};

#[test]
fn diagnostic_workspaces_preserve_application_history() {
    const MODE: &str = "ORG_STUDIO_PROFILE_TEST_MODE";
    if let Ok(mode) = std::env::var(MODE) {
        let root = std::env::current_dir().unwrap();
        if mode != "diagnostic" {
            settings::initialize_application_profile();
        }
        let mut history = recent_documents::load();
        if mode == "reopen" {
            assert_eq!(history.len(), 1);
            assert_eq!(history[0].path, root.join("notes.org"));
            return;
        }
        assert!(history.is_empty());
        let name = if matches!(mode.as_str(), "diagnostic" | "visual") {
            "sample.org"
        } else {
            "notes.org"
        };
        recent_documents::record_success(&mut history, root.join(name));
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while recent_documents::load() != history {
            assert!(
                std::time::Instant::now() < deadline,
                "history writer did not finish"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        return;
    }

    let home = tempfile::tempdir().unwrap();
    let root = home.path().canonicalize().unwrap();
    for name in ["notes.org", "sample.org"] {
        std::fs::write(root.join(name), "* Example\n").unwrap();
    }
    for mode in ["application", "diagnostic", "visual", "reopen"] {
        if mode == "visual" && !cfg!(feature = "visual-check") {
            continue;
        }
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "diagnostic_workspaces_preserve_application_history",
            ])
            .current_dir(&root)
            .env(MODE, mode)
            .env("HOME", &root)
            .env("APPDATA", &root)
            .env("XDG_CONFIG_HOME", &root)
            .env("TMPDIR", &root)
            .env_remove("ORG_STUDIO_PROFILE_DIR");
        // Seed and inspect a simulated user's store even when the application
        // binary under test is itself built for visual diagnostics.
        if cfg!(feature = "visual-check") && matches!(mode, "application" | "reopen") {
            let directory = if cfg!(target_os = "macos") {
                "Library/Application Support/Org Studio"
            } else if cfg!(target_os = "windows") {
                "Org Studio"
            } else {
                "org-studio"
            };
            child.env("ORG_STUDIO_PROFILE_DIR", root.join(directory));
        }
        let output = child.output().unwrap();
        assert!(
            output.status.success(),
            "{mode}: {}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
}
