use crate::parser::{compile, Expr, Stmt};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    fmt,
    io::Write,
    path::{Path, PathBuf},
    rc::Rc,
};

const MAX_DEPTH: usize = 500;

#[derive(Clone)]
pub enum Value {
    Number(f64),
    Str(String),
    Bool(bool),
    Null,
    Builtin(&'static str),
    Object(Object),
    Function(Rc<Function>),
    Array(Array),
    Module(Env),
    Class(Rc<Class>),
    Instance(Rc<Instance>),
    Bound(Rc<Bound>),
    // a method bound to its receiver
    Method(Box<Value>, &'static str),
}

type Array = Rc<RefCell<Vec<Value>>>;
// a Vec keeps properties in insertion order
type Object = Rc<RefCell<Vec<(String, Value)>>>;

// Where a piece of code was written: relative imports, the top scope
// and error messages follow the code, not whoever calls it.
pub struct Origin {
    base: PathBuf,
    root: Env,
    file: String,
    // the lines of that file, for error messages
    source: Vec<String>,
}

pub struct Class {
    name: String,
    parent: Option<Rc<Class>>,
    constructor: Option<Rc<Function>>,
    methods: Vec<(String, Rc<Function>)>,
    // static methods, as plain functions
    statics: Object,
}

pub struct Instance {
    class: Rc<Class>,
    props: Object,
}

impl Instance {
    pub fn props(&self) -> Object {
        self.props.clone()
    }
}

// A method together with the object it was read from. `home` is the class
// that defines it, which is where `super` starts looking.
pub struct Bound {
    func: Rc<Function>,
    this: Option<Value>,
    home: Option<Rc<Class>>,
}

pub struct Function {
    origin: Rc<Origin>,
    name: String,
    params: Vec<String>,
    body: Rc<Vec<Stmt>>,
    env: Env,
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        use Value::*;
        match (self, other) {
            (Number(a), Number(b)) => a == b,
            (Str(a), Str(b)) => a == b,
            (Bool(a), Bool(b)) => a == b,
            (Null, Null) => true,
            (Builtin(a), Builtin(b)) => a == b,
            (Object(a), Object(b)) => Rc::ptr_eq(a, b),
            (Function(a), Function(b)) => Rc::ptr_eq(a, b),
            (Array(a), Array(b)) => Rc::ptr_eq(a, b),
            (Module(a), Module(b)) => Rc::ptr_eq(a, b),
            (Class(a), Class(b)) => Rc::ptr_eq(a, b),
            (Instance(a), Instance(b)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl Value {
    // depth limit: an array may contain itself
    fn show(&self, f: &mut fmt::Formatter, depth: usize) -> fmt::Result {
        match self {
            Value::Module(_) => write!(f, "[module]"),
            Value::Class(c) => write!(f, "[class {}]", c.name),
            Value::Bound(b) => write!(f, "[function {}]", b.func.name),
            Value::Instance(_) if depth > 5 => write!(f, "[...]"),
            Value::Instance(i) => {
                write!(f, "{} ", i.class.name)?;
                Value::Object(i.props.clone()).show(f, depth)
            }
            Value::Array(_) if depth > 5 => write!(f, "[...]"),
            Value::Array(items) => {
                write!(f, "[")?;
                for (i, v) in items.borrow().iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    v.show(f, depth + 1)?;
                }
                write!(f, "]")
            }
            Value::Method(_, name) => write!(f, "[function {name}]"),
            Value::Number(n) => write!(f, "{n}"),
            Value::Str(s) => write!(f, "{s}"),
            Value::Bool(b) => write!(f, "{b}"),
            Value::Null => write!(f, "null"),
            Value::Builtin(name) => write!(f, "[function {name}]"),
            Value::Object(_) if depth > 5 => write!(f, "{{...}}"),
            Value::Object(props) => {
                write!(f, "{{")?;
                for (i, (k, v)) in props.borrow().iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{k}: ")?;
                    v.show(f, depth + 1)?;
                }
                write!(f, "}}")
            }
            Value::Function(func) => write!(f, "[function {}]", func.name),
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.show(f, 0)
    }
}

// Manual: deriving would recurse forever through closures.
impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Number(n) => *n != 0.0 && !n.is_nan(),
        Value::Str(s) => !s.is_empty(),
        Value::Bool(b) => *b,
        Value::Null => false,
        Value::Builtin(_) | Value::Object(_) | Value::Function(_) | Value::Array(_) | Value::Method(..) | Value::Module(_)
        | Value::Class(_) | Value::Instance(_) | Value::Bound(_) => true,
    }
}

type Env = Rc<Scope>;

pub struct Scope {
    // the bool marks a const
    vars: RefCell<HashMap<String, (Value, bool)>>,
    parent: Option<Env>,
}

impl Scope {
    fn child(parent: Option<Env>) -> Env {
        Rc::new(Scope { vars: RefCell::new(HashMap::new()), parent })
    }

    fn get(&self, name: &str) -> Option<Value> {
        match self.vars.borrow().get(name) {
            Some((v, _)) => Some(v.clone()),
            None => self.parent.as_ref()?.get(name),
        }
    }

    fn assign(&self, name: &str, value: Value) -> Result<(), String> {
        if let Some(slot) = self.vars.borrow_mut().get_mut(name) {
            if slot.1 {
                return Err(format!("cannot assign to const '{name}'"));
            }
            slot.0 = value;
            return Ok(());
        }
        match &self.parent {
            Some(p) => p.assign(name, value),
            None => Err(format!("'{name}' is not defined")),
        }
    }

    fn declare(&self, name: &str, value: Value, constant: bool) -> Result<(), String> {
        let mut vars = self.vars.borrow_mut();
        if vars.contains_key(name) {
            return Err(format!("'{name}' is already declared"));
        }
        vars.insert(name.to_string(), (value, constant));
        Ok(())
    }
}

// A missing file or a syntax error has no place yet: name the file it came from.
fn locate_error(path: &Path, e: Error) -> Error {
    if e.place.is_some() {
        e
    } else {
        Error { message: format!("{}: {}", path.display(), e.message), ..e }
    }
}

// Only declarations need a scope of their own
fn declares(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::At(_, _, inner) => declares(inner),
        Stmt::Let { .. } | Stmt::Function { .. } | Stmt::Class { .. } | Stmt::Import(_, Some(_)) => true,
        _ => false,
    }
}

/// Where in the code an error happened
#[derive(Debug, Clone)]
pub struct Place {
    pub file: String,
    pub line: usize,
    pub column: usize,
    pub snippet: String,
}

/// An error in a Nova program
#[derive(Debug, Clone)]
pub struct Error {
    pub message: String,
    pub place: Option<Place>,
    /// Where the failing code was called from, innermost first
    pub trace: Vec<(String, usize)>,
    // call depth at the last step of `trace`
    depth: usize,
}

impl Error {
    pub fn new(message: impl Into<String>) -> Self {
        Error { message: message.into(), place: None, trace: Vec::new(), depth: 0 }
    }
}

impl From<String> for Error {
    fn from(message: String) -> Self {
        Error::new(message)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}", self.message)?;
        let Some(place) = &self.place else { return Ok(()) };
        let line = place.line.to_string();
        let pad = " ".repeat(line.len());
        let file = if place.file.is_empty() { "<input>" } else { &place.file };
        write!(f, "\n{pad}--> {file}:{}:{}", place.line, place.column)?;
        if !place.snippet.is_empty() {
            let spaces = " ".repeat(place.column.saturating_sub(1));
            write!(f, "\n{pad} |\n{line} | {}\n{pad} | {spaces}^", place.snippet)?;
        }
        for (file, line) in &self.trace {
            let file = if file.is_empty() { "<input>" } else { file };
            write!(f, "\n{pad} = called from {file}:{line}")?;
        }
        Ok(())
    }
}

