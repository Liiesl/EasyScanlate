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
        // No set_manifest here (unlike the legacy root build.rs):
        // gpui-pre embeds its own Windows manifest resource, and a
        // second MANIFEST (ID 24)/ID 1 resource is a hard link error
        // (smoke run 48956899923, verbatim: 'rust-lld: error:
        // duplicate resource: type MANIFEST (ID 24)/name ID 1/
        // language 1033' between this package's resource.lib and
        // gpui-pre's gpui.lib). The framework manifest is the one
        // that ships; icon/version resources above are unaffected.
        // Note the comctl32-v6 dependency the legacy manifest carried
        // for rfd's TaskDialog custom-button dialogs now comes from
        // gpui-pre's embedded manifest, not from this build script.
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
