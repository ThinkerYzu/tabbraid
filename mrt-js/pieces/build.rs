// Finds the parameters of the pieces of bridge.js and prelude.js: runs tools/pieces_scope.js on each
// file in scope.cpp, a small program on the engine mrt-js is linked with. The tables are not kept in
// Git: they change with nearly every change of those files.
use std::path::PathBuf;
use std::process::Command;

#[path = "src/glue.rs"]
mod glue;
#[path = "../../tools/sdk/build.rs"]
mod sdk;

fn main() {
    let dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let script = dir.join("../tools/pieces_scope.js");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=scope.cpp");
    println!("cargo:rerun-if-changed={}", script.display());

    // The program runs here. A build for another system (Android) takes this one's engine, in $JS.
    let mut engine = sdk::engine(&dir.join("../.."));
    let mut cxx = std::env::var("CXX").unwrap_or_else(|_| "c++".into());
    if std::env::var("HOST") != std::env::var("TARGET") {
        let js = std::env::var_os("JS").expect("a build for another system needs JS: an object directory with SpiderMonkey for this one");
        engine = sdk::objdir(&PathBuf::from(js), cfg!(target_os = "macos"));
        cxx = "c++".into();
    }
    let program = out.join("scope");
    let library = format!("lib{}{}", engine.name, std::env::consts::DLL_SUFFIX);
    let status = Command::new(&cxx)
        .args(["-std=gnu++20", "-fno-rtti", "-isystem"]).arg(&engine.include)
        .arg("-include").arg(&engine.confdefs)
        .arg(dir.join("scope.cpp")).arg(engine.lib.join(library))
        .arg(format!("-Wl,-rpath,{}", engine.lib.display()))
        .arg("-o").arg(&program)
        .status().expect("run the C++ compiler");
    assert!(status.success(), "compiling pieces/scope.cpp failed");

    let mut names = Vec::new();
    for (file, source) in [("bridge", glue::bridge()), ("prelude", glue::prelude())] {
        let path = out.join(format!("{file}.js"));
        std::fs::write(&path, source).unwrap();
        let run = Command::new(&program).arg(&script).arg(&path).output().expect("run pieces/scope.cpp's program");
        assert!(run.status.success(), "{file}.js: {}", String::from_utf8_lossy(&run.stderr));
        let table = String::from_utf8(run.stdout).unwrap();
        names.extend(table.lines().map(|l| l.split(' ').next().unwrap().to_string()));
        std::fs::write(out.join(format!("{file}.txt")), table).unwrap();
    }
    names.sort();
    for pair in names.windows(2) {
        assert!(pair[0] != pair[1], "two pieces are named {}: the two files' names must differ", pair[0]);
    }
}