// What `catch (e)` receives
fn error_value(e: &Error) -> Value {
    let (file, line, column) = match &e.place {
        Some(p) => (
            if p.file.is_empty() { Value::Null } else { Value::Str(p.file.clone()) },
            Value::Number(p.line as f64),
            Value::Number(p.column as f64),
        ),
        None => (Value::Null, Value::Null, Value::Null),
    };
    let props = vec![
        ("message".to_string(), Value::Str(e.message.clone())),
        ("file".to_string(), file),
        ("line".to_string(), line),
        ("column".to_string(), column),
    ];
    Value::Object(Rc::new(RefCell::new(props)))
}

// Why execution stopped early
enum Signal {
    Return(Value),
    Break,
    Continue,
    Error(Error),
}

impl From<String> for Signal {
    fn from(e: String) -> Self {
        Signal::Error(Error::new(e))
    }
}

impl From<&str> for Signal {
    fn from(e: &str) -> Self {
        Signal::Error(Error::new(e))
    }
}

impl From<Error> for Signal {
    fn from(e: Error) -> Self {
        Signal::Error(e)
    }
}

pub struct Interpreter {
    env: Env,
    depth: usize,
    origin: Rc<Origin>,
    modules: HashMap<PathBuf, Env>,
    // files already included, per top scope
    imported: HashSet<(usize, PathBuf)>,
    // dependency name -> its main file, filled by `nova run`
    pub deps: HashMap<String, PathBuf>,
}

impl Default for Interpreter {
    fn default() -> Self {
        let builtins = Scope::child(None);
        for name in ["print", "input", "num", "readFile", "writeFile", "now"] {
            builtins.vars.borrow_mut().insert(name.into(), (Value::Builtin(name), true));
        }
        let mut math: Vec<(String, Value)> = ["floor", "ceil", "round", "abs", "sqrt", "pow", "min", "max", "random"]
            .into_iter()
            .map(|name| (name.to_string(), Value::Builtin(name)))
            .collect();
        math.push(("PI".into(), Value::Number(std::f64::consts::PI)));
        let http = [("get", "httpGet"), ("post", "httpPost")]
            .map(|(key, id)| (key.to_string(), Value::Builtin(id)));
        let json = [("parse", "jsonParse"), ("stringify", "jsonStringify")]
            .map(|(key, id)| (key.to_string(), Value::Builtin(id)));
        for (name, value) in [
            ("JSON", Value::Object(Rc::new(RefCell::new(json.to_vec())))),
            ("http", Value::Object(Rc::new(RefCell::new(http.to_vec())))),
            ("Math", Value::Object(Rc::new(RefCell::new(math)))),
            ("args", Value::Array(Rc::default())),
        ] {
            builtins.vars.borrow_mut().insert(name.into(), (value, true));
        }
        let globals = Scope::child(Some(builtins));
        Interpreter {
            env: globals.clone(),
            depth: 0,
            origin: Rc::new(Origin { base: PathBuf::new(), root: globals, file: String::new(), source: Vec::new() }),
            modules: HashMap::new(),
            imported: HashSet::new(),
            deps: HashMap::new(),
        }
    }
}

impl Interpreter {
    /// Returns the value of the last statement if it was an expression.
    pub fn run(&mut self, program: &[Stmt]) -> Result<Option<Value>, Error> {
        match self.block(program) {
            Ok(v) => Ok(v),
            Err(Signal::Error(e)) => Err(e),
            Err(Signal::Return(_)) => Err(Error::new("'return' outside a function")),
            Err(Signal::Break | Signal::Continue) => {
                Err(Error::new("'break'/'continue' outside a loop"))
            }
        }
    }

    /// The text that error messages quote, for code typed in the REPL.
    pub fn set_source(&mut self, text: &str) {
        let origin = Origin {
            base: self.origin.base.clone(),
            root: self.origin.root.clone(),
            file: self.origin.file.clone(),
            source: text.lines().map(str::to_string).collect(),
        };
        self.origin = Rc::new(origin);
    }

    /// The words after the file name on the command line.
    pub fn set_args(&mut self, args: Vec<String>) {
        let list = args.into_iter().map(Value::Str).collect();
        if let Some(builtins) = &self.origin.root.parent {
            let value = Value::Array(Rc::new(RefCell::new(list)));
            builtins.vars.borrow_mut().insert("args".into(), (value, true));
        }
    }

    fn locate(&self, path: &Path) -> Result<PathBuf, String> {
        let mut target = self.origin.base.join(path);
        // no extension given: try .nova, then .nv
        if target.extension().is_none() {
            if let Some(found) = ["nova", "nv"]
                .iter()
                .map(|ext| target.with_extension(ext))
                .find(|p| p.is_file())
            {
                target = found;
            } else if let Some(main) = path.to_str().and_then(|n| self.deps.get(n)) {
                // no local file with that name: use the dependency
                target = main.clone();
            }
        }
        target.canonicalize().map_err(|e| format!("{}: {e}", path.display()))
    }

    // Runs the file with `root` as its top scope
    fn run_file(&mut self, full: &Path, root: Env) -> Result<Option<Value>, Error> {
        let text = std::fs::read_to_string(full).map_err(|e| Error::new(e.to_string()))?;
        let program = compile(&text).map_err(Error::new)?;
        let origin = Origin {
            base: full.parent().map(Path::to_path_buf).unwrap_or_default(),
            root: root.clone(),
            file: full.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            source: text.lines().map(str::to_string).collect(),
        };
        let previous = std::mem::replace(&mut self.origin, Rc::new(origin));
        let env = std::mem::replace(&mut self.env, root);
        let result = self.run(&program);
        self.origin = previous;
        self.env = env;
        result
    }

