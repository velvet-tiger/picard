//! Command-line entry points that reuse the runner without the menu bar UI.
//!
//! `picard scan` lists what would be removed and changes nothing.
//! `picard run --yes` cleans every volume that is below its target.
//! Both accept `--config <path>` to use a config other than the default.

use std::path::PathBuf;
use std::time::SystemTime;

use anyhow::{Context, Result, bail};

use crate::config::{self, Config};
use crate::disk::{self, DiskSpace};
use crate::env::ToolEnv;
use crate::runner::{self, CleanRequest, DataPaths, TaskScan, VolumeRun};
use crate::tasks::SizeCache;
use crate::volume::{self, Volume};

const USAGE: &str = "usage:
  picard scan [--config <path>]        list what would be removed (changes nothing)
  picard run --yes [--config <path>]   remove it, on volumes below their target
  picard help";

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Scan,
    Run,
    Help,
}

#[derive(Debug, PartialEq, Eq)]
struct Args {
    command: Command,
    config: Option<PathBuf>,
    yes: bool,
}

/// True when the first argument is a CLI command. Anything else starts the app.
pub fn is_cli(args: &[String]) -> bool {
    matches!(
        args.first().map(String::as_str),
        Some("scan" | "run" | "help" | "--help" | "-h")
    )
}

/// Runs a CLI command and returns the process exit code.
pub fn main(args: &[String]) -> i32 {
    let parsed = match parse_args(args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("picard: {e:#}\n{USAGE}");
            return 2;
        }
    };
    let result = match parsed.command {
        Command::Help => {
            println!("{USAGE}");
            return 0;
        }
        Command::Run if !parsed.yes => {
            eprintln!("picard: run removes files; add --yes to confirm\n{USAGE}");
            return 2;
        }
        Command::Scan => load(parsed.config).map(|(c, _, env)| scan(&c, &env)),
        Command::Run => load(parsed.config).and_then(|(c, path, env)| run(&c, &path, &env)),
    };
    match result {
        Ok(code) => code,
        Err(e) => {
            eprintln!("picard: {e:#}");
            1
        }
    }
}

fn parse_args(args: &[String]) -> Result<Args> {
    let mut iter = args.iter();
    let command = match iter.next().map(String::as_str) {
        Some("scan") => Command::Scan,
        Some("run") => Command::Run,
        Some("help" | "--help" | "-h") => Command::Help,
        other => bail!("unknown command {other:?}"),
    };
    let mut parsed = Args {
        command,
        config: None,
        yes: false,
    };
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--yes" => parsed.yes = true,
            "--config" => {
                let p = iter.next().context("--config needs a path")?;
                parsed.config = Some(PathBuf::from(p));
            }
            other => bail!("unknown option {other:?}"),
        }
    }
    Ok(parsed)
}

/// Reads the config and resolves tools the way the app does, so a CLI run from a
/// bare environment (cron, launchd, `env -i`) finds the same git and npm.
fn load(config_path: Option<PathBuf>) -> Result<(Config, PathBuf, ToolEnv)> {
    let home = std::env::home_dir().context("cannot find the home folder")?;
    let path = config_path.unwrap_or_else(|| config::config_path(&home));
    let config = config::load(&path, &home)?;
    let env = ToolEnv::detect(&home, std::env::var_os("SHELL"));
    Ok((config, path, env))
}

/// Volumes holding roots, with their current free space. Prints the ones it skips.
fn mounted_volumes(config: &Config) -> Vec<(Volume, DiskSpace)> {
    let mut map = volume::map_roots(&config.roots, volume::locate);
    volume::attach_uuids(&mut map.volumes, &volume::UuidCache::default());
    for u in &map.unavailable {
        println!("{}: {} ({})", u.name, u.reason, u.root.display());
    }
    map.volumes
        .into_iter()
        .filter_map(|v| match disk::query(&v.mount) {
            Ok(space) => Some((v, space)),
            Err(e) => {
                println!("{}: cannot read free space: {e}", v.name);
                None
            }
        })
        .collect()
}

fn scan(config: &Config, env: &ToolEnv) -> i32 {
    let sizes = SizeCache::default();
    let mut code = 0;
    for (volume, space) in mounted_volumes(config) {
        match runner::preview_volume(config, &volume, &sizes, env, &|| false, SystemTime::now()) {
            Ok(scans) => print!("{}", format_scan(&volume.name, space, &scans)),
            Err(e) => {
                eprintln!("picard: {}: {e:#}", volume.name);
                code = 1;
            }
        }
    }
    code
}

fn run(config: &Config, config_path: &std::path::Path, env: &ToolEnv) -> Result<i32> {
    let paths = DataPaths::beside(config_path);
    let sizes = SizeCache::default();
    let mut code = 0;
    for (volume, _) in mounted_volumes(config) {
        match runner::clean_volume(
            config,
            &volume,
            &sizes,
            &paths,
            env,
            CleanRequest::UntilTarget,
            &runner::ignore_from_file(config_path, env.home()),
        ) {
            Ok(result) => {
                print!("{}", format_run(&volume.name, &result));
                if !result.failed.is_empty() {
                    code = 1;
                }
            }
            Err(e) => {
                println!("{}: cleanup failed: {e:#}", volume.name);
                code = 1;
            }
        }
    }
    println!("history: {}", paths.history.display());
    Ok(code)
}

