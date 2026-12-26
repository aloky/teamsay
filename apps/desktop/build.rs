//! Puts the icon, the version and who made it into teamsay.exe.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/teamsay.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("assets/teamsay.ico")
            .set("ProductName", "TeamSay")
            .set("FileDescription", "TeamSay")
            .set("CompanyName", "novo.kg")
            .set("LegalCopyright", "© 2026 novo.kg and TeamSay contributors")
            .compile()
            .expect("compile the Windows resources");
    }
}
