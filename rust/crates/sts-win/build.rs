fn main() {
    println!("cargo:rerun-if-changed=../../../assets/ScreenToSearch.ico");
    println!("cargo:rerun-if-changed=app.manifest");
    let mut res = winres::WindowsResource::new();
    res.set_icon_with_id("../../../assets/ScreenToSearch.ico", "1");
    res.set_manifest_file("app.manifest");
    res.set("ProductName", "Screen to Search");
    res.set("FileDescription", "Screen to Search");
    res.compile().expect("Failed to compile Windows icon/manifest resources");
}
