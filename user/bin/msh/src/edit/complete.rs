//! What Tab completes, and the candidates for it: the word before the
//! cursor, read in its command. The first word of a command, or one
//! after `if`, `while`, `not`, `run` or `exec`, is a command name: a
//! function, a built-in command, an alias or a program of `$env.PATH`,
//! or a file when it holds a `/`. A word that starts with `$` is a
//! variable, and one that starts with `-` an option that the command
//! declares: a function's flags, a script's `param` options, a built-in
//! command's own, or those that `extern` declares for the command and the

//! subcommands its words name. Other words take what their declared type
//! gives, and files where nothing is declared. An alias at the start of
//! a command is read as the words it stands for. A file or command name
//! that would not stay one word is put on the line quoted, and a word
//! that starts with a quote is completed inside it, which is closed once
//! the name is complete. Only Tab runs what declarations name to give
//! candidates: the pipelines of `from` types and programs declared with
//! `complete`; suggestions and colours take what msh knows itself.

use crate::ast::{Extern, Param, ParamType, Source, Thing};
use std::rc::Rc;

/// A way to complete the word.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    /// The text that replaces the word.
    pub text: String,
    /// What the menu shows.
    pub display: String,
    pub description: Option<String>,
    /// Whether the word is done, so that a space may follow it; a
    /// folder is not.
    pub done: bool,
}

/// The candidates for the word that starts at `start`.
#[derive(Debug, PartialEq, Eq)]
pub struct Completion {
    pub start: usize,
    pub candidates: Vec<Candidate>,
}

/// What completion runs on Tab for candidates.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// The pipeline of a `from` type, whose value's items or output's
    /// lines are the candidates.
    From(Rc<Source>),
    /// The program `name`, declared with `complete`, in completion mode
    /// with `words`, those after its name, the last the one completed;
    /// each line it writes is a candidate, perhaps with a tab and a
    /// description after it.
    Program { name: String, words: Vec<String> },
}

/// What completion asks of the shell.
pub trait Sources {
    /// The entries of `folder`, and whether each is a folder.
    fn entries(&self, folder: &str) -> Option<Vec<(String, bool)>>;
    /// The programs that the folders of `$env.PATH` hold.
    fn programs(&self) -> Vec<String>;
    /// The functions, with the names of their flags.
    fn functions(&self) -> Vec<(String, Vec<String>)>;
    /// The variables and environment variables, with their values as
    /// text.
    fn variables(&self) -> Vec<(String, String)>;
    fn environment(&self) -> Vec<(String, String)>;

    /// The options that the script at `path` declares.
    fn params(&self, path: &str) -> Option<Vec<Param>>;
    /// The current folder, which suggestions from the history prefer
    /// the entries of; none when it is not known.
    fn current_folder(&self) -> Option<String> {
        None
    }
    /// What the command `name`, or the subcommands `path` below it,
    /// takes, as it was declared, with the options declared above it.
    fn declaration(&self, _name: &str, _path: &[String]) -> Option<Rc<Extern>> {
        None
    }

    /// The subcommands declared right below the subcommands `path` of
    /// the command `name`.
    fn subcommands(&self, _name: &str, _path: &[String]) -> Vec<String> {
        Vec::new()
    }

    /// The words that the alias `name` stands for, if it is one.
    fn alias(&self, _name: &str) -> Option<Vec<String>> {
        None
    }
    /// The names of the aliases.
    fn aliases(&self) -> Vec<String> {
        Vec::new()
    }

    /// The names of the system's things of kind `thing`.
    fn things(&self, _thing: Thing) -> Vec<String> {
        Vec::new()
    }
    /// The lines that `request` gives once run, none when it fails or
    /// takes too long. Only Tab asks for them.
    fn run(&mut self, _request: &Request) -> Vec<String> {
        Vec::new()
    }
}

/// What an argument of a declared command is, as `Walk` reads it.
#[derive(Clone, Debug, PartialEq)]
pub enum Taken {
    /// It names a subcommand, whose declaration the arguments after it
    /// take.
    Subcommand,
    /// An option, `--name` or `-x`.
    Option,
    /// A value, of the declared type if one is declared for it.
    Value(Option<ParamType>),
}

/// The arguments of a command, read one by one as its declaration and
/// those of its subcommands take them: a word that is no option, before
/// any positional argument of the command or subcommand read, names a
/// subcommand when one of that name is declared below it; an option that
/// takes a value takes the next word.
pub struct Walk {
    name: String,

    path: Vec<String>,
    declared: Option<Rc<Extern>>,
    /// The positional arguments taken since the last subcommand.
    position: usize,
    /// The type of the value that the option before takes.
    option_value: Option<ParamType>,
}

impl Walk {
    /// The walk of the arguments of the command `name`.
    pub fn new(name: &str, sources: &dyn Sources) -> Walk {
        Walk {
            name: name.to_owned(),
            path: Vec::new(),
            declared: sources.declaration(name, &[]),
            position: 0,
            option_value: None,
        }
    }

    /// The declaration that the arguments read so far reach.
    pub fn declared(&self) -> Option<&Rc<Extern>> {
        self.declared.as_ref()
    }

    /// The command's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Takes the argument `word`.
    pub fn take(&mut self, word: &str, sources: &dyn Sources) -> Taken {
        if let Some(kind) = self.option_value.take() {
            return Taken::Value(Some(kind));
        }
        if word.starts_with('-') && word != "-" {
            self.option_value = self
                .declared
                .as_ref()
                .and_then(|d| d.option_value(word).cloned());
            return Taken::Option;
        }

        if self.position == 0 {
            let mut path = self.path.clone();
            path.push(word.to_owned());

            if sources
                .subcommands(&self.name, &self.path)
                .iter()
                .any(|s| s == word)
                && let Some(declared) = sources.declaration(&self.name, &path)
            {
                self.path = path;
                self.declared = Some(declared);
                return Taken::Subcommand;
            }
        }

        self.position += 1;
        let declared = self.declared.as_ref();
        Taken::Value(declared.and_then(|d| d.positional_type(self.position - 1).cloned()))
    }