    /// `import "x";` and the main file: names land in the current top scope.
    pub fn load(&mut self, path: &Path) -> Result<Option<Value>, Error> {
        let full = self.locate(path)?;
        let key = (Rc::as_ptr(&self.origin.root) as usize, full.clone());
        if !self.imported.insert(key.clone()) {
            return Ok(None);
        }
        let root = self.origin.root.clone();
        let before: HashSet<String> = root.vars.borrow().keys().cloned().collect();
        let result = self.run_file(&full, root.clone());
        if result.is_err() {
            // a failed import leaves nothing behind, so it can be retried
            self.imported.remove(&key);
            root.vars.borrow_mut().retain(|name, _| before.contains(name));
        }
        result.map_err(|e| locate_error(path, e))
    }

    // `import "x" as y;`: the file gets a top scope of its own
    fn module(&mut self, path: &Path) -> Result<Env, Error> {
        let full = self.locate(path)?;
        if let Some(env) = self.modules.get(&full) {
            return Ok(env.clone());
        }
        let env = Scope::child(self.origin.root.parent.clone()); // sees only the builtins
        self.modules.insert(full.clone(), env.clone()); // before running: stops cycles
        if let Err(e) = self.run_file(&full, env.clone()) {
            self.modules.remove(&full);
            return Err(locate_error(path, e));
        }
        Ok(env)
    }

    fn block(&mut self, body: &[Stmt]) -> Result<Option<Value>, Signal> {
        let mut last = None;
        for stmt in body {
            last = self.exec(stmt)?;
        }
        Ok(last)
    }

    // Runs body in `env`, then restores the previous scope, even on error.
    fn within(&mut self, env: Env, body: &[Stmt]) -> Result<(), Signal> {
        let previous = std::mem::replace(&mut self.env, env);
        let result = self.block(body);
        self.env = previous;
        result.map(|_| ())
    }

    fn scoped(&mut self, stmt: &Stmt) -> Result<(), Signal> {
        if !declares(stmt) {
            return self.exec(stmt).map(|_| ());
        }
        let env = Scope::child(Some(self.env.clone()));
        self.within(env, std::slice::from_ref(stmt))
    }

    fn exec(&mut self, stmt: &Stmt) -> Result<Option<Value>, Signal> {
        match stmt {
            Stmt::Expr(e) => return Ok(Some(self.eval(e)?)),
            Stmt::At(line, col, inner) => {
                return match self.exec(inner) {
                    Err(Signal::Error(mut e)) => {
                        let file = self.origin.file.clone();
                        if e.place.is_none() {
                            let snippet = self
                                .origin
                                .source
                                .get(line.saturating_sub(1))
                                .map(|l| l.trim_end().to_string())
                                .unwrap_or_default();
                            e.place = Some(Place { file, line: *line, column: *col, snippet });
                            e.depth = self.depth;
                        } else if self.depth < e.depth {
                            // the error came out of a function call made on this line
                            e.trace.push((file, *line));
                            e.depth = self.depth;
                        }
                        Err(Signal::Error(e))
                    }
                    other => other,
                };
            }
            Stmt::Let { name, value, constant } => {
                let v = self.eval(value)?;
                self.env.declare(name, v, *constant)?;
            }
            Stmt::Function { name, params, body } => {
                let func = Function {
                    origin: self.origin.clone(),
                    name: name.clone(),
                    params: params.clone(),
                    body: body.clone(),
                    env: self.env.clone(),
                };
                self.env.declare(name, Value::Function(Rc::new(func)), false)?;
            }
            Stmt::Class { name, parent, methods } => {
                let parent = match parent {
                    Some(e) => match self.eval(e)? {
                        Value::Class(c) => Some(c),
                        other => return Err(format!("'{other}' is not a class").into()),
                    },
                    None => None,
                };
                let mut constructor = None;
                let mut instance_methods = Vec::new();
                let statics = Object::default();
                for m in methods {
                    let func = Rc::new(Function {
                        origin: self.origin.clone(),
                        name: m.name.clone(),
                        params: m.params.clone(),
                        body: m.body.clone(),
                        env: self.env.clone(),
                    });
                    if m.is_static {
                        statics.borrow_mut().push((m.name.clone(), Value::Function(func)));
                    } else if m.name == "constructor" {
                        constructor = Some(func);
                    } else {
                        instance_methods.push((m.name.clone(), func));
                    }
                }
                let class = Class { name: name.clone(), parent, constructor, methods: instance_methods, statics };
                self.env.declare(name, Value::Class(Rc::new(class)), false)?;
            }
            Stmt::Return(e) => {
                let v = match e {
                    Some(e) => self.eval(e)?,
                    None => Value::Null,
                };
                return Err(Signal::Return(v));
            }
            Stmt::Block(body) => {
                if body.iter().any(declares) {
                    let env = Scope::child(Some(self.env.clone()));
                    self.within(env, body)?;
                } else {
                    self.block(body)?;
                }
            }
            Stmt::If(cond, then, other) => {
                if truthy(&self.eval(cond)?) {
                    self.scoped(then)?;
                } else if let Some(other) = other {
                    self.scoped(other)?;
                }
            }
            Stmt::Import(path, None) => {
                self.load(Path::new(path))?;
            }
            Stmt::Import(path, Some(alias)) => {
                let module = self.module(Path::new(path))?;
                self.env.declare(alias, Value::Module(module), true)?;
            }
            Stmt::Throw(e) => {
                let text = self.eval(e)?.to_string();
                return Err(Error::new(text).into());
            }
            Stmt::Try(body, name, handler) => {
                let env = Scope::child(Some(self.env.clone()));
                match self.within(env, body) {
                    Err(Signal::Error(e)) => {
                        let env = Scope::child(Some(self.env.clone()));
                        env.declare(name, error_value(&e), false)?;
                        self.within(env, handler)?;
                    }
                    other => other?,
                }
            }
            Stmt::Break => return Err(Signal::Break),
            Stmt::Continue => return Err(Signal::Continue),
            Stmt::While(cond, body, step, copy) => {
                while truthy(&self.eval(cond)?) {
                    match self.scoped(body) {
                        Ok(()) | Err(Signal::Continue) => {}
                        Err(Signal::Break) => break,
                        Err(other) => return Err(other),
                    }
                    // like JS `let`: closures keep this iteration's variables
                    if *copy {
                        let vars = self.env.vars.borrow().clone();
                        let parent = self.env.parent.clone();
                        self.env = Rc::new(Scope { vars: RefCell::new(vars), parent });
                    }
                    if let Some(step) = step {
                        self.eval(step)?;
                    }
                }
            }
        }
        Ok(None)
    }

    fn call(&mut self, callee: Value, args: Vec<Value>) -> Result<Value, Signal> {
        match callee {
            Value::Builtin(name) => builtin(name, args).map_err(Signal::from),
            Value::Function(f) => self.call_function(f, args, None, None),
            Value::Bound(b) => self.call_function(b.func.clone(), args, b.this.clone(), b.home.clone()),
            Value::Class(c) => Err(format!("class '{}' must be called with 'new'", c.name).into()),
            Value::Method(receiver, name @ ("map" | "filter" | "forEach")) => {
                self.each(*receiver, name, args)
            }
            Value::Method(receiver, name) => method(*receiver, name, args).map_err(Signal::from),
            other => Err(format!("'{other}' is not a function").into()),
        }
    }

