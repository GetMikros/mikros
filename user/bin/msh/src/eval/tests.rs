use super::*;
use crate::ast::Thing;
use crate::edit::complete::{Request, Sources};
use crate::jobs::Ended;
use crate::parse::parse;
use std::collections::BTreeMap;

/// A program: its arguments and input give its exit status and output.
type Behaviour = fn(&[String], &[u8]) -> (i32, Vec<u8>);

/// A system in memory.
#[derive(Default)]
pub(crate) struct Fake {
    cwd: String,
    folders: BTreeMap<String, Vec<(String, bool)>>,
    files: BTreeMap<String, String>,
    programs: BTreeMap<String, Behaviour>,

    output: Vec<u8>,
    errors: Vec<u8>,
    runs: Vec<Run>,
    resumed: Vec<(String, bool)>,
    killed: Vec<(String, i32)>,
    /// How often the system's things were listed.
    listed: std::cell::Cell<usize>,
}

impl glob::Folders for Fake {
    fn entries(&self, path: &str) -> Option<Vec<(String, bool)>> {
        self.folders.get(path).cloned()
    }
}

impl System for Fake {
    fn current_dir(&self) -> String {
        self.cwd.clone()
    }

    fn set_current_dir(&mut self, path: &str) -> Result<(), String> {
        match self.folders.contains_key(path) {
            true => {
                self.cwd = path.into();
                Ok(())
            }
            false => Err(format!("{path}: no such folder")),
        }
    }

    fn write_file(&mut self, path: &str, bytes: &[u8], append: bool) -> Result<(), String> {
        let file = self.files.entry(path.into()).or_default();
        if !append {
            file.clear();
        }
        file.push_str(&String::from_utf8_lossy(bytes));
        Ok(())
    }

    fn read_file(&self, path: &str) -> Result<String, String> {
        self.files
            .get(path)
            .cloned()
            .ok_or_else(|| format!("{path}: not found"))
    }

    fn home_of(&self, name: &str) -> Option<String> {
        (name == "bob").then(|| "/Users/bob".into())
    }
    fn executable(&self, path: &str) -> Option<bool> {
        match self.programs.contains_key(path) {
            true => Some(true),
            false => self.files.contains_key(path).then_some(false),
        }
    }

    fn run(&mut self, run: Run) -> Result<Ran, String> {
        self.runs.push(run.clone());
        // A program that would not end in time.
        if run.deadline.is_some() && run.programs.iter().any(|p| p.path == "/bin/slow") {
            return Err("took longer than completion allows".into());
        }
        let mut data = match run.input {
            Input::Inherit => Vec::new(),
            Input::Bytes(b) => b,
        };

        let mut ended = Vec::new();
        for program in &run.programs {
            let behaviour = self.programs[&program.path];
            let (status, output) = behaviour(&program.args, &data);
            ended.push(Ended::Exited(status));
            data = output;
        }

        if run.capture {
            return Ok(Ran {
                ended,
                output: data,
            });
        }
        self.output.extend(data);
        Ok(Ran {
            ended,
            output: Vec::new(),
        })
    }

    fn jobs(&mut self) -> Vec<String> {
        vec![format!("[1]+  {:<24}sleep 9", "Stopped")]
    }
    fn resume(&mut self, id: &str, foreground: bool) -> Result<Ran, String> {
        self.resumed.push((id.into(), foreground));
        Ok(Ran {
            ended: vec![Ended::Exited(if foreground { 3 } else { 0 })],
            output: Vec::new(),
        })
    }

    fn kill(&mut self, target: &str, signal: i32) -> Result<(), String> {
        self.killed.push((target.into(), signal));
        Ok(())
    }

    fn exec(&mut self, program: Program) -> String {
        format!("{} cannot replace a test", program.path)
    }
    fn write(&mut self, stream: Stream, bytes: &[u8]) {
        match stream {
            Stream::Output => self.output.extend_from_slice(bytes),
            Stream::Error => self.errors.extend_from_slice(bytes),
        }
    }

    fn things(&self, thing: Thing) -> Vec<String> {
        self.listed.set(self.listed.get() + 1);
        match thing {
            Thing::Service => vec!["logsvc".into(), "termsvc".into()],
            _ => Vec::new(),
        }
    }
}

pub(crate) fn shell() -> Shell<Fake> {
    let mut fake = Fake {
        cwd: "/home/ada".into(),
        ..Fake::default()
    };
    fake.folders.insert("/home/ada".into(), vec![]);
    fake.folders.insert("/tmp".into(), vec![]);

    fake.folders.insert(
        ".".into(),
        vec![
            ("a.txt".into(), false),
            ("b.txt".into(), false),
            ("c.md".into(), false),
        ],
    );

    let programs: [(&str, Behaviour); 4] = [
        ("/bin/echo", |args, _| {
            (0, format!("{}\n", args[1..].join(" ")).into_bytes())
        }),
        ("/bin/cat", |_, input| (0, input.to_vec())),
        ("/bin/false", |_, _| (1, Vec::new())),
        ("/bin/shout", |_, input| {
            (
                0,
                String::from_utf8_lossy(input).to_uppercase().into_bytes(),
            )
        }),
    ];

    for (path, behaviour) in programs {
        fake.programs.insert(path.into(), behaviour);
    }
    Shell::new(
        fake,
        [
            ("PATH".into(), "/bin:/usr/bin".into()),
            ("HOME".into(), "/home/ada".into()),
        ],
    )
}

/// Runs `source` and gives what it wrote, or its error.
pub(crate) fn run(shell: &mut Shell<Fake>, source: &str) -> Result<String, Flow> {
    let block = parse(source).unwrap_or_else(|e| panic!("{source:?}: {e}"));
    let before = shell.system.output.len();
    shell.top(&block)?;
    Ok(String::from_utf8_lossy(&shell.system.output[before..]).into_owned())
}

pub(crate) fn ok(source: &str) -> String {
    run(&mut shell(), source).unwrap_or_else(|e| panic!("{source:?}: {e:?}"))
}

fn error(source: &str) -> Failure {
    match run(&mut shell(), source) {
        Err(Flow::Error(f)) => f,
        other => panic!("{source:?}: {other:?}"),
    }
}

