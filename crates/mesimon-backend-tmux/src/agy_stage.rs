//! Temporary input ownership of one fresh agy seat on the board server.
use super::*;

/// The constructor accepts only the daemon's generated hex launch and session names.
/// No user text is interpolated into a tmux command.
pub struct AgyStage {
    name: String,
    token: String,
    public: String,
}

impl AgyStage {
    pub fn new(token: &str, public: &str) -> Self {
        assert!(token.len() == 32 && public.len() == 16);
        assert!(token.bytes().chain(public.bytes()).all(|b| b.is_ascii_hexdigit()));
        Self { name: format!("msmn-init-{token}"), token: token.into(), public: public.into() }
    }

    pub fn spawn(&self, tm: &TmuxBackend, cwd: &Path, argv: &[String]) -> Result<String> {
        tm.spawn_named(&self.name, cwd, argv, Some((&self.token, &self.public)))
    }

    pub fn screen(&self, tm: &TmuxBackend) -> Result<InputScreen> {
        tm.capture_live_input_screen(&format!("={}:", self.name))
    }

    fn guarded(&self, tm: &TmuxBackend, name: &str, condition: &str, command: &str) -> Result<()> {
        let target = format!("={name}:");
        let owner = format!("#{{==:#{{@mesimon_launch}},{}}}", self.token);
        let birth = format!("#{{==:#{{@mesimon_birth}},{}}}", conf::PANE_KEY);
        let check = format!("#{{&&:{owner},#{{&&:{birth},{condition}}}}}");
        let result = tm.run(&[
            "if-shell",
            "-F",
            "-t",
            &target,
            &check,
            command,
            "display-message -p stale",
        ])?;
        anyhow::ensure!(result.trim().is_empty(), "staged pane changed");
        Ok(())
    }

    pub fn key(&self, tm: &TmuxBackend, key: RegistryKey) -> Result<()> {
        let t = format!("={}:", self.name);
        let key = match key {
            RegistryKey::List => "-l /mcp",
            RegistryKey::Enter => "Enter",
            RegistryKey::Close => "Escape",
            RegistryKey::Clear => "C-u",
        };
        self.guarded(
            tm,
            &self.name,
            "#{==:#{session_attached},0}",
            &format!("select-pane -e -t {t} ; send-keys -t {t} {key} ; select-pane -d -t {t}"),
        )
    }

    /// The ready composer is still private. Paste the editable title under
    /// the same birth guard as the registry keys, without an Enter.
    pub fn prefill(&self, tm: &TmuxBackend, title: &str) -> Result<()> {
        let buf = tm.load_paste_buffer(&self.name, &format!("{title} "))?;
        let t = format!("={}:", self.name);
        let command = format!(
            "select-pane -e -t {t} ; paste-buffer -p -d -b {buf} -t {t} ; select-pane -d -t {t}"
        );
        let result = self.guarded(tm, &self.name, "#{==:#{session_attached},0}", &command);
        if result.is_err() {
            let _ = tm.run(&["delete-buffer", "-b", &buf]);
        }
        result
    }

    pub fn publish(&self, tm: &TmuxBackend) -> Result<()> {
        let t = format!("={}:", self.public);
        let name = &self.name;
        let public = &self.public;
        let command = format!(
            "rename-session -t ={name} {public} ; set-hook -u -t {t} client-attached ;              set-hook -u -t {t} pane-died ; select-pane -e -t {t}"
        );
        self.guarded(tm, name, "1", &command)
    }

    /// Recover the private launch identity for a queued message that retained
    /// its original session. Both the recorded pane and tmux's birth marker
    /// must still identify the published pane.
    pub fn from_public(tm: &TmuxBackend, public: &str, pane: &str) -> Result<Self> {
        let target = format!("={public}:");
        let row = tm.run(&[
            "display-message",
            "-p",
            "-t",
            &target,
            &format!("{} #{{@mesimon_birth}} #{{@mesimon_launch}}", conf::PANE_KEY),
        ])?;
        let mut fields = row.split_whitespace();
        anyhow::ensure!(
            fields.next() == Some(pane) && fields.next() == Some(pane),
            "original pane changed"
        );
        let token = fields.next().unwrap_or_default();
        anyhow::ensure!(
            token.len() == 32 && token.bytes().all(|c| c.is_ascii_hexdigit()),
            "original launch unavailable"
        );
        Ok(Self::new(token, public))
    }

    pub fn public_screen(&self, tm: &TmuxBackend) -> Result<InputScreen> {
        tm.capture_input_screen(&format!("={}:", self.public))
    }

    /// Both writes bind to the originally marked pane. An attach or a pane
    /// switch between them revokes Enter. Words reach tmux only on stdin.
    pub fn deliver(&self, tm: &TmuxBackend, words: &str, submit: bool) -> Result<()> {
        self.deliver_checked(tm, words, submit, || Ok(()))
    }

    pub fn deliver_checked(
        &self,
        tm: &TmuxBackend,
        words: &str,
        submit: bool,
        mut permitted: impl FnMut() -> Result<()>,
    ) -> Result<()> {
        let buf = tm.load_paste_buffer(&self.public, words)?;
        let t = format!("={}:", self.public);
        let free =
            "#{&&:#{==:#{session_attached},0},#{&&:#{==:#{pane_in_mode},0},#{==:#{pane_dead},0}}}";
        let paste = format!("paste-buffer -p -d -b {buf} -t {t}");
        if let Err(error) = permitted().and_then(|()| self.guarded(tm, &self.public, free, &paste))
        {
            let _ = tm.run(&["delete-buffer", "-b", &buf]);
            return Err(error);
        }
        if submit {
            permitted()?;
            self.guarded(tm, &self.public, free, &format!("send-keys -t {t} Enter"))?;
        }
        Ok(())
    }

    pub fn published(&self, tm: &TmuxBackend) -> bool {
        self.guarded(tm, &self.public, "1", "display-message -p ''").is_ok()
    }

    pub fn discard_private(&self, tm: &TmuxBackend) {
        let _ = self.guarded(tm, &self.name, "1", &format!("kill-session -t ={}", self.name));
    }

    pub fn discard(&self, tm: &TmuxBackend) {
        for name in [&self.name, &self.public] {
            let _ = self.guarded(tm, name, "1", &format!("kill-session -t ={name}"));
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistryKey {
    List,
    Enter,
    Close,
    Clear,
}
