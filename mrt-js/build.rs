// Compiles glue/mrt_js.cpp against the pinned SDK (or explicit maintainer source build), and Gecko's
// XPath engine, with glue/Makefile, and links the matching shared libmozjs. The shared library, not libjs_static.a: the static archive
// carries SpiderMonkey's own Rust code with its own copy of the Rust standard library, which clashes
// with ours in one binary. See docs/build.md for SDK selection.
use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "../tools/sdk/build.rs"]
mod sdk;

/// Variables that change what the compiler makes of the same options.
const COMPILER_ENV: [&str; 5] =
    ["CPATH", "CPLUS_INCLUDE_PATH", "MACOSX_DEPLOYMENT_TARGET", "SDKROOT", "DEVELOPER_DIR"];

const OPTIONS: [&str; 7] =
    ["-std=gnu++20", "-O2", "-fPIC", "-fno-exceptions", "-fno-rtti", "-Wall", "-Wno-unused-parameter"];

/// The C++ compiler: a name to find on PATH, or an absolute path, because make runs in another folder.
fn compiler() -> PathBuf {
    let cxx = PathBuf::from(std::env::var_os("CXX").unwrap_or_else(|| "c++".into()));
    if cxx.components().count() > 1 { absolute(&cxx) } else { cxx }
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Writes `text` to `path` unless the file has it already: make compiles again what is older than it.
fn write_if_changed(path: &Path, text: &str) {
    if std::fs::read_to_string(path).is_ok_and(|old| old == text) {
        return;
    }
    let new = path.with_extension("new");
    std::fs::write(&new, text).and_then(|()| std::fs::rename(&new, path))
        .unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
}

/// `args` as a response file, which GCC and Clang read for `@file`: one argument per line, with a
/// backslash before each character that would end or quote it.
fn response_file(args: &[String]) -> String {
    let mut text = String::new();
    for arg in args {
        for c in arg.chars() {
            if c.is_whitespace() || matches!(c, '\\' | '"' | '\'') {
                text.push('\\');
            }
            text.push(c);
        }
        text.push('\n');
    }
    text
}

/// What the compiler's path does not say: its version, and the variables it reads.
fn compiler_identity(cxx: &Path) -> String {
    let version = Command::new(cxx).arg("--version").output()
        .unwrap_or_else(|e| panic!("run the C++ compiler {}: {e}", cxx.display()));
    let mut text = format!("{}\n{}", cxx.display(), String::from_utf8_lossy(&version.stdout));
    for key in COMPILER_ENV {
        println!("cargo:rerun-if-env-changed={key}");
        text += &format!("{key}={:?}\n", std::env::var_os(key));
    }
    text
}

/// Runs glue/Makefile in `out`, within Cargo's limit on parallel jobs.
fn make(glue: &Path, out: &Path, cxx: &Path) {
    let mut make = Command::new("make");
    make.arg("-f").arg(glue.join("Makefile")).current_dir(out).env("GLUE", glue).env("CXX", cxx);
    // A make that runs Cargo must not pass its own options on to this one.
    for key in ["MAKEFLAGS", "MFLAGS", "MAKELEVEL", "MAKEFILES"] {
        make.env_remove(key);
    }
    // Cargo's jobserver: make takes a token from it for each compile beyond the first.
    match std::env::var_os("CARGO_MAKEFLAGS") {
        Some(flags) => { make.env("MAKEFLAGS", flags); }
        None => { make.arg(format!("-j{}", std::env::var("NUM_JOBS").unwrap_or_else(|_| "1".into()))); }
    }
    let status = make.status().expect("run make, which compiles mrt-js/glue");
    assert!(status.success(), "compiling mrt-js/glue failed");
}

/// Tells Cargo to run this script again when a header changes that the objects in `out` were compiled
/// with, the engine's and the system's too. `-MP` gives each header a line of its own, `path:`.
fn watch_headers(out: &Path) {
    let mut headers = std::collections::BTreeSet::new();
    for entry in std::fs::read_dir(out).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|x| x == "d") {
            let rules = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            headers.extend(rules.lines().filter_map(|line| line.strip_suffix(':'))
                .map(|name| name.replace("\\ ", " ").replace("\\#", "#").replace("$$", "$")));
        }
    }
    for header in headers {
        println!("cargo:rerun-if-changed={header}");
    }
}

