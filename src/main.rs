use anyhow::Result;
use forest::cli;

#[tokio::main]
async fn main() -> Result<()> {
    cli::process_command().await;
    Ok(())
}
