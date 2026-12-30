fn main() {
    println!("cargo:rerun-if-changed=../preload.js");
    println!("cargo:rerun-if-changed=ui-dist");
    println!("cargo:rerun-if-env-changed=TAURI_CONFIG");
    tauri_build::build()
}
