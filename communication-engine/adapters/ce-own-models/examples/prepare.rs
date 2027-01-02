//! Prepare the catalogue's Piper voices for sherpa-onnx (writes
//! `<id>.sherpa.onnx` and `<id>.tokens.txt` beside each voice).
//!
//! ```text
//! cargo run --release --example prepare -- MODELS_DIR
//! ```

#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::path::Path;
use std::process::ExitCode;

use ce_own_models::{Catalog, piper};

fn main() -> ExitCode {
    let Some(dir) = std::env::args().nth(1) else {
        eprintln!("usage: prepare MODELS_DIR");
        return ExitCode::FAILURE;
    };
    let result = Catalog::open(Path::new(&dir)).and_then(|c| piper::prepare_all(&c));
    match result {
        Ok(ids) => {
            println!("prepared: {}", ids.join(", "));
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("cannot prepare: {e}");
            ExitCode::FAILURE
        }
    }
}