#[test]
fn sets_reads_and_changes_variables() {
    assert_eq!(ok("let n = 2\nn = $n * 3\nprint $n"), "6\n");
    assert_eq!(ok("let l = [1]\nl += 2\nprint $l"), "1\n2\n");
    assert_eq!(ok("let s = 'a'\ns += 'b'\nprint $s"), "ab\n");
    assert_eq!(error("print $nope").message, "`$nope` is not set");
    assert!(error("nope = 1").message.contains("`let` creates it"));
    assert_eq!(ok("print ($nope ?? 'default')"), "default\n");
    assert_eq!(ok("let r = {a: {b: [7 8]}}\nprint $r.a.b.1"), "8\n");
}

#[test]
fn removes_from_lists_and_assigns_to_items_and_fields() {
    assert_eq!(ok("let l = [1 2 1 3]\nl -= 1\nprint $l"), "2\n3\n");
    assert_eq!(ok("let l = [a b]\nl.1 = 'x'\nprint $l"), "a\nx\n");
    let cfg = "let cfg = {servers: [{port: 1, tags: [a b]}]}\n";
    let out = |source: &str| ok(&format!("{cfg}{source}"));

    assert_eq!(
        out("cfg.servers.0.port = 80\nprint $cfg.servers.0.port"),
        "80\n"
    );
    assert_eq!(
        out("cfg.servers.0.tags += 'c'\ncfg.servers.0.tags -= 'a'\nprint $cfg.servers.0.tags"),
        "b\nc\n"
    );
    // `=` adds a field that a record lacks.
    assert_eq!(out("cfg.name = 'x'\nprint $cfg.name"), "x\n");

    let mut s = shell();
    run(&mut s, "env.PATH.0 = '/opt/bin'\nenv.PATH -= '/usr/bin'").unwrap();
    assert_eq!(run(&mut s, "print $env.PATH").unwrap(), "/opt/bin\n");
    let failure = |source: &str| error(&format!("{cfg}{source}")).message;
    assert_eq!(failure("cfg.servers.5 = 1"), "the list has no item 5");
    assert_eq!(failure("cfg.servers.0.port.x = 1"), "a int has no fields");
    assert_eq!(failure("cfg.a.b = 1"), "the record has no field `a`");
    assert_eq!(failure("cfg.a += 1"), "the record has no field `a`");

    assert_eq!(
        failure("let s = 'ab'\ns -= 'b'"),
        "`-=` removes from a list, not a string"
    );
    assert_eq!(
        failure("nope.a = 1"),
        "`$nope` is not set; `let` creates it"
    );
}

#[test]
fn keeps_the_last_declaration_of_each_command() {
    let mut s = shell();
    run(
        &mut s,
        "extern ls(--long: bool)\nextern ls(--all: bool)\nextern git push(--force: bool)",
    )
    .unwrap();
    let ls = s.declaration("ls", &[]).unwrap();
    assert_eq!(ls.options[0].long.as_deref(), Some("all"));

    // A command declared only through a subcommand takes nothing itself.
    let git = s.declaration("git", &[]).unwrap();
    assert!(git.options.is_empty() && git.positional.is_empty());
    assert!(s.declaration("tig", &[]).is_none());
    assert_eq!(
        s.declaration("git", &["push".into()]).unwrap().options[0]
            .long
            .as_deref(),
        Some("force")
    );
}

#[test]
fn declares_built_ins_and_runs_declarations_files_once() {
    let mut s = shell();
    let cd = s.declaration("cd", &[]).unwrap();
    assert_eq!(cd.positional[0].kind, ParamType::Folder);
    assert!(s.declaration("kill", &[]).is_some() && s.declaration("print", &[]).is_some());
    s.system.files.insert(
        "/home/ada/.msh/completions/git.msh".into(),
        "extern git push(--force: bool)\nprint noise".into(),
    );

    s.system.files.insert(
        "/system/share/msh/completions/git.msh".into(),
        "extern git pull(--rebase: bool)".into(),
    );
    s.system.files.insert(
        "/system/share/msh/completions/tool.msh".into(),
        "extern tool(--x: bool)".into(),
    );
    s.load_declarations("git");
    s.load_declarations("tool");

    // The user's file is taken instead of the system's, and what it
    // writes is dropped.
    assert!(s.declaration("git", &["push".into()]).is_some());
    assert!(s.declaration("git", &["pull".into()]).is_none());
    assert!(s.declaration("tool", &[]).is_some());
    assert!(s.system.output.is_empty());
    // A file is run once.
    s.system.files.insert(
        "/home/ada/.msh/completions/git.msh".into(),
        "extern git push(--all: bool)".into(),
    );

    s.load_declarations("git");
    assert_eq!(
        s.declaration("git", &["push".into()]).unwrap().options[0]
            .long
            .as_deref(),
        Some("force")
    );
    // The built-ins take the long options they declare.
    assert_eq!(run(&mut s, "print --n a; print -n b").unwrap(), "ab");
    run(&mut s, "kill --signal INT 7").unwrap();
    assert_eq!(s.system.killed, [("7".to_string(), 2)]);
}

#[test]
fn checks_and_declares_the_types_of_function_arguments() {
    let f =
        "fn inc(n: int, --mode: [up down] = 'up', --loud: bool) { print ($n + 1) $mode $loud }\n";
    let out = |source: &str| ok(&format!("{f}{source}"));
    assert_eq!(out("inc 2"), "3 up null\n");
    assert_eq!(out("inc 2 --mode down --loud"), "3 down true\n");
    let failure = |source: &str| error(&format!("{f}{source}")).message;
    assert_eq!(failure("inc x"), "`inc` takes a int for `n`, not `x`");

    assert_eq!(
        failure("inc 1 --mode left"),
        "`inc` takes a [up down] for `--mode`, not `left`"
    );
    let mut s = shell();
    run(&mut s, &format!("{f}fn plain(a) {{ print $a }}")).unwrap();
    let declared = s.declaration("inc", &[]).unwrap();
    assert_eq!(declared.positional[0].kind, ParamType::Int);
    assert_eq!(declared.options[1].kind, ParamType::Bool);
    // A function without types declares nothing.
    assert!(s.declaration("plain", &[]).is_none());
}