/// `text` with control characters written as escapes. A folder name can hold
/// any byte, and a terminal would act on the ones that control it.
fn printable(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_control() {
                c.escape_default().to_string()
            } else {
                c.to_string()
            }
        })
        .collect()
}

fn format_scan(name: &str, space: DiskSpace, scans: &[TaskScan]) -> String {
    let mut out = format!("{name}: {}\n", disk::format_free(space));
    let mut total = 0;
    for s in scans {
        for n in &s.notices {
            out.push_str(&format!(
                "  needs you     {:>9}  {}  ({})\n",
                disk::format_bytes(n.bytes),
                printable(&n.path.display().to_string()),
                n.message
            ));
        }
        match &s.result {
            Err(e) => out.push_str(&format!("  {}: scan failed: {}\n", s.task, printable(e))),
            Ok(c) if c.is_empty() => out.push_str(&format!("  {}: nothing to remove\n", s.task)),
            Ok(c) => {
                for cand in c {
                    let mark = if s.ignored.contains(&cand.path) {
                        "  [ignored]"
                    } else if s.holds_ignored.contains(&cand.path) {
                        "  [holds an ignored folder]"
                    } else {
                        total += cand.bytes;
                        ""
                    };
                    out.push_str(&format!(
                        "  {:<13} {:>9}  {}  ({}){}\n",
                        s.task,
                        cand.size_text(),
                        printable(&cand.path.display().to_string()),
                        cand.reason,
                        mark
                    ));
                }
            }
        }
    }
    out.push_str(&format!("  total: {}\n", disk::format_bytes(total)));
    out
}

