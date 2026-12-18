fn main() {
    let mut res = winres::WindowsResource::new();
    res.set_icon("../../src/ScreenToSearch/Assets/ScreenToSearch.ico");
    res.set_manifest_file("../../src/ScreenToSearch/app.manifest");
    res.set("ProductName", "Screen to Search");
    res.set("FileDescription", "Screen to Search");
    let _ = res.compile();
}
