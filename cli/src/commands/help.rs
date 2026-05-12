// Copyright 2024 The Jujutsu Authors
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
// https://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

use std::fmt::Write as _;
use std::io::Write as _;

use clap::Parser;
use clap::ValueHint;
use clap::builder::PossibleValue;
use clap::builder::StringValueParser;
use clap::builder::StyledStr;
use clap::builder::TypedValueParser;
use clap::builder::ValueParser;
use clap::error::ContextKind;
use clap_complete::ArgValueCandidates;
use clap_complete::CompletionCandidate;
use clap_complete::engine::ValueCandidates;
use crossterm::style::Stylize as _;
use itertools::Itertools as _;
use tracing::instrument;

use crate::cli_util::CommandHelper;
use crate::command_error::CommandError;
use crate::command_error::cli_error;
use crate::commands::Command;
use crate::ui::Ui;

/// Print this message or the help of the given subcommand(s)
#[derive(clap::Parser, Clone, Debug)]
pub(crate) struct HelpArgs {
    /// Print help for the subcommand(s)
    #[arg(value_parser = CommandParser(StringValueParser::new()))]
    pub(crate) command: Vec<String>,

    /// Show help for keywords instead of commands
    #[arg(
        long,
        short = 'k',
        conflicts_with = "command",
        value_parser = KEYWORDS
            .iter()
            .map(|k| PossibleValue::new(k.name).help(k.description))
            .collect_vec()
    )]
    pub(crate) keyword: Option<String>,
}

#[derive(Clone)]
struct CommandParser(StringValueParser);

impl TypedValueParser for CommandParser {
    type Value = String;

    fn parse_ref(
        &self,
        cmd: &clap::Command,
        arg: Option<&clap::Arg>,
        value: &std::ffi::OsStr,
    ) -> Result<Self::Value, clap::Error> {
        self.0.parse_ref(cmd, arg, value)
    }

    // TODO: ideally probably only wanna return Some(_) if completions were requested
    fn possible_values(&self) -> Option<Box<dyn Iterator<Item = PossibleValue> + '_>> {
        let trailing_args = std::env::args_os().skip_while(|a| a != "--").skip(1);
        let parsed = Command::try_parse_from(trailing_args).ok();
        let cmd_path: Vec<&str> = parsed
            .as_ref()
            .and_then(|cmd| {
                let Command::Help(help) = cmd else {
                    return None;
                };
                Some(help.command.iter().map(|p| p.as_str()).collect())
            })
            .unwrap_or_default();

        eprintln!("{cmd_path:?}, {parsed:?}, {:?}", std::env::args());

        // If anything failed to parse (e.g. if static completions were requested,
        // or no args after `help` are found), just complete top-level subcommands.
        let command = crate::commands::default_app();
        let mut command = &command;
        for p in cmd_path {
            if let Some(cmd) = command.find_subcommand(p) {
                command = cmd;
            } else {
                break;
            }
        }
        let values: Vec<_> = command
            .get_subcommands()
            .map(|subcommand| {
                if let Some(about) = subcommand.get_about() {
                    PossibleValue::new(subcommand.get_name().to_owned()).help(about.clone())
                } else {
                    PossibleValue::new(subcommand.get_name().to_owned())
                }
            })
            .collect();

        eprintln!("{values:?}");

        Some(Box::new(values.into_iter()))
    }
}

struct SubcommandHelper;

impl ValueCandidates for SubcommandHelper {
    fn candidates(&self) -> Vec<CompletionCandidate> {
        let trailing_args = std::env::args_os().skip_while(|a| a != "--").skip(1);
        let parsed = Command::try_parse_from(trailing_args).ok();
        let cmd_path: Vec<&str> = parsed
            .as_ref()
            .and_then(|cmd| {
                let Command::Help(help) = cmd else {
                    return None;
                };
                Some(help.command.iter().map(|p| p.as_str()).collect())
            })
            .unwrap_or_default();

        eprintln!("{cmd_path:?}, {parsed:?}, {:?}", std::env::args());

        // If anything failed to parse (e.g. if static completions were requested,
        // or no args after `help` are found), just complete top-level subcommands.
        let mut command = &crate::commands::default_app();
        for p in cmd_path {
            if let Some(cmd) = command.find_subcommand(p) {
                command = cmd;
            } else {
                break;
            }
        }

        command
            .get_subcommands()
            .map(|subcommand| {
                CompletionCandidate::new(subcommand.get_name())
                    .help(subcommand.get_about().map(|doc| doc.to_owned().into()))
            })
            .collect()
    }
}

