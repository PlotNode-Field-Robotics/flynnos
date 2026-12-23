//! TEMPORARY: what the corpus reads now against the code on main. Removed
//! before merge.
#![allow(dead_code, unused_imports, clippy::all)]

use std::cell::RefCell;

#[path = "zz_tmp/old_scrub.rs"]
mod old_scrub;
use kora_core::scrub as new_scrub;

thread_local! {
    static SINK: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static INPUTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

#[path = "zz_tmp/run_new.rs"]
mod run_new;
#[path = "zz_tmp/run_old.rs"]
mod run_old;

#[test]
fn zz_print_what_moved() {
    run_old::the_outputs();
    let old = SINK.with(|v| v.take());
    let inputs = INPUTS.with(|v| v.take());
    run_new::the_outputs();
    let new = SINK.with(|v| v.take());
    println!(
        "ZZ counts {} {} inputs {}",
        old.len(),
        new.len(),
        inputs.len()
    );
    let mut moved = 0;
    for (i, (a, b)) in old.iter().zip(&new).enumerate() {
        if a != b {
            moved += 1;
            if moved <= 600 {
                println!("ZZ {i}\nZZ- {a:?}\nZZ+ {b:?}");
            }
        }
    }
    panic!("ZZ moved {moved}");
}
