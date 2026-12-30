//! Clap renders help and validation failures before it returns a parsed command.
//! Select the same archive preference for those paths as for normal execution.
use super::Cli;
use ai_chat_sync::i18n::{self, Mode};
use clap::{
    Parser,
    error::{ContextKind as Key, ErrorKind},
};
use std::{
    ffi::OsString,
    io::{self, Write},
    path::PathBuf,
};

pub fn parse() -> Cli {
    let mut args: Vec<OsString> = std::env::args_os().collect();
    if cfg!(all(windows, feature = "gui")) && args.len() == 1 {
        args.push("ui".into());
    }
    let mut root = None;
    let mut mode = None;
    let mut globals = vec![&args[0]];
    let mut rest = Vec::new();
    let mut tokens = args[1..].iter().peekable();
    while let Some(arg) = tokens.next() {
        if arg == "--" {
            rest.push(arg);
            rest.extend(tokens);
            break;
        }
        let word = arg.to_str().unwrap_or_default();
        let (key, inline) = word
            .split_once('=')
            .map_or((word, None), |(k, v)| (k, Some(v)));
        if key == "--compact" {
            globals.push(arg);
        } else if matches!(key, "--root" | "--lang") {
            globals.push(arg);
            let value = if let Some(value) = inline {
                std::ffi::OsStr::new(value)
            } else if let Some(value) = tokens.next_if(|v| !v.as_encoded_bytes().starts_with(b"-"))
            {
                globals.push(value);
                value
            } else {
                continue; // Let clap report the missing value.
            };
            if key == "--root" {
                root = Some(PathBuf::from(value));
            } else {
                mode = value.to_str().and_then(|s| s.parse::<Mode>().ok());
            }
        } else {
            rest.push(arg);
        }
    }
    let root = root.unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".ai-chat-sync"));
    i18n::activate(&std::path::absolute(&root).unwrap_or(root), mode);

    // Clap's built-in 'help' treats everything after it as a command name.
    // Normalize only that invocation. Never reorder arguments for real commands.
    let help = rest.first().is_some_and(|s| *s == "help")
        || matches!(rest.as_slice(), [a, b, ..] if *a == "repo" && *b == "help");
    let parsed = if help {
        Cli::try_parse_from(globals.into_iter().chain(rest))
    } else {
        Cli::try_parse_from(&args)
    };
    match parsed {
        Ok(cli) => cli,
        Err(error) if i18n::is_zh() => exit_chinese(error),
        Err(error) => error.exit(),
    }
}

// Translate only clap's generated labels. All command and option descriptions
// come from their derive attributes, and user data never passes through here.
fn chinese_help(s: String) -> String {
    s.replace("Usage:", "用法：")
        .replace("Commands:", "命令：")
        .replace("Arguments:", "参数：")
        .replace("Options:", "选项：")
        .replace("[OPTIONS]", "[选项]")
        .replace("<COMMAND>", "<命令>")
        .replace("[COMMAND]", "[命令]")
        .replace("[default: ", "[默认值：")
        .replace("[possible values: ", "[可选值：")
        .replace(
            "Print this message or the help of the given subcommand(s)",
            "显示本页或指定子命令的帮助",
        )
        .replace("Print help for the subcommand(s)", "显示子命令帮助")
        .replace("Print help", "显示帮助")
        .replace("Print version", "显示版本")
}

fn exit_chinese(error: clap::Error) -> ! {
    let output = match error.kind() {
        ErrorKind::DisplayVersion => error.to_string(),
        ErrorKind::DisplayHelp | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => {
            chinese_help(error.to_string())
        }
        _ => diagnostic(&error),
    };
    if error.use_stderr() {
        let _ = io::stderr().write_all(output.as_bytes());
    } else {
        let _ = io::stdout().write_all(output.as_bytes());
    }
    std::process::exit(error.exit_code())
}

fn diagnostic(error: &clap::Error) -> String {
    let context = |key| error.get(key).map(ToString::to_string).unwrap_or_default();
    let arg = context(Key::InvalidArg);
    let detail = match error.kind() {
        ErrorKind::MissingRequiredArgument => format!("缺少必填参数 {arg}"),
        ErrorKind::MissingSubcommand => "请指定子命令".into(),
        ErrorKind::UnknownArgument => format!("无法识别参数 {arg}"),
        ErrorKind::InvalidSubcommand => {
            format!("无法识别子命令 {}", context(Key::InvalidSubcommand))
        }
        ErrorKind::ArgumentConflict => {
            let prior = context(Key::PriorArg);
            if prior == arg || prior.is_empty() {
                format!("参数 {arg} 不能重复指定")
            } else {
                format!("参数 {arg} 和 {prior} 不能同时使用")
            }
        }
        ErrorKind::InvalidValue | ErrorKind::ValueValidation => {
            if context(Key::InvalidValue).is_empty() {
                format!("请为参数 {arg} 指定值")
            } else {
                format!("参数 {arg} 的值无效")
            }
        }
        ErrorKind::TooFewValues | ErrorKind::TooManyValues | ErrorKind::WrongNumberOfValues => {
            format!("参数 {arg} 的值数量不正确")
        }
        ErrorKind::InvalidUtf8 => "参数必须是有效的 UTF-8 文本".into(),
        _ => "请检查命令和参数".into(),
    };
    let mut message = format!("错误：{detail}。\n");
    if let Some(choices) = error.get(Key::ValidValue) {
        message.push_str(&format!("可选值：{choices}\n"));
    } else if arg.contains("auto|zh|en") {
        message.push_str("可选值：auto（跟随系统）、zh（简体中文）、en（英文）\n");
    }
    if let Some(usage) = error.get(Key::Usage) {
        message.push_str(&format!("\n{}\n", chinese_help(usage.to_string())));
    }
    message.push_str("\n用 --help 查看帮助。\n");
    message
}