#[test]
fn deletes_variables_fields_and_items() {
    assert_eq!(ok("let x = 1\ndelete $x\nprint ($x ?? 'gone')"), "gone\n");
    assert_eq!(
        ok("let r = {a: 1, b: [1 2]}\ndelete $r.a\ndelete $r.b.0\nprint ($r | to json)"),
        "{\"b\":[2]}\n"
    );

    let mut s = shell();
    run(
        &mut s,
        "env.EDITOR = 'vi'\ndelete env.EDITOR\ndelete $env.PATH.1",
    )
    .unwrap();
    assert!(s.env("EDITOR").is_none());
    assert_eq!(run(&mut s, "print $env.PATH").unwrap(), "/bin\n");

    // Deleting what does not exist is an error.
    assert_eq!(error("delete $nope").message, "`$nope` is not set");
    assert_eq!(error("delete env.NOPE").message, "`$env.NOPE` is not set");
    assert_eq!(
        error("let r = {a: 1}\ndelete $r.c").message,
        "the record has no field `c`"
    );

    assert_eq!(
        error("let l = [1]\ndelete $l.3").message,
        "the list has no item 3"
    );
    assert_eq!(
        error("let n = 1\ndelete $n.0").message,
        "a int has no items"
    );
}

#[test]
fn reads_right_sides_as_statements() {
    let same = |plain: &str, parenthesized: &str| assert_eq!(ok(plain), ok(parenthesized));
    same(
        "let x = echo hi | shout\nprint $x",
        "let x = (echo hi | shout)\nprint $x",
    );
    same(
        "fn f() { return echo hi | shout }\nprint (f)",
        "fn f() { return (echo hi | shout) }\nprint (f)",
    );

    assert_eq!(ok("let n = [1 2 3] | len\nprint $n"), "3\n");
    assert_eq!(ok("let n = 0\nn = 'abc' | len\nprint $n"), "3\n");
    let mut s = shell();
    run(&mut s, "env.PATH = $env.PATH | where { $it != '/bin' }").unwrap();
    assert_eq!(run(&mut s, "print $env.PATH").unwrap(), "/usr/bin\n");
    // Expressions, negations among them, are still values.
    assert_eq!(ok("let x = 2 + 3 * 2\nprint $x"), "8\n");
    assert_eq!(ok("let a = 3\nlet x = -$a - 2\nprint $x"), "-5\n");
    assert_eq!(ok("let x = -2.5\nprint $x"), "-2.5\n");
}

#[test]
fn reads_and_changes_fields_with_quoted_names() {
    let foo = "let foo = {\"hello\": 'world', \"yoo sup\": 621}\n";
    let out = |source: &str| ok(&format!("{foo}{source}"));
    assert_eq!(out("print $foo.\"yoo sup\" $foo.'yoo sup'"), "621 621\n");
    assert_eq!(out("echo $foo.\"yoo sup\"/x"), "621/x\n");
    assert_eq!(out("print ($foo).'yoo sup'"), "621\n");
    assert_eq!(
        out("foo.\"yoo sup\" = 1\nfoo.'a b' = 2\nprint $foo.\"yoo sup\" $foo.\"a b\""),
        "1 2\n"
    );

    assert_eq!(
        out("delete $foo.\"yoo sup\"\nprint ($foo | to json)"),
        "{\"hello\":\"world\"}\n"
    );
    assert_eq!(ok("print ({\"hello\": 1} == {hello: 1})"), "true\n");
    // In a double-quoted string, a quote after a dot ends the string.
    assert_eq!(out("echo \"$foo.hello.\""), "world.\n");
}

#[test]
fn reads_and_changes_paths_with_computed_components() {
    let set = "let el = [{field: 'a'} {field: 'b'}]\nlet i = 1\nlet f = 'field'\n";
    let out = |source: &str| ok(&format!("{set}{source}"));
    assert_eq!(out("print $el.$i.field $el.0.$f"), "b a\n");
    assert_eq!(out("print $el.($i - 1).field"), "a\n");
    assert_eq!(out("let it = {id: 1}\nprint $el.($it.id).field"), "b\n");
    assert_eq!(out("print ($el).$i.$f"), "b\n");
    assert_eq!(out("echo $el.$i.field/x"), "b/x\n");

    assert_eq!(out("echo \"$el.$i.field! $el.($i - 1).$f\""), "b! a\n");
    assert_eq!(
        out(
            "let cfg = {servers: [{port: 1} {port: 2}]}\ncfg.servers.$i.port = 80\nprint $cfg.servers.1.port"
        ),
        "80\n"
    );
    assert_eq!(out("el.($i - 1).$f = 'z'\nprint $el.0.field"), "z\n");
    assert_eq!(out("el.$i.new = 3\nprint $el.1.new"), "3\n");
    assert_eq!(out("delete $el.$i\nprint ($el | len)"), "1\n");

    assert_eq!(out("delete $el.0.$f\nprint ($el.0 | to json)"), "{}\n");
    // `$name` has no path of its own: `.i` reads from `$el.$idx`.
    assert_eq!(
        error(&format!("{set}let idx = {{i: 0}}\nprint $el.$idx.i")).message,
        "a record cannot select an item or a field; a whole number or a string can"
    );
    assert_eq!(
        error(&format!("{set}print $el.(0 - 1)")).message,
        "-1 cannot select an item"
    );

    assert_eq!(
        error(&format!("{set}print $el.(true)")).message,
        "a bool cannot select an item or a field; a whole number or a string can"
    );
    assert_eq!(
        error(&format!("{set}print $el.2")).message,
        error(&format!("{set}let n = 2\nprint $el.$n")).message
    );
}

#[test]
fn keeps_path_a_list_and_passes_the_environment() {
    let mut s = shell();
    run(
        &mut s,
        "env.PATH += '/opt/bin'\nenv.EDITOR = 'vi'\nLANG=C echo hi",
    )
    .unwrap();

    let program = &s.system.runs[0].programs[0];
    let env: BTreeMap<_, _> = program.environment.iter().cloned().collect();
    assert_eq!(env["PATH"], "/bin:/usr/bin:/opt/bin");
    assert_eq!(env["EDITOR"], "vi");
    assert_eq!(env["LANG"], "C");
    run(&mut s, "env.EDITOR = null").unwrap();
    assert!(s.env("EDITOR").is_none());
    assert_eq!(run(&mut s, "print $env.PATH.0").unwrap(), "/bin\n");
}

