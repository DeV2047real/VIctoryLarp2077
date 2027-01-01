//! [nvfix] The crash guard the VISE money natives call the title's code through
//! (`src/script/vise_own/guard.c`): C, for Windows' `__try` / `__except`, which Rust has no syntax for.

fn main() {
    let guard = "src/script/vise_own/guard.c";
    println!("cargo:rerun-if-changed={guard}");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        panic!("larp-hle: the crash guard needs the MSVC target (__try / __except)");
    }
    cc::Build::new().file(guard).warnings(true).compile("larp_hle_guard");
}
