//! Puts the icon and version into teamsay.exe.

fn main() {
    println!("cargo:rerun-if-changed=assets/teamsay.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("assets/teamsay.ico")
            .set("ProductName", "TeamSay")
            .set("FileDescription", "TeamSay")
            .compile()
            .expect("compile the Windows resources");
    }
}