fn main() {
    let macos = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos");
    let cxx_runtime = if macos { "c++" } else { "stdc++" };
    let dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let engine = sdk::engine(&dir.join(".."));
    let include = &engine.include;
    let bin = &engine.lib;
    let libname = &engine.name;
    let objdir = std::env::var("MRT_JS_OBJDIR").unwrap_or_default();
    // (task ecc1f) the heap image experiment: only an engine built from its patch has this header
    // (tools/heap-image); the glue then defines checkpointHeapImage and the loader's entry point
    let heap_image = Path::new(include).join("js/experimental/HeapImage.h").exists();

    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=glue/mrt_js.cpp");
    println!("cargo:rerun-if-changed=glue/Makefile");
    println!("cargo:rerun-if-changed=glue/xpath");
    println!("cargo:rerun-if-env-changed=MRT_JS_OBJDIR");
    println!("cargo:rerun-if-env-changed=CXX");

    let android = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android");
    // brotli's headers: the system's on the host, the tree's own copy (built by build-android.sh) on Android
    let brotli_include: Vec<String> = if android {
        vec!["-isystem".into(), absolute(&Path::new(&objdir).join("../modules/brotli/include")).display().to_string()]
    } else if macos {
        println!("cargo:rerun-if-env-changed=MRT_BROTLI_PREFIX");
        let prefix = PathBuf::from(std::env::var_os("MRT_BROTLI_PREFIX").expect("MRT_BROTLI_PREFIX"));
        println!("cargo:rustc-link-search=native={}", prefix.join("lib").display());
        vec!["-isystem".into(), absolute(&prefix.join("include")).display().to_string()]
    } else {
        vec![]
    };
    let glue = dir.join("glue");
    let options = || OPTIONS.map(String::from).to_vec();
    let mut args = options();
    args.extend(brotli_include);
    args.extend(["-isystem".into(), absolute(include).display().to_string()]);
    // the defines the tree's own js build compiles with (XP_UNIX, XP_LINUX, ...)
    args.extend(["-include".into(), absolute(&engine.confdefs).display().to_string()]);
    if heap_image {
        args.push("-DMRT_HEAP_IMAGE".into());
    }
    args.push(format!("-I{}", glue.display()));
    // the tree's zlib.h, whose zconf.h includes mozzconf.h: zlib's functions as libz-rs-sys's
    // MOZ_Z_ symbols, as Gecko's C++ calls them
    args.extend(["-iquote".into(), dir.join("../vendor/zlib-headers").display().to_string()]);
    // Gecko's XPath engine (glue/xpath, PROVENANCE.md): its own files, with the shim's headers in
    // place of Gecko's; nothing of SpiderMonkey's
    let xpath = glue.join("xpath");
    let mut xpath_args = options();
    xpath_args.extend([format!("-I{}", xpath.display()), format!("-I{}", xpath.join("shim").display())]);

    // A folder of its own: only the makefile puts objects there.
    let out_glue = out.join("glue");
    std::fs::create_dir_all(&out_glue).unwrap();
    let cxx = compiler();
    write_if_changed(&out_glue.join("mrt_js.args"), &response_file(&args));
    write_if_changed(&out_glue.join("xpath.args"), &response_file(&xpath_args));
    write_if_changed(&out_glue.join("compiler.txt"), &compiler_identity(&cxx));
    make(&glue, &out_glue, &cxx);
    watch_headers(&out_glue);

    println!("cargo:rustc-link-search=native={}", out_glue.display());
    println!("cargo:rustc-link-lib=static=mrt_js_glue");
    println!("cargo:rustc-link-search=native={}", bin.display());
    println!("cargo:rustc-link-lib=dylib={libname}");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        // on the phone libmozjs sits next to the binary; the NDK's static libc++, and brotli as
        // static archives built from the tree's modules/brotli (MRT_BROTLI_LIB, IMPLEMENTATION-GUIDE)
        println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN");
        // the NDK's libc++_static.a (MRT_CXX_LIBDIR, set by mrt-js/tools/build-android.sh)
        println!("cargo:rerun-if-env-changed=MRT_CXX_LIBDIR");
        println!("cargo:rustc-link-search=native={}", std::env::var("MRT_CXX_LIBDIR").expect("MRT_CXX_LIBDIR"));
        println!("cargo:rustc-link-lib=static=c++_static");
        println!("cargo:rustc-link-lib=static=c++abi");
        println!("cargo:rerun-if-env-changed=MRT_BROTLI_LIB");
        let brotli = std::env::var("MRT_BROTLI_LIB").expect("MRT_BROTLI_LIB: brotli's static archives for Android");
        println!("cargo:rustc-link-search=native={brotli}");
        for lib in ["brotlienc", "brotlidec", "brotlicommon"] {
            println!("cargo:rustc-link-lib=static={lib}");
        }
        return;
    }
    if engine.sdk {
        // Binaries in release/ and tests in release/deps/ share a relocatable lib/ directory.
        let profile = out.ancestors().nth(3).expect("Cargo profile directory");
        let libs = profile.join("lib");
        std::fs::create_dir_all(&libs).unwrap();
        let soname = format!("lib{libname}.so");
        let staged = out.join(&soname);
        std::fs::copy(bin.join(&soname), &staged).expect("stage SDK engine library");
        std::fs::rename(staged, libs.join(&soname)).expect("install SDK engine library atomically");
        println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN/lib:$ORIGIN/../lib");
    } else {
        println!("cargo:rustc-link-arg=-Wl,-rpath,{}", bin.display());
    }
    println!("cargo:rustc-link-lib=dylib={cxx_runtime}");
    // CompressionStream's brotli (dom/compression); its zlib is libz-rs-sys, a dependency
    if macos {
        for lib in ["brotlienc", "brotlidec", "brotlicommon"] {
            println!("cargo:rustc-link-lib=static={lib}");
        }
        return;
    }
    for lib in ["brotlienc", "brotlidec"] {
        println!("cargo:rustc-link-lib=dylib={lib}");
    }
}
