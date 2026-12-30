//! The command line against a real `task` binary and a throwaway list: what
//! it refuses, and that what it refuses changes nothing.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct List(PathBuf);

impl List {
    /// `None` without Taskwarrior 3. The builder image the pre-push checks
    /// run in has it, so a skip there is a failure.
    fn new(name: &str) -> Option<List> {
        let three = Command::new("task")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.stdout.starts_with(b"3"));
        if !three {
            assert!(
                cfg!(windows) || std::env::var_os("LAMPROOM_BUILDER").is_none(),
                "the builder image needs Taskwarrior 3 for this test"
            );
            eprintln!("skipped: no Taskwarrior 3");
            return None;
        }
        let dir = std::env::temp_dir().join(format!("waybill-cli-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("data")).unwrap();
        std::fs::create_dir_all(dir.join("config")).unwrap();
        std::fs::write(
            dir.join("taskrc"),
            format!(
                "data.location={}\nuda.ref.type=string\nuda.resolution.type=string\n\
                 uda.dupof.type=string\nnews.version=3.5.0\n",
                dir.join("data").display()
            ),
        )
        .unwrap();
        let list = List(dir);
        list.config(&format!(
            "[task]\ncommand = \"task rc:{}\"\n[tags]\nhands = [\"nate\"]\n[theme]\nfrom = \"none\"\n",
            list.path("taskrc").display()
        ));
        Some(list)
    }

    fn path(&self, p: &str) -> PathBuf {
        self.0.join(p)
    }

    fn config(&self, text: &str) {
        std::fs::write(self.path("config/config.toml"), text).unwrap();
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_waybill"));
        c.args(args)
            .env("WAYBILL_CONFIG_DIR", self.path("config"))
            .env("WAYBILL_RUNTIME_DIR", self.path("run"))
            // Where a config that does not load would otherwise look.
            .env("HOME", &self.0)
            .env("TASKRC", self.path("taskrc"));
        c
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// What the command says as it refuses.
    fn refused(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(!out.status.success(), "{args:?} went through: {out:?}");
        String::from_utf8_lossy(&out.stderr).into_owned()
    }

    fn json(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.ok(args)).unwrap()
    }

    fn add(&self, title: &str, more: &[&str]) -> String {
        let mut args = vec!["add", "--json", "--project", "storefront"];
        args.extend(more);
        args.extend(["--", title]);
        self.json(&args)["uuid"].as_str().unwrap().to_string()
    }

    fn export(&self) -> Vec<Value> {
        let out = Command::new("task")
            .arg(format!("rc:{}", self.path("taskrc").display()))
            .args([
                "rc.verbose=nothing",
                "rc.gc=off",
                "rc.json.array=on",
                "export",
            ])
            .output()
            .unwrap();
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn task(&self, uuid: &str) -> Value {
        self.export()
            .into_iter()
            .find(|t| t["uuid"] == uuid)
            .unwrap()
    }
}

impl Drop for List {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_flag_it_does_not_know_changes_nothing() {
    let Some(list) = List::new("flags") else {
        return;
    };
    let uuid = list.add("Ship the cart", &[]);
    let before = list.export();
    for args in [
        vec!["next", "--peak"],
        vec!["next", "--dry-run"],
        vec!["next", "--demo"],
        vec!["done", &uuid, "--force"],
        vec!["visit", &uuid, "fixed", "--no-verify", "handling"],
        vec!["drop", &uuid, "--wont=later"],
        vec!["next", "--project", "--peek"],
        vec!["frobnicate"],
    ] {
        list.refused(&args);
    }
    // Asking for help is only that.
    for args in [
        vec!["next", "--help"],
        vec!["done", &uuid, "--help"],
        vec!["drop", &uuid, "-h"],
    ] {
        assert!(list.ok(&args).starts_with("waybill: a board"));
    }
    assert_eq!(list.export(), before);

    // A value can be written with =, and words after -- are only words.
    assert!(
        list.json(&["next", "--json", "--project=other"])["task"].is_null(),
        "--project=P is the filter"
    );
    let peek = list.json(&["next", "--json", "--peek"]);
    assert_eq!(peek["task"]["uuid"], uuid.as_str());
    assert_eq!(list.export(), before, "a peek changes nothing");
    list.ok(&["visit", &uuid, "--", "fixed the --force flag"]);
    assert_eq!(
        list.task(&uuid)["annotations"][0]["description"],
        "fixed the --force flag"
    );
}

#[test]
fn a_config_that_does_not_load_writes_nothing() {
    let Some(list) = List::new("config") else {
        return;
    };
    let uuid = list.add("Ship the cart", &["--tag", "nate"]);
    let before = list.export();
    for broken in [
        "[board]\nfullscren = true\n".as_bytes(),
        b"[task]\ncommand = \"\xff\"\n",
    ] {
        std::fs::write(list.path("config/config.toml"), broken).unwrap();
        for args in [
            vec!["next"],
            vec!["add", "--project", "x", "--", "Another"],
            vec!["done", &uuid],
            vec!["visit", &uuid, "hello"],
        ] {
            let said = list.refused(&args);
            assert!(said.contains("nothing was changed"), "{args:?}: {said}");
        }
        assert!(
            list.refused(&["serve", "--listen", "127.0.0.1:0"])
                .contains("nothing is served")
        );
        // Looking says why too: the defaults may name another list, and an
        // empty one there once made the lamp calm.
        assert!(list.refused(&["lanes"]).contains("did not load"));
    }
    assert_eq!(list.export(), before);
}

#[test]
fn what_fails_leaves_nothing_behind() {
    let Some(list) = List::new("halves") else {
        return;
    };
    let missing = list.path("missing.md");
    let missing = missing.to_str().unwrap();
    list.refused(&[
        "add",
        "--project",
        "x",
        "--note-file",
        missing,
        "--",
        "Half added",
    ]);
    list.refused(&["add", "--project", "my project", "--", "Half added"]);
    assert!(list.export().is_empty(), "no task without its note");
}

#[test]
fn an_ask_names_a_task_or_a_title() {
    let Some(list) = List::new("ask") else { return };
    let uuid = list.add("Pick the database", &[]);
    list.ok(&[
        "ask",
        &uuid[..8],
        "--pick",
        "Postgres",
        "--why",
        "we run it",
        "--option",
        "SQLite",
        "--",
        "Which one?",
    ]);
    assert_eq!(
        list.export().len(),
        1,
        "a question on a task files no other task"
    );
    let note = std::fs::read_to_string(list.path(&format!("data/notes/{uuid}.md"))).unwrap();
    assert!(note.contains("Which one?") && note.contains("- Postgres (pick)"));
    // A title may start like a uuid does.
    list.ok(&[
        "ask",
        "--project",
        "storefront",
        "--pick",
        "Red",
        "--why",
        "brand",
        "--option",
        "Blue",
        "--",
        "facade",
        "color",
    ]);
    assert!(
        list.export()
            .iter()
            .any(|t| t["description"] == "facade color")
    );
}

#[test]
fn the_protocol_from_the_command_line() {
    let Some(list) = List::new("protocol") else {
        return;
    };
    let uuid = list.add("Ship the cart", &["--note", "Carefully."]);
    let next = list.json(&["next", "--json"]);
    assert_eq!(
        (next["started"].as_bool(), &next["task"]["uuid"]),
        (Some(true), &uuid.clone().into())
    );
    assert!(list.ok(&["next"]).contains("Nothing is ready"));
    list.ok(&["done", &uuid, "shipped", "in", "a1b2c3d"]);
    let t = list.task(&uuid);
    assert_eq!(t["status"], "completed");
    assert_eq!(t["annotations"][0]["description"], "shipped in a1b2c3d");
    assert!(
        list.refused(&["start", &uuid])
            .contains("already closed as done")
    );

    // Everything that looks takes --json.
    for args in [
        vec!["lanes", "--json"],
        vec!["glance", "--json"],
        vec!["go", "--json", "storefront"],
        vec!["whoami", "--json"],
        vec!["lint", "--json"],
        vec!["show", &uuid, "--json"],
        vec!["find", "--json", "--all", "cart"],
        vec!["snapshot", "--json"],
    ] {
        list.json(&args);
    }
    list.add("No priority is fine", &["--force", "--tag", "odd"]);
    assert!(list.run(&["lint"]).status.success());
    assert!(!list.run(&["lint", "--strict"]).status.success());
    assert!(Path::new(&list.path("run/write.lock")).exists());
}

/// Makes a claim's process one that is gone.
fn end_session(list: &List, uuid: &str) {
    let path = list.path(&format!("run/claims/{uuid}.json"));
    let mut claim: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    claim["pid"] = i32::MAX.into();
    claim["born"] = 1.into();
    std::fs::write(path, claim.to_string()).unwrap();
}

#[test]
fn what_a_command_cannot_use_is_refused() {
    let Some(list) = List::new("extra") else {
        return;
    };
    let uuid = list.add("Alpha job", &[]);
    assert!(list.refused(&["next", "beta"]).contains("--project beta"));
    list.refused(&["start", &uuid, "abcdef12"]);
    list.refused(&["note", &uuid, "--append", "First.", "--append", "Second."]);
    let ask = [
        "--project",
        "storefront",
        "--pick",
        "A",
        "--option",
        "B",
        "--",
        "Which?",
    ];
    assert!(
        list.refused(&[&["ask", "abcdef12"], &ask[..]].concat())
            .contains("starts with abcdef12")
    );
    assert!(list.task(&uuid)["start"].is_null());
    assert!(!list.path(&format!("data/notes/{uuid}.md")).exists());
    assert_eq!(list.export().len(), 1);
}

#[test]
fn a_restarted_session_keeps_its_start_and_a_peek_stops_nothing() {
    let Some(list) = List::new("restarted") else {
        return;
    };
    let run = |session: &str, args: &[&str]| {
        let out = list
            .command(args)
            .env("WAYBILL_SESSION", session)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let uuid = list.add("Half built", &[]);
    run("one", &["start", &uuid]);
    end_session(&list, &uuid);
    assert!(!run("one", &["next", "--peek"]).contains("abandoned"));
    assert!(!run("one", &["next"]).contains("abandoned"));
    assert!(!list.task(&uuid)["start"].is_null());
    // Another session finds it abandoned, once that process is gone too.
    end_session(&list, &uuid);
    assert!(run("two", &["next", "--peek"]).contains("Would stop an abandoned start"));
    assert!(!list.task(&uuid)["start"].is_null());
    assert!(run("two", &["next"]).contains("Stopped an abandoned start"));
    assert!(list.task(&uuid)["start"].is_null());
}

#[test]
fn a_config_that_did_not_load_reads_no_list() {
    let Some(list) = List::new("unread") else {
        return;
    };
    let uuid = list.add("On the wrong list", &[]);
    list.config("[board]\nfullscren = true\n");
    for args in [
        &["show", &uuid][..],
        &["find", "wrong"],
        &["lint"],
        &["next", "--peek"],
        &["note", &uuid],
        &["lanes"],
        &["snapshot"],
    ] {
        assert!(list.refused(args).contains("did not load"), "{args:?}");
    }
}