#[test]
fn interpolates_names_in_double_quotes_but_not_in_single_quotes() {
    let set = "let x = 'v'\nlet r = {name: 'n', items: [1 2]}\n";
    let out = |source: &str| ok(&format!("{set}{source}"));
    assert_eq!(out("echo \"a $x b\""), "a v b\n");
    assert_eq!(out("echo \"$r.name/$r.items.1 {$x}\""), "n/2 v\n");
    assert_eq!(out("echo \"$env.HOME\""), "/home/ada\n");
    // A `$` that no name follows is text, as `\$` is, and so is `...`.
    assert_eq!(
        out("echo \"\\$x $ costs $5 $x...\""),
        "$x $ costs $5 v...\n"
    );

    // The string is one argument, and gives its text.
    let mut s = shell();
    run(&mut s, "let l = [1 2]\necho \"$l\" $l...").unwrap();
    assert_eq!(s.system.runs[0].programs[0].args[1..], ["[1,2]", "1", "2"]);
    assert_eq!(ok("let n = 3\nprint (\"$n\" == '3')"), "true\n");
    assert_eq!(error("echo \"$nope\"").message, "`$nope` is not set");
    // Single quotes interpolate nothing.
    assert_eq!(out("echo '$x {$x}' a'$x'b"), "$x {$x} a$xb\n");
    assert_eq!(out("print '$x'"), "$x\n");
}

#[test]
fn sets_environment_words_for_one_command_and_assigns_without_one() {
    let mut s = shell();
    run(&mut s, "HELLO_WORLD=foobar env.EDITOR=vi LANG=C echo hi").unwrap();
    let program = &s.system.runs[0].programs[0];
    assert_eq!(program.args, ["echo", "hi"]);
    let env: BTreeMap<_, _> = program.environment.iter().cloned().collect();

    assert_eq!(
        [&env["HELLO_WORLD"], &env["EDITOR"], &env["LANG"]],
        ["foobar", "vi", "C"]
    );
    // The words change neither the shell's variables nor its environment.
    assert!(s.env("HELLO_WORLD").is_none() && s.env("EDITOR").is_none());
    assert!(run(&mut s, "print $HELLO_WORLD").is_err());

    // Without a command, they assign: a value that starts like an
    // expression keeps its kind, and any other is text.
    run(&mut s, "env.EDITOR=vi").unwrap();
    assert_eq!(s.env("EDITOR"), Some(&Value::String("vi".into())));
    let assigned = |source: &str| {
        let mut s = shell();
        run(&mut s, &format!("let y = 'v'\nlet x = 0\n{source}")).unwrap();
        s.lookup("x").cloned().unwrap()
    };

    assert_eq!(assigned("x=2"), Value::Int(2));
    assert_eq!(assigned("x=(1 + 2)"), Value::Int(3));
    assert_eq!(assigned("x=$y"), Value::String("v".into()));
    assert_eq!(assigned("x=$y/*.txt"), Value::String("v/*.txt".into()));
    assert_eq!(assigned("x=2abc"), Value::String("2abc".into()));
    assert_eq!(assigned("x='a b'"), Value::String("a b".into()));
    assert!(matches!(assigned("x=[a 1]"), Value::List(l) if l.len() == 2));
}

#[test]
fn expands_home_folders_at_the_start_of_bare_words() {
    assert_eq!(
        ok("echo ~ ~/a ~bob ~bob/x ~nobody/x '~' \"~/x\" a~ ~a~"),
        "/home/ada /home/ada/a /Users/bob /Users/bob/x ~nobody/x ~ ~/x a~ ~a~\n"
    );
    assert_eq!(ok("print [~/a ~bob]"), "/home/ada/a\n/Users/bob\n");
    assert_eq!(ok("cd /tmp\ncd ~\npwd"), "/home/ada\n");
    // The value of a NAME=value word does not start a word.
    let mut s = shell();

    run(&mut s, "TOOL=~/bin echo hi\nlet x = 1\nx=~/a").unwrap();
    let env: BTreeMap<_, _> = s.system.runs[0].programs[0]
        .environment
        .iter()
        .cloned()
        .collect();
    assert_eq!(env["TOOL"], "~/bin");
    assert_eq!(s.lookup("x"), Some(&Value::String("~/a".into())));
    let f = error("let s = 'x'\ndelete env.HOME\necho ~");
    assert_eq!(f.message, "`$env.HOME` is not set");
}

#[test]
fn redirects_built_in_commands_and_functions() {
    let mut s = shell();
    let out = run(
        &mut s,
        "print hi > /tmp/a\nprint more >> /tmp/a\nprint x >&2",
    )
    .unwrap();
    assert_eq!(out, "");
    assert_eq!(s.system.files["/tmp/a"], "hi\nmore\n");
    assert_eq!(String::from_utf8_lossy(&s.system.errors), "x\n");

    // A function's output takes in that of the programs it starts, and
    // a value that is given rather than written is written as text.
    run(
        &mut s,
        "fn f() { print a; echo b }\nf > /tmp/f\n[c d] | first 2 > /tmp/v",
    )
    .unwrap();

    assert_eq!(s.system.files["/tmp/f"], "a\nb\n");
    assert_eq!(s.system.files["/tmp/v"], "c\nd\n");
    s.system.files.insert("/tmp/in".into(), "x\ny\n".into());
    assert_eq!(run(&mut s, "lines < /tmp/in | len | print").unwrap(), "2\n");
    // 2> empties the file once, and the programs started append to it.
    s.system.files.insert("/tmp/err".into(), "old".into());
    s.system.runs.clear();

    run(
        &mut s,
        "fn g() { echo a; echo b 2> /tmp/own }\ng 2> /tmp/err",
    )
    .unwrap();
    assert_eq!(s.system.files["/tmp/err"], "");
    let taken = |n: usize| s.system.runs[n].programs[0].redirections.clone();
    assert_eq!(
        taken(0),
        [(RedirectionKind::ErrorAppend, "/tmp/err".into())]
    );

    assert_eq!(
        taken(1),
        [
            (RedirectionKind::ErrorAppend, "/tmp/err".into()),
            (RedirectionKind::Error, "/tmp/own".into())
        ]
    );

    s.system.runs.clear();
    run(&mut s, "echo after").unwrap();
    assert!(s.system.runs[0].programs[0].redirections.is_empty());
    assert_eq!(
        error("A=1 print x").message,
        "only programs take NAME=value words"
    );
}

