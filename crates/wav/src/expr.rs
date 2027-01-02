//! Bounded arithmetic expression language for the `fn` waveform op: lex,
//! parse to a fixed-shape AST and evaluate per sample in f64 with no
//! variables, state, loops, random, time, IO or external runtime.

const MAX_EXPR_BYTES: usize = 1024;
const MAX_TOKENS: usize = 256;
const MAX_NESTING: usize = 32;
const MAX_NODES: usize = 64;

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Num(f64),
    Ident(String),
    Plus,
    Minus,
    Star,
    Slash,
    LParen,
    RParen,
    Comma,
}

#[derive(Debug, Clone)]
pub struct Expr {
    root: Node,
}

#[derive(Debug, Clone)]
enum Node {
    Num(f64),
    Var(Var),
    Neg(Box<Node>),
    Binary {
        op: BinOp,
        lhs: Box<Node>,
        rhs: Box<Node>,
    },
    Call {
        func: Func,
        args: Box<[Node]>,
    },
}

#[derive(Debug, Clone, Copy)]
enum Var {
    X,
    I,
    N,
    T,
    Ch,
    SampleRate,
}

#[derive(Debug, Clone, Copy)]
enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
}

#[derive(Debug, Clone, Copy)]
enum Func {
    Sin,
    Cos,
    Tan,
    Abs,
    Sqrt,
    Floor,
    Ceil,
    Min,
    Max,
    Clamp,
}

impl Func {
    fn arity(self) -> usize {
        match self {
            Func::Min | Func::Max => 2,
            Func::Clamp => 3,
            _ => 1,
        }
    }
}

/// Per-sample inputs available to the expression variables.
#[derive(Debug, Clone, Copy)]
pub struct Vars {
    pub x: f64,
    pub i: u64,
    pub n: u64,
    pub ch: u32,
    pub sample_rate: u32,
}

fn op_err(idx: usize, msg: impl Into<String>) -> String {
    format!("op[{idx}]: {}", msg.into())
}

/// Lex, parse and bound-check `src`, attaching `op[idx]` to every error.
pub fn compile(src: &str, idx: usize) -> Result<Expr, String> {
    if src.trim().is_empty() {
        return Err(op_err(idx, "fn requires non-empty params.expr"));
    }
    if src.len() > MAX_EXPR_BYTES {
        return Err(op_err(
            idx,
            format!("expression exceeds length limit ({MAX_EXPR_BYTES} bytes)"),
        ));
    }
    let tokens = lex(src, idx)?;
    let mut parser = Parser {
        tokens,
        pos: 0,
        depth: 0,
        nodes: 0,
        idx,
    };
    let root = parser.parse_expr()?;
    if parser.pos != parser.tokens.len() {
        return Err(op_err(idx, "syntax error: unexpected trailing input"));
    }
    Ok(Expr { root })
}

