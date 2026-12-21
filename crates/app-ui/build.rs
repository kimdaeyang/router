fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=assets/icon.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "VoiceTalk Router");
        res.set(
            "FileDescription",
            "KakaoTalk VoiceTalk Router for Scarlett 2i2",
        );
        res.compile().expect("failed to compile Windows icon resource");
    }
}
