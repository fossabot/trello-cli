//! Interactive input: stdin lines and hidden prompts.
//!
//! Prompts are allowed only when stdin is a terminal and `--no-input` is not
//! set (SPECIFICATION.md, "Command contract"). Explicit stdin reads such as
//! `--token-stdin` work either way.

use std::io::{self, BufRead, IsTerminal};

use crate::error::{CliError, ExitStatus, Result};
use crate::http::Secret;

/// Terminal and stdin access, replaceable in tests.
pub trait Console {
    /// Read one line from stdin, without its line ending. `None` at end of input.
    fn read_line(&mut self) -> io::Result<Option<String>>;
    /// Whether stdin is an interactive terminal.
    fn interactive(&self) -> bool;
    /// Show `prompt` and read a line without echo.
    fn prompt_hidden(&mut self, prompt: &str) -> io::Result<String>;
    /// Tell the user something on stderr.
    fn notify(&mut self, message: &str);
    /// Open `url` in the default browser without waiting for it.
    fn open_browser(&mut self, url: &str) -> io::Result<()>;
}

/// The process's stdin and terminal.
#[derive(Debug, Default)]
pub struct SystemConsole;

impl Console for SystemConsole {
    fn read_line(&mut self) -> io::Result<Option<String>> {
        let mut line = String::new();
        if io::stdin().lock().read_line(&mut line)? == 0 {
            return Ok(None);
        }
        Ok(Some(strip_line_ending(line)))
    }

    fn interactive(&self) -> bool {
        io::stdin().is_terminal()
    }

    fn prompt_hidden(&mut self, prompt: &str) -> io::Result<String> {
        rpassword::prompt_password(prompt)
    }

    fn notify(&mut self, message: &str) {
        eprintln!("{message}");
    }

    fn open_browser(&mut self, url: &str) -> io::Result<()> {
        open::that_detached(url)
    }
}

/// Fail with exit 2 unless a prompt can be shown: stdin must be a terminal
/// and `--no-input` unset. `hint` names the non-interactive alternative.
pub fn require_prompt(console: &dyn Console, no_input: bool, hint: &str) -> Result<()> {
    if no_input || !console.interactive() {
        return Err(
            CliError::usage("a token is required but prompts are disabled").with_note(hint),
        );
    }
    Ok(())
}

fn strip_line_ending(mut line: String) -> String {
    if line.ends_with('\n') {
        line.pop();
        if line.ends_with('\r') {
            line.pop();
        }
    }
    line
}

/// How the user supplies a token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenInput {
    /// Given on the command line.
    Argument(String),
    /// `--token-stdin`: one line from stdin.
    Stdin,
    /// A hidden prompt.
    Prompt,
}

/// Obtain a token. Empty input and a prompt that is disabled exit 2;
/// cancelling the prompt exits 130.
pub fn read_token(console: &mut dyn Console, input: &TokenInput, no_input: bool) -> Result<Secret> {
    let token = match input {
        TokenInput::Argument(token) => token.clone(),
        TokenInput::Stdin => console
            .read_line()
            .map_err(|error| {
                CliError::local("cannot read the token from stdin").with_source(error)
            })?
            .unwrap_or_default(),
        TokenInput::Prompt => {
            require_prompt(
                console,
                no_input,
                "pass --token-stdin and supply the token on stdin",
            )?;
            match console.prompt_hidden("Trello token: ") {
                Ok(token) => token,
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::Interrupted | io::ErrorKind::UnexpectedEof
                    ) =>
                {
                    return Err(CliError::new(ExitStatus::Cancelled, "cancelled"));
                }
                Err(error) => {
                    return Err(CliError::local("cannot read the token").with_source(error));
                }
            }
        }
    };
    let token = token.trim();
    if token.is_empty() {
        return Err(CliError::usage("the token must not be empty"));
    }
    Ok(Secret::new(token))
}

#[cfg(test)]
pub mod scripted {
    //! A console with scripted stdin and prompt answers.

    use std::collections::VecDeque;

    use super::*;

