use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

fn main() {
    assert!(
        Path::new("../../engine/7z2606-src.tar.xz").is_file(),
        "Run python3 scripts/backend.py (Windows: python scripts/backend.py)"
    );
    match env::var("CARGO_CFG_TARGET_OS").unwrap().as_str() {
        "windows" => build_windows(),
        "linux" => build_linux(),
        _ => {}
    }
}

fn target_bin_dir(out: &Path) -> PathBuf {
    out.ancestors()
        .find(|p| p.file_name() == Some(std::ffi::OsStr::new("build")))
        .unwrap()
        .parent()
        .unwrap()
        .to_owned()
}

fn build_windows() {
    assert!(
        Path::new("../../engine/7z.dll").is_file(),
        "Run python scripts/backend.py"
    );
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
    let bin = target_bin_dir(&out);
    for path in [bin.join("engine"), bin.join("deps/engine")] {
        fs::create_dir_all(&path).unwrap();
        let dll = path.join("7z.dll");
        let bytes = fs::read("../../engine/7z.dll").unwrap();
        if fs::read(&dll).ok().as_ref() != Some(&bytes) {
            fs::write(dll, &bytes).unwrap();
        }
    }
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn tail(text: &str, lines: usize) -> String {
    let all = text.lines().collect::<Vec<_>>();
    all[all.len().saturating_sub(lines)..].join("\n")
}

fn run_build(mut command: Command, log: &Path, what: &str) {
    let output = command.output().unwrap_or_else(|e| panic!("{what}: {e}"));
    if output.status.success() {
        return;
    }
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    let _ = fs::write(log, &text);
    panic!(
        "{what} 失败（{}），完整日志：{}\n{}",
        output.status,
        log.display(),
        tail(&text, 40)
    );
}

fn build_linux() {
    // glibc localtime and gmtime share a buffer. Concurrent ZIP readers can
    // otherwise disagree about the timestamp of a byte-identical member.
    const TIME_BIAS: &str = include_str!("../../engine/linux-time.inc");
    println!("cargo:rerun-if-changed=../../engine/linux-time.inc");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let src = Path::new("../../engine/7z2606-src.tar.xz");
    println!("cargo:rerun-if-changed={}", src.display());
    println!("cargo:rerun-if-changed=src/seven.cpp");

    let tree = out.join("seven-src");
    let build = out.join("seven-build");
    let so = build.join("7z.so");
    let stamp = out.join("seven-build.stamp");
    let archive = fs::read(src).expect("读取 7-Zip 源码包");
    let want = format!(
        "{:016x}-{:016x}\n",
        fnv1a(&archive),
        fnv1a(TIME_BIAS.as_bytes())
    );
    let makefile = tree.join("CPP/7zip/Bundles/Format7zF/makefile.gcc");
    let fresh = so.is_file()
        && makefile.is_file()
        && fs::read_to_string(&stamp).ok().as_deref() == Some(want.as_str());

    if !fresh {
        let _ = fs::remove_dir_all(&tree);
        let _ = fs::remove_dir_all(&build);
        fs::create_dir_all(&tree).unwrap();
        let mut tar = Command::new("tar");
        tar.args(["-xf"]).arg(src).arg("-C").arg(&tree);
        run_build(tar, &out.join("seven-tar.log"), "解压 7-Zip 源码包");

        let file = tree.join("CPP/Common/MyWindows.cpp");
        let source = fs::read_to_string(&file).unwrap();
        let (before, body) = source
            .split_once("static LONG TIME_GetBias()")
            .expect("expected the 7-Zip 26.06 POSIX time implementation");
        let (bias, rest) = body
            .split_once("#define TICKS_PER_SEC")
            .expect("missing end of the POSIX time function");
        assert!(bias.contains("localtime(&utc)") && bias.contains("gmtime(&utc)"));
        // The upstream tar stores the original file read-only.
        let modified = file.with_extension("cpp.new");
        fs::write(
            &modified,
            format!("{before}{TIME_BIAS}\n#define TICKS_PER_SEC{rest}"),
        )
        .unwrap();
        fs::rename(modified, file).unwrap();

        fs::create_dir_all(&build).unwrap();
        let jobs = env::var("NUM_JOBS").unwrap_or_else(|_| "2".into());
        let mut make = Command::new("make");
        make.current_dir(tree.join("CPP/7zip/Bundles/Format7zF"))
            .arg("-f")
            .arg("makefile.gcc")
            .arg(format!("-j{jobs}"))
            .arg(format!("O={}", build.display()))
            // Newer GCC can warn in upstream code; keep the full format set
            // (including RAR/RAR5 decoders) instead of dropping handlers.
            .arg("CXX_WARN_FLAGS=-Wno-error");
        run_build(make, &out.join("seven-make.log"), "编译 7z.so");
        if !so.is_file() {
            panic!("7-Zip 构建未生成 {}", so.display());
        }
        fs::write(&stamp, want).unwrap();
    }

    cc::Build::new()
        .cpp(true)
        .include(tree.join("CPP"))
        .define("NOMINMAX", None)
        .define("UNICODE", None)
        .define("_UNICODE", None)
        .define("_GNU_SOURCE", None)
        .define("_FILE_OFFSET_BITS", Some("64"))
        .flag_if_supported("-std=c++17")
        .flag_if_supported("-fPIC")
        .file("src/seven.cpp")
        .file(tree.join("CPP/Common/MyWindows.cpp"))
        .compile("taba_seven");
    println!("cargo:rustc-link-lib=dl");

    // Cargo run and integration tests use the same relative layout as the portable build.
    let bin = target_bin_dir(&out);
    let bytes = fs::read(&so).unwrap();
    for path in [bin.join("engine"), bin.join("deps/engine")] {
        fs::create_dir_all(&path).unwrap();
        let lib = path.join("7z.so");
        if fs::read(&lib).ok().as_ref() != Some(&bytes) {
            fs::write(lib, &bytes).unwrap();
        }
    }
}
