use std::path::PathBuf;

#[test]
fn gs_detect() {
    cr_ocr_lib::paths::init(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources"));
    println!("configured=\"\" -> {:?}", cr_ocr_lib::formats::docs::find_ghostscript(""));
    println!(
        "configured=path -> {:?}",
        cr_ocr_lib::formats::docs::find_ghostscript(r"C:/Program Files/gs/gs10.08.1/bin/gswin64c.exe")
    );
    println!("read_dir test: {:?}", std::fs::read_dir(r"C://Program Files//gs").map(|d| d.count()));
    println!("read_dir plain: {:?}", std::fs::read_dir(r"C:/Program Files/gs").map(|d| d.count()));
}
