fn main() {
    println!("cargo:rerun-if-changed=src/pdf.c");
    let lib = pkg_config::Config::new()
        .cargo_metadata(false)
        .probe("mupdf")
        .unwrap();
    cc::Build::new()
        .opt_level(2)
        // MuPDF calls the devices with more than each function needs.
        .flag("-Wno-unused-parameter")
        .includes(lib.include_paths)
        .file("src/pdf.c")
        .compile("pages");
    pkg_config::probe_library("mupdf").unwrap();
}
