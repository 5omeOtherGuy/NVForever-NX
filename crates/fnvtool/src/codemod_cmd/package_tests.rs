use super::*;
use std::fs;
use std::io::Read;

fn fixture(folder: &Path) {
    fs::write(
        folder.join("codemod.toml"),
        include_str!("../../../../examples/codemods/hello/codemod.toml"),
    )
    .unwrap();
    fs::write(folder.join("mod.wasm"), b"component bytes").unwrap();
}

#[test]
fn zip_has_sorted_mod_manager_paths_and_reproducible_bytes() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("guest");
    fs::create_dir(&folder).unwrap();
    fixture(&folder);
    fs::create_dir_all(folder.join("ui/target")).unwrap();
    fs::create_dir_all(folder.join(".git")).unwrap();
    fs::write(folder.join("ui/menu.xml"), "<menu/>").unwrap();
    fs::write(folder.join("ui/target/file"), "build artifact").unwrap();
    fs::write(folder.join(".git/config"), "repository metadata").unwrap();
    fs::write(folder.join("config.toml"), "enabled = true").unwrap();
    package(&folder, None).unwrap();
    let first = fs::read(tmp.path().join("hello.zip")).unwrap();
    package(&folder, None).unwrap();
    assert_eq!(first, fs::read(tmp.path().join("hello.zip")).unwrap());
    let mut zip = zip::ZipArchive::new(io::Cursor::new(first)).unwrap();
    assert_eq!(
        zip.file_names()
            .map(|name| name.unwrap().into_owned())
            .collect::<Vec<_>>(),
        [
            "NVForever/CodeMods/hello/codemod.toml",
            "NVForever/CodeMods/hello/config.toml",
            "NVForever/CodeMods/hello/mod.wasm",
            "NVForever/CodeMods/hello/ui/menu.xml",
        ]
    );
    let mut wasm = Vec::new();
    zip.by_name("NVForever/CodeMods/hello/mod.wasm")
        .unwrap()
        .read_to_end(&mut wasm)
        .unwrap();
    assert_eq!(wasm, b"component bytes");
}

#[test]
fn package_refuses_traversal_and_ui_directory_links() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("guest");
    let outside = tmp.path().join("outside");
    fs::create_dir(&folder).unwrap();
    fs::create_dir(&outside).unwrap();
    fixture(&folder);
    let manifest = folder.join("codemod.toml");
    let original = fs::read_to_string(&manifest).unwrap();
    fs::write(&manifest, original.replace("mod.wasm", "../outside.wasm")).unwrap();
    assert!(package(&folder, None).is_err());
    assert!(!tmp.path().join("hello.zip").exists());
    fs::write(manifest, original).unwrap();
    fs::write(outside.join("secret.xml"), b"outside").unwrap();
    let link = folder.join("ui");
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside, &link).unwrap();
    #[cfg(windows)]
    assert!(std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(outside)
        .status()
        .unwrap()
        .success());
    assert!(package(&folder, None).is_err());
    assert!(!tmp.path().join("hello.zip").exists());
}

#[test]
fn cli_rejects_internal_outputs_and_can_repeat_external_packaging() {
    use clap::Parser;

    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("guest");
    let ui = folder.join("ui");
    fs::create_dir_all(&ui).unwrap();
    fixture(&folder);
    fs::write(ui.join("menu.xml"), "<menu/>").unwrap();
    let invoke = |out: &Path| {
        let cli = crate::Cli::try_parse_from([
            OsStr::new("fnvtool"),
            OsStr::new("codemod"),
            OsStr::new("package"),
            folder.as_os_str(),
            OsStr::new("--out"),
            out.as_os_str(),
        ])
        .unwrap();
        let crate::Cmd::Codemod(cmd) = cli.cmd else {
            panic!("expected codemod command")
        };
        crate::codemod_cmd::run(cmd)
    };

    for out in [
        folder.join("inside.zip"),
        ui.join("inside.zip"),
        ui.join("../inside.zip"),
    ] {
        let error = invoke(&out).unwrap_err();
        assert!(error.to_string().contains("outside the package input tree"));
        assert!(!out.exists());
    }
    let output = tmp.path().join("outside.zip");
    assert_eq!(invoke(&output).unwrap()["entries"], 3);
    let bytes = fs::read(&output).unwrap();
    assert_eq!(invoke(&output).unwrap()["entries"], 3);
    assert_eq!(fs::read(&output).unwrap(), bytes);
}