fn lex(src: &str, idx: usize) -> Result<Vec<Token>, String> {
    let bytes = src.as_bytes();
    let mut tokens = Vec::new();
    let mut pos = 0usize;
    while pos < bytes.len() {
        let b = bytes[pos];
        if b.is_ascii_whitespace() {
            pos += 1;
            continue;
        }
        if tokens.len() >= MAX_TOKENS {
            return Err(op_err(
                idx,
                format!("expression exceeds token limit ({MAX_TOKENS})"),
            ));
        }
        let token = match b {
            b'+' => {
                pos += 1;
                Token::Plus
            }
            b'-' => {
                pos += 1;
                Token::Minus
            }
            b'*' => {
                pos += 1;
                Token::Star
            }
            b'/' => {
                pos += 1;
                Token::Slash
            }
            b'(' => {
                pos += 1;
                Token::LParen
            }
            b')' => {
                pos += 1;
                Token::RParen
            }
            b',' => {
                pos += 1;
                Token::Comma
            }
            b'0'..=b'9' => {
                let start = pos;
                while pos < bytes.len() && bytes[pos].is_ascii_digit() {
                    pos += 1;
                }
                if pos < bytes.len() && bytes[pos] == b'.' {
                    pos += 1;
                    let frac_start = pos;
                    while pos < bytes.len() && bytes[pos].is_ascii_digit() {
                        pos += 1;
                    }
                    if pos == frac_start {
                        return Err(op_err(idx, "syntax error: malformed number"));
                    }
                }
                let text = &src[start..pos];
                let value: f64 = text.parse().map_err(|_| {
                    op_err(idx, format!("syntax error: malformed number \"{text}\""))
                })?;
                if !value.is_finite() {
                    return Err(op_err(
                        idx,
                        format!("non-finite numeric literal \"{text}\""),
                    ));
                }
                Token::Num(value)
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                let start = pos;
                while pos < bytes.len()
                    && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_')
                {
                    pos += 1;
                }
                Token::Ident(src[start..pos].to_string())
            }
            other => {
                return Err(op_err(
                    idx,
                    format!("syntax error: unexpected character '{}'", other as char),
                ));
            }
        };
        tokens.push(token);
    }
    if tokens.is_empty() {
        return Err(op_err(idx, "fn requires non-empty params.expr"));
    }
    Ok(tokens)
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    depth: usize,
    nodes: usize,
    idx: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<Token> {
        let token = self.tokens.get(self.pos).cloned();
        if token.is_some() {
            self.pos += 1;
        }
        token
    }

    fn count_node(&mut self) -> Result<(), String> {
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err(op_err(
                self.idx,
                format!("expression exceeds node limit ({MAX_NODES})"),
            ));
        }
        Ok(())
    }

    fn enter(&mut self) -> Result<(), String> {
        self.depth += 1;
        if self.depth > MAX_NESTING {
            return Err(op_err(
                self.idx,
                format!("expression exceeds nesting limit ({MAX_NESTING})"),
            ));
        }
        Ok(())
    }

    fn parse_expr(&mut self) -> Result<Node, String> {
        let mut lhs = self.parse_term()?;
        loop {
            let op = match self.peek() {
                Some(Token::Plus) => BinOp::Add,
                Some(Token::Minus) => BinOp::Sub,
                _ => break,
            };
            self.pos += 1;
            let rhs = self.parse_term()?;
            self.count_node()?;
            lhs = Node::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_term(&mut self) -> Result<Node, String> {
        let mut lhs = self.parse_unary()?;
        loop {
            let op = match self.peek() {
                Some(Token::Star) => BinOp::Mul,
                Some(Token::Slash) => BinOp::Div,
                _ => break,
            };
            self.pos += 1;
            let rhs = self.parse_unary()?;
            self.count_node()?;
            lhs = Node::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<Node, String> {
        if matches!(self.peek(), Some(Token::Minus)) {
            self.pos += 1;
            let rhs = self.parse_unary()?;
            self.count_node()?;
            return Ok(Node::Neg(Box::new(rhs)));
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Result<Node, String> {
        match self.next() {
            Some(Token::Num(value)) => {
                self.count_node()?;
                Ok(Node::Num(value))
            }
            Some(Token::Ident(name)) => {
                if matches!(self.peek(), Some(Token::LParen)) {
                    self.parse_call(&name)
                } else {
                    self.count_node()?;
                    match name.as_str() {
                        "x" => Ok(Node::Var(Var::X)),
                        "i" => Ok(Node::Var(Var::I)),
                        "n" => Ok(Node::Var(Var::N)),
                        "t" => Ok(Node::Var(Var::T)),
                        "ch" => Ok(Node::Var(Var::Ch)),
                        "sample_rate" => Ok(Node::Var(Var::SampleRate)),
                        "pi" => Ok(Node::Num(std::f64::consts::PI)),
                        "e" => Ok(Node::Num(std::f64::consts::E)),
                        other => Err(op_err(
                            self.idx,
                            format!("unknown identifier \"{other}\" in expression"),
                        )),
                    }
                }
            }
            Some(Token::LParen) => {
                self.enter()?;
                let inner = self.parse_expr()?;
                match self.next() {
                    Some(Token::RParen) => {
                        self.depth -= 1;
                        Ok(inner)
                    }
                    _ => Err(op_err(
                        self.idx,
                        "syntax error: missing closing parenthesis",
                    )),
                }
            }
            Some(other) => Err(op_err(
                self.idx,
                format!("syntax error: unexpected {}", token_name(&other)),
            )),
            None => Err(op_err(
                self.idx,
                "syntax error: unexpected end of expression",
            )),
        }
    }

    fn parse_call(&mut self, name: &str) -> Result<Node, String> {
        let func = match name {
            "sin" => Func::Sin,
            "cos" => Func::Cos,
            "tan" => Func::Tan,
            "abs" => Func::Abs,
            "sqrt" => Func::Sqrt,
            "floor" => Func::Floor,
            "ceil" => Func::Ceil,
            "min" => Func::Min,
            "max" => Func::Max,
            "clamp" => Func::Clamp,
            other => {
                return Err(op_err(
                    self.idx,
                    format!("unknown function \"{other}\" in expression"),
                ));
            }
        };
        self.pos += 1;
        self.enter()?;
        let mut args = Vec::new();
        if !matches!(self.peek(), Some(Token::RParen)) {
            loop {
                args.push(self.parse_expr()?);
                if matches!(self.peek(), Some(Token::Comma)) {
                    self.pos += 1;
                } else {
                    break;
                }
            }
        }
        match self.next() {
            Some(Token::RParen) => self.depth -= 1,
            _ => {
                return Err(op_err(
                    self.idx,
                    "syntax error: missing closing parenthesis",
                ))
            }
        }
        let arity = func.arity();
        if args.len() != arity {
            return Err(op_err(
                self.idx,
                format!(
                    "function \"{name}\" expects {arity} argument{}, got {}",
                    if arity == 1 { "" } else { "s" },
                    args.len()
                ),
            ));
        }
        self.count_node()?;
        Ok(Node::Call {
            func,
            args: args.into_boxed_slice(),
        })
    }
}

fn token_name(token: &Token) -> &'static str {
    match token {
        Token::Num(_) => "number",
        Token::Ident(_) => "identifier",
        Token::Plus => "\"+\"",
        Token::Minus => "\"-\"",
        Token::Star => "\"*\"",
        Token::Slash => "\"/\"",
        Token::LParen => "\"(\"",
        Token::RParen => "\")\"",
        Token::Comma => "\",\"",
    }
}

impl Expr {
    /// Evaluates the expression for one sample, rejecting any non-finite
    /// intermediate or final value.
    pub fn eval(&self, vars: Vars) -> Result<f64, ()> {
        eval_node(&self.root, vars)
    }
}

fn finite(value: f64) -> Result<f64, ()> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(())
    }
}

fn eval_node(node: &Node, vars: Vars) -> Result<f64, ()> {
    match node {
        Node::Num(value) => finite(*value),
        Node::Var(var) => {
            let value = match var {
                Var::X => vars.x,
                Var::I => vars.i as f64,
                Var::N => vars.n as f64,
                Var::T => vars.i as f64 / f64::from(vars.sample_rate),
                Var::Ch => f64::from(vars.ch),
                Var::SampleRate => f64::from(vars.sample_rate),
            };
            finite(value)
        }
        Node::Neg(rhs) => finite(-eval_node(rhs, vars)?),
        Node::Binary { op, lhs, rhs } => {
            let a = eval_node(lhs, vars)?;
            let b = eval_node(rhs, vars)?;
            let value = match op {
                BinOp::Add => a + b,
                BinOp::Sub => a - b,
                BinOp::Mul => a * b,
                BinOp::Div => a / b,
            };
            finite(value)
        }
        Node::Call { func, args } => {
            let mut vals = [0.0f64; 3];
            for (slot, arg) in args.iter().enumerate() {
                vals[slot] = eval_node(arg, vars)?;
            }
            let value = match func {
                Func::Sin => vals[0].sin(),
                Func::Cos => vals[0].cos(),
                Func::Tan => vals[0].tan(),
                Func::Abs => vals[0].abs(),
                Func::Sqrt => vals[0].sqrt(),
                Func::Floor => vals[0].floor(),
                Func::Ceil => vals[0].ceil(),
                Func::Min => vals[0].min(vals[1]),
                Func::Max => vals[0].max(vals[1]),
                Func::Clamp => {
                    if vals[0] < vals[1] {
                        vals[1]
                    } else if vals[0] > vals[2] {
                        vals[2]
                    } else {
                        vals[0]
                    }
                }
            };
            finite(value)
        }
    }
}