    // `new Class(args)`
    fn construct(&mut self, class: Rc<Class>, args: Vec<Value>) -> Result<Value, Signal> {
        let this = Value::Instance(Rc::new(Instance { class: class.clone(), props: Object::default() }));
        self.run_constructor(&class, &this, args)?;
        Ok(this)
    }

    // Runs the nearest constructor from `class` upwards, if there is one
    fn run_constructor(&mut self, class: &Rc<Class>, this: &Value, args: Vec<Value>) -> Result<(), Signal> {
        let mut current = Some(class.clone());
        while let Some(c) = current {
            if let Some(ctor) = &c.constructor {
                self.call_function(ctor.clone(), args, Some(this.clone()), Some(c.clone()))?;
                return Ok(());
            }
            current = c.parent.clone();
        }
        Ok(())
    }

    fn call_function(
        &mut self,
        func: Rc<Function>,
        args: Vec<Value>,
        this: Option<Value>,
        home: Option<Rc<Class>>,
    ) -> Result<Value, Signal> {
        if args.len() != func.params.len() {
            return Err(format!(
                "{} expects {} argument(s), got {}",
                func.name,
                func.params.len(),
                args.len()
            )
            .into());
        }
        if self.depth >= MAX_DEPTH {
            return Err("maximum recursion depth exceeded".into());
        }
        let env = Scope::child(Some(func.env.clone()));
        if let Some(this) = this {
            env.declare("this", this, true)?;
        }
        if let Some(parent) = home.and_then(|h| h.parent.clone()) {
            env.declare("super", Value::Class(parent), true)?;
        }
        for (p, a) in func.params.iter().zip(args) {
            env.declare(p, a, false)?;
        }
        // run the body as the file that defined it
        let caller = (!Rc::ptr_eq(&self.origin, &func.origin))
            .then(|| std::mem::replace(&mut self.origin, func.origin.clone()));
        self.depth += 1;
        let result = self.within(env, &func.body);
        self.depth -= 1;
        if let Some(caller) = caller {
            self.origin = caller;
        }
        match result {
            Ok(()) => Ok(Value::Null),
            Err(Signal::Return(v)) => Ok(v),
            Err(e @ Signal::Error(_)) => Err(e),
            Err(Signal::Break | Signal::Continue) => Err("'break'/'continue' outside a loop".into()),
        }
    }

    // map, filter and forEach: the callback gets (item) or (item, index)
    fn each(&mut self, receiver: Value, name: &str, args: Vec<Value>) -> Result<Value, Signal> {
        let (Value::Array(array), [callback]) = (receiver, args.as_slice()) else {
            return Err(format!("{name} expects one function").into());
        };
        let items = array.borrow().clone(); // the callback may change the array
        // how many of (item, index) the callback takes
        let arity = match callback {
            Value::Function(f) if f.params.len() <= 2 => f.params.len(),
            Value::Builtin(_) | Value::Method(..) => 1,
            other => return Err(format!("{name}: '{other}' is not a valid callback").into()),
        };
        let mut out = Vec::new();
        for (i, item) in items.into_iter().enumerate() {
            let mut call_args = vec![item.clone(), Value::Number(i as f64)];
            call_args.truncate(arity);
            let result = self.call(callback.clone(), call_args)?;
            match name {
                "map" => out.push(result),
                "filter" if truthy(&result) => out.push(item),
                _ => {}
            }
        }
        Ok(if name == "forEach" { Value::Null } else { Value::Array(Rc::new(RefCell::new(out))) })
    }

    // inside a method of a class that extends another
    fn super_and_this(&self) -> Result<(Rc<Class>, Value), Signal> {
        match (self.env.get("super"), self.env.get("this")) {
            (Some(Value::Class(parent)), Some(this)) => Ok((parent, this)),
            _ => Err("'super' is only valid inside a class that extends another".into()),
        }
    }

    fn eval(&mut self, expr: &Expr) -> Result<Value, Signal> {
        use Value::{Bool, Number, Str};
        Ok(match expr {
            Expr::Number(n) => Number(*n),
            Expr::Str(s) => Str(s.clone()),
            Expr::Bool(b) => Bool(*b),
            Expr::Null => Value::Null,
            Expr::Var(n) => self.env.get(n).ok_or_else(|| format!("'{n}' is not defined"))?,
            Expr::Assign(name, value) => {
                let v = self.eval(value)?;
                self.env.assign(name, v.clone())?;
                v
            }
            Expr::Call(callee, args) => {
                let callee = self.eval(callee)?;
                let mut values = Vec::new();
                for a in args {
                    values.push(self.eval(a)?);
                }
                self.call(callee, values)?
            }
            Expr::Array(items) => {
                let mut values = Vec::new();
                for item in items {
                    values.push(self.eval(item)?);
                }
                Value::Array(Rc::new(RefCell::new(values)))
            }
            Expr::Object(props) => {
                let object = Object::default();
                for (key, e) in props {
                    let v = self.eval(e)?;
                    set(&Value::Object(object.clone()), &Str(key.clone()), v)?;
                }
                Value::Object(object)
            }
            Expr::Index(target, index) => {
                let (target, key) = (self.eval(target)?, self.eval(index)?);
                get(&target, &key)?
            }
            Expr::SetIndex(target, index, op, value) => {
                let (target, key) = (self.eval(target)?, self.eval(index)?);
                let v = match op {
                    Some(op) => {
                        let old = get(&target, &key)?;
                        binary(op, old, self.eval(value)?)?
                    }
                    None => self.eval(value)?,
                };
                set(&target, &key, v.clone())?;
                v
            }
            Expr::Member(target, name) => match (self.eval(target)?, name.as_str()) {
                (Value::Array(a), "length") => Number(a.borrow().len() as f64),
                (Str(s), "length") => Number(s.chars().count() as f64),
                (v @ Value::Object(_), name) => get(&v, &Str(name.into()))?,
                (Value::Instance(i), name) => instance_member(&i, name),
                (Value::Class(c), name) => class_member(&c, name),
                (Value::Module(env), name) => env
                    .vars
                    .borrow()
                    .get(name)
                    .map(|(v, _)| v.clone())
                    .ok_or_else(|| format!("module has no '{name}'"))?,
                (v, name) => {
                    let found = METHODS.iter().find(|(array, m)| {
                        *m == name && matches!((&v, array), (Value::Array(_), true) | (Str(_), false))
                    });
                    match found {
                        Some((_, m)) => Value::Method(Box::new(v), m),
                        None => return Err(format!("{v} has no property '{name}'").into()),
                    }
                }
            },
            Expr::Ternary(cond, then, other) => {
                if truthy(&self.eval(cond)?) {
                    self.eval(then)?
                } else {
                    self.eval(other)?
                }
            }
            Expr::Update(target, op, prefix) => {
                let (old, new) = match &**target {
                    Expr::Var(name) => {
                        let old = self.env.get(name).ok_or_else(|| format!("'{name}' is not defined"))?;
                        let new = step_number(op, &old)?;
                        self.env.assign(name, new.clone())?;
                        (old, new)
                    }
                    Expr::Index(object, index) => {
                        let (object, key) = (self.eval(object)?, self.eval(index)?);
                        let old = get(&object, &key)?;
                        let new = step_number(op, &old)?;
                        set(&object, &key, new.clone())?;
                        (old, new)
                    }
                    _ => return Err("invalid '++' or '--' target".into()),
                };
                if *prefix { new } else { old }
            }
            Expr::Function(params, body) => Value::Function(Rc::new(Function {
                origin: self.origin.clone(),
                name: "anonymous".into(),
                params: params.clone(),
                body: body.clone(),
                env: self.env.clone(),
            })),
            Expr::New(callee, args) => {
                let class = match self.eval(callee)? {
                    Value::Class(c) => c,
                    other => return Err(format!("'{other}' is not a class").into()),
                };
                let mut values = Vec::new();
                for a in args {
                    values.push(self.eval(a)?);
                }
                self.construct(class, values)?
            }
            Expr::SuperCall(args) => {
                let (parent, this) = self.super_and_this()?;
                let mut values = Vec::new();
                for a in args {
                    values.push(self.eval(a)?);
                }
                self.run_constructor(&parent, &this, values)?;
                Value::Null
            }
            Expr::SuperMember(name) => {
                let (parent, this) = self.super_and_this()?;
                let (func, owner) =
                    find_method(&parent, name).ok_or_else(|| format!("super has no method '{name}'"))?;
                Value::Bound(Rc::new(Bound { func, this: Some(this), home: Some(owner) }))
            }
            Expr::Unary(op, e) => match (*op, self.eval(e)?) {
                ("!", v) => Bool(!truthy(&v)),
                ("-", Number(n)) => Number(-n),
                (op, v) => return Err(format!("cannot apply '{op}' to {v}").into()),
            },
            Expr::Binary(l, op @ ("&&" | "||"), r) => {
                let left = self.eval(l)?;
                if truthy(&left) == (*op == "||") { left } else { self.eval(r)? }
            }
            Expr::Binary(l, op, r) => {
                let (a, b) = (self.eval(l)?, self.eval(r)?);
                binary(op, a, b)?
            }
        })
    }

}

