//! Optional native icon and version metadata. No extra build dependencies.
//! A machine without the Windows SDK/resource tools can still compile the app.
use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=assets/orbit.rc");
    println!("cargo:rerun-if-changed=assets/orbit.ico");
    println!("cargo:rerun-if-env-changed=WINDRES");
    println!("cargo:rerun-if-env-changed=RC");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let resource = "assets/orbit.rc";
    let msvc = env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    let (path, status) = if msvc {
        let path = out.join("orbit.res");
        let status = Command::new(env::var_os("RC").unwrap_or_else(|| "rc.exe".into()))
            .args(["/nologo", "/fo"])
            .arg(&path)
            .arg(resource)
            .status();
        (path, status)
    } else {
        let path = out.join("orbit-res.o");
        let native = env::var("HOST").ok() == env::var("TARGET").ok();
        let fallback = if native {
            "windres"
        } else {
            "x86_64-w64-mingw32-windres"
        };
        let tool = env::var_os("WINDRES").unwrap_or_else(|| fallback.into());
        let mut cmd = Command::new(tool);
        if !native
            && env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86_64")
            && Command::new("x86_64-w64-mingw32-gcc-posix")
                .arg("--version")
                .output()
                .is_ok()
        {
            cmd.args([
                "--preprocessor=x86_64-w64-mingw32-gcc-posix",
                "--preprocessor-arg=-E",
                "--preprocessor-arg=-xc",
            ]);
        }
        let status = cmd
            .args(["-i", resource, "-O", "coff", "-o"])
            .arg(&path)
            .status();
        (path, status)
    };
    if matches!(status,Ok(s) if s.success()) {
        println!("cargo:rustc-link-arg-bins={}", path.display());
    } else {
        println!("cargo:warning=Windows resource compiler unavailable. Building without the optional icon and version metadata.");
    }
}
