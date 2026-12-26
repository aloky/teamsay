//! Says in teamsay-server.exe what it is and who made it.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set("ProductName", "TeamSay")
            .set("FileDescription", "TeamSay server")
            .set("CompanyName", "novo.kg")
            .set("LegalCopyright", "© 2026 novo.kg and TeamSay contributors")
            .compile()
            .expect("compile the Windows resources");
    }
}
