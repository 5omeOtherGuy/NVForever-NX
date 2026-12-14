//! The program icon in the Windows executable (Explorer, shortcuts, the taskbar before the
//! window opens). The running window sets the same picture itself (window_icon.rs).
//! Nothing here depends on the checkout's commit, so a commit does not rerun it
//! (frame telemetry reads the commit at run time: frame_telemetry/git_paths.rs, #1312).
const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <heapType xmlns="http://schemas.microsoft.com/SMI/2020/WindowsSettings">SegmentHeap</heapType>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2, PerMonitor</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>
"#;

fn main() {
    println!("cargo:rerun-if-changed=assets/nvforever.ico");
    // Official release builds may send player reports to the project's server (reports/mod.rs).
    println!("cargo:rerun-if-env-changed=NVF_OFFICIAL_BUILD");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("horizon") {
        // Wrap newlib's `_memalign_r` alongside the target JSON's `--wrap=_malloc_r`/`_free_r`
        // without editing `aarch64-nintendo-horizon.json` (which rebuilds all crates + build-std).
        println!("cargo:rustc-link-arg=--wrap=_memalign_r");
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/nvforever.ico");
        // Per-monitor DPI aware from the first instruction (`dpiAwareness` PerMonitorV2, the
        // awareness winit asks for once the event loop is made; `dpiAware` true/pm for Windows
        // before 10 1607) [documented: Microsoft Learn, "Application manifests", dpiAware and
        // dpiAwareness]: the handoff cover reads the old window's place and copies the screen
        // before winit runs, and a DPI-unaware process reads both scaled down (1707x960 for a
        // 2560x1440 window at 150 %), so the cover showed a shrunken picture (#6166).
        // Common Controls 6, so the system's dialogs before the window (rfd's Task Dialog: the
        // reports popup's own button words) are the current ones. `heapType` SegmentHeap: the
        // default heap gave memory back to the system in one go under its lock, a 17-21 ms
        // stall of every allocating thread at some cell crossings
        // (docs/design/streaming-hitches.md section 3.6). Nothing else changes.
        res.set_manifest(MANIFEST);
        res.compile().expect("embedding the program icon (needs the Windows SDK's rc.exe)");
    }
}
