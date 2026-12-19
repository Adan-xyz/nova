use crate::lexer::{lex_positions, Token};
use std::rc::Rc;

#[derive(Debug, PartialEq)]
pub enum Expr {
    Number(f64),
    Str(String),
    Bool(bool),
    Null,
    Var(String),
    Unary(&'static str, Box<Expr>),
    Binary(Box<Expr>, &'static str, Box<Expr>),
    Assign(String, Box<Expr>),
    Call(Box<Expr>, Vec<Expr>),
    Array(Vec<Expr>),
    Index(Box<Expr>, Box<Expr>),
    // target, index, operator for += / -=, value
    SetIndex(Box<Expr>, Box<Expr>, Option<&'static str>, Box<Expr>),
    Member(Box<Expr>, String),
    New(Box<Expr>, Vec<Expr>),
    SuperCall(Vec<Expr>),
    SuperMember(String),
    Object(Vec<(String, Expr)>),
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>),
    // anonymous function or arrow: parameters, body
    Function(Vec<String>, Rc<Vec<Stmt>>),
    // ++ / -- : target, "+" or "-", true if written before the target
    Update(Box<Expr>, &'static str, bool),
}

#[derive(Debug, PartialEq)]
pub struct MethodDef {
    pub name: String,
    pub params: Vec<String>,
    pub body: Rc<Vec<Stmt>>,
    pub is_static: bool,
}

#[derive(Debug, PartialEq)]
pub enum Stmt {
    Class { name: String, parent: Option<Expr>, methods: Vec<MethodDef> },
    Let { name: String, value: Expr, constant: bool },
    Expr(Expr),
    Block(Vec<Stmt>),
    If(Expr, Box<Stmt>, Option<Box<Stmt>>),
    // condition, body, `for` step, copy loop variables each iteration
    While(Expr, Box<Stmt>, Option<Expr>, bool),
    Break,
    Continue,
    // path, and the name given with `as`
    Import(String, Option<String>),
    Throw(Expr),
    // try body, name of the caught error, catch body
    Try(Vec<Stmt>, String, Vec<Stmt>),
    Function { name: String, params: Vec<String>, body: Rc<Vec<Stmt>> },
    Return(Option<Expr>),
    // line, column, statement
    At(usize, usize, Box<Stmt>),
}

struct Parser<'a> {
    tokens: &'a [Token],
    lines: &'a [usize],
    cols: &'a [usize],
    pos: usize,
    // functions parsed so far, to spot closures inside a loop
    functions: usize,
}

fn update(target: Expr, op: &str, prefix: bool) -> Result<Expr, String> {
    let math = if op == "++" { "+" } else { "-" };
    let target = match target {
        Expr::Member(object, key) => Expr::Index(object, Box::new(Expr::Str(key))),
        t @ (Expr::Var(_) | Expr::Index(..)) => t,
        _ => return Err(format!("cannot apply '{op}' to that")),
    };
    Ok(Expr::Update(Box::new(target), math, prefix))
}

fn precedence(op: &str) -> Option<u8> {
    Some(match op {
        "||" => 1,
        "&&" => 2,
        "==" | "!=" | "===" | "!==" => 3,
        "<" | ">" | "<=" | ">=" | "instanceof" => 4,
        "+" | "-" => 5,
        "*" | "/" | "%" => 6,
        _ => return None,
    })
}

impl<'a> Parser<'a> {
    fn peek(&self) -> &'a Token {
        self.tokens.get(self.pos).unwrap_or(&Token::Eof)
    }

    fn next(&mut self) -> &'a Token {
        let t = self.peek();
        self.pos += 1;
        t
    }

    fn expect(&mut self, op: &str) -> Result<(), String> {
        match self.next() {
            Token::Op(o) if *o == op => Ok(()),
            t => Err(format!("expected '{op}', found {t}")),
        }
    }

    fn eat(&mut self, op: &str) -> bool {
        let found = matches!(self.peek(), Token::Op(o) if *o == op);
        if found {
            self.pos += 1;
        }
        found
    }

    // `a.b.c`, as written after `new` or `extends`
    fn path(&mut self) -> Result<Expr, String> {
        let mut e = Expr::Var(self.name()?);
        while self.eat(".") {
            e = Expr::Member(Box::new(e), self.name()?);
        }
        Ok(e)
    }

    fn name(&mut self) -> Result<String, String> {
        match self.next() {
            Token::Ident(n) => Ok(n.clone()),
            t => Err(format!("expected a name, found {t}")),
        }
    }

