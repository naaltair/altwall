fn main() {
    println!("cargo:rerun-if-changed=exports.def");
    let def_path = std::path::Path::new("exports.def").canonicalize().unwrap();
    let s = def_path.to_string_lossy();
    let clean = s.strip_prefix(r"\\?\").unwrap_or(&s);
    println!("cargo:rustc-cdylib-link-arg=/DEF:{clean}");
}
