use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn probe(state: &Path, source: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_clave"))
        .arg("probe")
        .arg(state)
        .arg(source)
        .output()
        .unwrap()
}

fn success(run: Output) -> String {
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    String::from_utf8(run.stdout).unwrap()
}

// r[verify cli.probe] r[verify cli.initial] r[verify cli.output] r[verify function.tail]
#[test]
fn independent_invocations_restore_bindings_closures_and_the_prelude() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state with spaces");
    success(probe(&state, "(let times (fn (x) (* x factor)) factor 2)"));
    success(probe(&state, "(let factor 3)"));
    assert_eq!(success(probe(&state, "(times 7)")), "21\n");
    assert_eq!(success(probe(&state, "-1")), "-1\n");
    assert_eq!(
        success(probe(
            &state,
            include_str!("../../../examples/countdown.clave")
        )),
        "50005000\n"
    );
    assert_eq!(
        success(probe(&state, "(error \"sample\")")),
        "(error \"sample\")\n"
    );
}

// r[verify cli.abort] r[verify cli.form] r[verify cli.state] r[verify limits.evaluation-depth]
#[test]
fn failures_leave_state_intact_after_reload() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("db");
    assert!(!probe(&state, "missing").status.success());
    assert!(!state.exists());
    success(probe(&state, "(let loop (fn () (- 1 (loop))))"));
    let committed = fs::read(&state).unwrap();
    for (source, reason) in [
        ("", "form"),
        ("(let x 2) x", "form"),
        ("(loop)", "evaluation nesting limit exceeded"),
    ] {
        let out = probe(&state, source);
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        assert!(String::from_utf8_lossy(&out.stderr).contains(reason));
        assert_eq!(fs::read(&state).unwrap(), committed);
    }
    fs::write(&state, "(malformed)").unwrap();
    assert!(!probe(&state, "(let x 4)").status.success());
    assert_eq!(fs::read(&state).unwrap(), b"(malformed)");
}

// r[verify cli.state]
#[test]
fn collected_bindings_stay_absent_and_native_aliases_survive_shadowing() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    success(probe(&state, "(let product *)"));
    success(probe(&state, "(let * 23 clave-gc-keep '{product product})"));
    success(probe(&state, "(gc)"));
    assert_eq!(success(probe(&state, "(product 3 4)")), "12\n");
    assert!(!probe(&state, "*").status.success());
}

// r[verify cli.commit]
#[test]
fn overlapping_processes_keep_each_successful_update() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("counter");
    success(probe(&state, "0"));
    let workers: Vec<_> = (0..6)
        .map(|i| {
            Command::new(env!("CARGO_BIN_EXE_clave"))
                .arg("probe")
                .arg(&state)
                .arg(format!("(let x{i} {i})"))
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    for mut worker in workers {
        assert!(worker.wait().unwrap().success());
    }
    assert_eq!(
        success(probe(&state, "(list x0 x1 x2 x3 x4 x5)")),
        "(0 1 2 3 4 5)\n"
    );
}

#[test]
fn legacy_binding_locks_expire_and_lock_is_an_ordinary_name() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    fs::write(&state, "'{bindings {x 1} locks (x lock)}").unwrap();
    assert!(!probe(&state, "(lock x)").status.success());
    success(probe(&state, "(let x 2 lock (fn (v) v))"));
    assert_eq!(success(probe(&state, "(lock x)")), "2\n");
    assert!(!fs::read_to_string(state).unwrap().contains("locks"));
}

// r[verify server.revisions]
#[test]
fn exports_a_historical_revision_after_independent_writers() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("trial.redb");
    success(probe(&state, "(let x (fn (v) (* v 2)))"));
    success(probe(&state, "(let x 99)"));
    let original = fs::read(&state).unwrap();
    let stamp = state.metadata().unwrap().modified().unwrap();
    assert_eq!(success(probe(&state, "x")), "99\n");
    assert!(!probe(&state, "missing").status.success());
    assert_eq!(fs::read(&state).unwrap(), original);
    assert_eq!(state.metadata().unwrap().modified().unwrap(), stamp);
    let exported = success(
        Command::new(env!("CARGO_BIN_EXE_clave"))
            .arg("export")
            .arg(&state)
            .args(["--revision", "0"])
            .output()
            .unwrap(),
    );
    let independent = dir.path().join("old.clave");
    fs::write(&independent, exported).unwrap();
    assert_eq!(success(probe(&independent, "(x 21)")), "42\n");
    assert_eq!(success(probe(&state, "x")), "99\n");
}