    fn property(&mut self) -> Result<(String, Expr), String> {
        let key = match self.next() {
            Token::Ident(k) | Token::Str(k) => k.clone(),
            t => return Err(format!("expected a property name, found {t}")),
        };
        self.expect(":")?;
        Ok((key, self.expression()?))
    }

    // Comma-separated items up to `end`; the opening bracket is already consumed
    fn list<T>(&mut self, end: &str, item: fn(&mut Self) -> Result<T, String>) -> Result<Vec<T>, String> {
        let mut items = Vec::new();
        if self.eat(end) {
            return Ok(items);
        }
        loop {
            items.push(item(self)?);
            if self.eat(end) {
                return Ok(items);
            }
            self.expect(",")?;
        }
    }

    fn condition(&mut self) -> Result<Expr, String> {
        self.expect("(")?;
        let e = self.expression()?;
        self.expect(")")?;
        Ok(e)
    }

    fn statement(&mut self) -> Result<Stmt, String> {
        let at = (self.lines.get(self.pos).copied(), self.cols.get(self.pos).copied());
        let stmt = self.plain_statement()?;
        Ok(match at {
            (Some(line), Some(col)) => Stmt::At(line, col, Box::new(stmt)),
            _ => stmt,
        })
    }

    // Statements up to '}'; the '{' is already consumed
    fn block(&mut self) -> Result<Vec<Stmt>, String> {
        let mut body = Vec::new();
        loop {
            while self.eat(";") {}
            if self.eat("}") {
                return Ok(body);
            }
            if *self.peek() == Token::Eof {
                return Err("expected '}'".into());
            }
            body.push(self.statement()?);
        }
    }

    fn plain_statement(&mut self) -> Result<Stmt, String> {
        if self.eat("{") {
            return Ok(Stmt::Block(self.block()?));
        }
        let stmt = match self.peek() {
            Token::Class => {
                self.pos += 1;
                let name = self.name()?;
                let parent = if *self.peek() == Token::Extends {
                    self.pos += 1;
                    Some(self.path()?)
                } else {
                    None
                };
                self.expect("{")?;
                let mut methods = Vec::new();
                loop {
                    while self.eat(";") {}
                    if self.eat("}") {
                        break;
                    }
                    // `static` is only special before a method name
                    let is_static = matches!(self.peek(), Token::Ident(w) if w == "static")
                        && matches!(self.tokens.get(self.pos + 1), Some(Token::Ident(_)));
                    if is_static {
                        self.pos += 1;
                    }
                    let name = self.name()?;
                    self.expect("(")?;
                    let params = self.list(")", Self::name)?;
                    self.expect("{")?;
                    self.functions += 1;
                    let body = Rc::new(self.block()?);
                    methods.push(MethodDef { name, params, body, is_static });
                }
                return Ok(Stmt::Class { name, parent, methods });
            }
            Token::Function => {
                self.pos += 1;
                self.functions += 1;
                let name = self.name()?;
                self.expect("(")?;
                let params = self.list(")", Self::name)?;
                self.expect("{")?;
                let body = self.block()?;
                return Ok(Stmt::Function { name, params, body: Rc::new(body) });
            }
            Token::Return => {
                self.pos += 1;
                if matches!(self.peek(), Token::Op(";")) {
                    Stmt::Return(None)
                } else {
                    Stmt::Return(Some(self.expression()?))
                }
            }
            Token::For => {
                self.pos += 1;
                self.expect("(")?;
                let is_let = matches!(self.peek(), Token::Let);
                let before = self.functions;
                let init = self.statement()?;
                let cond = self.expression()?;
                self.expect(";")?;
                let step = self.expression()?;
                self.expect(")")?;
                let body = Box::new(self.statement()?);
                let copy = is_let && self.functions > before;
                return Ok(Stmt::Block(vec![init, Stmt::While(cond, body, Some(step), copy)]));
            }
            Token::Import => {
                self.pos += 1;
                match self.next() {
                    Token::Str(path) => {
                        // `as` is only special here, so it stays usable as a name
                        let alias = match self.peek() {
                            Token::Ident(word) if word == "as" => {
                                self.pos += 1;
                                Some(self.name()?)
                            }
                            _ => None,
                        };
                        Stmt::Import(path.clone(), alias)
                    }
                    t => return Err(format!("expected a file name string, found {t}")),
                }
            }
            Token::Throw => {
                self.pos += 1;
                Stmt::Throw(self.expression()?)
            }
            Token::Try => {
                self.pos += 1;
                self.expect("{")?;
                let body = self.block()?;
                if *self.next() != Token::Catch {
                    return Err("expected 'catch' after try block".into());
                }
                self.expect("(")?;
                let name = self.name()?;
                self.expect(")")?;
                self.expect("{")?;
                return Ok(Stmt::Try(body, name, self.block()?));
            }
            Token::Break => {
                self.pos += 1;
                Stmt::Break
            }
            Token::Continue => {
                self.pos += 1;
                Stmt::Continue
            }
            Token::If => {
                self.pos += 1;
                let cond = self.condition()?;
                let then = Box::new(self.statement()?);
                let mut other = None;
                if *self.peek() == Token::Else {
                    self.pos += 1;
                    other = Some(Box::new(self.statement()?));
                }
                return Ok(Stmt::If(cond, then, other));
            }
            Token::While => {
                self.pos += 1;
                let cond = self.condition()?;
                return Ok(Stmt::While(cond, Box::new(self.statement()?), None, false));
            }
            Token::Let | Token::Const => {
                let constant = *self.next() == Token::Const;
                let name = self.name()?;
                self.expect("=")?;
                Stmt::Let { name, value: self.expression()?, constant }
            }
            _ => Stmt::Expr(self.expression()?),
        };
        self.expect(";")?;
        Ok(stmt)
    }