fn step_number(op: &str, value: &Value) -> Result<Value, String> {
    match value {
        Value::Number(n) => Ok(Value::Number(if op == "+" { n + 1.0 } else { n - 1.0 })),
        other => Err(format!("cannot apply '{op}{op}' to {other}")),
    }
}

fn position(key: &Value, len: usize) -> Result<usize, String> {
    match key {
        Value::Number(n) if *n >= 0.0 && n.fract() == 0.0 && (*n as usize) < len => Ok(*n as usize),
        other => Err(format!("index {other} out of range (length {len})")),
    }
}

// The nearest method called `name`, and the class that defines it
fn find_method(class: &Rc<Class>, name: &str) -> Option<(Rc<Function>, Rc<Class>)> {
    let mut current = Some(class.clone());
    while let Some(c) = current {
        if let Some((_, f)) = c.methods.iter().find(|(n, _)| n == name) {
            return Some((f.clone(), c.clone()));
        }
        current = c.parent.clone();
    }
    None
}

fn is_subclass(class: &Rc<Class>, target: &Rc<Class>) -> bool {
    let mut current = Some(class.clone());
    while let Some(c) = current {
        if Rc::ptr_eq(&c, target) {
            return true;
        }
        current = c.parent.clone();
    }
    false
}

// A property of the object, else a method of its class (bound to the object)
fn instance_member(instance: &Rc<Instance>, name: &str) -> Value {
    if let Some((_, v)) = instance.props.borrow().iter().find(|(k, _)| k == name) {
        return v.clone();
    }
    match find_method(&instance.class, name) {
        Some((func, owner)) => Value::Bound(Rc::new(Bound {
            func,
            this: Some(Value::Instance(instance.clone())),
            home: Some(owner),
        })),
        None => Value::Null,
    }
}

// Static methods of the class or of a parent class
fn class_member(class: &Rc<Class>, name: &str) -> Value {
    let mut current = Some(class.clone());
    while let Some(c) = current {
        let found = c.statics.borrow().iter().find(|(n, _)| n == name).map(|(_, v)| v.clone());
        if let Some(value) = found {
            return match value {
                Value::Function(func) => Value::Bound(Rc::new(Bound {
                    func,
                    this: Some(Value::Class(class.clone())),
                    home: None,
                })),
                other => other,
            };
        }
        current = c.parent.clone();
    }
    Value::Null
}

fn put(props: &Object, key: &str, value: Value) {
    let mut props = props.borrow_mut();
    match props.iter_mut().find(|(name, _)| name == key) {
        Some(slot) => slot.1 = value,
        None => props.push((key.to_string(), value)),
    }
}

fn get(target: &Value, key: &Value) -> Result<Value, String> {
    match (target, key) {
        (Value::Array(a), _) => {
            let a = a.borrow();
            Ok(a[position(key, a.len())?].clone())
        }
        // a missing property reads as null
        (Value::Object(o), Value::Str(k)) => Ok(o
            .borrow()
            .iter()
            .find(|(name, _)| name == k)
            .map_or(Value::Null, |(_, v)| v.clone())),
        (Value::Instance(i), Value::Str(k)) => Ok(instance_member(i, k)),
        _ => Err(format!("cannot index {target} with {key}")),
    }
}

fn set(target: &Value, key: &Value, value: Value) -> Result<(), String> {
    match (target, key) {
        (Value::Array(a), _) => {
            let len = a.borrow().len();
            let i = position(key, len)?;
            a.borrow_mut()[i] = value;
        }
        (Value::Object(o), Value::Str(k)) => put(o, k, value),
        (Value::Instance(i), Value::Str(k)) => put(&i.props, k, value),
        _ => return Err(format!("cannot index {target} with {key}")),
    }
    Ok(())
}

// (true = array method, false = string method)
const METHODS: &[(bool, &str)] = &[
    (true, "push"), (true, "map"), (true, "filter"), (true, "forEach"), (true, "splice"), (true, "pop"), (true, "join"), (true, "includes"), (true, "indexOf"),
    (false, "split"), (false, "trim"), (false, "includes"),
    (false, "toUpperCase"), (false, "toLowerCase"),
];

