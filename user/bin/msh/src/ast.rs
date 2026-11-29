//! The syntax tree of msh's command language.

use std::rc::Rc;

/// A script, or a line typed at the prompt: statements in order.
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub statements: Vec<Statement>,
}

/// A statement, with the line it starts on.
#[derive(Clone, Debug, PartialEq)]
pub struct Statement {
    pub line: usize,
    pub kind: StatementKind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum StatementKind {
    /// `let name = value`.
    Let {
        name: String,
        value: Expr,
    },

    /// `name = value`, `name += value` or `name -= value`, where the
    /// target may be `env.NAME` and have a path, as `cfg.port` does.
    Assign {
        target: Variable,
        op: AssignOp,
        value: Expr,
    },

    /// A pipeline of commands, perhaps run in the background.
    Pipeline(Pipeline),
    /// An expression in parentheses at the start of a line.
    Expr(Expr),

    If {
        condition: Condition,
        then: Block,
        otherwise: Option<Block>,
    },
    While {
        condition: Condition,
        body: Block,
    },

    For {
        name: String,
        items: Expr,
        body: Block,
    },
    Match {
        value: Expr,
        arms: Vec<Arm>,
    },
    Fn(Function),
    Param(Param),

    Try {
        body: Block,
        name: String,
        handler: Block,
    },
    Use(Word),

    Return(Option<Expr>),
    /// `delete $name`, `delete env.NAME`, or with a path, as in
    /// `delete $env.PATH.1`.
    Delete(Variable),
    /// `extern name(…)`, or `extern name sub(…)` and deeper.
    Extern(Extern),
}

/// What a command, or a subcommand of it, takes, as `extern` declares
/// it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Extern {
    pub command: String,
    /// The subcommands below the command, outermost first, whose
    /// arguments these are; none for the command's own.
    pub subcommands: Vec<String>,

    pub positional: Vec<Positional>,
    pub options: Vec<Declared>,
    /// Written with `complete` after the parentheses: the program
    /// gives the candidates for its arguments itself.
    pub complete: bool,
}

impl Extern {
    /// The declared option that `word`, `--name` or `-x`, with or
    /// without `=value`, names.
    pub fn option(&self, word: &str) -> Option<&Declared> {
        let word = word.split('=').next().unwrap_or(word);
        self.options.iter().find(|o| match word.strip_prefix("--") {
            Some(name) => o.long.as_deref() == Some(name),
            None => o.short.is_some() && o.short.as_deref() == word.strip_prefix('-'),
        })
    }

    /// The type of the positional argument at `position`, or of the rest
    /// past the others; `None` past all of them.
    pub fn positional_type(&self, position: usize) -> Option<&ParamType> {
        let item = self
            .positional
            .get(position)
            .or_else(|| self.positional.iter().find(|p| p.rest))?;
        Some(&item.kind)
    }

    /// The type of the value of the option `word`, when it names one that
    /// takes its value from the next word.
    pub fn option_value(&self, word: &str) -> Option<&ParamType> {
        let option = self.option(word)?;
        (option.kind != ParamType::Bool && !word.contains('=')).then_some(&option.kind)
    }
}

/// A positional argument that `extern` declares.
#[derive(Clone, Debug, PartialEq)]
pub struct Positional {
    pub label: String,
    pub kind: ParamType,
    /// Written with `?` after its label.
    pub optional: bool,
    /// `...label`, which takes all the remaining positional arguments.
    pub rest: bool,
    pub description: Option<String>,
}

/// An option that `extern` declares: `--long`, `-short`, or both, as
/// `--long(-short)`.
#[derive(Clone, Debug, PartialEq)]
pub struct Declared {
    pub long: Option<String>,
    pub short: Option<String>,
    /// `bool` for an option that takes no value.
    pub kind: ParamType,
    pub description: Option<String>,
}

impl Declared {
    /// Whether `other` declares the option of the same name: the same
    /// long form, or, for two that have only a short form, the same
    /// short one.
    pub fn same_name(&self, other: &Declared) -> bool {
        match (&self.long, &other.long) {
            (Some(a), Some(b)) => a == b,
            (None, None) => self.short == other.short,
            _ => false,
        }
    }

    /// The forms the option is typed in: `--long`, then `-short`.
    pub fn forms(&self) -> Vec<String> {
        let long = self.long.iter().map(|l| format!("--{l}"));
        long.chain(self.short.iter().map(|s| format!("-{s}")))
            .collect()
    }
}

/// How an assignment changes its target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssignOp {
    /// `=`
    Set,
    /// `+=`
    Append,
    /// `-=`
    Remove,
}

/// The condition of `if` and `while`.
#[derive(Clone, Debug, PartialEq)]
pub enum Condition {
    Expr(Expr),
    Command(Pipeline),
}

