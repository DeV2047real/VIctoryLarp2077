//! Builds Luau 0.748 (Roblox Corporation, MIT; its LICENSE.txt and lua_LICENSE.txt beside its sources) from the
//! source folder `LARP_LUAU_SRC` names, by default `third-party/luau-0.748` of this workspace: the libraries its
//! `Sources.cmake` names for Luau.Common, Luau.Ast, Luau.Bytecode, Luau.Compiler and Luau.VM (the commit VISE 1.1.0
//! pins, 3d91c9d5, its tarball's SHA-256 4d88a27f...ec90). No CLI, analysis, code generation or require library.

use std::path::{Path, PathBuf};

const LIBRARIES: [&str; 5] = ["Common", "Ast", "Bytecode", "Compiler", "VM"];

fn main() {
    let root = std::env::var_os("LARP_LUAU_SRC").map(PathBuf::from).unwrap_or_else(|| {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("third-party").join("luau-0.748")
    });
    println!("cargo:rerun-if-env-changed=LARP_LUAU_SRC");
    println!("cargo:rerun-if-changed={}", root.display());
    if !root.join("VM").join("include").join("lua.h").exists() {
        panic!("luau: no sources at {} (set LARP_LUAU_SRC)", root.display());
    }
    let mut build = cc::Build::new();
    build.cpp(true).std("c++17").warnings(false).define("LUA_USE_LONGJMP", "0");
    // The C API with C names (its headers default to `extern`, C++ names in a C++ build).
    for api in ["LUA_API", "LUALIB_API", "LUACODE_API"] {
        build.define(api, "extern \"C\"");
    }
    for lib in LIBRARIES {
        build.include(root.join(lib).join("include"));
        let mut sources: Vec<PathBuf> = std::fs::read_dir(root.join(lib).join("src"))
            .unwrap_or_else(|e| panic!("luau: {lib}: {e}"))
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "cpp"))
            .collect();
        sources.sort();
        build.files(sources);
    }
    // The VM's sources include its own `src` headers.
    build.include(root.join("VM").join("src"));
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // C++ exceptions carry Luau's errors (LUA_USE_LONGJMP 0).
        build.flag("/EHsc");
    }
    build.compile("larp_luau");
}
