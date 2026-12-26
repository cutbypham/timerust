fn main() {
    #[cfg(target_os = "windows")]
    {
        let mut res = winres::WindowsResource::new();
        res.set_icon("assets/timerust.ico");
        res.set("ProductName", "TimeRust");
        res.set("FileDescription", "TimeRust - Ultra-lightweight Windows activity & Chrome time logger");
        if let Err(err) = res.compile() {
            println!("cargo:warning=winres failed: {err}");
        }
    }
}