/// Commands joined by `|`.
#[derive(Clone, Debug, PartialEq)]
pub struct Pipeline {
    pub commands: Vec<Command>,
    /// Started with `&`.
    pub background: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// A program, function or built-in command with its arguments.
    Simple(Simple),
    /// An expression in parentheses as a pipeline's command.
    Expr(Expr),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Simple {
    /// The `NAME=value` words before the command.
    pub environment: Vec<(String, Word)>,
    /// The command's name and arguments.
    pub words: Vec<Argument>,
    pub redirections: Vec<Redirection>,
}

/// An argument: a word, or a block such as `{ $it + 1 }`.
#[derive(Clone, Debug, PartialEq)]
pub enum Argument {
    Word(Word),
    Block(Block),
}

/// A word: its parts, joined into one argument, unless it is a single
/// `$list...`, which gives one argument for each item.
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub parts: Vec<WordPart>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum WordPart {
    /// Text as written outside quotes, where glob patterns count.
    Bare(String),
    /// Text from quotes or escapes, where they do not.
    Quoted(String),

    /// `$name`, `$name.field.0`, or `$name...`.
    Variable(Variable),
    /// A double-quoted string's `{expr}`, or `(expr)` in a word.
    Expr(Expr),
    /// `~`, or `~name` with the user's name, at the start of a bare word,
    /// alone or before `/`.
    Home(Option<String>),
}

/// A variable with the fields and items read from it.
#[derive(Clone, Debug, PartialEq)]
pub struct Variable {
    /// `env.NAME` reads an environment variable.
    pub environment: bool,
    pub name: String,
    pub path: Vec<Access>,
    /// `$list...`.
    pub spread: bool,
}

/// `.name`, `.0`, or a component computed when the path is read:
/// `.$name` or `.(expr)`.
#[derive(Clone, Debug, PartialEq)]
pub enum Access {
    Field(String),
    Item(usize),
    /// Selects an item for a whole number of zero or more, and a field
    /// for a string.
    Computed(Box<Expr>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Redirection {
    pub kind: RedirectionKind,
    pub target: Word,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RedirectionKind {
    /// `<`
    Input,
    /// `>`
    Output,
    /// `>>`
    Append,

    /// `2>`
    Error,
    /// `2>&1`, whose target is empty.
    ErrorToOutput,
    /// `>&2`, whose target is empty.
    OutputToError,
    /// `2>` that appends, which the syntax lacks: what the programs that
    /// a built-in command or function redirected with `2>` starts take.
    ErrorAppend,
}

/// An expression.
#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Literal(Literal),
    /// A double-quoted string, with its interpolations.
    String(Vec<StringPart>),
    Variable(Variable),
    List(Vec<Expr>),
    Record(Vec<(String, Expr)>),
    Unary(Unary, Box<Expr>),
    Binary(Binary, Box<Expr>, Box<Expr>),

    Access(Box<Expr>, Access),
    /// A pipeline in parentheses, whose value or output it gives.
    Pipeline(Box<Pipeline>),
    /// A block, as an argument of `each` or `where`.
    Block(Block),
    /// Words, as the items of `for`, each a string after expansion.
    Words(Vec<Word>),
    /// `(command)?` or `(expr)?`, whose error returns to the caller of
    /// the function it is in.
    Propagate(Box<Expr>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum StringPart {
    Text(String),
    Expr(Expr),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Literal {
    Int(i64),
    Float(f64),
    /// In bytes.
    Size(i64),

    /// In nanoseconds.
    Duration(i64),
    Date(Date),
    String(String),
    Bool(bool),
    Null,
}

/// A date: seconds and nanoseconds since 1970-01-01T00:00:00Z, and the
/// offset it was written with, in seconds, or `None` for the system's
/// time zone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Date {
    /// For a date without an offset, the local time as if it were UTC.
    pub seconds: i64,
    pub nanos: u32,
    pub offset: Option<i32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unary {
    Negate,
    Not,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Binary {
    Multiply,
    Divide,
    Remainder,
    Add,
    Subtract,
    Default,
    Equal,

    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    Matches,
    NotMatches,
    And,
    Or,
}

/// An arm of `match`.
#[derive(Clone, Debug, PartialEq)]
pub struct Arm {
    pub pattern: Pattern,
    pub guard: Option<Expr>,
    pub body: Block,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Pattern {
    Literal(Literal),
    Any,
    Bind(String),
    Range(Literal, Literal),

    List {
        items: Vec<Pattern>,
        rest: Option<String>,
    },
    Record(Vec<(String, Pattern)>),
    Either(Vec<Pattern>),
}

/// `fn name(arg, --flag = default) { }`.
#[derive(Clone, Debug, PartialEq)]
pub struct Function {
    pub name: String,
    pub arguments: Vec<String>,
    pub flags: Vec<(String, Option<Expr>)>,
    /// The types written after arguments, by their names, and after
    /// flags, by `--name`.
    pub types: Vec<(String, ParamType)>,
    pub body: Block,
}

impl Function {
    /// The type written after the argument `key`, or the flag `--key`.
    pub fn type_of(&self, key: &str) -> Option<&ParamType> {
        self.types.iter().find(|(k, _)| k == key).map(|(_, t)| t)
    }

    /// Whether the flag `name` takes no value: its type is `bool`, or its
    /// default a boolean.
    pub fn bool_flag(&self, name: &str) -> bool {
        let default = self.flags.iter().find(|(n, _)| n == name).map(|(_, d)| d);
        matches!(self.type_of(&format!("--{name}")), Some(ParamType::Bool))
            || matches!(default, Some(Some(Expr::Literal(Literal::Bool(_)))))
    }

    /// What the function takes, as `extern` would declare it, when it
    /// gives any of its arguments or flags a type; the others are `any`.
    pub fn declaration(&self) -> Option<Extern> {
        if self.types.is_empty() {
            return None;
        }
        let kind = |key: &str| self.type_of(key).cloned().unwrap_or(ParamType::Any);

        Some(Extern {
            command: self.name.clone(),
            subcommands: Vec::new(),

            positional: self
                .arguments
                .iter()
                .map(|a| Positional {
                    label: a.clone(),
                    kind: kind(a),
                    optional: false,
                    rest: false,
                    description: None,
                })
                .collect(),

            options: self
                .flags
                .iter()
                .map(|(n, _)| Declared {
                    long: Some(n.clone()),
                    short: None,

                    kind: match self.bool_flag(n) {
                        true => ParamType::Bool,
                        false => kind(&format!("--{n}")),
                    },
                    description: None,
                })
                .collect(),

            complete: false,
        })
    }
}

/// `param --name: type = default`.
#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub name: String,
    pub kind: ParamType,
    pub default: Option<Expr>,
}

/// The type of a script's option, of a declared argument or option, or
/// of a function's.
#[derive(Clone, Debug, PartialEq)]
pub enum ParamType {
    String,
    Int,

    Float,
    Bool,
    Size,
    Duration,
    Date,
    /// A file or a folder.
    Path,

    Folder,
    File,
    /// A command's name.
    Command,
    List,
    Any,

    /// One of the words.
    Choices(Vec<String>),
    /// The name of a thing of the system, which msh lists.
    Thing(Thing),
    /// `from (pipeline)` or `from cached (pipeline)`.
    From(Rc<Source>),
}

/// A kind of thing of the system whose names msh lists for completion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Thing {
    Service,
    User,
    App,
    Permission,
    Volume,
    Device,
}

impl Thing {
    pub const ALL: [(Thing, &str); 6] = [
        (Thing::Service, "service"),
        (Thing::User, "user"),
        (Thing::App, "app"),
        (Thing::Permission, "permission"),
        (Thing::Volume, "volume"),
        (Thing::Device, "device"),
    ];

    /// The thing that the type `name` stands for, if it is one.
    pub fn named(name: &str) -> Option<Thing> {
        Thing::ALL.iter().find(|(_, n)| *n == name).map(|(t, _)| *t)
    }

    /// The type's name.
    pub fn name(self) -> &'static str {
        Thing::ALL
            .iter()
            .find(|(t, _)| *t == self)
            .map_or("", |(_, n)| n)
    }
}

/// The pipeline of a `from` type, whose output or value gives the
/// candidates of completion.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    /// Written `from cached`, whose candidates may be kept for the line.
    pub cached: bool,
    /// The text in the parentheses, as written.
    pub text: String,
    pub expr: Expr,
}

impl ParamType {
    /// The type as it is written.
    pub fn written(&self) -> String {
        let name = match self {
            ParamType::String => "string",
            ParamType::Int => "int",
            ParamType::Float => "float",
            ParamType::Bool => "bool",
            ParamType::Size => "size",
            ParamType::Duration => "duration",
            ParamType::Date => "date",
            ParamType::Path => "path",

            ParamType::Folder => "folder",
            ParamType::File => "file",
            ParamType::Command => "command",
            ParamType::List => "list",
            ParamType::Any => "any",
            ParamType::Choices(words) => return format!("[{}]", words.join(" ")),
            ParamType::Thing(thing) => thing.name(),
            ParamType::From(source) => {
                let cached = if source.cached { "cached " } else { "" };
                return format!("from {cached}({})", source.text);
            }
        };

        name.into()
    }
}