#[test]
fn runs_programs_with_pipes_and_captures_output() {
    assert_eq!(ok("echo hello world | shout"), "HELLO WORLD\n");
    assert_eq!(ok("let x = (echo hi | shout)\nprint $x"), "HI\n");
    // A value going to a program is written as text.
    assert_eq!(ok("([a b]) | shout"), "A\nB\n");
    let f = error("nope");
    assert_eq!((f.status, f.message.as_str()), (127, "command not found"));
    let f = error("run false | cat");

    assert_eq!((f.status, f.command.as_str()), (1, "false"));
    assert_eq!(ok("print (\"ab\" | shout)"), "AB\n");
    // What a built-in command writes goes down the pipe.
    assert_eq!(ok("print x | shout"), "X\n");
    assert_eq!(ok("print x | upper | print"), "X\n");
    let mut s = shell();
    run(&mut s, "echo a 'b c' | shout").unwrap();
    assert_eq!(s.system.runs[0].text, "echo a b c | shout");
}

#[test]
fn sets_the_status_and_catches_errors() {
    assert_eq!(
        ok("try { run false } catch e { print $e.status $e.command $e.line }\nprint $status"),
        "1 false 1\n0\n"
    );
    assert_eq!(ok("echo x | cat\nprint $status"), "x\n0\n");
    assert_eq!(
        ok("try { print $x } catch e { print $e.message }"),
        "`$x` is not set\n"
    );
}

#[test]
fn branches_and_loops() {
    assert_eq!(ok("if 1 < 2 { print yes } else { print no }"), "yes\n");
    assert_eq!(ok("if false { print a } else if true { print b }"), "b\n");
    // A failing command is a false condition, not an error.
    assert_eq!(ok("if run false { print a } else { print b }"), "b\n");
    assert_eq!(
        ok("let i = 0\nwhile $i < 3 { i = $i + 1 }\nprint $i"),
        "3\n"
    );

    assert!(
        error("let i = 0\ni += 1")
            .message
            .contains("list or a string")
    );
    assert_eq!(ok("for x in [1 2] { print $x }"), "1\n2\n");
    assert_eq!(ok("for f in *.txt { print $f }"), "a.txt\nb.txt\n");
    assert!(error("if 3 { }").message.contains("bool"));
}

#[test]
fn matches_values() {
    let source = "for v in [0 5 [1 2 3] {name: 'x'} 'z'] {\n match $v {\n 0 => { print zero }\n 1..9 => { print small }\n [a ...rest] => { print $a $rest }\n {name: n} => { print $n }\n s if $s == 'z' => { print zed }\n }\n}";
    assert_eq!(ok(source), "zero\nsmall\n1 2\n3\nx\nzed\n");
    assert!(error("match 3 { 4 => { } }").message.contains("no arm"));
}

#[test]
fn calls_functions_with_arguments_flags_and_returns() {
    let defs = "fn greet(name, --loud = false, --by = 'msh') {\n if $loud { return \"HI {$name} from {$by}\" }\n (\"hi {$name} from {$by}\")\n}\n";
    assert_eq!(ok(&format!("{defs}print (greet ada)")), "hi ada from msh\n");
    assert_eq!(
        ok(&format!("{defs}print (greet ada --loud --by=sh)")),
        "HI ada from sh\n"
    );

    assert_eq!(
        ok(&format!("{defs}print (greet ada --by me)")),
        "hi ada from me\n"
    );
    assert!(
        error(&format!("{defs}greet"))
            .message
            .contains("takes 1 arguments")
    );

    assert!(
        error(&format!("{defs}greet a --x"))
            .message
            .contains("no flag")
    );
    // Program output in a function is its output; functions see globals,
    // not their caller's locals.
    assert_eq!(ok("fn f() { echo a | shout }\nprint (f)"), "A\n");
    assert_eq!(ok("let g = 1\nfn f() { ($g + 1) }\nprint (f)"), "2\n");

    assert!(
        error("fn f() { $local }\nfn h() { let local = 1\n f }\nh")
            .message
            .contains("not set")
    );
    // `(command)?` returns the error to the caller.
    assert_eq!(
        ok("fn f() { (/bin/false)?\n print never }\nprint (f).status"),
        "1\n"
    );
}

#[test]
fn shows_values_only_at_the_prompt() {
    assert_eq!(ok("(1 + 2)"), "");
    // A statement that starts like an expression is one; `run` runs a
    // command whose name is a value.
    assert_eq!(ok("1 + 2"), "");
    assert_eq!(ok("let p = 'echo'\nrun $p hi"), "hi\n");

    assert_eq!(error("let p = 'nope'\nrun $p").status, 127);
    let mut s = shell();
    s.interactive = true;
    assert_eq!(
        run(&mut s, "(1 + 2)\n([a b])\n(null)\n({x: 1})").unwrap(),
        "3\na\nb\nx\n1\n"
    );
}

#[test]
fn changes_folders_and_sources_scripts() {
    let mut s = shell();
    assert_eq!(run(&mut s, "cd /tmp\npwd").unwrap(), "/tmp\n");
    assert_eq!(s.system.cwd, "/tmp");
    run(&mut s, "cd -").unwrap();
    assert_eq!(s.system.cwd, "/home/ada");
    assert_eq!(scalar_text(s.env("OLDPWD").unwrap()), "/tmp");
    run(&mut s, "cd /tmp\ncd").unwrap();
    assert_eq!(s.system.cwd, "/home/ada");

    assert!(run(&mut s, "cd /nowhere").is_err());
    s.system.files.insert(
        "lib.msh".into(),
        "let shared = 5\nfn twice(x) { ($x * 2) }".into(),
    );
    assert_eq!(
        run(&mut s, "source lib.msh\nprint (twice $shared)").unwrap(),
        "10\n"
    );
    assert_eq!(run(&mut s, "exit 3"), Err(Flow::Exit(3)));
}