    fn expression(&mut self) -> Result<Expr, String> {
        let left = self.binary(1)?;
        let op = match self.peek() {
            Token::Op("?") => {
                self.pos += 1;
                let then = self.expression()?;
                self.expect(":")?;
                let other = self.expression()?;
                return Ok(Expr::Ternary(Box::new(left), Box::new(then), Box::new(other)));
            }
            Token::Op(op @ ("=" | "+=" | "-=" | "*=" | "/=")) => *op,
            _ => return Ok(left),
        };
        self.pos += 1;
        let left = match left {
            // obj.key = v is the same as obj["key"] = v
            Expr::Member(target, key) => Expr::Index(target, Box::new(Expr::Str(key))),
            other => other,
        };
        let name = match left {
            Expr::Var(name) => name,
            Expr::Index(target, index) => {
                let math = match op {
                    "+=" => Some("+"),
                    "-=" => Some("-"),
                    "*=" => Some("*"),
                    "/=" => Some("/"),
                    _ => None,
                };
                let value = self.expression()?;
                return Ok(Expr::SetIndex(target, index, math, Box::new(value)));
            }
            _ => return Err(format!("cannot assign with '{op}' to that")),
        };
        let mut value = self.expression()?;
        if op != "=" {
            let math = match op {
                "+=" => "+",
                "-=" => "-",
                "*=" => "*",
                _ => "/",
            };
            value = Expr::Binary(Box::new(Expr::Var(name.clone())), math, Box::new(value));
        }
        Ok(Expr::Assign(name, Box::new(value)))
    }

    fn binary(&mut self, min: u8) -> Result<Expr, String> {
        let mut left = self.unary()?;
        while let Token::Op(op) = self.peek() {
            let op: &'static str = *op;
            let Some(p) = precedence(op) else { break };
            if p < min {
                break;
            }
            self.pos += 1;
            let right = self.binary(p + 1)?;
            left = Expr::Binary(Box::new(left), op, Box::new(right));
        }
        Ok(left)
    }

    fn unary(&mut self) -> Result<Expr, String> {
        if let Token::Op(op @ ("-" | "!")) = self.peek() {
            self.pos += 1;
            return Ok(Expr::Unary(*op, Box::new(self.unary()?)));
        }
        if let Token::Op(op @ ("++" | "--")) = self.peek() {
            self.pos += 1;
            let target = self.unary()?;
            return update(target, op, true);
        }
        let mut e = self.primary()?;
        loop {
            if self.eat("(") {
                e = Expr::Call(Box::new(e), self.list(")", Self::expression)?);
            } else if self.eat("[") {
                let index = self.expression()?;
                self.expect("]")?;
                e = Expr::Index(Box::new(e), Box::new(index));
            } else if self.eat(".") {
                e = Expr::Member(Box::new(e), self.name()?);
            } else if let Token::Op(op @ ("++" | "--")) = self.peek() {
                self.pos += 1;
                return update(e, op, false);
            } else {
                return Ok(e);
            }
        }
    }

    // Called after '(': is the matching ')' followed by '=>'?
    fn arrow_ahead(&self) -> bool {
        let mut depth = 1;
        for (i, t) in self.tokens.iter().enumerate().skip(self.pos) {
            match t {
                Token::Op("(") => depth += 1,
                Token::Op(")") => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                return matches!(self.tokens.get(i + 1), Some(Token::Op("=>")));
            }
        }
        false
    }

