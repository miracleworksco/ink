use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentChoice {
    Mock,
    Claude,
    Codex,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeChoice {
    #[default]
    Dark,
    Light,
}

impl ThemeChoice {
    fn parse(s: &str) -> Option<ThemeChoice> {
        match s {
            "dark" => Some(ThemeChoice::Dark),
            "light" => Some(ThemeChoice::Light),
            _ => None,
        }
    }

    pub fn other(self) -> ThemeChoice {
        match self {
            ThemeChoice::Dark => ThemeChoice::Light,
            ThemeChoice::Light => ThemeChoice::Dark,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub model: Option<PathBuf>,
    pub agent: AgentChoice,
    pub project: PathBuf,
    pub theme: ThemeChoice,
    pub cwd: PathBuf,
}

pub const USAGE: &str = "usage: ink-app [--mock-agent] [--agent claude|codex|mock] [--project DIR] [--theme dark|light] [MODEL.ink]";

impl Options {
    pub fn parse(args: impl IntoIterator<Item = String>, cwd: &Path, env_theme: Option<&str>) -> Result<Option<Options>, String> {
        let (mut model, mut agent, mut project) = (None, AgentChoice::Claude, None);
        let mut theme = None;
        let mut args = args.into_iter();
        while let Some(a) = args.next() {
            match a.as_str() {
                "--mock-agent" => agent = AgentChoice::Mock,
                "--agent" => {
                    agent = match args.next().as_deref() {
                        Some("claude") => AgentChoice::Claude,
                        Some("codex") => AgentChoice::Codex,
                        Some("mock") => AgentChoice::Mock,
                        other => return Err(format!("--agent takes claude, codex or mock, not {other:?}")),
                    }
                }
                "--theme" => {
                    let t = args.next();
                    theme = Some(t.as_deref().and_then(ThemeChoice::parse).ok_or_else(|| format!("--theme takes dark or light, not {t:?}"))?);
                }
                "--project" => project = Some(args.next().filter(|p| !p.is_empty() && !p.starts_with('-')).ok_or("--project takes a folder")?.into()),
                "-h" | "--help" => return Ok(None),
                f if f.starts_with('-') => return Err(format!("unknown flag {f}\n{USAGE}")),
                f if model.is_none() => model = Some(PathBuf::from(f)),
                f => return Err(format!("one model at a time ({f} too)\n{USAGE}")),
            }
        }
        let abs = |p: PathBuf| if p.is_absolute() { p } else { cwd.join(p) };
        let model = model.map(abs);
        let project = match (project, &model) {
            (Some(p), _) => abs(p),
            (None, Some(m)) => m.parent().map_or_else(|| cwd.to_path_buf(), Path::to_path_buf),
            (None, None) => cwd.to_path_buf(),
        };
        let theme = match (theme, env_theme.map(str::trim).filter(|t| !t.is_empty())) {
            (Some(t), _) => t,
            (None, Some(t)) => ThemeChoice::parse(t).ok_or_else(|| format!("INK_APP_THEME is dark or light, not {t:?}"))?,
            (None, None) => ThemeChoice::Dark,
        };
        Ok(Some(Options { model, agent, project, theme, cwd: cwd.to_path_buf() }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(a: &[&str]) -> Result<Options, String> {
        Options::parse(a.iter().map(|s| s.to_string()), Path::new("/work"), None).map(Option::unwrap)
    }

    #[test]
    fn a_file_opens_in_the_real_viewport_with_claude() {
        let o = parse(&["bots/arm.ink"]).unwrap();
        assert_eq!(o.model.as_deref(), Some(Path::new("/work/bots/arm.ink")));
        assert_eq!(o.agent, AgentChoice::Claude);
        assert_eq!(o.project, Path::new("/work/bots"), "the agents work where the model is");
    }

    #[test]
    fn no_file_is_the_empty_stage_working_where_started() {
        let o = parse(&[]).unwrap();
        assert_eq!((o.model, o.project, o.agent), (None, PathBuf::from("/work"), AgentChoice::Claude));
        let o = parse(&["--project", "p"]).unwrap();
        assert_eq!((o.project, o.cwd), (PathBuf::from("/work/p"), PathBuf::from("/work")), "relative to where it started, which is kept");
        assert!(parse(&["--demo"]).is_err(), "the made-up robot is gone");
    }

    #[test]
    fn agents_and_project() {
        let o = parse(&["--agent", "codex", "--project", "/p", "a.ink"]).unwrap();
        assert_eq!((o.agent, o.project), (AgentChoice::Codex, PathBuf::from("/p")));
        assert_eq!(parse(&["--mock-agent", "a.ink"]).unwrap().agent, AgentChoice::Mock);
        assert!(parse(&["--agent", "gpt"]).is_err());
        assert!(parse(&["--wat"]).is_err());
        assert!(parse(&["a.ink", "b.ink"]).is_err());
    }

    #[test]
    fn theme_from_flag_then_env_then_dark() {
        assert_eq!(parse(&["a.ink"]).unwrap().theme, ThemeChoice::Dark);
        assert_eq!(parse(&["--theme", "light", "a.ink"]).unwrap().theme, ThemeChoice::Light);
        assert!(parse(&["--theme", "blue"]).is_err());
        let env = |e: &str, a: &[&str]| Options::parse(a.iter().map(|s| s.to_string()), Path::new("/w"), Some(e)).map(|o| o.unwrap().theme);
        assert_eq!(env("light", &[]), Ok(ThemeChoice::Light));
        assert_eq!(env("light", &["--theme", "dark"]), Ok(ThemeChoice::Dark), "the flag wins");
        assert_eq!(env("", &[]), Ok(ThemeChoice::Dark));
        assert_eq!(env("sepia", &["--theme", "light"]), Ok(ThemeChoice::Light));
        assert!(env("sepia", &[]).is_err());
    }
}
