//! Finds how far the rate can go down before the coefficient table becomes too large.
#[path = "../examples/support/mod.rs"]
mod support;

use vernier_src::{Error, Kernel, PhaseBank, Prototype, Ratio};

fn main() -> Result<(), Error> {
    let prototype = Prototype::new(&support::lowpass(0.9, 1.0, 180.0), None)?;
    let kernel = Kernel::new(&prototype)?;
    println!("prototype: {} taps\n", prototype.taps().len());
    println!("| Input | Every output rate from | Factor | Lower rates that also work |");
    println!("|---:|---:|---:|---|");
    for input in [768_000_u32, 192_000, 44_100] {
        // A smaller factor only makes the table smaller, so the search can stop at 1500.
        let mut accepted = Vec::new();
        let mut last_refused = 0;
        for output in 1..=input / 1500 {
            match PhaseBank::new(&kernel, input, output, Ratio::ZERO) {
                Ok(_) => accepted.push(output),
                Err(Error::TableLimit) => last_refused = output,
                Err(error) => return Err(error),
            }
        }
        let every = last_refused + 1;
        let lower: Vec<_> = accepted
            .iter()
            .filter(|&&output| output < every)
            .map(u32::to_string)
            .collect();
        println!(
            "| {input} | {every} | {:.0} | {} |",
            f64::from(input) / f64::from(every),
            lower.join(", ")
        );
    }
    Ok(())
}
