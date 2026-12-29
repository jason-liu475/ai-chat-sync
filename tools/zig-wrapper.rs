//! Keep Cargo/cc-rs arguments (including spaces and @response files) intact on Windows.
//! Invoked by cross.ps1 under the filenames zig-cc.exe and zig-ar.exe.
use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    let archiver = env::current_exe().unwrap().file_stem().unwrap() == "zig-ar";
    let mut cmd = Command::new(env::var_os("CHAT_SYNC_ZIG").expect("missing Zig path"));
    let mut response = None;
    let args = env::args_os().skip(1);
    if archiver {
        cmd.arg("ar").args(args);
    } else {
        cmd.arg("cc")
            .arg("-target")
            .arg(env::var_os("CHAT_SYNC_TARGET").expect("missing Zig target"));
        // rustc and cc-rs can pass a second target or an SDK discovered on the host.
        // Zig ships its own libc headers and target library stubs.
        let mut skip = false;
        for a in args {
            if skip {
                skip = false;
                continue;
            }
            if a == "-isysroot" || a == "-target" || a == "--target" {
                skip = true;
                continue;
            }
            let s = a.to_string_lossy();
            // Long Rust link lines arrive as a GNU response file. Keep the single
            // argument per line escaping intact and never change the input file.
            if let Some(file) = s.strip_prefix('@')
                && env::var("CHAT_SYNC_TARGET").unwrap().contains("macos")
                && let Ok(text) = fs::read_to_string(file)
                && text.lines().any(|s| s.trim_matches('"') == "-liconv")
            {
                let output =
                    PathBuf::from(file).with_extension(format!("zig-{}.rsp", std::process::id()));
                let args = text
                    .lines()
                    .filter(|s| s.trim_matches('"') != "-liconv")
                    .collect::<Vec<_>>()
                    .join("\n");
                fs::write(&output, args).expect("write link response");
                cmd.arg(format!("@{}", output.display()));
                response = Some(output);
                continue;
            }
            // The Darwin libc bindings request iconv even without references.
            // Do not ask Zig for a missing SDK stub. Unresolved symbols still fail at link time.
            if a == "-liconv"
                || s.starts_with("--target=")
                || s.starts_with("-mmacosx-version-min=")
                || s.starts_with("--sysroot=")
            {
                continue;
            }
            cmd.arg(a);
        }
    }
    let status = cmd.status().expect("could not start zig");
    if let Some(file) = response {
        let _ = fs::remove_file(file);
    }
    std::process::exit(status.code().unwrap_or(1));
}
