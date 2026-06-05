use crate::{core::Forest, web};
use clap::{ArgAction, Parser, Subcommand};
use clap_verbosity_flag::Verbosity;
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(version,
          about = "Relatable (rltbl): Connect your data!",
          long_about = None)]
pub struct Cli {
    #[command(flatten)]
    verbose: Verbosity,

    // Subcommand:
    #[command(subcommand)]
    pub command: Command,
}

// Note that the subcommands are declared below in the order in which we want them to appear
// in the usage statement that is printed when valve is run with the option `--help`.
#[derive(Subcommand, Debug)]
pub enum Command {
    /// Run a Relatable server
    Serve {
        /// Server host address
        #[arg(long, default_value="0.0.0.0", action = ArgAction::Set)]
        host: String,

        /// Server port
        #[arg(long, default_value="0", action = ArgAction::Set)]
        port: u16,

        /// Prefix table
        #[arg(value_name="PREFIXES", action = ArgAction::Set)]
        prefix_path: PathBuf,

        /// OWL files
        #[arg(value_name="OWL_FILES", action = ArgAction::Set)]
        owl_paths: Vec<PathBuf>,
    },
}
pub async fn process_command() {
    tracing::trace!("process_command()");

    let cli = Cli::parse();

    // Initialize tracing using --verbose flags
    let subscriber = tracing_subscriber::FmtSubscriber::builder()
        .with_max_level(cli.verbose.tracing_level())
        .with_writer(std::io::stderr)
        .finish();
    tracing::subscriber::set_global_default(subscriber).expect("setting default subscriber failed");

    tracing::debug!("CLI {cli:?}");

    match &cli.command {
        Command::Serve {
            host,
            port,
            prefix_path,
            owl_paths,
        } => {
            println!("{prefix_path:?} {owl_paths:?}");
            let forest = Forest::load(prefix_path, owl_paths);
            web::serve(forest, &cli, &host, &port)
                .await
                .expect("Operation: 'serve' failed")
        }
    }
}