    /// The type of the next word, by the option before it or its
    /// position; `None` past what is declared.
    pub fn next_type(&self) -> Option<ParamType> {
        if let Some(kind) = &self.option_value {
            return Some(kind.clone());
        }
        self.declared
            .as_ref()?
            .positional_type(self.position)
            .cloned()
    }

    /// The subcommands that the next word may name.
    pub fn subcommands(&self, sources: &dyn Sources) -> Vec<String> {
        match self.position == 0 && self.option_value.is_none() {
            true => sources.subcommands(&self.name, &self.path),
            false => Vec::new(),
        }
    }
}

/// The options of built-in commands that their declarations cannot
/// give, with what they do.
const BUILTIN_OPTIONS: [(&str, &str, &str); 11] = [
    ("cd", "-", "the previous folder"),
    ("kill", "-HUP", "signal 1"),
    ("kill", "-INT", "signal 2"),
    ("kill", "-QUIT", "signal 3"),
    ("kill", "-KILL", "signal 9"),
    ("kill", "-USR1", "signal 10"),
    ("kill", "-USR2", "signal 12"),
    ("kill", "-TERM", "signal 15"),
    ("kill", "-CONT", "signal 18"),
    ("kill", "-STOP", "signal 19"),
    ("kill", "-TSTP", "signal 20"),
];

/// The words after which a command name follows.
const COMMAND_KEYWORDS: [&str; 6] = ["if", "while", "not", "run", "exec", "else"];

/// The words of the command that the cursor is in, and where each
/// starts, up to the cursor, without their quotes; the last is the word
/// being completed, empty after a blank. With them, the quote that is
/// open at the cursor, if one is.
fn words(before: &str) -> (Vec<(usize, String)>, Option<char>) {
    let mut words: Vec<(usize, String)> = Vec::new();
    let mut current: Option<(usize, String)> = None;
    let mut quote = None;

    for (i, c) in before.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => current.get_or_insert((i, String::new())).1.push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                current.get_or_insert((i, String::new()));
            }

            (None, '|' | ';' | '&' | '(' | ')' | '{' | '}' | '\n') => {
                words.clear();
                current = None;
            }
            (None, c) if c.is_whitespace() => words.extend(current.take()),
            (None, c) => current.get_or_insert((i, String::new())).1.push(c),
        }
    }

    words.push(current.unwrap_or((before.len(), String::new())));
    (words, quote)
}

fn candidate(text: String, display: String, description: Option<&str>, done: bool) -> Candidate {
    Candidate {
        text,
        display,
        description: description.map(Into::into),
        done,
    }
}

/// The characters that a name must be quoted for, besides blanks.
const QUOTED: &str = "|;&><(){}[]'\"$#";

/// `name` as completion puts it on the line: quoted when it has a blank
/// or one of `QUOTED`, or when `open` is the quote open at the cursor;
/// in single quotes, or in double quotes with `"`, `$`, `{` and `\\`
/// escaped when it holds a `'` or the open quote is `"`. The quote is
/// closed once the name is `done`, and a folder's before its `/`, so
/// that the line is whole and the rest of the path can follow, as in
/// `'hello world'/`.
fn quoted(name: &str, open: Option<char>, done: bool) -> String {
    let needs = |text: &str| {
        text.chars()
            .any(|c| c.is_whitespace() || QUOTED.contains(c))
    };

    if open.is_none() && !needs(name) {
        return name.to_owned();
    }
    if let Some(folder) = name.strip_suffix('/')
        && !done
        && !folder.is_empty()
    {
        return format!("{}/", quoted(folder, open, true));
    }

    let quote = match open {
        _ if name.contains('\'') => '"',
        Some(q) => q,
        None => '\'',
    };
    let mut text = String::from(quote);

    for c in name.chars() {
        if quote == '"' && matches!(c, '"' | '$' | '{' | '\\') {
            text.push('\\');
        }
        text.push(c);
    }
    if done {
        text.push(quote);
    }
    text
}

/// `text` as a word on the line: quoted when it would not stay one.
pub fn as_word(text: &str) -> String {
    quoted(text, None, true)
}

/// `path` with each run of `/` as one, which names the same file.
pub fn collapsed(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for c in path.chars() {
        if !(c == '/' && out.ends_with('/')) {
            out.push(c);
        }
    }
    out
}

