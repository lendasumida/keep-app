//! Grava nome, versão e autoria no executável (exigido para assinar o app).

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource
        .set("ProductName", "Keep")
        .set("FileDescription", "Keep")
        .set("CompanyName", "lendasumida")
        .set("LegalCopyright", "Copyright (c) 2026 lendasumida");
    resource.compile().expect("não foi possível gravar as informações do executável");
}
