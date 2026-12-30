//! Portable equivalent of `carto catalog replay`. No native dependencies.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let rows = args.next().ok_or("missing row count")?.parse()?;
    let rounds = args.next().ok_or("missing repetition count")?.parse()?;
    if args.next().is_some() {
        return Err("expected row and repetition counts".into());
    }
    let run = carto_catalog::replay::measure(rows, rounds)?;
    println!("{}", serde_json::to_string(&run)?);
    Ok(())
}