fn format_run(name: &str, run: &VolumeRun) -> String {
    let mut out = format!("{name}:\n");
    for (task, r) in &run.removed {
        out.push_str(&format!(
            "  removed  {:<13} {:>9}  {}\n",
            task,
            disk::format_bytes(r.bytes),
            printable(&r.path.display().to_string())
        ));
    }
    for (task, path, why) in &run.failed {
        out.push_str(&format!(
            "  FAILED   {:<13} {}: {}\n",
            task,
            printable(&path.display().to_string()),
            printable(why)
        ));
    }
    for (task, path, why) in &run.skipped {
        out.push_str(&format!(
            "  skipped  {:<13} {}: {why}\n",
            task,
            printable(&path.display().to_string())
        ));
    }
    if let Some(why) = &run.stopped {
        out.push_str(&format!("  stopped: {why}\n"));
    }
    out.push_str(&format!(
        "  freed: {}\n",
        disk::format_bytes(run.freed_bytes())
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::{Candidate, Estimate, Notice, Removed};

    fn s(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| a.to_string()).collect()
    }

    #[test]
    fn scan_shows_notices_and_leaves_them_out_of_the_total() {
        let scans = vec![TaskScan {
            task: "git_worktrees",
            result: Ok(vec![]),
            ignored: Default::default(),
            holds_ignored: Default::default(),
            notices: vec![Notice {
                path: PathBuf::from("/w/stuck"),
                bytes: 3_000_000_000,
                message: "broken git worktree".into(),
                deletable: true,
            }],
        }];
        let space = DiskSpace {
            free_bytes: 1,
            total_bytes: 2,
        };
        let text = format_scan("Disk", space, &scans);
        assert!(
            text.contains("needs you        3.0 GB  /w/stuck  (broken git worktree)"),
            "{text}"
        );
        assert!(text.contains("total: 0 MB"), "{text}");
    }

    #[test]
    fn a_scan_error_escapes_control_characters() {
        let scans = vec![TaskScan {
            task: "build_output",
            result: Err("bad \u{1b}[2J".to_string()),
            ignored: Default::default(),
            holds_ignored: Default::default(),
            notices: Vec::new(),
        }];
        let space = DiskSpace {
            free_bytes: 1,
            total_bytes: 2,
        };
        let text = format_scan("Disk", space, &scans);
        assert!(text.contains(r"bad \u{1b}[2J"), "{text:?}");
        assert!(!text.contains('\u{1b}'), "{text:?}");
    }

    #[test]
    fn every_listed_path_escapes_control_characters() {
        let path = PathBuf::from("/w/a\u{1b}[2J");
        let shown = r"/w/a\u{1b}[2J";
        let scans = vec![TaskScan {
            task: "node_modules",
            result: Ok(vec![Candidate {
                path: path.clone(),
                bytes: 1,
                reason: "old".into(),
                estimate: Estimate::Exact,
                eligible_at: None,
            }]),
            ignored: Default::default(),
            holds_ignored: Default::default(),
            notices: Vec::new(),
        }];
        let space = DiskSpace {
            free_bytes: 1,
            total_bytes: 2,
        };
        let run = VolumeRun {
            removed: vec![(
                "node_modules",
                Removed {
                    path: path.clone(),
                    bytes: 1,
                },
            )],
            failed: vec![("node_modules", path.clone(), "held by \u{1b}[2J".into())],
            skipped: vec![("node_modules", path, "is ignored")],
            stopped: None,
        };
        let scan = format_scan("Disk", space, &scans);
        assert!(scan.contains(shown) && !scan.contains('\u{1b}'), "{scan:?}");
        let text = format_run("Disk", &run);
        assert_eq!(text.matches(shown).count(), 3, "{text:?}");
        assert!(text.contains(r"held by \u{1b}[2J"), "{text:?}");
        assert!(!text.contains('\u{1b}'), "{text:?}");
    }

    #[test]
    fn a_notice_escapes_control_characters_in_its_path() {
        let scans = vec![TaskScan {
            task: "git_worktrees",
            result: Ok(vec![]),
            ignored: Default::default(),
            holds_ignored: Default::default(),
            notices: vec![Notice {
                path: PathBuf::from("/w/a\u{1b}[2J\nb é"),
                bytes: 0,
                message: "broken".into(),
                deletable: false,
            }],
        }];
        let space = DiskSpace {
            free_bytes: 1,
            total_bytes: 2,
        };
        let text = format_scan("Disk", space, &scans);
        assert!(text.contains(r"/w/a\u{1b}[2J\nb é  (broken)"), "{text:?}");
        assert!(!text.contains('\u{1b}'), "{text:?}");
    }

    #[test]
    fn only_known_commands_are_cli() {
        assert!(is_cli(&s(&["scan"])));
        assert!(is_cli(&s(&["run", "--yes"])));
        assert!(!is_cli(&s(&[])));
        assert!(!is_cli(&s(&["-psn_0_12345"])));
    }

    #[test]
    fn parses_flags() {
        assert_eq!(
            parse_args(&s(&["run", "--yes", "--config", "/tmp/c.toml"])).unwrap(),
            Args {
                command: Command::Run,
                config: Some(PathBuf::from("/tmp/c.toml")),
                yes: true
            }
        );
        assert!(parse_args(&s(&["scan", "--config"])).is_err());
        assert!(parse_args(&s(&["scan", "--force"])).is_err());
    }

    #[test]
    fn run_without_yes_is_refused() {
        assert_eq!(main(&s(&["run"])), 2);
    }

    #[test]
    fn formats_scan_with_total_leaving_out_ignored_items() {
        let scans = vec![
            TaskScan {
                task: "node_modules",
                result: Ok(vec![
                    Candidate {
                        path: PathBuf::from("/w/a/node_modules"),
                        bytes: 2_000_000_000,
                        reason: "untouched for 40 days".into(),
                        estimate: Estimate::Exact,
                        eligible_at: None,
                    },
                    Candidate {
                        path: PathBuf::from("/w/b/node_modules"),
                        bytes: 7_000_000_000,
                        reason: "untouched for 50 days".into(),
                        estimate: Estimate::Exact,
                        eligible_at: None,
                    },
                ]),
                ignored: [PathBuf::from("/w/b/node_modules")].into_iter().collect(),
                holds_ignored: Default::default(),
                notices: Vec::new(),
            },
            TaskScan {
                task: "command",
                result: Ok(vec![Candidate {
                    path: PathBuf::from("command: docker"),
                    bytes: 0,
                    reason: "will run".into(),
                    estimate: Estimate::Unknown,
                    eligible_at: None,
                }]),
                ignored: Default::default(),
                holds_ignored: Default::default(),
                notices: Vec::new(),
            },
            TaskScan {
                task: "cargo_clean",
                result: Ok(vec![]),
                ignored: Default::default(),
                holds_ignored: Default::default(),
                notices: Vec::new(),
            },
        ];
        let text = format_scan(
            "Startup disk",
            DiskSpace {
                free_bytes: 12_000_000_000,
                total_bytes: 994_000_000_000,
            },
            &scans,
        );
        assert_eq!(
            text,
            "Startup disk: 12 GB free (1%)\n  node_modules     2.0 GB  /w/a/node_modules  (untouched for 40 days)\n  node_modules     7.0 GB  /w/b/node_modules  (untouched for 50 days)  [ignored]\n  command         unknown  command: docker  (will run)\n  cargo_clean: nothing to remove\n  total: 2.0 GB\n"
        );
    }

    #[test]
    fn formats_run_with_stop_reason() {
        let run = VolumeRun {
            removed: vec![(
                "cargo_clean",
                Removed {
                    path: PathBuf::from("/w/r/target"),
                    bytes: 5_000_000_000,
                },
            )],
            failed: vec![],
            skipped: vec![(
                "node_modules",
                PathBuf::from("/w/k/node_modules"),
                "is ignored",
            )],
            stopped: Some("enough space is free".into()),
        };
        let text = format_run("X", &run);
        assert!(text.contains("removed  cargo_clean"));
        assert!(
            text.contains("skipped  node_modules  /w/k/node_modules: is ignored"),
            "{text}"
        );
        assert!(text.contains("stopped: enough space is free"));
        assert!(text.ends_with("freed: 5.0 GB\n"));
    }
}
