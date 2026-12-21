#[cfg(target_os = "macos")]
mod large_alloc;

fn main() {
    if studio_pdf::worker::serve().is_err() {
        std::process::exit(1);
    }
}
