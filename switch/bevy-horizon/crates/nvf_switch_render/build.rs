use std::{env, path::PathBuf, process::Command};

const SHADERS: &[(&str, &str)] = &[
    ("world.vert", "vert"),
    ("skinned.vert", "vert"),
    ("foliage.vert", "vert"),
    ("terrain.vert", "vert"),
    ("sky.vert", "vert"),
    ("water.vert", "vert"),
    ("shadow.vert", "vert"),
    ("shadow_skinned.vert", "vert"),
    ("post_grade.vert", "vert"),
    ("ui.vert", "vert"),
    ("world_opaque.frag", "frag"),
    ("world_cutout.frag", "frag"),
    ("world_blend.frag", "frag"),
    ("terrain.frag", "frag"),
    ("sky.frag", "frag"),
    ("water.frag", "frag"),
    ("shadow_cutout.frag", "frag"),
    ("post_grade.frag", "frag"),
    ("ui.frag", "frag"),
];

const C_SOURCES: &[&str] = &["native/dk_mem.c", "native/dk_core.c", "native/dk_draw.c"];

fn main() {
    println!("cargo:rerun-if-env-changed=BEVY_HORIZON_UAM_LIB");
    println!("cargo:rerun-if-env-changed=NVF_UAM_BIN");
    println!("cargo:rerun-if-changed=native/dk_render.h");
    for src in C_SOURCES {
        println!("cargo:rerun-if-changed={src}");
    }
    for (file, _) in SHADERS {
        println!("cargo:rerun-if-changed=shaders/{file}");
    }

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("horizon") {
        return;
    }

    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let uam = env::var("NVF_UAM_BIN").unwrap_or_else(|_| "uam".to_string());

    for (file, stage) in SHADERS {
        let src_path = format!("shaders/{file}");
        let dksh_path = out.join(format!("{file}.dksh"));
        let status = Command::new(&uam)
            .args(["-s", stage, &src_path, "-o"])
            .arg(&dksh_path)
            .status()
            .unwrap_or_else(|e| panic!("failed to run uam ({uam}) for {src_path}: {e}"));
        assert!(status.success(), "uam failed compiling {src_path}");
        // Verify no Maxwell PRET opcode (0xe270...) was emitted (early returns or non-inlined
        // helper functions generate PRET+RET, which is slower on GM20B and unsupported in Eden).
        let bytes = std::fs::read(&dksh_path).expect("read compiled dksh");
        let code_start = if bytes.len() >= 12 {
            u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize
        } else {
            0x100
        };
        let mut off = code_start;
        while off + 8 <= bytes.len() {
            if (off - code_start) % 32 != 0 {
                let q = u64::from_le_bytes(bytes[off..off + 8].try_into().unwrap());
                assert!(
                    (q >> 48) != 0xe270,
                    "shader {src_path} emitted Maxwell PRET opcode ({q:#x}) at {off:#x}; inline helpers and avoid early return in main()"
                );
            }
            off += 8;
        }
    }

    let mut objs = Vec::with_capacity(C_SOURCES.len());
    for src in C_SOURCES {
        let stem = PathBuf::from(src).file_stem().unwrap().to_string_lossy().into_owned();
        let obj = out.join(format!("nvs_{stem}.o"));
        let status = Command::new("aarch64-none-elf-gcc")
            .args([
                "-march=armv8-a+crc+crypto",
                "-mtune=cortex-a57",
                "-mtp=soft",
                "-fPIE",
                "-D__SWITCH__",
                "-O3",
                "-Wall",
                "-Wextra",
                "-Werror",
                "-I/opt/devkitpro/libnx/include",
                "-Inative",
                "-c",
                src,
                "-o",
            ])
            .arg(&obj)
            .status()
            .expect("run aarch64-none-elf-gcc (devkitA64)");
        assert!(status.success(), "compiling {src} failed");
        objs.push(obj);
    }

    let archive = out.join("libnvs_native.a");
    let _ = std::fs::remove_file(&archive);
    let mut ar = Command::new("aarch64-none-elf-ar");
    ar.arg("crs").arg(&archive);
    for obj in &objs {
        ar.arg(obj);
    }
    let status = ar.status().expect("run aarch64-none-elf-ar");
    assert!(status.success(), "archiving libnvs_native.a failed");

    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=nvs_native");

    let lib = match env::var_os("BEVY_HORIZON_UAM_LIB") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../deko3d/lib"),
    };
    assert!(
        lib.join("libdeko3d_bh.a").is_file(),
        "missing {}: run scripts/build_uam.sh",
        lib.join("libdeko3d_bh.a").display()
    );
    println!("cargo:rustc-link-search=native={}", lib.display());
    println!("cargo:rustc-link-lib=static=deko3d_bh");
    println!("cargo:rustc-link-lib=stdc++");
}
