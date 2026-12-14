pub mod commands;

#[cfg(test)]
mod version_pins {
    #[test]
    fn release_version_is_format_version() {
        assert_eq!(env!("CARGO_PKG_VERSION"), format!("0.{}", gazedeck_core::recording_format::FORMAT_VERSION));
    }

    /// The installer and `getVersion()` take the crate's Cargo version; a literal here would split them.
    #[test]
    fn tauri_config_takes_version_from_cargo() {
        let conf: serde_json::Value = serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
        assert!(conf.get("version").is_none(), "tauri.conf.json must not carry its own version");
    }
}
#[cfg(test)]
mod ts_export;