    #[derive(Debug, Default)]
    pub struct ScriptedConsole {
        pub stdin: VecDeque<String>,
        pub interactive: bool,
        pub answers: VecDeque<io::Result<String>>,
        pub prompts: Vec<String>,
        /// Messages written to stderr.
        pub messages: Vec<String>,
        /// URLs the browser was asked to open.
        pub opened: Vec<String>,
        /// Make opening a browser fail.
        pub no_browser_available: bool,
    }

    impl ScriptedConsole {
        pub fn stdin(lines: &[&str]) -> Self {
            Self {
                stdin: lines.iter().map(|l| (*l).to_owned()).collect(),
                ..Self::default()
            }
        }

        pub fn terminal(answer: io::Result<String>) -> Self {
            Self {
                interactive: true,
                answers: VecDeque::from([answer]),
                ..Self::default()
            }
        }
    }

    impl Console for ScriptedConsole {
        fn read_line(&mut self) -> io::Result<Option<String>> {
            Ok(self.stdin.pop_front())
        }

        fn interactive(&self) -> bool {
            self.interactive
        }

        fn prompt_hidden(&mut self, prompt: &str) -> io::Result<String> {
            self.prompts.push(prompt.to_owned());
            self.answers
                .pop_front()
                .unwrap_or_else(|| Err(io::ErrorKind::UnexpectedEof.into()))
        }

        fn notify(&mut self, message: &str) {
            self.messages.push(message.to_owned());
        }

        fn open_browser(&mut self, url: &str) -> io::Result<()> {
            self.opened.push(url.to_owned());
            if self.no_browser_available {
                return Err(io::ErrorKind::NotFound.into());
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::scripted::ScriptedConsole;
    use super::*;

    #[test]
    fn line_endings_are_stripped() {
        assert_eq!(strip_line_ending("t\r\n".into()), "t");
        assert_eq!(strip_line_ending("t\n".into()), "t");
        assert_eq!(strip_line_ending("t".into()), "t");
    }

    #[test]
    fn stdin_token_reads_one_line() {
        let mut console = ScriptedConsole::stdin(&["tok", "ignored"]);
        let token = read_token(&mut console, &TokenInput::Stdin, true).unwrap();
        assert_eq!(token.expose(), "tok");
        assert_eq!(console.stdin.len(), 1);
    }

    #[test]
    fn empty_explicit_input_exits_2() {
        for (mut console, input) in [
            (ScriptedConsole::stdin(&[]), TokenInput::Stdin),
            (ScriptedConsole::stdin(&[""]), TokenInput::Stdin),
            (
                ScriptedConsole::default(),
                TokenInput::Argument("  ".into()),
            ),
            (
                ScriptedConsole::terminal(Ok(String::new())),
                TokenInput::Prompt,
            ),
        ] {
            let error = read_token(&mut console, &input, false).unwrap_err();
            assert_eq!(error.status(), ExitStatus::Usage, "{input:?}");
        }
    }

    #[test]
    fn prompt_is_hidden_and_used_when_interactive() {
        let mut console = ScriptedConsole::terminal(Ok("secret".into()));
        let token = read_token(&mut console, &TokenInput::Prompt, false).unwrap();
        assert_eq!(token.expose(), "secret");
        assert_eq!(console.prompts, ["Trello token: "]);
    }

    #[test]
    fn disabled_prompt_exits_2_without_prompting() {
        let mut no_input = ScriptedConsole::terminal(Ok("secret".into()));
        let error = read_token(&mut no_input, &TokenInput::Prompt, true).unwrap_err();
        assert_eq!(error.status(), ExitStatus::Usage);
        assert!(no_input.prompts.is_empty());

        let mut redirected = ScriptedConsole::default();
        let error = read_token(&mut redirected, &TokenInput::Prompt, false).unwrap_err();
        assert_eq!(error.status(), ExitStatus::Usage);
        assert!(error.to_string().contains("--token-stdin"), "{error}");
    }

    #[test]
    fn cancelled_prompt_exits_130() {
        for kind in [io::ErrorKind::Interrupted, io::ErrorKind::UnexpectedEof] {
            let mut console = ScriptedConsole::terminal(Err(kind.into()));
            let error = read_token(&mut console, &TokenInput::Prompt, false).unwrap_err();
            assert_eq!(error.status(), ExitStatus::Cancelled, "{kind:?}");
        }
    }
}