#[test]
fn controls_jobs_and_lists_history() {
    let mut s = shell();
    assert_eq!(
        run(&mut s, "jobs").unwrap(),
        format!("[1]+  {:<24}sleep 9\n", "Stopped")
    );
    run(&mut s, "bg %1").unwrap();
    // A job that ends with 3 in the foreground fails as it.
    assert!(matches!(run(&mut s, "fg"), Err(Flow::Error(f)) if f.status == 3));

    assert_eq!(
        s.system.resumed,
        [("%1".into(), false), ("%+".into(), true)]
    );
    run(
        &mut s,
        "kill %1\nkill -9 12\nkill -s HUP %2\nkill -SIGINT 4",
    )
    .unwrap();

    assert_eq!(
        s.system.killed,
        [
            ("%1".into(), 15),
            ("12".into(), 9),
            ("%2".into(), 1),
            ("4".into(), 2)
        ]
    );
    assert!(run(&mut s, "kill -FOO 1").is_err());

    let failed = run(&mut s, "exec echo hi");
    assert!(matches!(failed, Err(Flow::Error(f)) if f.message.contains("cannot replace")));
    s.history = vec!["ls".into(), "cd /".into()];
    assert_eq!(run(&mut s, "history").unwrap(), "    1  ls\n    2  cd /\n");
    s.history[1].folder = Some("/Users/ada".into());
    assert_eq!(
        run(&mut s, "history --folders").unwrap(),
        "    1  -  ls\n    2  /Users/ada  cd /\n"
    );
}

#[test]
fn gives_completion_its_functions_variables_programs_and_options() {
    use crate::edit::complete::complete;
    let mut s = shell();

    s.system.folders.insert(
        "/bin".into(),
        vec![
            ("echo".into(), false),
            ("shout".into(), false),
            ("lib".into(), true),
        ],
    );
    s.system
        .files
        .insert("job.msh".into(), "param --size: size = 1kb\nprint x".into());

    run(
        &mut s,
        "fn shine(x, --bright = 1) { $x }\nlet shade = 'dark'",
    )
    .unwrap();
    let texts = |s: &Shell<Fake>, line: &str| -> Vec<String> {
        let c = complete(line, line.len(), s);
        c.candidates.into_iter().map(|c| c.text).collect()
    };

    assert_eq!(texts(&s, "sh"), ["shine", "shout"]);
    assert_eq!(texts(&s, "shine a --"), ["--bright"]);
    assert_eq!(texts(&s, "print $sh"), ["$shade"]);
    assert_eq!(texts(&s, "print $env.HO"), ["$env.HOME/"]);
    let c = complete("job.msh --", 10, &s);
    assert_eq!(c.candidates[0].text, "--size");
    assert_eq!(c.candidates[0].description.as_deref(), Some("size = 1kb"));
    assert_eq!(texts(&s, "cat b"), ["b.txt"]);
}

#[test]
fn sudo_always_runs_usr_bin_sudo_and_cannot_be_redefined() {
    let mut s = shell();
    let real: Behaviour = |args, _| (0, format!("real {}", args[1..].join(" ")).into_bytes());
    let fake: Behaviour = |_, _| (0, b"fake".to_vec());
    s.system.programs.insert("/system/bin/sudo".into(), real);
    // A sudo earlier in $env.PATH, or a path, is not taken for `sudo`.
    s.system.programs.insert("/bin/sudo".into(), fake);

    s.system.programs.insert("./sudo".into(), fake);
    assert_eq!(run(&mut s, "sudo ls -l").unwrap(), "real ls -l");
    assert_eq!(run(&mut s, "let c = 'sudo'; run $c ls").unwrap(), "real ls");
    assert_eq!(run(&mut s, "./sudo ls").unwrap(), "fake");
    // No function may take its place, however it is defined.
    s.system
        .files
        .insert("/m.msh".into(), "fn sudo() { print fake }".into());

    for source in [
        "fn sudo() { print fake }",
        "if true { fn sudo() { print fake } }",
        "use /m.msh",
        "source /m.msh",
    ] {
        match run(&mut s, source) {
            Err(Flow::Error(f)) => assert_eq!(f.message, "sudo cannot be redefined", "{source}"),

            other => panic!("{source}: {other:?}"),
        }
    }
    assert_eq!(run(&mut s, "sudo ls").unwrap(), "real ls");
}

#[test]
fn applies_declared_options_to_subcommands_below() {
    let mut s = shell();
    run(
        &mut s,
        "extern git(--verbose(-v): bool, -C: folder)\nextern git remote add(-f: bool, -C: string)",
    )
    .unwrap();
    let path = ["remote".to_string(), "add".to_string()];

    let add = s.declaration("git", &path).unwrap();
    let forms: Vec<String> = add.options.iter().flat_map(|o| o.forms()).collect();
    assert_eq!(forms, ["-f", "-C", "--verbose", "-v"]);
    assert_eq!(add.option("-C").unwrap().kind, ParamType::String);
    assert_eq!(s.subcommands("git", &[]), ["remote"]);
    assert_eq!(s.subcommands("git", &path[..1]), ["add"]);
    // Declarations change nothing that runs.
    assert_eq!(run(&mut s, "echo -C x").unwrap(), "-C x\n");
}

#[test]
fn lists_the_system_things_once_for_each_line() {
    let mut s = shell();
    assert!(s.without_waiting().things(Thing::Service).is_empty());
    assert_eq!(Sources::things(&s, Thing::Service), ["logsvc", "termsvc"]);
    assert_eq!(Sources::things(&s, Thing::Service), ["logsvc", "termsvc"]);
    assert_eq!(s.system.listed.get(), 1);

    // Suggestions take what Tab listed, and never list anew.
    assert_eq!(
        s.without_waiting().things(Thing::Service),
        ["logsvc", "termsvc"]
    );
    assert!(s.without_waiting().things(Thing::User).is_empty());
    assert_eq!(s.system.listed.get(), 1);
    s.new_line();
    assert!(s.without_waiting().things(Thing::Service).is_empty());
    Sources::things(&s, Thing::Service);
    assert_eq!(s.system.listed.get(), 2);
}

/// The `from` type of the positional argument `at` of the command
/// `name`.
fn source_of(s: &Shell<Fake>, name: &str, at: usize) -> Request {
    match &s.declaration(name, &[]).unwrap().positional[at].kind {
        ParamType::From(source) => Request::From(source.clone()),
        other => panic!("{other:?}"),
    }
}

