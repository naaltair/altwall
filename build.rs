fn main() {
    println!("cargo:rerun-if-changed=assets/icons/altwall.ico");
    println!("cargo:rerun-if-changed=assets/icons/tray_32.rgba");
    println!("cargo:rerun-if-changed=assets/ui/index.html");

    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icons/altwall.ico");
        res.set("ProductName", "ALTWALL");
        res.set("FileDescription", "ALTWALL — Native Windows Live Wallpaper Engine");
        res.set("LegalCopyright", "© ALTWALL v1.0 2026 naaltair");
        res.set("CompanyName", "naaltair");
        res.set_manifest(
            r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0" xmlns:asmv3="urn:schemas-microsoft-com:asm.v3">
  <assemblyIdentity version="1.0.0.0" processorArchitecture="*" name="naaltair.altwall" type="win32"/>
  <description>ALTWALL native Windows live wallpaper engine</description>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
  <asmv3:application>
    <asmv3:windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    </asmv3:windowsSettings>
  </asmv3:application>
</assembly>"#,
        );
        if let Err(e) = res.compile() {
            println!("cargo:warning=winresource compile failed: {e}");
        }
    }
}
