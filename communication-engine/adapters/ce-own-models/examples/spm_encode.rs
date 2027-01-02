//! Tokenize stdin lines with a `.spm` model; prints pieces joined by spaces.
#![allow(clippy::print_stdout)]
use std::io::BufRead;
fn main() {
    let path = std::env::args()
        .nth(1)
        .expect("usage: spm_encode MODEL.spm < lines");
    let spm = ce_own_models::spm::Spm::open(std::path::Path::new(&path)).expect("model");
    for line in std::io::stdin().lock().lines() {
        let line = line.expect("utf-8 line");
        println!("{}", spm.encode(&line).expect("not too long").join(" "));
    }
}
