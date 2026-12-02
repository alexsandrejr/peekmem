fn main() {
    // Erro claro em vez de dezenas de erros de FFI em outros sistemas.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        panic!("peekmem only supports Windows since 0.5.0 (0.3.0 is the last version for Linux)");
    }
}
