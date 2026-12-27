//! Mette l'icona dentro `fucina.exe`.

fn main() {
    println!("cargo:rerun-if-changed=../../packaging/windows");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        embed_resource::compile("../../packaging/windows/fucina.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("icona non inclusa");
    }
}
