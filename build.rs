use std::{env, fs, path::PathBuf};
fn main() {
    println!("cargo:rerun-if-env-changed=RBOOT_CONFIG");
    if let Ok(path) = std::env::var("RBOOT_CONFIG") {
        println!("cargo:rerun-if-changed={path}")
    }
    for path in [
        ".config",
        "Kconfig",
        "configs/qemu_virt_defconfig",
        "tools/configure.py",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    println!("cargo:rerun-if-env-changed=PYTHON");
    let python = env::var_os("PYTHON")
        .unwrap_or_else(|| if cfg!(windows) { "python" } else { "python3" }.into());
    let cfg = std::process::Command::new(python)
        .args(["tools/configure.py", "emit"])
        .output()
        .expect("python and kconfiglib");
    assert!(
        cfg.status.success(),
        "{}",
        String::from_utf8_lossy(&cfg.stderr)
    );
    for line in String::from_utf8(cfg.stdout).unwrap().lines() {
        let (key, val) = line.split_once('=').unwrap();
        if key == "HISTORY_SIZE" {
            println!("cargo:rustc-env=HISTORY_SIZE={val}");
            continue;
        }
        println!("cargo:rustc-check-cfg=cfg(CONFIG_{key})");
        if val == "y" {
            println!("cargo:rustc-cfg=CONFIG_{key}")
        }
    }
    println!("cargo:rerun-if-changed=vendor/libfdt");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut ar = std::process::Command::new("llvm-ar");
    ar.arg("rcs").arg(out.join("libfdt.a"));
    for source in [
        "fdt",
        "fdt_check",
        "fdt_ro",
        "fdt_rw",
        "fdt_wip",
        "fdt_overlay",
        "fdt_strerror",
        "runtime",
    ] {
        let obj = out.join(format!("{source}.o"));
        assert!(std::process::Command::new("clang")
            .args([
                "--target=aarch64-none-elf",
                "-mgeneral-regs-only",
                "-ffreestanding",
                "-Os",
                "-fno-stack-protector",
                "-ffunction-sections",
                "-Ivendor/libfdt",
                "-c"
            ])
            .arg(format!("vendor/libfdt/{source}.c"))
            .arg("-o")
            .arg(&obj)
            .status()
            .unwrap()
            .success());
        ar.arg(obj);
    }
    assert!(ar.status().unwrap().success());
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=fdt");
    println!("cargo:rerun-if-env-changed=RBOOT_BSP");
    let board = env::var("RBOOT_BSP").unwrap_or_else(|_| "qemu_virt".to_owned());
    assert!(
        board
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_'),
        "invalid BSP name"
    );
    let dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .join("bsp")
        .join(&board);
    let module = dir.join("mod.rs");
    println!("cargo:rustc-check-cfg=cfg(imx8mp)");
    if board == "imx8mp_evk" {
        println!("cargo:rustc-cfg=imx8mp");
    }
    let script = if board == "qemu_virt_el2" || board == "imx8mp_evk" {
        dir.join("../qemu_virt/link.ld")
    } else {
        dir.join("link.ld")
    };
    assert!(
        module.is_file() && script.is_file(),
        "missing BSP files in {}",
        dir.display()
    );
    println!("cargo:rerun-if-changed={}", script.display());
    println!("cargo:rustc-link-arg-bin=rboot=-T{}", script.display());
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("board.rs");
    fs::write(output, format!("#[path={module:?}] mod bsp;")).unwrap();
}
