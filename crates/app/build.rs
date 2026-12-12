fn main() {
    // Re-run when the release version env changes, so repacking a new
    // version in one job does not reuse the previous resource block.
    println!("cargo:rerun-if-env-changed=VELPK_VERSION");
    println!("cargo:rerun-if-env-changed=VPK_PACK_VERSION");
    println!("cargo:rerun-if-env-changed=VERSION");
    #[cfg(windows)]
    {
        let mut res = winres::WindowsResource::new();
        // Asset paths are relative to this package root (crates/app):
        // resolve against CARGO_MANIFEST_DIR so the icon is found
        // regardless of the build script's working directory.
        let manifest_dir = env!("CARGO_MANIFEST_DIR");
        let icon_path = format!("{manifest_dir}/../../assets/app_icon.ico");
        res.set_icon(&icon_path);
        // Version: CI injects VELPK_VERSION / VPK_PACK_VERSION / VERSION (stripped tag, e.g. 0.1.0).
        // Fallback is Cargo package version so local cargo build still shows 0.1.0.
        let version = std::env::var("VELPK_VERSION")
            .or_else(|_| std::env::var("VPK_PACK_VERSION"))
            .or_else(|_| std::env::var("VERSION"))
            .unwrap_or_else(|_| env!("CARGO_PKG_VERSION").to_string());
        // winres expects numeric "x,y,z,w": drop any prerelease/build
        // suffix (a "-smoke.1" pack version must not leak letters into
        // the PE version resource), keep leading digits per component,
        // and pad/truncate to 4 parts.
        let numeric = version
            .split(['-', '+'])
            .next()
            .unwrap_or("0")
            .to_string();
        let mut parts: Vec<String> = numeric
            .split('.')
            .map(|part| {
                let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
                if digits.is_empty() {
                    "0".to_string()
                } else {
                    digits
                }
            })
            .collect();
        while parts.len() < 4 {
            parts.push("0".to_string());
        }
        let ver = parts[..4].join(",");
        res.set("FileVersion", &ver);
        res.set("ProductVersion", &ver);
        res.set("ProductName", "EasyScanlate");
        res.set("FileDescription", "EasyScanlate — Manga Translation Tool");
        res.set("CompanyName", "Liie");
        res.set("LegalCopyright", "© Liie");
        res.set_language(0x0409); // en-US
        // App manifest: required for comctl32 v6 (TaskDialog used by rfd's
        // `common-controls-v6` message dialogs, e.g. the crash reporter with
        // its custom "Report issue" button). Without this dependency the
        // loader resolves comctl32 v5, which has no TaskDialogIndirect.
        // Side effect: v6 visual styles for native dialogs app-wide.
        res.set_manifest(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity version="1.0.0.0" processorArchitecture="*" name="Liie.EasyScanlate" type="win32"/>
  <description>EasyScanlate — Manga Translation Tool</description>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
</assembly>"#,
        );
        // Fail the build if the icon/manifest resource cannot be
        // compiled: a release exe without its icon or comctl32-v6
        // manifest is a broken package, and silently shipping it
        // (the legacy root build.rs only logged this) hides exactly
        // the packaging defects the release smoke job checks for.
        if let Err(e) = res.compile() {
            panic!("winres compile failed for icon {icon_path}: {e}");
        }
    }
}