/// `word` as the shell expands it before it looks up a path: `~` or
/// `~/` at its start as `$env.HOME`, and each `$name` and `$env.NAME` as
/// its value; `None` when one is not set or reads a field, which only
/// running could tell, so that completion and colours never run
/// anything. Runs of `/` are collapsed.
pub fn expanded(word: &str, sources: &dyn Sources) -> Option<String> {
    if !word.contains('$') && !word.starts_with('~') {
        return Some(collapsed(word));
    }
    let environment = sources.environment();

    let value_of = |name: &str| match name.strip_prefix("env.") {
        Some(var) => environment
            .iter()
            .find(|(n, _)| n == var)
            .map(|(_, v)| v.clone()),
        None => sources
            .variables()
            .into_iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v),
    };

    let name_char = |c: char| c.is_ascii_alphanumeric() || c == '_';
    // A value that ends in `/` before a `/`, such as a home folder `/`,
    // gives one.
    let joined = |value: String, next: &str| match next.starts_with('/') {
        true => value.trim_end_matches('/').to_owned(),
        false => value,
    };
    let mut out = String::new();
    let mut rest = word;

    if let Some(after) = word.strip_prefix('~')
        && (after.is_empty() || after.starts_with('/'))
    {
        out.push_str(&joined(value_of("env.HOME")?, after));
        rest = after;
    }

    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let length = after.find(|c| !name_char(c)).unwrap_or(after.len());
        let mut name = after[..length].to_owned();
        let mut used = length;
        if name == "env" && after[used..].starts_with('.') {
            let var = &after[used + 1..];
            let length = var.find(|c| !name_char(c)).unwrap_or(var.len());
            name = format!("env.{}", &var[..length]);
            used += 1 + length;
        }

        if name.is_empty() {
            out.push('$');
            rest = after;
            continue;
        }
        if after[used..].starts_with('.') && after[used + 1..].starts_with(name_char) {
            return None;
        }
        out.push_str(&joined(value_of(&name)?, &after[used..]));
        rest = &after[used..];
    }

    out.push_str(rest);
    Some(collapsed(&out))
}

/// `found` with the text of each quoted as completion puts it on the
/// line, `open` being the quote that the word starts with.
fn quote_names(mut found: Vec<Candidate>, open: Option<char>) -> Vec<Candidate> {
    for c in &mut found {
        c.text = quoted(&c.text, open, c.done);
    }
    found
}

/// The candidates for `line` with the cursor at byte `cursor`, from what
/// msh knows itself, without running anything.
pub fn complete(line: &str, cursor: usize, sources: &dyn Sources) -> Completion {
    let (mut completion, _) = gather(line, cursor, sources);
    tidy(&mut completion.candidates);
    completion
}

/// The candidates for Tab on `line` with the cursor at byte `cursor`:
/// those of `complete`, and those that the pipelines of `from` types and
/// the programs declared with `complete` give, which start as the word
/// does.
pub fn complete_on_tab(line: &str, cursor: usize, sources: &mut dyn Sources) -> Completion {
    let (mut completion, pending) = gather(line, cursor, &*sources);

    if let Some(pending) = pending {
        for request in &pending.requests {
            let lines = sources.run(request);
            let program = matches!(request, Request::Program { .. });
            let found = ran(&lines, program, &pending.word, pending.open);
            completion.candidates.extend(found);
        }
    }
    tidy(&mut completion.candidates);
    completion
}

/// Sorts `candidates` by their text and keeps the first of each.
fn tidy(candidates: &mut Vec<Candidate>) {
    candidates.sort_by(|a, b| a.text.cmp(&b.text));
    candidates.dedup_by(|a, b| a.text == b.text);
}

/// What completion would run for the word `word`, `open` being the
/// quote that it starts with.
struct Pending {
    requests: Vec<Request>,
    word: String,
    open: Option<char>,
}

/// The candidates that `lines`, which a request gave, hold for `word`:
/// those that start as it does, with the description after a tab when a
/// `program` wrote them. A value that ends in `/` is a folder, which the
/// rest of a path may follow.
fn ran(lines: &[String], program: bool, word: &str, open: Option<char>) -> Vec<Candidate> {
    lines
        .iter()
        .map(|line| match line.split_once('\t') {
            Some((value, description)) if program => (value, Some(description)),

            _ => (line.as_str(), None),
        })
        .filter(|(value, _)| !value.is_empty() && value.starts_with(word))
        .map(|(value, description)| {
            let done = !value.ends_with('/');
            let text = quoted(value, open, done);
            let description = description.filter(|d| !d.is_empty());
            candidate(text, value.to_owned(), description, done)
        })
        .collect()
}

/// The candidates for `line` with the cursor at byte `cursor` that msh
/// knows itself, and what Tab would run for more.
fn gather(line: &str, cursor: usize, sources: &dyn Sources) -> (Completion, Option<Pending>) {
    let (words, open) = words(&line[..cursor]);
    let (start, word) = words.last().cloned().unwrap_or_default();
    let raw = &line[start..cursor];
    let index = words.len() - 1;
    let mut first = 0;

    while first < index && COMMAND_KEYWORDS.contains(&words[first].1.as_str()) {
        first += 1;
    }
    // After `run` and `exec`, a command's name is taken as it is.
    let literal = words[..first]
        .iter()
        .any(|(_, w)| w == "run" || w == "exec");
    let mut requests = Vec::new();

    let candidates = if word.starts_with('$') && !word.contains('/') {
        // A variable whose value names a folder goes on with its `/`,
        // as the folder's path would, rather than a blank.
        let mut found = variables(&word, sources);
        for c in &mut found {
            let names_folder = expanded(&c.text, sources)
                .is_some_and(|path| !c.text.ends_with('.') && sources.entries(&path).is_some());
            if names_folder {
                c.text.push('/');
                c.done = false;
            }
        }

        found
    } else if index == first && !word.contains('/') {
        quote_names(commands(&word, sources, !literal), open)
    } else if index == first {
        files(&word, raw, sources, open)
    } else {
        let command = match literal {
            true => words[first..index].to_vec(),
            false => unaliased(&words[first..index], sources),
        };

        let mut walk = Walk::new(&command[0].1, sources);
        for (_, arg) in &command[1..] {
            walk.take(arg, sources);
        }
        let declared = walk.declared().cloned();

        if declared.as_ref().is_some_and(|d| d.complete) {
            let mut after: Vec<String> = command[1..].iter().map(|(_, w)| w.clone()).collect();
            after.push(word.clone());
            requests.push(Request::Program {
                name: walk.name().to_owned(),
                words: after,
            });
        }

        if word.starts_with('-') {
            let mut found = options(&word, &command, sources);
            if let Some(declared) = &declared {
                found.extend(declared_options(&word, declared));
            }
            found
        } else {
            let kind = match &declared {
                Some(_) => walk.next_type(),
                None => option_type(&command, sources),
            };

            let mut found: Vec<Candidate> = walk
                .subcommands(sources)
                .into_iter()
                .filter(|s| s.starts_with(&word))
                .map(|s| candidate(s.clone(), s, Some("subcommand"), true))
                .collect();

            match (kind, found.is_empty()) {
                (Some(ParamType::From(source)), _) => requests.push(Request::From(source)),
                (Some(kind), _) => found.extend(by_type(&kind, &word, raw, sources, open)),
                // Subcommands are offered without files.
                (None, true) => found = files(&word, raw, sources, open),
                (None, false) => {}
            }
            found
        }
    };

    let pending = (!requests.is_empty()).then_some(Pending {
        requests,
        word: word.clone(),
        open,
    });
    (Completion { start, candidates }, pending)
}

