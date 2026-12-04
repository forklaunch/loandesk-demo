//! Writes the sample PDFs in `sample-docs/` (a developer tool, not part of any
//! deployed binary):
//!
//! ```sh
//! cargo run -p shared --example gen_samples -- sample-docs
//! ```
use std::{env, error::Error, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn Error>> {
    let dir = PathBuf::from(env::args().nth(1).ok_or("usage: gen_samples <dir>")?);
    for (name, bytes) in shared::pdfgen::sample_documents() {
        fs::write(dir.join(name), bytes)?;
        println!("wrote {name}");
    }
    Ok(())
}