fn method(receiver: Value, name: &str, args: Vec<Value>) -> Result<Value, String> {
    use Value::{Array, Bool, Null, Number, Str};
    let new_array = |items| Array(Rc::new(RefCell::new(items)));
    Ok(match (receiver, name, args.as_slice()) {
        (Array(a), "push", _) => {
            a.borrow_mut().extend(args.iter().cloned());
            Number(a.borrow().len() as f64)
        }
        // splice(start, count) removes and returns those items
        (Array(a), "splice", [Number(start), Number(count)]) => {
            let mut a = a.borrow_mut();
            let valid = |n: f64| n >= 0.0 && n.fract() == 0.0;
            if !valid(*start) || !valid(*count) || *start as usize > a.len() {
                return Err("splice: invalid start or count".into());
            }
            let from = *start as usize;
            let to = from + (*count as usize).min(a.len() - from);
            let removed = a.drain(from..to).collect();
            new_array(removed)
        }
        (Array(a), "pop", []) => a.borrow_mut().pop().unwrap_or(Null),
        (Array(a), "join", [Str(sep)]) => {
            let parts: Vec<String> = a.borrow().iter().map(ToString::to_string).collect();
            Str(parts.join(sep))
        }
        (Array(a), "includes", [x]) => Bool(a.borrow().contains(x)),
        (Array(a), "indexOf", [x]) => {
            Number(a.borrow().iter().position(|v| v == x).map_or(-1.0, |i| i as f64))
        }
        (Str(s), "split", [Str(sep)]) if sep.is_empty() => {
            new_array(s.chars().map(|c| Str(c.to_string())).collect())
        }
        (Str(s), "split", [Str(sep)]) => {
            new_array(s.split(sep.as_str()).map(|p| Str(p.to_string())).collect())
        }
        (Str(s), "trim", []) => Str(s.trim().to_string()),
        (Str(s), "includes", [Str(x)]) => Bool(s.contains(x.as_str())),
        (Str(s), "toUpperCase", []) => Str(s.to_uppercase()),
        (Str(s), "toLowerCase", []) => Str(s.to_lowercase()),
        _ => return Err(format!("wrong arguments for '{name}'")),
    })
}

fn math(name: &str, args: &[Value]) -> Result<Value, String> {
    let mut n = Vec::with_capacity(args.len());
    for a in args {
        match a {
            Value::Number(x) => n.push(*x),
            other => return Err(format!("Math.{name}: '{other}' is not a number")),
        }
    }
    Ok(Value::Number(match (name, n.as_slice()) {
        ("floor", [x]) => x.floor(),
        ("ceil", [x]) => x.ceil(),
        ("round", [x]) => (x + 0.5).floor(), // like JS
        ("abs", [x]) => x.abs(),
        ("sqrt", [x]) => x.sqrt(),
        ("pow", [x, y]) => x.powf(*y),
        ("min", [first, rest @ ..]) => rest.iter().fold(*first, |a, b| a.min(*b)),
        ("max", [first, rest @ ..]) => rest.iter().fold(*first, |a, b| a.max(*b)),
        ("random", []) => random(),
        _ => return Err(format!("Math.{name}: wrong number of arguments")),
    }))
}

// xorshift, seeded from the clock: fine for games, not for secrets
fn random() -> f64 {
    use std::cell::Cell;
    thread_local!(static SEED: Cell<u64> = Cell::new(
        std::time::UNIX_EPOCH.elapsed().map_or(1, |d| d.as_nanos() as u64) | 1
    ));
    SEED.with(|seed| {
        let mut x = seed.get();
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        seed.set(x);
        (x >> 11) as f64 / (1u64 << 53) as f64
    })
}

fn post_body(body: &Value) -> Result<String, String> {
    match body {
        Value::Object(_) | Value::Array(_) => crate::json::stringify(body),
        other => Ok(other.to_string()),
    }
}

fn post(url: &str, body: &Value, kind: &str, headers: &[(String, String)]) -> Result<Value, String> {
    request(url, Some((&post_body(body)?, kind)), headers)
}

// `{Authorization: "Bot abc"}` as a list, checking that nothing can break the request
fn headers_from(value: &Value) -> Result<Vec<(String, String)>, String> {
    let Value::Object(props) = value else {
        return Err("headers must be an object".into());
    };
    let mut out = Vec::new();
    for (name, value) in props.borrow().iter() {
        let text = match value {
            Value::Str(s) => s.clone(),
            Value::Number(_) | Value::Bool(_) => value.to_string(),
            other => return Err(format!("header '{name}': '{other}' is not text")),
        };
        let bad_name = name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if bad_name || text.contains(['\r', '\n', '\0']) {
            return Err(format!("header '{name}' is not valid"));
        }
        out.push((name.clone(), text));
    }
    Ok(out)
}

// A line of curl's config format. Headers go in through stdin, not the
// command line, so a token is not visible in the process list.
fn header_line(config: &mut String, name: &str, value: &str) {
    let text = format!("{name}: {value}").replace('\\', "\\\\").replace('"', "\\\"");
    config.push_str(&format!("header = \"{text}\"\n"));
}