/// The words `command`, with its first, when it names an alias, as the
/// words the alias stands for.
fn unaliased(command: &[(usize, String)], sources: &dyn Sources) -> Vec<(usize, String)> {
    let Some(((at, name), rest)) = command.split_first() else {
        return Vec::new();
    };
    let Some(words) = sources.alias(name).filter(|w| !w.is_empty()) else {
        return command.to_vec();
    };
    let words = words.into_iter().map(|w| (*at, w));
    words.chain(rest.iter().cloned()).collect()
}

/// The options of `declared` that start as `word` does, long and short,
/// with their descriptions.
fn declared_options(word: &str, declared: &Extern) -> Vec<Candidate> {
    let mut found = Vec::new();

    for option in &declared.options {
        for text in option.forms().into_iter().filter(|t| t.starts_with(word)) {
            found.push(candidate(
                text.clone(),
                text,
                option.description.as_deref(),
                true,
            ));
        }
    }
    found
}

/// The candidates for a value of type `kind`: only folders for a
/// folder, files and folders for a file or path, commands for a command,
/// the choices of a list, the names of the system's things for their
/// types, and none for the other types, whose candidates, if any, Tab
/// runs something for.
fn by_type(
    kind: &ParamType,
    word: &str,
    raw: &str,
    sources: &dyn Sources,
    open: Option<char>,
) -> Vec<Candidate> {
    match kind {
        ParamType::Folder => files(word, raw, sources, open)
            .into_iter()
            .filter(|c| !c.done)
            .collect(),

        ParamType::File | ParamType::Path | ParamType::Bool => files(word, raw, sources, open),

        ParamType::Command => quote_names(commands(word, sources, false), open),
        ParamType::Choices(choices) => choices
            .iter()
            .filter(|c| c.starts_with(word))
            .map(|c| candidate(c.clone(), c.clone(), None, true))
            .collect(),

        ParamType::Thing(thing) => {
            let names = sources.things(*thing);
            let found = names
                .into_iter()
                .filter(|n| n.starts_with(word))
                .map(|n| candidate(n.clone(), n, None, true))
                .collect();
            quote_names(found, open)
        }
        _ => Vec::new(),
    }
}

fn variables(word: &str, sources: &dyn Sources) -> Vec<Candidate> {
    let short = |v: &str| {
        let line = v.lines().next().unwrap_or("");
        match line.chars().count() > 30 || v.contains('\n') {
            true => format!("{}…", line.chars().take(30).collect::<String>()),
            false => line.to_owned(),
        }
    };

    if let Some(prefix) = word.strip_prefix("$env.") {
        return sources
            .environment()
            .into_iter()
            .filter(|(name, _)| name.starts_with(prefix))
            .map(|(name, value)| {
                let text = format!("$env.{name}");
                candidate(text.clone(), text, Some(&short(&value)), true)
            })
            .collect();
    }

    let prefix = &word[1..];
    let mut found: Vec<Candidate> = sources
        .variables()
        .into_iter()
        .filter(|(name, _)| name.starts_with(prefix))
        .map(|(name, value)| {
            let text = format!("${name}");
            candidate(text.clone(), text, Some(&short(&value)), true)
        })
        .collect();

    if "env".starts_with(prefix) {
        found.push(candidate("$env.".into(), "$env.".into(), None, false));
    }
    found
}

/// The commands whose names start with `word`, with the aliases when
/// `aliases`.
fn commands(word: &str, sources: &dyn Sources, aliases: bool) -> Vec<Candidate> {
    let named = |name: String, what: &str| candidate(name.clone(), name, Some(what), true);
    let aliases = match aliases {
        true => sources.aliases(),
        false => Vec::new(),
    };
    let functions = sources.functions().into_iter().map(|(n, _)| n);
    let builtins = crate::eval::builtins::names().into_iter().map(String::from);

    let programs = sources.programs();
    aliases
        .into_iter()
        .map(|n| named(n, "alias"))
        .chain(functions.map(|n| named(n, "function")))
        .chain(builtins.map(|n| named(n, "built-in")))
        .chain(programs.into_iter().map(|n| named(n, "program")))
        .filter(|c| c.text.starts_with(word))
        .collect()
}

/// Where the last part of the word `raw`, as typed, starts: after its
/// last `/` outside quotes.
fn last_part(raw: &str) -> usize {
    let mut quote = None;
    let mut at = 0;

    for (i, c) in raw.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(c),
            (None, '/') => at = i + 1,
            _ => {}
        }
    }
    at
}

