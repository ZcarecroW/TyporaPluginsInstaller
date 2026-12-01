//! Gives the executable its icon, its version information and its manifest.
//!
//! The manifest asks for the user's own rights (`asInvoker`): the app watches Typora and
//! downloads updates without administrator rights, and starts itself elevated only for the
//! few steps that change Typora's files (see `pluginkeeper_typora::elevated`). It also opts in to
//! per-monitor DPI awareness and long paths.

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="dev.zcarecrow.pluginkeeper" version="1.0.0.0"/>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
      <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
    </windowsSettings>
  </application>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
</assembly>
"#;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../assets/app-icon/pluginkeeper.ico");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource.set_icon("../../assets/app-icon/pluginkeeper.ico");
    resource.set_manifest(MANIFEST);
    resource.set("ProductName", "Plugin Keeper for Typora");
    resource.set("FileDescription", "Plugin Keeper for Typora");
    resource.set("LegalCopyright", "MIT licence. An independent tool, not affiliated with Typora or typora-community-plugin.");
    if let Err(error) = resource.compile() {
        panic!("could not compile the Windows resources: {error}");
    }
}
