mod cli;
mod commands;
mod output;

use clap::Parser;
use cli::{AppCli, Command};
use output::{AppError, Class, Output};

/// Run the CLI and return the process exit code (see `docs/en/cli.md`).
pub fn run() -> i32 {
    let cli = AppCli::parse();
    let json = cli.json;
    match dispatch(cli) {
        Ok(()) => 0,
        Err(err) => {
            err.report(json);
            err.class.exit_code()
        }
    }
}

fn dispatch(cli: AppCli) -> Result<(), AppError> {
    let out = Output::new(cli.json);
    match cli.command {
        Command::Render(args) => {
            // The legacy --book renderer prints human progress on stdout; reject
            // JSON before it runs instead of mixing text into the stream.
            if out.json && args.project.is_none() {
                return Err(AppError::new(
                    Class::Input,
                    "--json render supports --project only",
                )
                .with_hint("the legacy --book renderer has no structured payload yet"));
            }
            commands::run_render(args, &out)
                .map_err(|err| AppError::from_anyhow(Class::Render, err))
        }
        Command::Background(args) => {
            reject_json(&out, "background")?;
            commands::run_background(args, &out)
                .map_err(|err| AppError::from_anyhow(Class::Dependency, err))
        }
        Command::Tool { command } => {
            reject_json(&out, "tool")?;
            commands::run_tool(command, &out)
                .map_err(|err| AppError::from_anyhow(Class::Render, err))
        }
        Command::Template { command } => commands::run_template(command, &out)
            .map_err(|err| AppError::from_anyhow(Class::Input, err)),
        Command::Project { command } => commands::run_project(command, &out)
            .map_err(|err| AppError::from_anyhow(Class::Input, err)),
        Command::Harness { command } => commands::run_harness(command, &out)
            .map_err(|err| AppError::from_anyhow(Class::Render, err)),
        Command::Typeset(args) => commands::run_typeset(args, &out)
            .map_err(|err| AppError::from_anyhow(Class::Render, err)),
        Command::Inspect(args) => commands::run_inspect(args, &out)
            .map_err(|err| AppError::from_anyhow(Class::Input, err)),
        Command::Split(args) => commands::run_split(args, &out)
            .map_err(|err| AppError::from_anyhow(Class::Input, err)),
        Command::Diff(args) => commands::run_diff(args, &out)
            .map_err(|err| AppError::from_anyhow(Class::Input, err)),
        Command::Verify(args) => commands::run_verify(args, &out),
        Command::Capabilities { pretty } => commands::run_capabilities(&out, pretty)
            .map_err(|err| AppError::from_anyhow(Class::Internal, err)),
        Command::Schema { kind, pretty } => commands::run_schema(kind, &out, pretty)
            .map_err(|err| AppError::from_anyhow(Class::Internal, err)),
    }
}

/// Verbs without a structured payload refuse `--json` **before** running, so an
/// agent never gets text mixed into a JSON stream.
fn reject_json(out: &Output, verb: &str) -> Result<(), AppError> {
    if out.json {
        return Err(AppError::new(
            Class::Input,
            format!("{verb} does not support --json yet"),
        )
        .with_hint(
            "drop --json for this verb; `press capabilities --json` lists json_verbs",
        ));
    }
    Ok(())
}
