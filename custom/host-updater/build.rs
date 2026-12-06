//! Embeds the Punktfunk icon and an `asInvoker` manifest on Windows builds so `--pack` and
//! `--version` run unprivileged while interactive install elevates on demand via UAC.

#[cfg(windows)]
const MANIFEST: &str = r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false" />
      </requestedPrivileges>
    </security>
  </trustInfo>
</assembly>"#;

fn main() {
    #[cfg(windows)]
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let icon = "../../packaging/windows/branding/punktfunk.ico";
        println!("cargo:rerun-if-changed={icon}");
        winresource::WindowsResource::new()
            .set_icon_with_id(icon, "1")
            .set("FileDescription", "PTFEnhanced Host Overlay Updater")
            .set("ProductName", "PTFEnhanced")
            .set("CompanyName", "PTFEnhanced")
            .set_manifest(MANIFEST)
            .compile()
            .expect("embed windows updater resources");
    }
}
