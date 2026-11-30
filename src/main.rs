use noc_spike::{run_pipeline_from_url, run_pipeline_render_from_url};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let render = args.iter().any(|a| a == "--render");
    let url = match args.iter().skip(1).find(|a| !a.starts_with("--")) {
        Some(u) => u.clone(),
        None => {
            eprintln!("Usage: noc-spike [--render] <URL>");
            std::process::exit(1);
        }
    };

    let result = if render {
        run_pipeline_render_from_url(&url)?
    } else {
        run_pipeline_from_url(&url)?
    };
    println!("{}", result);
    Ok(())
}
