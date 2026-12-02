use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=resona.rc");
    println!("cargo:rerun-if-changed=../../assets/icons/resona.ico");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let manifest_dir = PathBuf::from(
        env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR must be set"),
    );
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR must be set"));
    let rc_path = manifest_dir.join("resona.rc");
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();

    if target_env == "msvc" {
        compile_msvc(&manifest_dir, &rc_path, &out_dir);
    } else {
        compile_mingw(&manifest_dir, &rc_path, &out_dir, &target_arch);
    }
}

fn compile_msvc(manifest_dir: &Path, rc_path: &Path, out_dir: &Path) {
    let out_res = out_dir.join("resona_res.res");

    if let Some(rc_bin) = find_tool(&["rc.exe", "rc", "llvm-rc"]) {
        let status = Command::new(&rc_bin)
            .current_dir(manifest_dir)
            .arg("/nologo")
            .arg("/fo")
            .arg(&out_res)
            .arg(rc_path)
            .status();

        match status {
            Ok(s) if s.success() => {
                println!("cargo:rustc-link-arg-bin=resona={}", out_res.display());
            }
            Ok(s) => {
                println!(
                    "cargo:warning=Resource compiler ({}) exited with status {}; building without embedded Windows icon/version info",
                    rc_bin.display(),
                    s
                );
            }
            Err(err) => {
                println!(
                    "cargo:warning=Failed to execute resource compiler ({}): {}; building without embedded Windows icon/version info",
                    rc_bin.display(),
                    err
                );
            }
        }
    } else {
        println!(
            "cargo:warning=No Windows resource compiler (rc.exe / llvm-rc) found for MSVC target; building without embedded icon/version info"
        );
    }
}

fn compile_mingw(manifest_dir: &Path, rc_path: &Path, out_dir: &Path, target_arch: &str) {
    let out_obj = out_dir.join("resona_res.o");

    let mut windres_candidates: Vec<&str> = Vec::new();
    if target_arch == "aarch64" {
        windres_candidates.push("aarch64-w64-mingw32-windres");
    } else if target_arch == "x86" {
        windres_candidates.push("i686-w64-mingw32-windres");
    } else {
        windres_candidates.push("x86_64-w64-mingw32-windres");
    }
    windres_candidates.extend_from_slice(&["llvm-windres", "windres"]);

    if let Some(windres) = find_tool(&windres_candidates) {
        let mut cmd = Command::new(&windres);
        cmd.current_dir(manifest_dir)
            .arg("-i")
            .arg(rc_path)
            .arg("-o")
            .arg(&out_obj)
            .arg("-O")
            .arg("coff");

        // Ensure llvm-windres / windres targets the matching PE machine when invoked generically
        if target_arch == "x86_64" {
            cmd.arg("-F").arg("pe-x86-64");
        } else if target_arch == "x86" {
            cmd.arg("-F").arg("pe-i386");
        }

        let status = cmd.status().unwrap_or_else(|e| {
            panic!("Failed to spawn windres ({}): {e}", windres.display());
        });

        assert!(
            status.success(),
            "windres ({}) failed compiling {} with status {status}",
            windres.display(),
            rc_path.display()
        );

        println!("cargo:rustc-link-arg-bin=resona={}", out_obj.display());
        return;
    }

    // Fallback to llvm-rc producing a .res file (accepted by lld-link / mingw lld)
    if let Some(llvm_rc) = find_tool(&["llvm-rc"]) {
        let out_res = out_dir.join("resona_res.res");
        let status = Command::new(&llvm_rc)
            .current_dir(manifest_dir)
            .arg("/fo")
            .arg(&out_res)
            .arg(rc_path)
            .status()
            .unwrap_or_else(|e| {
                panic!("Failed to spawn llvm-rc ({}): {e}", llvm_rc.display());
            });

        assert!(
            status.success(),
            "llvm-rc ({}) failed compiling {} with status {status}",
            llvm_rc.display(),
            rc_path.display()
        );

        println!("cargo:rustc-link-arg-bin=resona={}", out_res.display());
        return;
    }

    println!(
        "cargo:warning=No Windows resource compiler (x86_64-w64-mingw32-windres / llvm-windres / windres / llvm-rc) found; building without embedded icon/version info"
    );
}

fn find_tool(names: &[&str]) -> Option<PathBuf> {
    let path_var = env::var_os("PATH");
    let home_llvm_mingw = env::var_os("HOME")
        .map(PathBuf::from)
        .map(|h| h.join(".local").join("llvm-mingw").join("bin"));

    for name in names {
        // 1. Check PATH
        if let Some(ref paths) = path_var {
            for dir in env::split_paths(paths) {
                let candidate = dir.join(name);
                if is_executable_file(&candidate) {
                    return Some(candidate);
                }
            }
        }
        // 2. Check $HOME/.local/llvm-mingw/bin
        if let Some(ref dir) = home_llvm_mingw {
            let candidate = dir.join(name);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}