// r[verify tui.inline-completion] r[verify prelude.skill] r[verify cli.inline-upgrade]
#[test]
fn upgrading_a_shortcut_registry_keeps_custom_values_and_installs_the_skill_form() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("upgrade.redb");
    // Remove the new names from the GC roots to reproduce the previous bundled state.
    success(probe(&state, "(let previous-keep clave-gc-keep)"));
    let legacy = r#"(let clave/human/shortcuts '{old "retained"}
        clave/human/inline-sexp-helper-completions (fn (form index) '(custom))
        clave-gc-keep (set previous-keep "state"
            (cons 'clave/human/shortcuts (filter (fn (name) (not (= name 'skill)))
                (get-or previous-keep "state" ())))))"#;
    success(probe(&state, &format!("(cond ({legacy} (gc)))")));
    assert_eq!(
        success(probe(
            &state,
            "(clave/human/inline-sexp-helper-completions '(a) 0)"
        )),
        "(custom)\n"
    );
    assert_eq!(
        success(probe(&state, "(clave/is-string (skill clave))")),
        "true\n"
    );
    success(probe(&state, "(gc)"));
    assert_eq!(
        success(probe(&state, "(get-or clave/human/shortcuts 'old false)")),
        "\"retained\"\n"
    );
}

// r[verify cli.inline-upgrade]
#[test]
fn previous_default_completion_helper_acquires_skill_descriptions_on_reload() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("completions.redb");
    let legacy = include_str!("../src/store/legacy-inline-helper.clave");
    success(probe(
        &state,
        &format!("(let clave/human/inline-sexp-helper-completions {legacy})"),
    ));
    let source = "(clave/human/inline-sexp-helper-completions '(skill cl) 1)";
    assert_eq!(
        success(probe(&state, source)).trim(),
        r#"((clave "info on the clave language"))"#
    );
}

// r[verify minds.set-model] r[verify cli.inline-upgrade]
#[test]
fn existing_mind_state_acquires_lexical_model_commands_and_dependent_completions() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("model-upgrade.redb");
    success(probe(
        &state,
        "(let id (mind/new) saved-registry clave-gc-keep)",
    ));
    let previous = include_str!("../src/store/skill-inline-helper.clave");
    let downgrade = format!(
        "(let clave/human/inline-sexp-helper-completions {previous} clave-gc-keep (set saved-registry \"state\" '(id minds skills mind/new mind/send clave/human/inline-sexp-helper-completions)))"
    );
    success(probe(&state, &format!("(cond ({downgrade} (gc)))")));
    assert_eq!(
        success(probe(&state, "(with-mind id (set-model 'test 'echo 'low))")).trim(),
        "(ok ())"
    );
    success(probe(&state, "(gc)"));
    assert_eq!(
        success(probe(&state, "(set-model 'test 'echo 'low)")).trim(),
        "(error \"no current mind\")"
    );
    assert!(
        success(probe(
            &state,
            "(clave/human/inline-sexp-helper-completions '(set-model test ec) 2)"
        ))
        .contains("echo")
    );
}

// r[verify minds.model-rank] r[verify cli.inline-upgrade]
#[test]
fn old_model_options_and_setter_upgrade_once_without_policing_custom_completion_data() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("ranked.redb");
    let options = include_str!("../src/store/legacy-model-options.clave");
    success(probe(&state, "(let saved-roots clave-gc-keep)"));
    success(probe(
        &state,
        &format!(
            r#"(cond ((let mind/model-options '{options}
            set-model (fn (provider model level) (error "no current mind"))
            clave-gc-keep (set saved-roots "state" (filter (fn (name) (not (= name 'mind/spawn))) (get-or saved-roots "state" ())))) (gc)))"#
        ),
    ));
    assert_eq!(
        success(probe(
            &state,
            "(get-or (get-or mind/model-options 'oai {}) 'gpt-5.4-2026-03-05 ())"
        ))
        .trim(),
        "(none low medium high xhigh)"
    );
    assert_eq!(
        success(probe(&state, "(clave/is-function mind/spawn)")).trim(),
        "true"
    );
    success(probe(
        &state,
        "(let mind/model-options '{test {custom (ultra)}})",
    ));
    assert_eq!(
        success(probe(&state, "(keys (get-or mind/model-options 'test {}))")).trim(),
        "(custom)"
    );
    success(probe(&state, "(let id (mind/new))"));
    assert_eq!(
        success(probe(&state, "(mind/set-model id 'test 'custom 'ultra)")).trim(),
        r#"(error "unsupported provider, model or thinking level")"#
    );
}

// r[verify minds.model-rank]
#[test]
fn explicit_versions_work_for_creation_selection_and_completion_after_reload() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("catalog.redb");
    success(probe(
        &state,
        r#"(let id (mind/new "kimi-k3.1-pro" "moonshot"))"#,
    ));
    assert!(success(probe(&state, "(get-or minds id ())")).contains("thinking_level low"));
    assert_eq!(
        success(probe(
            &state,
            "(mind/set-model id 'anthropic 'claude-opus-5 'high)"
        ))
        .trim(),
        "(ok ())"
    );
    assert_eq!(
        success(probe(
            &state,
            "(mind/set-model id 'anthropic 'opus-5 'high)"
        ))
        .trim(),
        "(error \"unsupported provider, model or thinking level\")"
    );
    success(probe(&state, "(gc)"));
    assert_eq!(
        success(probe(
            &state,
            "(clave/human/inline-sexp-helper-completions '(mind/spawn moonshot kimi-k3.1-pro ||) 3)"
        ))
        .trim(),
        "((low) (high) (max))"
    );
}
