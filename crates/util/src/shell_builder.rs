use std::borrow::Cow;

use crate::shell::get_system_shell;
use crate::shell::{Shell, ShellKind, aros_quote, is_aros_shell};

/// AROS redirection of each command line's input to `NIL:`, placed after the
/// command name as AmigaDOS requires (`List <NIL: RAM:`).
fn aros_redirect_stdin_to_nil(command: &str) -> String {
    command
        .lines()
        .map(|line| {
            let trimmed = line.trim_start();
            if trimmed.is_empty() {
                return line.to_owned();
            }
            let indent = &line[..line.len() - trimmed.len()];
            match trimmed.split_once(char::is_whitespace) {
                Some((name, rest)) => format!("{indent}{name} <NIL: {rest}"),
                None => format!("{indent}{trimmed} <NIL:"),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// ShellBuilder is used to turn a user-requested task into a
/// program that can be executed by the shell.
pub struct ShellBuilder {
    /// The shell to run
    program: String,
    args: Vec<String>,
    interactive: bool,
    /// Whether to redirect stdin to /dev/null for the spawned command as a subshell.
    redirect_stdin: bool,
    substitute_variables: bool,
    kind: ShellKind,
}

impl ShellBuilder {
    /// Create a new ShellBuilder as configured.
    pub fn new(shell: &Shell, is_windows: bool) -> Self {
        let (program, args) = match shell {
            Shell::System => (get_system_shell(), Vec::new()),
            Shell::Program(shell) => (shell.clone(), Vec::new()),
            Shell::WithArguments { program, args, .. } => (program.clone(), args.clone()),
        };

        let kind = ShellKind::new(&program, is_windows);
        Self {
            program,
            args,
            interactive: true,
            kind,
            redirect_stdin: false,
            substitute_variables: true,
        }
    }
    pub fn non_interactive(mut self) -> Self {
        self.interactive = false;
        self
    }

    pub fn literal_args(mut self) -> Self {
        self.substitute_variables = false;
        self
    }

    /// Returns the label to show in the terminal tab
    pub fn command_label(&self, command_to_use_in_label: &str) -> String {
        if command_to_use_in_label.trim().is_empty() {
            self.program.clone()
        } else if is_aros_shell(&self.program) {
            format!("{} -c '{command_to_use_in_label}'", self.program)
        } else {
            match self.kind {
                ShellKind::PowerShell | ShellKind::Pwsh => {
                    format!("{} -C '{}'", self.program, command_to_use_in_label)
                }
                ShellKind::Cmd => {
                    format!("{} /C \"{}\"", self.program, command_to_use_in_label)
                }
                ShellKind::Posix
                | ShellKind::Nushell
                | ShellKind::Fish
                | ShellKind::Csh
                | ShellKind::Tcsh
                | ShellKind::Rc
                | ShellKind::Xonsh
                | ShellKind::Elvish => {
                    let interactivity = self.interactive.then_some("-i ").unwrap_or_default();
                    format!(
                        "{PROGRAM} {interactivity}-c '{command_to_use_in_label}'",
                        PROGRAM = self.program
                    )
                }
            }
        }
    }

    pub fn redirect_stdin_to_dev_null(mut self) -> Self {
        self.redirect_stdin = true;
        self
    }

    /// The AmigaDOS Shell form of a task: `Shell -c LINE`, where LINE is
    /// one AmigaDOS command line (no `-i`: the Shell knows no such option).
    /// Words are quoted the AmigaDOS way when `quote` is set, and input is
    /// redirected with `<NIL:` after the command name, where AmigaDOS
    /// expects redirections.
    fn build_aros(
        mut self,
        task_command: String,
        task_args: &[String],
        quote: bool,
    ) -> (String, Vec<String>) {
        let mut line = if quote && !task_args.is_empty() {
            aros_quote(&task_command).into_owned()
        } else {
            task_command
        };
        for arg in task_args {
            let arg = if self.substitute_variables {
                Cow::Owned(self.kind.to_shell_variable(arg))
            } else {
                Cow::Borrowed(arg.as_str())
            };
            line.push(' ');
            if quote {
                line.push_str(&aros_quote(&arg));
            } else {
                line.push_str(&arg);
            }
        }
        if self.redirect_stdin {
            line = aros_redirect_stdin_to_nil(&line);
        }
        self.args.extend(["-c".to_owned(), line]);
        (self.program, self.args)
    }

    /// Returns the program and arguments to run this task in a shell.
    pub fn build(
        mut self,
        task_command: Option<String>,
        task_args: &[String],
    ) -> (String, Vec<String>) {
        if is_aros_shell(&self.program)
            && let Some(task_command) = task_command
        {
            return self.build_aros(task_command, task_args, true);
        }
        if let Some(task_command) = task_command {
            let task_command = if !task_args.is_empty() {
                match self.kind.try_quote_prefix_aware(&task_command) {
                    Some(task_command) => task_command.into_owned(),
                    None => task_command,
                }
            } else {
                task_command
            };
            let mut combined_command = task_args.iter().fold(task_command, |mut command, arg| {
                command.push(' ');
                let shell_variable = if self.substitute_variables {
                    Cow::Owned(self.kind.to_shell_variable(arg))
                } else {
                    Cow::Borrowed(arg.as_str())
                };
                command.push_str(&match self.kind.try_quote(&shell_variable) {
                    Some(shell_variable) => shell_variable,
                    None => shell_variable,
                });
                command
            });
            if self.redirect_stdin {
                match self.kind {
                    ShellKind::Posix => {
                        // Perform the STDIN redirection prior to the actual
                        // command on a separate line, so that it is already
                        // active if the command contains a syntax error.
                        // Otherwise, with -i, dash will fall back to an
                        // interactive shell in this case.
                        combined_command.insert_str(0, "exec </dev/null\n");
                    }
                    ShellKind::Fish => {
                        combined_command.insert_str(0, "begin; ");
                        combined_command.push_str("; end </dev/null");
                    }
                    ShellKind::Nushell
                    | ShellKind::Csh
                    | ShellKind::Tcsh
                    | ShellKind::Rc
                    | ShellKind::Xonsh
                    | ShellKind::Elvish => {
                        combined_command.insert(0, '(');
                        combined_command.push_str("\n) </dev/null");
                    }
                    ShellKind::PowerShell | ShellKind::Pwsh => {
                        combined_command.insert_str(0, "$null | & {");
                        combined_command.push_str("}");
                    }
                    ShellKind::Cmd => {
                        combined_command.push_str("< NUL");
                    }
                }
            }

            self.args
                .extend(self.kind.args_for_shell(self.interactive, combined_command));
        }

        (self.program, self.args)
    }

    // This should not exist, but our task infra is broken beyond repair right now
    #[doc(hidden)]
    pub fn build_no_quote(
        mut self,
        task_command: Option<String>,
        task_args: &[String],
    ) -> (String, Vec<String>) {
        if is_aros_shell(&self.program)
            && let Some(task_command) = task_command
        {
            return self.build_aros(task_command, task_args, false);
        }
        if let Some(task_command) = task_command {
            let mut combined_command = task_args.iter().fold(task_command, |mut command, arg| {
                command.push(' ');
                command.push_str(&self.kind.to_shell_variable(arg));
                command
            });
            if self.redirect_stdin {
                match self.kind {
                    ShellKind::Posix => {
                        combined_command.insert_str(0, "exec </dev/null\n");
                    }
                    ShellKind::Fish => {
                        combined_command.insert_str(0, "begin; ");
                        combined_command.push_str("; end </dev/null");
                    }
                    ShellKind::Nushell
                    | ShellKind::Csh
                    | ShellKind::Tcsh
                    | ShellKind::Rc
                    | ShellKind::Xonsh
                    | ShellKind::Elvish => {
                        combined_command.insert(0, '(');
                        combined_command.push_str("\n) </dev/null");
                    }
                    ShellKind::PowerShell | ShellKind::Pwsh => {
                        combined_command.insert_str(0, "$null | & {");
                        combined_command.push_str("}");
                    }
                    ShellKind::Cmd => {
                        combined_command.push_str("< NUL");
                    }
                }
            }

            self.args
                .extend(self.kind.args_for_shell(self.interactive, combined_command));
        }

        (self.program, self.args)
    }

    /// Builds a `smol::process::Command` with the given task command and arguments.
    ///
    /// Prefer this over manually constructing a command with the output of `Self::build`,
    /// as this method handles `cmd` weirdness on windows correctly.
    pub fn build_smol_command(
        self,
        task_command: Option<String>,
        task_args: &[String],
    ) -> smol::process::Command {
        smol::process::Command::from(self.build_std_command(task_command, task_args))
    }

    /// Builds a `std::process::Command` with the given task command and arguments.
    ///
    /// Prefer this over manually constructing a command with the output of `Self::build`,
    /// as this method handles `cmd` weirdness on windows correctly.
    pub fn build_std_command(
        self,
        mut task_command: Option<String>,
        task_args: &[String],
    ) -> std::process::Command {
        #[cfg(windows)]
        let kind = self.kind;
        // A lone program name is quoted the AmigaDOS way for the AmigaDOS
        // Shell: POSIX quoting would put single quotes in its command line.
        if task_args.is_empty() && is_aros_shell(&self.program) {
            task_command = task_command.map(|cmd| aros_quote(&cmd).into_owned());
        } else if task_args.is_empty() {
            task_command = task_command
                .as_ref()
                .map(|cmd| self.kind.try_quote_prefix_aware(&cmd).map(Cow::into_owned))
                .unwrap_or(task_command);
        }
        let (program, args) = self.build(task_command, task_args);

        let mut child = crate::command::new_std_command(program);

        #[cfg(windows)]
        if kind == ShellKind::Cmd {
            use std::os::windows::process::CommandExt;

            for arg in args {
                child.raw_arg(arg);
            }
        } else {
            child.args(args);
        }

        #[cfg(not(windows))]
        child.args(args);

        child
    }

    pub fn kind(&self) -> ShellKind {
        self.kind
    }
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn aros_shell_task_forms() {
        let shell = Shell::Program("Shell".to_owned());
        let (program, args) = ShellBuilder::new(&shell, false)
            .build(Some("List".into()), &["RAM:My Dir".to_string(), "$HOME".to_string()]);
        assert_eq!(program, "Shell");
        assert_eq!(args, vec!["-c", "List \"RAM:My Dir\" $HOME"]);

        let (_, args) = ShellBuilder::new(&shell, false)
            .build_no_quote(Some("Echo".into()), &["a b".to_string()]);
        assert_eq!(args, vec!["-c", "Echo a b"]);

        let (_, args) = ShellBuilder::new(&shell, false)
            .non_interactive()
            .redirect_stdin_to_dev_null()
            .build(Some("Echo".into()), &["hello".to_string()]);
        assert_eq!(args, vec!["-c", "Echo <NIL: hello"]);

        let (_, args) = ShellBuilder::new(&shell, false)
            .redirect_stdin_to_dev_null()
            .build(Some("Version".into()), &[]);
        assert_eq!(args, vec!["-c", "Version <NIL:"]);

        let command = ShellBuilder::new(&shell, false)
            .build_std_command(Some("Work:My Tools/agent".into()), &[]);
        assert_eq!(command.get_program(), "Shell");
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            vec!["-c", "\"Work:My Tools/agent\""]
        );

        assert_eq!(
            ShellBuilder::new(&shell, false).command_label("List RAM:"),
            "Shell -c 'List RAM:'"
        );
        assert_eq!(crate::shell::aros_quote("a\"b*"), "\"a*\"b**\"");
        assert_eq!(crate::shell::aros_quote(""), "\"\"");
        assert!(crate::shell::is_aros_shell("shell"));
        assert!(!crate::shell::is_aros_shell("C:Shell"));
        assert!(!crate::shell::is_aros_shell("/bin/sh"));
    }

    #[test]
    fn test_nu_shell_variable_substitution() {
        let shell = Shell::Program("nu".to_owned());
        let shell_builder = ShellBuilder::new(&shell, false);

        let (program, args) = shell_builder.build(
            Some("echo".into()),
            &[
                "${hello}".to_string(),
                "$world".to_string(),
                "nothing".to_string(),
                "--$something".to_string(),
                "$".to_string(),
                "${test".to_string(),
            ],
        );

        assert_eq!(program, "nu");
        assert_eq!(
            args,
            vec![
                "-i",
                "-c",
                "echo '$env.hello' '$env.world' nothing '--($env.something)' '$' '${test'"
            ]
        );
    }

    #[test]
    fn test_literal_args_skip_variable_substitution() {
        let shell = Shell::Program("nu".to_owned());
        let (program, args) = ShellBuilder::new(&shell, false)
            .non_interactive()
            .literal_args()
            .build(
                Some("ssh".into()),
                &[
                    "host".to_string(),
                    "cd \"$HOME\"/project && exec \"$HOME\"/'a b' exec".to_string(),
                    "${braced}".to_string(),
                ],
            );

        assert_eq!(program, "nu");
        assert_eq!(
            args,
            vec![
                "-c",
                "ssh host \"cd \\\"$HOME\\\"/project && exec \\\"$HOME\\\"/'a b' exec\" '${braced}'"
            ]
        );
    }

    #[test]
    fn redirect_stdin_to_dev_null_precedence() {
        let shell = Shell::Program("nu".to_owned());
        let shell_builder = ShellBuilder::new(&shell, false);

        let (program, args) = shell_builder
            .redirect_stdin_to_dev_null()
            .build(Some("echo".into()), &["nothing".to_string()]);

        assert_eq!(program, "nu");
        assert_eq!(args, vec!["-i", "-c", "(echo nothing\n) </dev/null"]);
    }

    #[test]
    fn redirect_stdin_to_dev_null_fish() {
        let shell = Shell::Program("fish".to_owned());
        let shell_builder = ShellBuilder::new(&shell, false);

        let (program, args) = shell_builder
            .redirect_stdin_to_dev_null()
            .build(Some("echo".into()), &["test".to_string()]);

        assert_eq!(program, "fish");
        assert_eq!(args, vec!["-i", "-c", "begin; echo test; end </dev/null"]);
    }

    #[test]
    fn redirect_stdin_to_dev_null_preserves_heredoc() {
        let shell = Shell::Program("sh".to_owned());
        let shell_builder = ShellBuilder::new(&shell, false);

        let command = "cat <<EOF\nhello\nEOF";
        let (program, args) = shell_builder
            .redirect_stdin_to_dev_null()
            .build(Some(command.into()), &[]);

        assert_eq!(program, "sh");
        assert_eq!(
            args,
            vec!["-i", "-c", "exec </dev/null\ncat <<EOF\nhello\nEOF"]
        );
    }

    #[test]
    fn non_interactive_omits_interactive_flag() {
        // Headless hosts (e.g. the eval CLI) build the agent's shell command
        // non-interactively so it works without a controlling TTY.
        let shell = Shell::Program("sh".to_owned());
        let shell_builder = ShellBuilder::new(&shell, false).non_interactive();

        let (program, args) = shell_builder.build(Some("echo hello".into()), &[]);

        assert_eq!(program, "sh");
        assert_eq!(args, vec!["-c", "echo hello"]);
        assert!(
            !args.iter().any(|arg| arg == "-i"),
            "non-interactive shell command must not include `-i`"
        );
    }

    #[test]
    fn does_not_quote_sole_command_only() {
        let shell = Shell::Program("fish".to_owned());
        let shell_builder = ShellBuilder::new(&shell, false);

        let (program, args) = shell_builder.build(Some("echo".into()), &[]);

        assert_eq!(program, "fish");
        assert_eq!(args, vec!["-i", "-c", "echo"]);

        let shell = Shell::Program("fish".to_owned());
        let shell_builder = ShellBuilder::new(&shell, false);

        let (program, args) = shell_builder.build(Some("echo oo".into()), &[]);

        assert_eq!(program, "fish");
        assert_eq!(args, vec!["-i", "-c", "echo oo"]);
    }

    #[test]
    fn windows_powershell_preserves_spaced_arg_as_single_shell_argument() {
        let worktree_root = r"C:\worktrees\Godot Projects\sample-game";
        let shell = Shell::Program("powershell".to_owned());

        let (program, args) = ShellBuilder::new(&shell, true)
            .build(Some("echo".into()), &[worktree_root.to_string()]);

        assert_eq!(program, "powershell");
        assert_eq!(
            args,
            vec!["-C".to_string(), format!("echo '{worktree_root}'")]
        );
    }

    #[test]
    fn windows_cmd_preserves_spaced_arg_as_single_shell_argument() {
        let worktree_root = r"C:\worktrees\Godot Projects\sample-game";
        let shell = Shell::Program("cmd".to_owned());

        let (program, args) = ShellBuilder::new(&shell, true)
            .build(Some("echo".into()), &[worktree_root.to_string()]);

        assert_eq!(program, "cmd");
        assert_eq!(
            args,
            vec![
                "/S".to_string(),
                "/C".to_string(),
                format!("\"echo ^\"{worktree_root}^\"\""),
            ]
        );
    }
}
