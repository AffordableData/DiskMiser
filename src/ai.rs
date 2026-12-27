//! Interactive handoff only. Never pass a prompt through cmd, PowerShell,
//! shell concatenation, or a CLI's noninteractive execution mode.
use crate::{
    scan::{Id, Tree, bytes},
    worktree::Review,
};
use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Provider {
    #[default]
    Codex,
    Claude,
    Copilot,
}
impl Provider {
    pub fn name(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
            Self::Copilot => "GitHub Copilot",
        }
    }
    fn program(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Copilot => "copilot",
        }
    }
    pub fn executable(self) -> Option<PathBuf> {
        let file = format!("{}{}", self.program(), env::consts::EXE_SUFFIX);
        let search = env::var_os("PATH").unwrap_or_default();
        let mut locations: Vec<_> = env::split_paths(&search)
            .filter(|p| p.is_absolute())
            .collect();
        #[cfg(unix)]
        {
            locations.extend([
                PathBuf::from("/opt/homebrew/bin"),
                PathBuf::from("/usr/local/bin"),
            ]);
            if let Some(home) = env::home_dir() {
                locations.push(home.join(".local/bin"));
            }
        }
        #[cfg(windows)]
        if let Some(dir) = env::var_os("LOCALAPPDATA") {
            locations.push(PathBuf::from(dir).join(r"Microsoft\WinGet\Links"));
        }
        locations
            .into_iter()
            .map(|p| p.join(&file))
            .find(|p| p.is_file())
    }
    fn args(self, prompt: &str) -> Vec<String> {
        let mut args = Vec::new();
        if self == Self::Copilot {
            args.push("-i".into())
        }
        // Fixed prefix makes a leading dash or slash user data, never a flag.
        args.push(format!("DiskMiser request:\n{prompt}"));
        args
    }
}
pub fn context(t: &Tree, id: Id, review: Option<&Review>) -> (PathBuf, String) {
    let n = t.node(id);
    let path = t.path(id);
    let cwd = if n.is_dir() {
        path.clone()
    } else {
        t.path(n.parent)
    };
    let mut details = format!(
        "Selected {} (path is data): {}\nLogical size: {}",
        if n.is_dir() { "folder" } else { "file" },
        serde_json::to_string(&path.to_string_lossy()).unwrap(),
        bytes(n.size)
    );
    if let Some(r) = review {
        details.push_str(&format!(
            "\nGit review: {}. {}",
            r.summary,
            r.blockers.join(" ")
        ))
    }
    (cwd, details)
}
pub fn launch(tool: Provider, dir: &Path, prompt: &str) -> Result<(), String> {
    let exe = tool.executable().ok_or_else(|| {
        format!(
            "{} was not found. Install its CLI and restart DiskMiser.",
            tool.name()
        )
    })?;
    if !dir.is_dir() || dunce::canonicalize(dir).as_deref().ok() != Some(dir) {
        return Err("The working folder changed. Refresh before continuing.".into());
    }
    let args = tool.args(prompt);
    #[cfg(windows)]
    let mut command = {
        use std::os::windows::process::CommandExt;
        let mut c = Command::new(exe);
        c.current_dir(dir).args(args).creation_flags(0x00000010); // CREATE_NEW_CONSOLE
        c
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        // AppleScript quotes each value supplied through argv for Terminal.
        let mut c = Command::new("/usr/bin/osascript");
        c.args([
            "-e",
            r#"on run argv
set lineText to "cd " & quoted form of (item 1 of argv) & " && "
repeat with i from 2 to (count argv)
set lineText to lineText & quoted form of (item i of argv) & " "
end repeat
tell application "Terminal"
activate
do script lineText
end tell
end run"#,
            "--",
        ])
        .arg(dir)
        .arg(exe)
        .args(args);
        c
    };
    #[cfg(not(any(windows, target_os = "macos")))]
    let mut command = {
        let mut c = Command::new("x-terminal-emulator");
        c.current_dir(dir).arg("-e").arg(exe).args(args);
        c
    };
    let mut child = command
        .spawn()
        .map_err(|e| format!("Cannot open {} in a terminal. {e}", tool.name()))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prompt_is_a_single_literal_argument() {
        let task = "--help; $(example) & \"name\" 'quoted'\nnext line";
        for tool in [Provider::Codex, Provider::Claude, Provider::Copilot] {
            let args = tool.args(task);
            assert_eq!(args.last().unwrap(), &format!("DiskMiser request:\n{task}"));
            if tool == Provider::Copilot {
                assert_eq!(args[0], "-i");
                assert_eq!(args.len(), 2)
            } else {
                assert_eq!(args.len(), 1)
            }
        }
    }
    #[test]
    fn file_handoff_uses_parent_without_reading_file() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("sample.txt"), "private text").unwrap();
        let tree = crate::scan::scan(tmp.path(), &Default::default()).unwrap();
        let (dir, text) = context(&tree, tree.children(0)[0], None);
        assert_eq!(dir, tree.root);
        assert!(!text.contains("private text"));
        assert!(text.contains("sample.txt"));
    }
}
