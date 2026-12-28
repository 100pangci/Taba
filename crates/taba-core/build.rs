use std::{env, path::PathBuf, process::Command};
fn main() {
    if env::var("CARGO_CFG_TARGET_OS").unwrap() != "windows" {
        return;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let src = "../../engine/7z2606-src.tar.xz";
    println!("cargo:rerun-if-changed={src}");
    println!("cargo:rerun-if-changed=src/seven.cpp");
    println!("cargo:rerun-if-changed=../../engine/7z.dll");
    assert!(
        Command::new("tar.exe")
            .args(["-xf", src, "-C"])
            .arg(&out)
            .args([
                "CPP/Common",
                "CPP/7zip/Archive/IArchive.h",
                "CPP/7zip/IDecl.h",
                "CPP/7zip/IProgress.h",
                "CPP/7zip/IPassword.h",
                "CPP/7zip/IStream.h",
                "CPP/7zip/PropID.h",
                "C"
            ])
            .status()
            .expect("Windows tar.exe")
            .success()
    );
    cc::Build::new()
        .cpp(true)
        .include(out.join("CPP"))
        .define("NOMINMAX", None)
        .define("UNICODE", None)
        .define("_UNICODE", None)
        .flag_if_supported("/std:c++17")
        .flag_if_supported("/EHsc")
        .flag_if_supported("/utf-8")
        .file("src/seven.cpp")
        .compile("taba_seven");
    for lib in ["ole32", "oleaut32", "uuid"] {
        println!("cargo:rustc-link-lib={lib}");
    }
    // Cargo run and integration tests use the same relative layout as the portable build.
    let bin = out
        .ancestors()
        .find(|p| p.file_name() == Some(std::ffi::OsStr::new("build")))
        .unwrap()
        .parent()
        .unwrap();
    for path in [bin.join("engine"), bin.join("deps/engine")] {
        std::fs::create_dir_all(&path).unwrap();
        let dll = path.join("7z.dll");
        let bytes = std::fs::read("../../engine/7z.dll").unwrap();
        if std::fs::read(&dll).ok().as_ref() != Some(&bytes) {
            std::fs::write(dll, &bytes).unwrap();
        }
    }
}