/// `raw` without the quotes around its parts.
fn unquoted(raw: &str) -> String {
    let mut quote = None;
    let mut out = String::new();

    for c in raw.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '\'' | '"') => quote = Some(c),
            (_, c) => out.push(c),
        }
    }
    out
}

/// The entries of the folder that `word`, without its quotes, names up
/// to its last `/` whose names start as the rest does, hidden ones only
/// for a rest that starts with `.`. The folder is looked up as
/// `expanded` gives it. On the line, the word as typed, `raw`, keeps
/// what comes before its last part, with its quotes, `~` and variables,
/// and only the name completed is quoted as needed, unless the last part
/// is inside a quote that is still open. A word that ends in `~` or a
/// variable goes on with the `/` after it when that names a folder.
fn files(word: &str, raw: &str, sources: &dyn Sources, open: Option<char>) -> Vec<Candidate> {
    let full = match open {
        Some('\'') => Some(collapsed(word)),

        _ => expanded(word, sources),
    };

    let Some(full) = full else {
        return Vec::new();
    };
    let at = word.rfind('/');
    let last = &word[at.map_or(0, |at| at + 1)..];

    if full != word && (last.contains('$') || word == "~") {
        return match sources.entries(&full) {
            Some(_) => vec![candidate(
                format!("{raw}/"),
                format!("{last}/"),
                None,
                false,
            )],
            None => Vec::new(),
        };
    }

    let prefix = &word[at.map_or(0, |at| at + 1)..];
    let cut = last_part(raw);
    let kept = collapsed(&raw[..cut]);
    let inner = unquoted(&raw[cut..]);
    let inner_folder = &inner[..inner.rfind('/').map_or(0, |at| at + 1)];

    let full_folder = match full.rfind('/') {
        Some(at) => &full[..=at],
        None => "",
    };
    let listed = match full_folder {
        "" => ".",
        "/" => "/",
        f => f.trim_end_matches('/'),
    };

    let Some(entries) = sources.entries(listed) else {
        return Vec::new();
    };

    entries
        .into_iter()
        .filter(|(name, _)| name.starts_with(prefix))
        .filter(|(name, _)| prefix.starts_with('.') || !name.starts_with('.'))
        .map(|(name, folder_entry)| {
            let slash = if folder_entry { "/" } else { "" };
            let named = format!("{name}{slash}");
            let last = quoted(&format!("{inner_folder}{named}"), open, !folder_entry);
            candidate(format!("{kept}{last}"), named, None, !folder_entry)
        })
        .collect()
}

/// The script that `command` runs, if it runs one: a file it names, or
/// the first argument of `msh` that is not an option.
fn script(command: &[(usize, String)]) -> Option<&str> {
    let name = command.first()?.1.as_str();
    if name == "msh" {
        return command[1..]
            .iter()
            .map(|(_, w)| w.as_str())
            .find(|w| !w.starts_with('-'));
    }
    (name.contains('/') || name.ends_with(".msh")).then_some(name)
}

/// What a script's option shows: its type, and its default if any.
fn describe(param: &Param) -> String {
    let kind = param.kind.written();
    match &param.default {
        Some(crate::ast::Expr::Literal(l)) => {
            let default = crate::value::scalar_text(&crate::value::Value::from(l));
            format!("{kind} = {default}")
        }
        Some(_) => format!("{kind}, optional"),
        None => kind,
    }
}

fn options(word: &str, command: &[(usize, String)], sources: &dyn Sources) -> Vec<Candidate> {
    let Some((_, name)) = command.first() else {
        return Vec::new();
    };
    let mut found = Vec::new();

    if let Some((_, flags)) = sources.functions().into_iter().find(|(f, _)| f == name) {
        for flag in flags {
            let text = format!("--{flag}");
            found.push(candidate(text.clone(), text, Some("flag"), true));
        }
    } else if let Some(params) = script(command).and_then(|s| sources.params(s)) {
        for param in params {
            let text = format!("--{}", param.name);

            found.push(candidate(text.clone(), text, Some(&describe(&param)), true));
        }
    } else {
        for (_, option, what) in BUILTIN_OPTIONS.iter().filter(|(b, _, _)| b == name) {
            found.push(candidate(
                option.to_string(),
                option.to_string(),
                Some(what),
                true,
            ));
        }
    }

    found.retain(|c| c.text.starts_with(word));
    found
}

