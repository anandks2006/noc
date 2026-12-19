use std::io::Write;

use noc_spike::eink::render_text_pbm;
use noc_spike::{run_pipeline_from_url, run_pipeline_render_from_url};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let render = args.iter().any(|a| a == "--render" || a == "--pbm");
    let pbm = args.iter().any(|a| a == "--pbm");
    let url = match args.iter().skip(1).find(|a| !a.starts_with("--")) {
        Some(u) => u.clone(),
        None => {
            eprintln!("Usage: noc-spike [--render|--pbm] <URL>");
            std::process::exit(1);
        }
    };

    if pbm {
        let text = run_pipeline_render_from_url(&url)?;
        let bytes = render_text_pbm(&text, 72, 2);
        std::io::stdout().write_all(&bytes)?;
        return Ok(());
    }
    let result = if render {
        run_pipeline_render_from_url(&url)?
    } else {
        run_pipeline_from_url(&url)?
    };
    println!("{}", result);
    Ok(())
}
