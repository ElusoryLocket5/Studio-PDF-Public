fn main() {
    if studio_pdf::worker::serve().is_err() {
        std::process::exit(1);
    }
}