/// The type of the script option that the word before the one being
/// completed names, when it is one that takes a value.
fn option_type(command: &[(usize, String)], sources: &dyn Sources) -> Option<ParamType> {
    let previous = command.last()?.1.strip_prefix("--")?;
    let params = sources.params(script(command)?)?;
    params
        .into_iter()
        .find(|p| p.name == previous)
        .map(|p| p.kind.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eval::declarations::Declarations;
    use crate::parse::parse;

    struct Fake;

    /// The declarations that `Fake` gives.
    const DECLARED: &str = r#"
extern git push(remote?: [origin upstream], ...refs: string, --force(-f): bool "overwrite", --repo: folder)
extern cd(folder?: folder)
extern print(--n(-n): bool, ...values: any)
extern pick(choice: [red green], target: file, run: command)
extern vcs(--verbose(-v): bool "say more", -C: folder "where to run")
extern vcs remote add(name: string, url: string, -f: bool "fetch it")
extern services stop(name: service "the service")
extern sv(who: user, -n: int)
extern scm checkout(branch: from (branches), --track: from cached (branches))
extern tool(--json: bool) complete
extern tool stop(name: service, --force(-f): bool "do it anyway") complete
"#;

    impl Sources for Fake {
        fn declaration(&self, name: &str, path: &[String]) -> Option<Rc<Extern>> {
            Declarations::parse(DECLARED).get(name, path)
        }
        fn subcommands(&self, name: &str, path: &[String]) -> Vec<String> {
            Declarations::parse(DECLARED).subcommands(name, path)
        }

        fn alias(&self, name: &str) -> Option<Vec<String>> {
            let words: &[&str] = match name {
                "gr" => &["vcs", "remote"],
                "ts" => &["tool", "stop"],
                "p2" => &["printf", "%s"],
                _ => return None,
            };
            Some(words.iter().map(|w| w.to_string()).collect())
        }
        fn aliases(&self) -> Vec<String> {
            vec!["gr".into(), "ts".into(), "p2".into()]
        }

        fn things(&self, thing: Thing) -> Vec<String> {
            let names: &[&str] = match thing {
                Thing::Service => &["logsvc", "termsvc", "time svc"],
                Thing::User => &["ada", "bob"],
                _ => &[],
            };
            names.iter().map(|n| n.to_string()).collect()
        }

        fn entries(&self, folder: &str) -> Option<Vec<(String, bool)>> {
            let entries: &[(&str, bool)] = match folder {
                "." => &[("notes.txt", false), ("src", true), (".hidden", false)],
                "src" => &[("main.rs", false), ("mod", true)],
                "/" => &[("usr", true), ("Users", true)],
                "odd/My Docs" => &[("inner", true)],

                "odd" => &[
                    ("My Docs", true),
                    ("a b.txt", false),
                    ("it's.txt", false),
                    ("$x{y}", false),
                    ("plain", false),
                ],
                _ => return None,
            };
            Some(entries.iter().map(|(n, f)| (n.to_string(), *f)).collect())
        }

        fn programs(&self) -> Vec<String> {
            vec!["printf".into(), "cat".into()]
        }
        fn functions(&self) -> Vec<(String, Vec<String>)> {
            vec![("deploy".into(), vec!["dry".into(), "target".into()])]
        }

        fn variables(&self) -> Vec<(String, String)> {
            vec![
                ("status".into(), "0".into()),
                ("stuff".into(), "a\nb".into()),
                ("here".into(), "src".into()),
                ("o".into(), "odd".into()),
            ]
        }

        fn environment(&self) -> Vec<(String, String)> {
            vec![
                ("PATH".into(), "/usr/bin".into()),
                ("PWD".into(), "/".into()),
                ("HOME".into(), "/".into()),
            ]
        }

        fn params(&self, path: &str) -> Option<Vec<Param>> {
            if path != "./go.msh" && path != "go.msh" {
                return None;
            }
            let block =
                parse("param --count: int = 3\nparam --out: path\nparam --fast: bool").ok()?;

            Some(
                block
                    .statements
                    .into_iter()
                    .filter_map(|s| match s.kind {
                        crate::ast::StatementKind::Param(p) => Some(p),
                        _ => None,
                    })
                    .collect(),
            )
        }
    }

    fn texts(line: &str) -> Vec<String> {
        complete(line, line.len(), &Fake)
            .candidates
            .into_iter()
            .map(|c| c.text)
            .collect()
    }

    /// `Fake`, which also answers what Tab runs, and notes what it was
    /// asked to run.
    #[derive(Default)]
    struct Tab {
        asked: Vec<Request>,
    }

    impl Sources for Tab {
        fn entries(&self, folder: &str) -> Option<Vec<(String, bool)>> {
            Fake.entries(folder)
        }
        fn programs(&self) -> Vec<String> {
            Fake.programs()
        }

        fn functions(&self) -> Vec<(String, Vec<String>)> {
            Fake.functions()
        }
        fn variables(&self) -> Vec<(String, String)> {
            Fake.variables()
        }

        fn environment(&self) -> Vec<(String, String)> {
            Fake.environment()
        }
        fn params(&self, path: &str) -> Option<Vec<Param>> {
            Fake.params(path)
        }
        fn declaration(&self, name: &str, path: &[String]) -> Option<Rc<Extern>> {
            Fake.declaration(name, path)
        }
        fn subcommands(&self, name: &str, path: &[String]) -> Vec<String> {
            Fake.subcommands(name, path)
        }

        fn alias(&self, name: &str) -> Option<Vec<String>> {
            Fake.alias(name)
        }
        fn aliases(&self) -> Vec<String> {
            Fake.aliases()
        }
        fn things(&self, thing: Thing) -> Vec<String> {
            Fake.things(thing)
        }

        fn run(&mut self, request: &Request) -> Vec<String> {
            self.asked.push(request.clone());
            let lines: &[&str] = match request {
                Request::From(source) if source.text == "branches" => {
                    &["main", "mine", "feature/x", "with\ttab"]
                }
                Request::From(_) => &[],

                Request::Program { .. } => &[
                    "termite\tan insect",
                    "test",
                    "stop\tstops it",
                    "te dir/",
                    "tea\t",
                    "",
                ],
            };

            lines.iter().map(|l| l.to_string()).collect()
        }
    }

    /// The candidates of Tab for `line`, and what it ran for them.
    fn tab(line: &str) -> (Vec<Candidate>, Vec<Request>) {
        let mut sources = Tab::default();
        let found = complete_on_tab(line, line.len(), &mut sources);
        (found.candidates, sources.asked)
    }

    fn tab_texts(line: &str) -> Vec<String> {
        tab(line).0.into_iter().map(|c| c.text).collect()
    }

    #[test]
    fn completes_command_names() {
        assert_eq!(texts("pr"), ["print", "printf"]);
        assert_eq!(texts("ls | de"), ["deploy"]);
        assert_eq!(texts("if ca"), ["cat"]);
        let c = complete("pri", 3, &Fake);
        assert_eq!(c.candidates[0].description.as_deref(), Some("built-in"));
        assert_eq!(c.candidates[1].description.as_deref(), Some("program"));
        assert_eq!(texts("src/m"), ["src/main.rs", "src/mod/"]);
    }

    #[test]
    fn completes_files_and_folders() {
        let c = complete("cat n", 5, &Fake);
        assert_eq!(c.start, 4);
        assert_eq!(c.candidates[0].text, "notes.txt");
        assert!(c.candidates[0].done);
        assert_eq!(texts("cat "), ["notes.txt", "src/"]);

        assert_eq!(texts("cat ."), [".hidden"]);
        assert_eq!(texts("cd /U"), ["/Users/"]);
        let c = complete("cat src/", 8, &Fake);
        assert_eq!(c.candidates[1].display, "mod/");
        assert!(!c.candidates[1].done);
        assert_eq!(texts("cat 'src/ma"), ["'src/main.rs'"]);
    }

    #[test]
    fn completes_paths_with_runs_of_slashes_as_one() {
        assert_eq!(texts("cat src//m"), ["src/main.rs", "src/mod/"]);
        assert_eq!(texts("cd //U"), ["/Users/"]);
        assert_eq!(texts("cd ~//U"), ["~/Users/"]);
        assert_eq!(collapsed("a//b///c/"), "a/b/c/");
    }

    #[test]
    fn completes_paths_after_expanding_them() {
        assert_eq!(texts("cd ~/U"), ["~/Users/"]);
        assert_eq!(texts("cat $here/m"), ["$here/main.rs", "$here/mod/"]);
        // A word that ends in what expands goes on with its `/`.
        assert_eq!(texts("cd ~"), ["~/"]);
        assert_eq!(texts("cd $env.HOME"), ["$env.HOME/"]);
        assert_eq!(texts("cd $env.HO"), ["$env.HOME/"]);

        assert_eq!(texts("cd $he"), ["$here/"]);
        // A variable that names no folder is done, and a blank follows.
        assert!(complete("print $sta", 10, &Fake).candidates[0].done);
        // Only the completed name is quoted.
        assert_eq!(texts("cd $o/M"), ["$o/'My Docs'/"]);
        assert!(texts("cat $nope/x").is_empty());
        assert!(texts("cat $here.x/y").is_empty());
    }

    #[test]
    fn completes_from_declarations() {
        assert_eq!(texts("git p"), ["push"]);
        assert_eq!(texts("git push -"), ["--force", "--repo", "-f"]);
        let c = complete("git push --f", 12, &Fake);
        assert_eq!(c.candidates[0].description.as_deref(), Some("overwrite"));
        // Values by the type of their position, past options.
        assert_eq!(texts("git push o"), ["origin"]);
        assert_eq!(texts("git push --force o"), ["origin"]);
        assert!(texts("git push origin ").is_empty());

        // An option's value by the option's type.
        assert_eq!(texts("git push --repo "), ["src/"]);
        assert_eq!(texts("cd "), ["src/"]);
        assert_eq!(texts("cd -"), ["-"]);
        assert_eq!(texts("pick g"), ["green"]);
        assert_eq!(texts("pick red n"), ["notes.txt"]);
        assert_eq!(texts("pick red notes.txt ca"), ["cat"]);
        // Past what is declared, files.
        assert_eq!(texts("pick red notes.txt cat n"), ["notes.txt"]);
    }

    #[test]
    fn completes_subcommands_at_any_depth_with_the_options_above() {
        assert_eq!(texts("vcs "), ["remote"]);
        assert_eq!(texts("vcs remote "), ["add"]);
        // A subcommand may follow options, and options their values.
        assert_eq!(texts("vcs -v remote a"), ["add"]);
        assert_eq!(texts("vcs -C src remote a"), ["add"]);
        // Its own options, and those of the command above it.
        assert_eq!(texts("vcs remote add -"), ["--verbose", "-C", "-f", "-v"]);

        let c = complete("vcs remote add -f", 17, &Fake);
        assert_eq!(c.candidates[0].description.as_deref(), Some("fetch it"));
        // The value of an option that has only a short form.
        assert_eq!(texts("vcs -C "), ["src/"]);
        assert_eq!(texts("vcs remote add -C "), ["src/"]);
        // A positional argument is no subcommand, and after one none is.
        assert!(texts("vcs remote add origin ").is_empty());
        assert_eq!(texts("vcs x a"), Vec::<String>::new());
    }

    #[test]
    fn completes_the_names_of_system_things() {
        assert_eq!(texts("services stop "), ["'time svc'", "logsvc", "termsvc"]);
        assert_eq!(texts("services stop t"), ["'time svc'", "termsvc"]);
        assert_eq!(texts("sv a"), ["ada"]);
        // An option's value is no position.
        assert_eq!(texts("sv -n 3 b"), ["bob"]);
        // Past what is declared, files.
        assert_eq!(texts("sv ada "), ["notes.txt", "src/"]);
    }

    #[test]
    fn runs_from_pipelines_only_on_tab() {
        // Without Tab, nothing is run, and a `from` type gives nothing.
        assert!(texts("scm checkout m").is_empty());
        let (found, asked) = tab("scm checkout m");
        let shown: Vec<_> = found.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(shown, ["main", "mine"]);
        assert!(found.iter().all(|c| c.done && c.description.is_none()));
        let [Request::From(source)] = asked.as_slice() else {
            panic!("{asked:?}")
        };

        assert!(!source.cached);
        // Lines are taken whole, and a value that ends in `/` goes on.
        assert_eq!(tab_texts("scm checkout f"), ["feature/x"]);
        assert_eq!(tab_texts("scm checkout w"), ["'with\ttab'"]);
        let (_, asked) = tab("scm checkout --track ");
        assert!(matches!(asked.as_slice(), [Request::From(s)] if s.cached));
        // A word that is no value of the type asks for nothing.
        assert!(tab("scm checkout -").1.is_empty());
        assert!(tab("scm ").1.is_empty());
    }

    #[test]
    fn asks_programs_declared_with_complete_on_tab() {
        let (found, asked) = tab("tool stop te");
        assert_eq!(
            asked,
            [Request::Program {
                name: "tool".into(),
                words: vec!["stop".into(), "te".into()],
            }]
        );

        // Its candidates that start as the word does, with their
        // descriptions, and those that the declaration gives.
        let shown: Vec<_> = found
            .iter()
            .map(|c| (c.text.as_str(), c.description.as_deref(), c.done))
            .collect();

        assert_eq!(
            shown,
            [
                ("'te dir'/", None, false),
                ("tea", None, true),
                ("termite", Some("an insect"), true),
                ("termsvc", None, true),
                ("test", None, true),
            ]
        );

        // Without Tab, only the declaration's.
        assert_eq!(texts("tool stop te"), ["termsvc"]);
        // The words after the name, as typed, the last empty after a
        // blank; options too are asked for.
        let (_, asked) = tab("tool --json ");
        assert_eq!(
            asked,
            [Request::Program {
                name: "tool".into(),
                words: vec!["--json".into(), String::new()],
            }]
        );

        let (found, _) = tab("tool stop --f");
        let shown: Vec<_> = found.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(shown, ["--force"]);
        // The command's name, variables, and commands without `complete`
        // ask for nothing.
        assert!(tab("too").1.is_empty());
        assert!(tab("tool $sta").1.is_empty());
        assert!(tab("vcs remote add ").1.is_empty());
    }

    #[test]
    fn reads_an_alias_as_the_words_it_stands_for() {
        let c = complete("g", 1, &Fake);
        let gr = c.candidates.iter().find(|c| c.text == "gr").unwrap();
        assert_eq!(gr.description.as_deref(), Some("alias"));
        assert_eq!(texts("gr "), ["add"]);
        assert_eq!(texts("gr add -"), ["--verbose", "-C", "-f", "-v"]);
        let (_, asked) = tab("ts l");

        assert_eq!(
            asked,
            [Request::Program {
                name: "tool".into(),
                words: vec!["stop".into(), "l".into()],
            }]
        );

        assert_eq!(texts("ts l"), ["logsvc"]);
        // After `run` and `exec`, and as a value, a name is no alias.
        assert!(!texts("run gr").contains(&"gr".to_string()));
        assert!(texts("gr").contains(&"gr".to_string()));
        assert!(texts("run gr ").contains(&"notes.txt".to_string()));
        assert!(!texts("pick red notes.txt g").contains(&"gr".to_string()));
    }

    #[test]
    fn quotes_names_that_would_not_stay_one_word() {
        assert_eq!(texts("cat odd/a"), ["odd/'a b.txt'"]);
        assert_eq!(texts("cat odd/pl"), ["odd/plain"]);
        // A folder's quote stays open for the rest of the path.
        assert_eq!(texts("cd odd/M"), ["odd/'My Docs'/"]);
        assert_eq!(texts("cat odd/i"), ["odd/\"it's.txt\""]);
        assert_eq!(texts("cat odd/$"), ["odd/'$x{y}'"]);
        // A word that starts with a quote is completed inside it.
        assert_eq!(texts("cat 'odd/p"), ["'odd/plain'"]);
        assert_eq!(texts("cat \"odd/$"), ["\"odd/\\$x\\{y}\""]);

        // A folder's quote is closed before its `/`, and a word whose
        // quote was closed goes on quoted anew.
        assert_eq!(texts("cd 'odd/M"), ["'odd/My Docs'/"]);
        // A part whose quote is closed stays as typed, and only the
        // name completed after it is quoted, as it needs.
        assert_eq!(texts("cd 'odd/My Docs'/"), ["'odd/My Docs'/inner/"]);
        assert_eq!(texts("cd odd/'My Docs'/i"), ["odd/'My Docs'/inner/"]);
        assert_eq!(texts("cd odd/'M"), ["odd/'My Docs'/"]);
        // Variables and options are not names.
        assert_eq!(texts("print $env.P"), ["$env.PATH", "$env.PWD/"]);
    }

    #[test]
    fn completes_variables() {
        assert_eq!(texts("print $st"), ["$status", "$stuff"]);
        assert_eq!(texts("print $e"), ["$env."]);
        assert_eq!(texts("print $env.P"), ["$env.PATH", "$env.PWD/"]);
        let c = complete("$stu", 4, &Fake);
        assert_eq!(c.candidates[0].description.as_deref(), Some("a…"));
    }

    #[test]
    fn completes_declared_options() {
        assert_eq!(texts("deploy x --"), ["--dry", "--target"]);
        assert_eq!(texts("./go.msh --c"), ["--count"]);
        let c = complete("msh go.msh --", 13, &Fake);
        let shown: Vec<_> = c.candidates.iter().map(|c| c.description.clone()).collect();

        assert_eq!(
            shown,
            [
                Some("int = 3".to_string()),
                Some("bool".to_string()),
                Some("path".to_string())
            ]
        );

        assert_eq!(texts("print -"), ["--n", "-n"]);
        assert_eq!(texts("kill -T"), ["-TERM", "-TSTP"]);
        // A path option's value is a file; an int's has no candidates.
        assert_eq!(texts("./go.msh --out n"), ["notes.txt"]);
        assert!(texts("./go.msh --count ").is_empty());
        assert_eq!(texts("./go.msh --fast n"), ["notes.txt"]);
    }
}
