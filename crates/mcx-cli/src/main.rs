mod cli;
mod commands;
mod tui;
mod web;

use clap::{Arg, ArgAction, CommandFactory, FromArgMatches};
use mcx_core::instance::InstanceStore;
use mcx_core::paths::DataDirs;

/// clap 自带的 `--help` / `--version` 文案和分区标题是英文的，
/// 这里递归地把每个子命令都换成中文模板。
fn localize(command: clap::Command) -> clap::Command {
    let subcommands: Vec<String> = command
        .get_subcommands()
        .map(|sub| sub.get_name().to_string())
        .collect();
    let has_positionals = command.get_positionals().next().is_some();
    let has_version = command.get_version().is_some();

    let mut template = String::from("用法：{usage}\n\n");
    if !subcommands.is_empty() {
        template.push_str("子命令：\n{subcommands}\n\n");
    }
    if has_positionals {
        template.push_str("参数：\n{positionals}\n\n");
    }
    template.push_str("选项：\n{options}");

    let mut command = command
        .help_template(template)
        .disable_help_flag(true)
        .arg(
            Arg::new("help")
                .short('h')
                .long("help")
                .action(ArgAction::Help)
                .help("显示帮助"),
        );

    if has_version {
        command = command.disable_version_flag(true).arg(
            Arg::new("version")
                .short('V')
                .long("version")
                .action(ArgAction::Version)
                .help("显示版本"),
        );
    }

    for name in subcommands {
        command = command.mut_subcommand(name, localize);
    }
    command
}

#[tokio::main]
async fn main() -> color_eyre::Result<()> {
    color_eyre::install()?;
    let matches = localize(cli::Cli::command()).get_matches();
    let cli = cli::Cli::from_arg_matches(&matches)?;

    let root = cli
        .home
        .clone()
        .unwrap_or_else(DataDirs::default_root);
    let dirs = DataDirs::new(root);
    dirs.ensure()?;
    let store = InstanceStore::new(dirs.clone());

    let http = reqwest::Client::builder()
        .user_agent(format!("mcx/{}", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(120))
        .build()?;

    match cli.command {
        None => tui::run(dirs, store, http).await?,
        Some(command) => commands::run(command, dirs, store, http).await?,
    }
    Ok(())
}