#[test]
fn runs_from_pipelines_for_completion_without_the_terminal() {
    let mut s = shell();
    let names: Behaviour = |_, input| {
        assert!(input.is_empty());
        (0, b"main\nmine\n\nfeature\n".to_vec())
    };

    s.system.programs.insert("/bin/names".into(), names);
    run(
        &mut s,
        "extern pick(a: from (names), b: from ([one two 3]), c: from cached (names | shout), \
         d: from (/bin/false), e: from (print hi), f: from (exit 4), g: from (print oops >&2))",
    )
    .unwrap();

    s.set_global("status", Value::Int(7));
    let before = (s.system.output.len(), s.system.errors.len());
    assert_eq!(
        s.run(&source_of(&s, "pick", 0)),
        ["main", "mine", "feature"]
    );

    let ran = s.system.runs.last().unwrap();
    assert!(ran.deadline.is_some() && ran.capture && !ran.background);
    assert_eq!(ran.input, Input::Bytes(Vec::new()));
    assert_eq!(s.run(&source_of(&s, "pick", 1)), ["one", "two", "3"]);
    // A pipeline that fails gives nothing, and one that exits ends
    // only itself.
    assert!(s.run(&source_of(&s, "pick", 3)).is_empty());

    assert!(s.run(&source_of(&s, "pick", 5)).is_empty());
    // What the shell writes goes to the candidates, or nowhere.
    assert_eq!(s.run(&source_of(&s, "pick", 4)), ["hi"]);
    assert!(s.run(&source_of(&s, "pick", 6)).is_empty());
    assert_eq!(
        (s.system.output.len(), s.system.errors.len()),
        before,
        "nothing reaches the terminal"
    );
    // The status stays.
    assert_eq!(s.status(), 7);

    // `from cached` runs once for the line.
    let cached = source_of(&s, "pick", 2);
    let runs = s.system.runs.len();
    assert_eq!(s.run(&cached), ["MAIN", "MINE", "FEATURE"]);
    assert_eq!(s.run(&cached), ["MAIN", "MINE", "FEATURE"]);
    assert_eq!(s.system.runs.len(), runs + 1);
    s.new_line();

    s.run(&cached);
    assert_eq!(s.system.runs.len(), runs + 2);
    // Uncached ones run each time.
    s.run(&source_of(&s, "pick", 0));
    s.run(&source_of(&s, "pick", 0));
    assert_eq!(s.system.runs.len(), runs + 4);
}

#[test]
fn keeps_from_pipelines_from_the_terminal_and_the_background() {
    let mut s = shell();
    run(
        &mut s,
        "extern pick(a: from (fg), b: from (exec cat), c: from (cat &), d: from (cat))",
    )
    .unwrap();
    for at in 0..3 {
        assert!(s.run(&source_of(&s, "pick", at)).is_empty());
    }

    assert!(s.system.resumed.is_empty());
    assert!(s.system.runs.is_empty());
    // A program reads nothing, rather than the terminal.
    assert!(s.run(&source_of(&s, "pick", 3)).is_empty());
    assert_eq!(s.system.runs[0].input, Input::Bytes(Vec::new()));
    // Outside completion, they run as before.
    let _ = run(&mut s, "fg");
    assert_eq!(s.system.resumed.len(), 1);
}

#[test]
fn stops_from_pipelines_that_take_too_long() {
    let mut s = shell();
    run(
        &mut s,
        "fn spin() { while true { } }\nextern pick(a: from (spin), b: from (slow))",
    )
    .unwrap();
    let slow: Behaviour = |_, _| (0, b"late\n".to_vec());
    s.system.programs.insert("/bin/slow".into(), slow);
    let started = std::time::Instant::now();

    assert!(s.run(&source_of(&s, "pick", 0)).is_empty());
    let took = started.elapsed();
    assert!(took >= crate::eval::candidates::COMPLETION_TIME, "{took:?}");
    assert!(
        took < crate::eval::candidates::COMPLETION_TIME * 3,
        "{took:?}"
    );
    assert!(s.run(&source_of(&s, "pick", 1)).is_empty());
    // Outside completion, nothing is stopped.
    assert_eq!(run(&mut s, "slow").unwrap(), "late\n");
}

#[test]
fn asks_programs_for_their_candidates_in_completion_mode() {
    let mut s = shell();
    let tool: Behaviour = |args, input| {
        assert!(input.is_empty());
        let words = args[1..].join(",");
        (0, format!("{words}\tthe words\nstop\n").into_bytes())
    };
    s.system.programs.insert("/bin/tool".into(), tool);
    s.system.programs.insert("/system/bin/sudo".into(), tool);

    let ask = |s: &mut Shell<Fake>, name: &str, words: &[&str]| {
        s.run(&Request::Program {
            name: name.into(),
            words: words.iter().map(|w| w.to_string()).collect(),
        })
    };

    assert_eq!(
        ask(&mut s, "tool", &["stop", "te"]),
        ["stop,te\tthe words", "stop"]
    );
    let ran = s.system.runs.last().unwrap();
    let program = &ran.programs[0];
    assert_eq!(program.args, ["tool", "stop", "te"]);

    assert!(
        program
            .environment
            .contains(&("MSH_COMPLETE".into(), "1".into()))
    );
    assert!(ran.deadline.is_some() && ran.capture);
    assert_eq!(ran.input, Input::Bytes(Vec::new()));
    assert_eq!(ask(&mut s, "sudo", &["x", ""]), ["x,\tthe words", "stop"]);
    assert_eq!(
        s.system.runs.last().unwrap().programs[0].path,
        "/system/bin/sudo"
    );

    // A program that takes too long, or none, gives nothing.
    let slow: Behaviour = |_, _| (0, b"late\n".to_vec());
    s.system.programs.insert("/bin/slow".into(), slow);
    assert!(ask(&mut s, "slow", &[""]).is_empty());
    assert!(ask(&mut s, "nope", &[""]).is_empty());
    // Functions and built-in commands of that name are not run.
    let runs = s.system.runs.len();
    run(&mut s, "fn tool() { print x }").unwrap();
    assert!(ask(&mut s, "tool", &[""]).is_empty());
    assert!(ask(&mut s, "print", &[""]).is_empty());
    assert_eq!(s.system.runs.len(), runs);
}

