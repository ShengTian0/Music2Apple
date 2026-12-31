fn main() {
    println!("cargo:rerun-if-changed=../web");
    println!("cargo:rerun-if-changed=../web/index.html");
    println!("cargo:rerun-if-changed=../web/icon.png");
    println!("cargo:rerun-if-changed=../web/icon2.png");
    tauri_build::build()
}
