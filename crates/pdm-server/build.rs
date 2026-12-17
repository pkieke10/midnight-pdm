//! Ensure webui/dist exists at compile time so rust-embed has a folder to
//! embed. Real builds (CI/install.sh) produce the actual SPA; without Node
//! we embed this stub page instead.
fn main() {
    let dist = "../../webui/dist";
    let index = format!("{dist}/index.html");
    if !std::path::Path::new(&index).exists() {
        let _ = std::fs::create_dir_all(dist);
        let _ = std::fs::write(
            &index,
            "<!doctype html><title>Midnight PDM</title><p>Web UI not built.</p>",
        );
    }
    println!("cargo:rerun-if-changed=../../webui/dist");
}
