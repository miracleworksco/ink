use super::*;

#[test]
fn the_real_ink_draws_the_beams_load_before_its_reactions() {
    let Some(ink) = crate::live_agent::find_ink_for_solve() else {
        eprintln!("no solve-capable ink CLI built: skipped");
        return;
    };
    let beam = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../sim/examples/beam.ink");
    // A private cache, so the first run is cold (nothing of the beam's solve held) and the second warm.
    let dir = std::env::temp_dir().join(format!("ink-forces-real-{}-{:?}", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let wrapped = dir.join("ink");
    let cache = dir.join("cache");
    write_script(&wrapped, &format!("#!/bin/sh\nXDG_CACHE_HOME='{}' exec '{}' \"$@\"\n", cache.display(), ink.display()));
    let Some(cold) = loads_then_reactions(&wrapped, &beam, Duration::from_secs(300)) else {
        let _ = std::fs::remove_dir_all(&dir);
        return;
    };
    if cold.is_none() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let dirs: Vec<PathBuf> = ink_viewport::ink_open::import_root(&beam).into_iter().collect();
        match rt.block_on(run_ink_solve_importing(&wrapped, &beam, "press", Stage::Setup, None, &dirs, TIMEOUT)).unwrap() {
            Err(e) if setup_refused(&e) => {
                eprintln!("this ink refuses --setup ({e}): solved whole");
                let _ = std::fs::remove_dir_all(&dir);
                return;
            }
            other => panic!("cold: the load was not drawn before the reactions, though ink set the study up: {other:?}"),
        }
    }
    // Warm: ink now holds the beam's solve. An ink that answers a setup with a held solve's reactions
    // draws all at once; an older one (on $PATH, not built from this tree: the simulation packages test
    // the one that is) sets the study up again, and the app draws the loads first as cold.
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let dirs: Vec<PathBuf> = ink_viewport::ink_open::import_root(&beam).into_iter().collect();
    let setup = rt.block_on(run_ink_solve_importing(&wrapped, &beam, "press", Stage::Setup, None, &dirs, TIMEOUT)).unwrap().unwrap();
    if setup.reactions != Reactions::Solved {
        eprintln!("this ink's --setup does not answer a held solve's reactions: warm not checked");
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    let warm = loads_then_reactions(&wrapped, &beam, Duration::from_secs(300)).expect("the same ink");
    assert_eq!(warm, None, "warm: the held solve's reactions came with its loads");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Written by a child shell so this process holds no open write fd (avoids ETXTBSY).
fn write_script(path: &Path, script: &str) {
    use std::io::Write as _;
    let mut sh = std::process::Command::new("/bin/sh").args(["-c", "cat > \"$0\" && chmod 755 \"$0\""]).arg(path).stdin(std::process::Stdio::piped()).spawn().unwrap();
    sh.stdin.take().unwrap().write_all(script.as_bytes()).unwrap();
    assert!(sh.wait().unwrap().success());
}

fn fake_ink(path: &Path, old: bool) {
    let setup = if old {
        r#"printf '{"ok":false,"error":{"message":"unknown option --setup for '\''solve'\''","hint":"'\''solve'\'' takes --compact --study --t"}}'; exit 2"#
    } else {
        r#"printf '{"ok":true,"setup_only":true,"study":"%s","loads":[{"name":"hand","total":[0,0,-1000],"kind":"force","landed":{"at":[100,0,0]}}],"fixes":[{"name":"pin","dofs":["x","y","z"],"landed":{"at":[0,0,-5]}},{"name":"roller","dofs":["z"],"landed":{"at":[200,0,-5]}}]}' "$study"; exit 0"#
    };
    let script = format!(
        r#"#!/bin/sh
study=; setup=
for a in "$@"; do case "$a" in --setup) setup=1;; --study=*) study="${{a#--study=}}";; esac; done
if [ -n "$setup" ]; then {setup}; fi
printf '{{"ok":true,"study":"%s","loads":[{{"name":"hand","total":[0,0,-1000],"kind":"force","landed":{{"at":[100,0,0]}}}}],"reactions":[{{"name":"pin","total":[0,0,500],"landed":{{"at":[0,0,-5]}}}},{{"name":"roller","total":[0,0,500],"landed":{{"at":[200,0,-5]}}}}]}}' "$study"
"#
    );
    write_script(path, &script);
}

fn loads_then_reactions(ink: &Path, model: &Path, most: Duration) -> Option<Option<Duration>> {
    let mut f = Forces::new(Some(ink.to_path_buf()));
    f.shown(model, None, None, written(model));
    f.set_on(true);
    let t = Instant::now();
    let (mut loads_at, mut whole_at) = (None, None);
    while t.elapsed() < most && whole_at.is_none() {
        f.poll(None);
        match f.overlay(None).unwrap().status {
            ForceStatus::Computing => {}
            ForceStatus::LoadsOnly => {
                loads_at.get_or_insert(t.elapsed());
            }
            _ => whole_at = Some(t.elapsed()),
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let o = f.overlay(None).unwrap();
    if o.notes.iter().any(|n| n.contains("upgrade ink")) {
        eprintln!("an ink with no sources: skipped ({:?})", o.notes);
        return None;
    }
    assert_eq!(o.status, ForceStatus::Shown, "{o:?}");
    let got: Vec<(&str, ForceKind)> = o.arrows.iter().map(|a| (a.name.as_str(), a.kind)).collect();
    assert_eq!(got, [("hand", ForceKind::Applied), ("pin", ForceKind::Reaction), ("roller", ForceKind::Reaction)]);
    let whole_at = whole_at.unwrap();
    if let Some(loads_at) = loads_at {
        eprintln!("{}: the load drawn after {loads_at:.2?}, the reactions after {whole_at:.2?}", model.display());
        assert!(loads_at < whole_at);
    }
    Some(loads_at)
}

#[test]
fn an_ink_with_no_setup_still_draws_the_beam_whole() {
    let dir = std::env::temp_dir().join(format!("ink-app-forces-old-ink-{}", std::process::id()));
    let m = model(&dir, "beam.ink", "(study press (shape x))");
    let ink = dir.join("ink");
    fake_ink(&ink, true);
    assert_eq!(loads_then_reactions(&ink, &m, SOON), Some(None), "solved whole: no load drawn alone");
    fake_ink(&ink, false);
    assert!(loads_then_reactions(&ink, &m, SOON).is_some_and(|l| l.is_some()), "the load drawn first");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_ink_replaced_at_the_same_path_is_asked_for_a_setup_again() {
    let dir = std::env::temp_dir().join(format!("ink-app-forces-upgraded-ink-{}", std::process::id()));
    let m = model(&dir, "a.ink", "(study press (shape x))\n(study twist (shape x))");
    let ink = dir.join("ink");
    fake_ink(&ink, true);
    let mut f = Forces::new(Some(ink.clone()));
    f.shown(&m, None, None, written(&m));
    f.set_on(true);
    assert_eq!(f.running(), Some(Stage::Setup));
    assert!(wait(&mut f));
    assert_eq!(f.running(), Some(Stage::Solve), "refused: solved whole");
    assert!(wait(&mut f));
    assert_eq!(f.overlay(None).unwrap().status, ForceStatus::Shown);
    fake_ink(&ink, false);
    f.choose("twist").unwrap();
    assert_eq!(f.running(), Some(Stage::Setup), "the new ink is asked for a setup");
    assert!(wait(&mut f));
    assert_eq!(f.overlay(None).unwrap().status, ForceStatus::LoadsOnly);
    assert!(wait(&mut f));
    assert_eq!((f.overlay(None).unwrap().status, f.arrows(None).len()), (ForceStatus::Shown, 3));
    let _ = std::fs::remove_dir_all(&dir);
}
