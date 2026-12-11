#![forbid(unsafe_code)]

fn main() {
    if std::env::args().any(|arg| arg == "--version" || arg == "-V") {
        println!("runebooru {}", rune_leafbooru::build_stamp());
        return;
    }
    rune_leafbooru::run_desktop();
}
