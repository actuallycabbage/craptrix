//! Prints a GDTF file as a profile: `convert FILE [MODE]`, counting from 1.
//! Without a mode, says what there is.

use std::error::Error;

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let file = args.next().ok_or("usage: convert FILE [MODE]")?;
    let fixture = craptrix_gdtf::read(&std::fs::read(file)?)?;
    if let Some(mode) = args.next() {
        let mode = mode.parse::<usize>()?.saturating_sub(1);
        print!("{}", craptrix_gdtf::to_toml(&fixture, &[mode]));
        return Ok(());
    }
    println!("{} {}", fixture.manufacturer, fixture.name);
    for (i, mode) in fixture.modes.iter().enumerate() {
        match &mode.pixels {
            Err(problem) => println!("{}. {}: {problem}", i + 1, mode.name),
            Ok(p) => println!(
                "{}. {}: {} pixels, {} and {} other channels. {}",
                i + 1,
                mode.name,
                p.cells.len(),
                p.before.len(),
                p.after.len(),
                p.notes.join(" ")
            ),
        }
    }
    Ok(())
}