#[instrument(skip_all)]
pub(crate) async fn cmd_help(
    ui: &mut Ui,
    command: &CommandHelper,
    args: &HelpArgs,
) -> Result<(), CommandError> {
    if let Some(name) = &args.keyword {
        let keyword = find_keyword(name).expect("clap should check this with `value_parser`");
        ui.request_pager();
        write!(ui.stdout(), "{}", keyword.content)?;

        return Ok(());
    }

    let bin_name = command
        .string_args()
        .first()
        .map_or(command.app().get_name(), |name| name.as_ref());
    let mut args_to_get_command = vec![bin_name];
    args_to_get_command.extend(args.command.iter().map(|s| s.as_str()));

    let mut app = command.app().clone();
    // This propagates global arguments to subcommand, and generates error if
    // the subcommand doesn't exist.
    if let Err(err) = app.try_get_matches_from_mut(args_to_get_command) {
        if err.get(ContextKind::InvalidSubcommand).is_some() {
            return Err(err.into());
        } else {
            // `help log -- -r`, etc. shouldn't generate an argument error.
        }
    }
    let command = args
        .command
        .iter()
        .try_fold(&mut app, |cmd, name| cmd.find_subcommand_mut(name))
        .ok_or_else(|| cli_error(format!("Unknown command: {}", args.command.join(" "))))?;

    ui.request_pager();
    let help_text = command.render_long_help();
    if ui.color() {
        write!(ui.stdout(), "{}", help_text.ansi())?;
    } else {
        write!(ui.stdout(), "{help_text}")?;
    }
    Ok(())
}

#[derive(Clone)]
struct Keyword {
    name: &'static str,
    description: &'static str,
    content: &'static str,
}

// TODO: Add all documentation to keywords
//
// Maybe adding some code to build.rs to find all the docs files and build the
// `KEYWORDS` at compile time.
//
// It would be cool to follow the docs hierarchy somehow.
//
// One of the problems would be `config.md`, as it has the same name as a
// subcommand.
//
// TODO: Find a way to render markdown using ANSI escape codes.
//
// Maybe we can steal some ideas from https://github.com/jj-vcs/jj/pull/3130
const KEYWORDS: &[Keyword] = &[
    Keyword {
        name: "bookmarks",
        description: "Named pointers to revisions (similar to Git's branches)",
        content: include_str!(concat!("../../", env!("JJ_DOCS_DIR"), "bookmarks.md")),
    },
    Keyword {
        name: "config",
        description: "How and where to set configuration options",
        content: include_str!(concat!("../../", env!("JJ_DOCS_DIR"), "config.md")),
    },
    Keyword {
        name: "filesets",
        description: "A functional language for selecting a set of files",
        content: include_str!(concat!("../../", env!("JJ_DOCS_DIR"), "filesets.md")),
    },
    Keyword {
        name: "glossary",
        description: "Definitions of various terms",
        content: include_str!(concat!("../../", env!("JJ_DOCS_DIR"), "glossary.md")),
    },
    Keyword {
        name: "revsets",
        description: "A functional language for selecting a set of revision",
        content: include_str!(concat!("../../", env!("JJ_DOCS_DIR"), "revsets.md")),
    },
    Keyword {
        name: "templates",
        description: "A functional language to customize command output",
        content: include_str!(concat!("../../", env!("JJ_DOCS_DIR"), "templates.md")),
    },
    Keyword {
        name: "tutorial",
        description: "Show a tutorial to get started with jj",
        content: include_str!(concat!("../../", env!("JJ_DOCS_DIR"), "tutorial.md")),
    },
];

fn find_keyword(name: &str) -> Option<&Keyword> {
    KEYWORDS.iter().find(|keyword| keyword.name == name)
}

pub fn show_keyword_hint_after_help() -> StyledStr {
    let mut ret = StyledStr::new();
    writeln!(
        ret,
        "{} lists available keywords. Use {} to show help for one of these keywords.",
        "'jj help --help'".bold(),
        "'jj help -k'".bold(),
    )
    .unwrap();
    ret
}