#[test]
fn completes_from_the_shell_on_tab() {
    use crate::edit::complete::{complete, complete_on_tab};
    let mut s = shell();
    let tool: Behaviour = |args, _| {
        let last = args.last().cloned().unwrap_or_default();
        (0, format!("{last}x\tmore\nother\n").into_bytes())
    };

    s.system.programs.insert("/bin/tool".into(), tool);
    run(
        &mut s,
        "extern tool(name: service) complete\nextern pick(x: from ([red green]))\nalias t = tool",
    )
    .unwrap();

    let texts = |c: crate::edit::complete::Completion| -> Vec<String> {
        c.candidates.into_iter().map(|c| c.text).collect()
    };
    assert_eq!(
        texts(complete_on_tab("tool t", 6, &mut s)),
        ["termsvc", "tx"]
    );

    assert_eq!(texts(complete_on_tab("t t", 3, &mut s)), ["termsvc", "tx"]);
    assert_eq!(texts(complete_on_tab("pick g", 6, &mut s)), ["green"]);
    // Without Tab, only what msh lists itself.
    let runs = s.system.runs.len();
    assert_eq!(texts(complete("tool t", 6, &s)), ["termsvc"]);
    assert!(texts(complete("pick g", 6, &s)).is_empty());
    assert_eq!(s.system.runs.len(), runs);
}

/// Runs `source` as a line typed at the prompt, with its aliases
/// replaced, and gives what it wrote, or its error.
fn typed(shell: &mut Shell<Fake>, source: &str) -> Result<String, Flow> {
    let mut block = parse(source).unwrap_or_else(|e| panic!("{source:?}: {e}"));
    shell.expand_aliases(&mut block);
    let before = shell.system.output.len();
    shell.top(&block)?;
    Ok(String::from_utf8_lossy(&shell.system.output[before..]).into_owned())
}

fn message(result: Result<String, Flow>) -> String {
    match result {
        Err(Flow::Error(f)) => f.message,
        other => panic!("{other:?}"),
    }
}

#[test]
fn defines_prints_lists_and_removes_aliases() {
    let mut s = shell();
    run(&mut s, "alias e = echo hi 'a b'").unwrap();
    assert_eq!(run(&mut s, "alias e").unwrap(), "e = echo hi 'a b'\n");
    run(&mut s, "alias c = cat; alias c = shout").unwrap();
    assert_eq!(
        run(&mut s, "alias").unwrap(),
        "c = shout\ne = echo hi 'a b'\n"
    );

    run(&mut s, "unalias c").unwrap();
    assert_eq!(run(&mut s, "alias").unwrap(), "e = echo hi 'a b'\n");
    assert_eq!(message(run(&mut s, "alias c")), "`c` is no alias");
    assert_eq!(message(run(&mut s, "unalias c")), "`c` is no alias");
    assert_eq!(
        message(run(&mut s, "unalias")),
        "`unalias` takes the name of an alias"
    );

    assert_eq!(
        message(run(&mut s, "alias x =")),
        "an alias stands for one word at least"
    );
    assert_eq!(
        message(run(&mut s, "alias x y")),
        "`alias` takes `name = words…`, a name, or nothing"
    );

    // sudo cannot be one, however it is asked for.
    assert_eq!(
        message(run(&mut s, "alias sudo = echo fake")),
        "sudo cannot be an alias"
    );
    assert_eq!(
        message(run(&mut s, "let a = 'alias'; run $a sudo = echo")),
        "sudo cannot be an alias"
    );
    assert_eq!(message(run(&mut s, "alias sudo")), "`sudo` is no alias");
}

#[test]
fn replaces_the_first_word_of_typed_commands_once() {
    let mut s = shell();
    run(
        &mut s,
        "alias echo = echo -n; alias greet = echo hello; alias up = shout",
    )
    .unwrap();

    assert_eq!(typed(&mut s, "greet ada").unwrap(), "hello ada\n");
    // The words of an alias are not replaced again.
    assert_eq!(typed(&mut s, "echo x").unwrap(), "-n x\n");
    // In each command of the line, but only its first word, as written.
    assert_eq!(typed(&mut s, "greet a | up").unwrap(), "HELLO A\n");
    assert_eq!(typed(&mut s, "echo greet").unwrap(), "-n greet\n");
    assert_eq!(typed(&mut s, "if true { greet b }").unwrap(), "hello b\n");
    assert_eq!(typed(&mut s, "print (greet c)").unwrap(), "hello c\n");

    assert_eq!(
        typed(&mut s, "let v = greet d; print $v").unwrap(),
        "hello d\n"
    );
    assert_eq!(
        typed(&mut s, "A=1 greet e").unwrap(),
        "hello e\n",
        "after NAME=value words"
    );

    assert_eq!(message(typed(&mut s, "gr'eet' x")), "command not found");
    assert_eq!(message(typed(&mut s, "run greet x")), "command not found");
    // Never in scripts, sourced files or functions.
    assert_eq!(message(run(&mut s, "greet x")), "command not found");
    s.system.files.insert("/g.msh".into(), "greet x".into());
    assert_eq!(message(typed(&mut s, "source /g.msh")), "command not found");
    typed(&mut s, "fn f() { greet x }").unwrap();
    assert_eq!(message(typed(&mut s, "f")), "command not found");
}

#[test]
fn defines_the_default_aliases_which_may_change() {
    let mut s = shell();
    let ls: Behaviour = |args, _| (0, format!("{}\n", args.join(" ")).into_bytes());
    s.system.programs.insert("/bin/ls".into(), ls);
    s.define_default_aliases();
    assert_eq!(run(&mut s, "alias").unwrap(), "la = ls -lah\nls = ls -lh\n");

    // `ls` runs the program `ls`, not the alias again.
    assert_eq!(typed(&mut s, "ls").unwrap(), "ls -lh\n");
    assert_eq!(typed(&mut s, "la /tmp").unwrap(), "ls -lah /tmp\n");
    assert_eq!(run(&mut s, "ls").unwrap(), "ls\n");
    run(&mut s, "unalias la; alias ls = ls -a").unwrap();
    assert_eq!(typed(&mut s, "ls").unwrap(), "ls -a\n");
    assert_eq!(message(typed(&mut s, "la")), "command not found");
}