    // Called at '=>'
    fn arrow(&mut self, params: Vec<String>) -> Result<Expr, String> {
        self.expect("=>")?;
        self.functions += 1;
        let body = if self.eat("{") {
            self.block()?
        } else {
            vec![Stmt::Return(Some(self.expression()?))]
        };
        Ok(Expr::Function(params, Rc::new(body)))
    }

    fn primary(&mut self) -> Result<Expr, String> {
        Ok(match self.next() {
            Token::New => {
                let callee = self.path()?;
                self.expect("(")?;
                Expr::New(Box::new(callee), self.list(")", Self::expression)?)
            }
            Token::Super => {
                if self.eat("(") {
                    Expr::SuperCall(self.list(")", Self::expression)?)
                } else {
                    self.expect(".")?;
                    Expr::SuperMember(self.name()?)
                }
            }
            Token::Function => {
                self.functions += 1;
                self.expect("(")?;
                let params = self.list(")", Self::name)?;
                self.expect("{")?;
                Expr::Function(params, Rc::new(self.block()?))
            }
            Token::Op("(") if self.arrow_ahead() => {
                let params = self.list(")", Self::name)?;
                self.arrow(params)?
            }
            Token::Ident(n) if matches!(self.peek(), Token::Op("=>")) => {
                self.arrow(vec![n.clone()])?
            }
            Token::Op("(") => {
                let e = self.expression()?;
                self.expect(")")?;
                e
            }
            Token::Op("{") => Expr::Object(self.list("}", Self::property)?),
            Token::Op("[") => Expr::Array(self.list("]", Self::expression)?),
            Token::Number(n) => Expr::Number(*n),
            Token::Str(s) => Expr::Str(s.clone()),
            Token::True => Expr::Bool(true),
            Token::False => Expr::Bool(false),
            Token::Null => Expr::Null,
            Token::Ident(n) => Expr::Var(n.clone()),
            t => return Err(format!("unexpected {t}")),
        })
    }
}

// Lex and parse; the final ';' is optional
pub fn compile(src: &str) -> Result<Vec<Stmt>, String> {
    let (mut tokens, mut lines, mut cols) = lex_positions(src)?;
    let end = tokens.len() - 1; // position of Eof
    if end > 0 && tokens[end - 1] != Token::Op(";") {
        tokens.insert(end, Token::Op(";"));
        lines.insert(end, lines[end - 1]);
        cols.insert(end, cols[end - 1] + 1);
    }
    parse_positions(&tokens, &lines, &cols)
}

#[cfg(test)]
pub fn parse(tokens: &[Token]) -> Result<Vec<Stmt>, String> {
    parse_positions(tokens, &[], &[])
}

fn parse_positions(tokens: &[Token], lines: &[usize], cols: &[usize]) -> Result<Vec<Stmt>, String> {
    let mut p = Parser { tokens, lines, cols, pos: 0, functions: 0 };
    let mut out = Vec::new();
    loop {
        while p.eat(";") {}
        if *p.peek() == Token::Eof {
            break;
        }
        match p.statement() {
            Ok(s) => out.push(s),
            Err(e) => {
                let at = p.pos.saturating_sub(1);
                return Err(match lines.get(at).or(lines.last()) {
                    Some(line) => match cols.get(at).or(cols.last()) {
                        Some(col) => format!("line {line}:{col}: {e}"),
                        None => format!("line {line}: {e}"),
                    },
                    None => e,
                });
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::lex;

    fn run(src: &str) -> Result<Vec<Stmt>, String> {
        parse(&lex(src)?)
    }

    fn num(n: f64) -> Box<Expr> {
        Box::new(Expr::Number(n))
    }

    #[test]
    fn precedence_and_associativity() {
        let mul = Expr::Binary(num(2.0), "*", num(3.0));
        assert_eq!(run("1 + 2 * 3;").unwrap(),
            vec![Stmt::Expr(Expr::Binary(num(1.0), "+", Box::new(mul)))]);
        let sub = Expr::Binary(num(5.0), "-", num(2.0));
        assert_eq!(run("5 - 2 - 1;").unwrap(),
            vec![Stmt::Expr(Expr::Binary(Box::new(sub), "-", num(1.0)))]);
    }

    #[test]
    fn declarations_and_errors() {
        assert_eq!(run("const x = 1;").unwrap(),
            vec![Stmt::Let { name: "x".into(), value: Expr::Number(1.0), constant: true }]);
        assert!(run("let = 1;").is_err());
        assert!(run("(1 + 2;").is_err());
        assert!(run("1 +").is_err());
    }
}
