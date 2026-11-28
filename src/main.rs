use noc_spike::run_pipeline_from_url;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let url = match args.get(1) {
        Some(u) => u.clone(),
        None => {
            eprintln!("Usage: noc-spike <URL>");
            std::process::exit(1);
        }
    };

    let result = run_pipeline_from_url(&url)?;
    println!("{}", result);
    Ok(())
}