// Uses the `curl` program, so the interpreter needs no crates.
// body: (text, content type) turns the request into a POST
fn request(url: &str, body: Option<(&str, &str)>, headers: &[(String, String)]) -> Result<Value, String> {
    use std::io::Write;
    use std::process::Stdio;
    let mut config = String::new();
    let own_type = headers.iter().any(|(name, _)| name.eq_ignore_ascii_case("content-type"));
    if let (Some((_, kind)), false) = (body, own_type) {
        header_line(&mut config, "Content-Type", kind);
    }
    for (name, value) in headers {
        header_line(&mut config, name, value);
    }
    let mut curl = std::process::Command::new("curl");
    curl.args(["--silent", "--show-error", "--location", "--globoff", "--max-time", "30"])
        // web addresses only: no file:// or other protocols, also after redirects
        .args(["--proto", "=http,https", "--proto-redir", "=http,https"])
        .args(["--write-out", "\n%{http_code}", "--config", "-"]);
    if let Some((text, _)) = body {
        // --data-raw never treats a leading '@' as a file name
        curl.arg("--data-raw").arg(text);
    }
    let mut child = curl
        .arg("--url")
        .arg(url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("http: cannot run curl: {e}"))?;
    child
        .stdin
        .take()
        .ok_or("http: cannot talk to curl")?
        .write_all(config.as_bytes())
        .map_err(|e| format!("http: {e}"))?;
    let out = child.wait_with_output().map_err(|e| format!("http: {e}"))?;
    if !out.status.success() {
        return Err(format!("http: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let (content, status) = text.rsplit_once('\n').ok_or("http: no response")?;
    let status: f64 = status.parse().map_err(|_| "http: bad status".to_string())?;
    let fields = vec![
        ("status".to_string(), Value::Number(status)),
        ("body".to_string(), Value::Str(content.to_string())),
    ];
    Ok(Value::Object(Rc::new(RefCell::new(fields))))
}

fn builtin(name: &str, args: Vec<Value>) -> Result<Value, String> {
    let text = args.iter().map(ToString::to_string).collect::<Vec<_>>().join(" ");
    match name {
        "print" => {
            println!("{text}");
            Ok(Value::Null)
        }
        "input" => {
            print!("{text}");
            std::io::stdout().flush().map_err(|e| e.to_string())?;
            let mut line = String::new();
            std::io::stdin().read_line(&mut line).map_err(|e| e.to_string())?;
            Ok(Value::Str(line.trim_end_matches(['\r', '\n']).to_string()))
        }
        // null if the file does not exist yet
        "readFile" => match std::fs::read_to_string(&text) {
            Ok(content) => Ok(Value::Str(content)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Value::Null),
            Err(e) => Err(format!("readFile: {text}: {e}")),
        },
        "writeFile" => match args.as_slice() {
            [Value::Str(path), content] => std::fs::write(path, content.to_string())
                .map(|_| Value::Null)
                .map_err(|e| format!("writeFile: {path}: {e}")),
            _ => Err("writeFile expects (path, content)".into()),
        },
        "httpGet" => match args.as_slice() {
            [Value::Str(url)] => request(url, None, &[]),
            [Value::Str(url), headers @ Value::Object(_)] => request(url, None, &headers_from(headers)?),
            _ => Err("http.get expects (url, headers?)".into()),
        },
        // objects and arrays are sent as JSON
        "httpPost" => match args.as_slice() {
            [Value::Str(url), body] => post(url, body, "application/json", &[]),
            [Value::Str(url), body, Value::Str(kind)] => post(url, body, kind, &[]),
            [Value::Str(url), body, headers @ Value::Object(_)] => {
                post(url, body, "application/json", &headers_from(headers)?)
            }
            [Value::Str(url), body, Value::Str(kind), headers @ Value::Object(_)] => {
                post(url, body, kind, &headers_from(headers)?)
            }
            _ => Err("http.post expects (url, body, contentType?, headers?)".into()),
        },
        "jsonParse" => match args.as_slice() {
            [Value::Str(text)] => crate::json::parse(text),
            _ => Err("JSON.parse expects a string".into()),
        },
        "jsonStringify" => match args.as_slice() {
            [value] => crate::json::stringify(value).map(Value::Str),
            _ => Err("JSON.stringify expects one value".into()),
        },
        "now" => {
            let elapsed = std::time::UNIX_EPOCH.elapsed().map_err(|e| e.to_string())?;
            Ok(Value::Number(elapsed.as_millis() as f64))
        }
        "floor" | "ceil" | "round" | "abs" | "sqrt" | "pow" | "min" | "max" | "random" => math(name, &args),
        _ => text
            .trim()
            .parse()
            .map(Value::Number)
            .map_err(|_| format!("num: '{text}' is not a number")),
    }
}

fn binary(op: &str, a: Value, b: Value) -> Result<Value, String> {
    use Value::{Bool, Number, Str};
    Ok(match (op, a, b) {
                ("==" | "===", a, b) => Bool(a == b),
                ("!=" | "!==", a, b) => Bool(a != b),
                ("instanceof", Value::Instance(i), Value::Class(c)) => Bool(is_subclass(&i.class, &c)),
                ("instanceof", _, Value::Class(_)) => Bool(false),
                ("+", Str(a), b) => Str(format!("{a}{b}")),
                ("+", a, Str(b)) => Str(format!("{a}{b}")),
                ("+", Number(a), Number(b)) => Number(a + b),
                ("-", Number(a), Number(b)) => Number(a - b),
                ("*", Number(a), Number(b)) => Number(a * b),
                ("/", Number(a), Number(b)) => Number(a / b),
                ("%", Number(a), Number(b)) => Number(a % b),
                ("<", Number(a), Number(b)) => Bool(a < b),
                (">", Number(a), Number(b)) => Bool(a > b),
                ("<=", Number(a), Number(b)) => Bool(a <= b),
                (">=", Number(a), Number(b)) => Bool(a >= b),
                ("<", Str(a), Str(b)) => Bool(a < b),
                (">", Str(a), Str(b)) => Bool(a > b),
                ("<=", Str(a), Str(b)) => Bool(a <= b),
                (">=", Str(a), Str(b)) => Bool(a >= b),
                (op, a, b) => return Err(format!("cannot apply '{op}' to {a} and {b}")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{lexer::lex, parser::parse};

    fn run(src: &str) -> Result<Option<Value>, String> {
        Interpreter::default().run(&parse(&lex(src)?)?).map_err(|e| e.to_string())
    }

    fn number(src: &str) -> f64 {
        match run(src) {
            Ok(Some(Value::Number(n))) => n,
            other => panic!("expected a number, got {other:?}"),
        }
    }

    #[test]
    fn expressions_and_control_flow() {
        assert_eq!(number("let x = 2; (x + 1) * 3;"), 9.0);
        assert_eq!(number("let i = 0; let s = 0; while (i < 5) { i += 1; s += i; } s;"), 15.0);
        assert_eq!(number("let x = 1; if (x > 0) { let x = 2; } x;"), 1.0);
    }

    #[test]
    fn functions_recursion_and_closures() {
        assert_eq!(number("function f(n) { if (n < 2) return n; return f(n-1) + f(n-2); } f(10);"), 55.0);
        let src = "function counter() { let n = 0; function inc() { n += 1; return n; } return inc; }
                   let c = counter(); c(); c();";
        assert_eq!(number(src), 2.0);
    }

    #[test]
    fn arrays_for_and_lines() {
        let src = "let a = []; for (let i = 0; i < 4; i += 1) a.push(i); a[0] += 10; a[0] + a[3] + a.length;";
        assert_eq!(number(src), 17.0);
        assert!(run("[1][1];").is_err());
        let program = crate::parser::compile("let a = 1;\nb;").unwrap();
        let place = Interpreter::default().run(&program).unwrap_err().place.unwrap();
        assert_eq!((place.line, place.column), (2, 1));
    }

    #[test]
    fn objects_break_continue() {
        assert_eq!(number("let o = {a: 1}; o.b = 2; o.a += 10; o[\"a\"] + o.b;"), 13.0);
        let src = "let s = 0; for (let i = 0; i < 10; i += 1) { if (i == 2) continue; if (i == 5) break; s += i; } s;";
        assert_eq!(number(src), 8.0);
        assert_eq!(number("num(\" 42 \") + 1;"), 43.0);
        assert!(run("break;").is_err());
    }

    #[test]
    fn methods() {
        let src = "let a = \"a,b,c\".split(\",\"); a.pop(); a.join(\"-\").toUpperCase();";
        assert_eq!(run(src).unwrap(), Some(Value::Str("A-B".into())));
        assert_eq!(number("[5, 6].indexOf(6);"), 1.0);
        assert!(run("\"x\".pop();").is_err());
    }

    #[test]
    fn splice() {
        let src = "let a = [1, 2, 3, 4]; let cut = a.splice(1, 2); a.join(\",\") + cut.join(\",\");";
        assert_eq!(run(src).unwrap(), Some(Value::Str("1,42,3".into())));
        assert!(run("[1].splice(2, 1);").is_err());
    }

    #[test]
    fn try_catch() {
        let src = "let m = \"\"; try { throw \"boom\"; } catch (e) { m = e.message; } m;";
        assert_eq!(run(src).unwrap(), Some(Value::Str("boom".into())));
        let src = "function f() { try { return num(\"x\"); } catch (e) { return 7; } } f();";
        assert_eq!(number(src), 7.0);
        assert!(run("throw 1;").is_err());
    }

    #[test]
    fn operators_and_loop_closures() {
        assert_eq!(number("let i = 5; let a = i++; let b = ++i; a * 100 + b * 10 + i;"), 577.0);
        assert_eq!(number("let o = {n: 2}; o.n *= 6; o.n /= 4; o.n--; o.n > 1 ? 10 : o.n;"), 10.0);
        let src = "let f = []; for (let i = 0; i < 3; i++) { function g() { return i; } f.push(g); }
                   f[0]() * 100 + f[1]() * 10 + f[2]();";
        assert_eq!(number(src), 12.0);
    }

    #[test]
    fn arrows_and_higher_order() {
        let src = "let a = [1, 2, 3, 4].filter(x => x % 2 == 0).map((x, i) => x * 10 + i); a.join(\",\");";
        assert_eq!(run(src).unwrap(), Some(Value::Str("20,41".into())));
        assert_eq!(number("let s = 0; [1, 2].forEach(function (x) { s += x; }); (() => s + (1))();"), 4.0);
    }

    #[test]
    fn error_columns() {
        let e = crate::parser::compile("let a = 1;\nlet = 2;").unwrap_err();
        assert_eq!(e, "line 2:5: expected a name, found '='");
    }

    #[test]
    fn loop_without_let() {
        assert_eq!(number("let i = 0; let s = 0; for (i = 0; i < 3; i++) { s += i; } i * 10 + s;"), 33.0);
    }

    #[test]
    fn template_strings() {
        let src = "let n = 2; `n=${n}, next=${n + 1}, ${ {a: \"}\"}.a }`;";
        assert_eq!(run(src).unwrap(), Some(Value::Str("n=2, next=3, }".into())));
        assert!(run("`abc").is_err());
    }

    #[test]
    fn modules_do_not_clash() {
        let dir = std::env::temp_dir().join(format!("nova-mod-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.nova"), "function name() { return \"a\"; }").unwrap();
        std::fs::write(dir.join("b.nv"), "function name() { return \"b\"; }").unwrap();
        std::fs::write(
            dir.join("main.nova"),
            "import \"a\" as a; import \"b\" as b; a.name() + b.name();",
        )
        .unwrap();
        let result = Interpreter::default().load(&dir.join("main")).unwrap();
        assert_eq!(result, Some(Value::Str("ab".into())));
        std::fs::remove_dir_all(dir).ok();
    }

    fn string(src: &str) -> String {
        let program = crate::parser::compile(src).unwrap();
        match Interpreter::default().run(&program) {
            Ok(Some(v)) => v.to_string(),
            other => panic!("expected a value, got {other:?}"),
        }
    }

    #[test]
    fn review_regressions() {
        // used to panic with BorrowError
        assert_eq!(string("let m = \"\"; let a = []; try { a[a] = 1; } catch (e) { m = \"caught\"; } m;"), "caught");
        assert_eq!(string("let x = 1; x += (x = 5); let a = [1]; a[0] += (a[0] = 5); x * 10 + a[0];"), "66");
        assert_eq!(string("let m = \"\"; try { throw \"line 7: contoh\"; } catch (e) { m = e.message; } m;"), "line 7: contoh");
        assert!(run("[].map(42);").is_err());
        assert_eq!(string("let n = 0; [1, 2].forEach(() => n++); n;"), "2");
    }

    #[test]
    fn http_only_speaks_http() {
        assert!(run("http.get(\"file:///etc/hosts\");").is_err());
        assert!(run("http.get(1);").is_err());
        // rejected before anything is sent
        assert!(run("http.get(\"https://example.com\", {A: \"x\\ny\"});").is_err());
        assert!(run("http.get(\"https://example.com\", {\"bad name\": \"x\"});").is_err());
        assert!(run("http.get(\"https://example.com\", 5);").is_err());
    }

    #[test]
    fn failed_import_leaves_nothing_behind() {
        let dir = std::env::temp_dir().join(format!("nova-import-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("bad.nova"), "let a = 0; throw \"boom\";").unwrap();
        std::fs::write(dir.join("main.nova"), "import \"bad\";").unwrap();
        let mut it = Interpreter::default();
        for _ in 0..2 {
            let e = it.load(&dir.join("main")).unwrap_err();
            assert!(e.message.contains("boom") && !e.message.contains("already"), "{e}");
        }
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn errors_know_their_place_and_callers() {
        let src = "function f() {\n  missing;\n}\nf();";
        let mut it = Interpreter::default();
        it.set_source(src);
        let e = it.run(&crate::parser::compile(src).unwrap()).unwrap_err();
        let place = e.place.as_ref().unwrap();
        assert_eq!((place.line, place.column), (2, 3));
        assert_eq!(place.snippet, "  missing;");
        assert_eq!(e.trace, vec![(String::new(), 4)]);
        assert_eq!(
            e.to_string(),
            "'missing' is not defined\n --> <input>:2:3\n  |\n2 |   missing;\n  |   ^\n  = called from <input>:4"
        );
    }

    #[test]
    fn classes() {
        let base = "class Animal {
            constructor(name) { this.name = name; }
            speak() { return this.name + \" makes a sound\"; }
            static create(name) { return new Animal(name); }
        }
        class Dog extends Animal {
            constructor(name) { super(name); this.tricks = 0; }
            speak() { return super.speak() + \" (woof)\"; }
        }
        let d = new Dog(\"Rex\");";
        assert_eq!(string(&format!("{base} d.speak();")), "Rex makes a sound (woof)");
        assert_eq!(string(&format!("{base} Animal.create(\"A\").name;")), "A");
        assert_eq!(string(&format!("{base} (d instanceof Animal) + \",\" + (Animal.create(\"x\") instanceof Dog);")), "true,false");
        assert_eq!(string(&format!("{base} d;")), "Dog {name: Rex, tricks: 0}");
        assert!(run("class A {} A();").is_err());
        assert!(run("class B extends 5 {}").is_err());
        assert!(run("class C { m() { return super.x(); } } new C().m();").is_err());
    }

    #[test]
    fn errors() {
        assert!(run("y;").is_err());
        assert!(run("const c = 1; c = 2;").is_err());
        assert!(run("return 1;").is_err());
        assert!(run("function f(a) {} f();").is_err());
        assert!(run("let n = 1; n();").is_err());
    }
}
