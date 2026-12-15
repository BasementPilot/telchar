//! PostScript calculator programs of Type 4 functions (ISO 32000-2 7.10.5,
//! Annex B): parser and evaluator.
//!
//! A program is compiled into a flat instruction list with forward jumps, so
//! neither parsing nor evaluation recurses.

use telchar_syntax::{Error, ErrorKind, Result};

/// Operand stack size every implementation shall provide (7.10.5.3).
pub const MAX_STACK: usize = 100;
/// Deepest nesting of `{ }` a writer may use (7.10.5.3).
pub const MAX_NESTING: usize = 255;

fn bad(m: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidContent, m)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Value {
    Int(i32),
    Real(f64),
    Bool(bool),
}

/// The operators of Table 42 except `if` and `ifelse`, which become jumps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Operator {
    Abs,
    Add,
    Atan,
    Ceiling,
    Cos,
    Cvi,
    Cvr,
    Div,
    Exp,
    Floor,
    Idiv,
    Ln,
    Log,
    Mod,
    Mul,
    Neg,
    Round,
    Sin,
    Sqrt,
    Sub,
    Truncate,
    And,
    Bitshift,
    Eq,
    Ge,
    Gt,
    Le,
    Lt,
    Ne,
    Not,
    Or,
    Xor,
    Copy,
    Dup,
    Exch,
    Index,
    Pop,
    Roll,
}

impl Operator {
    fn parse(token: &str) -> Option<Self> {
        Some(match token {
            "abs" => Self::Abs,
            "add" => Self::Add,
            "atan" => Self::Atan,
            "ceiling" => Self::Ceiling,
            "cos" => Self::Cos,
            "cvi" => Self::Cvi,
            "cvr" => Self::Cvr,
            "div" => Self::Div,
            "exp" => Self::Exp,
            "floor" => Self::Floor,
            "idiv" => Self::Idiv,
            "ln" => Self::Ln,
            "log" => Self::Log,
            "mod" => Self::Mod,
            "mul" => Self::Mul,
            "neg" => Self::Neg,
            "round" => Self::Round,
            "sin" => Self::Sin,
            "sqrt" => Self::Sqrt,
            "sub" => Self::Sub,
            "truncate" => Self::Truncate,
            "and" => Self::And,
            "bitshift" => Self::Bitshift,
            "eq" => Self::Eq,
            "ge" => Self::Ge,
            "gt" => Self::Gt,
            "le" => Self::Le,
            "lt" => Self::Lt,
            "ne" => Self::Ne,
            "not" => Self::Not,
            "or" => Self::Or,
            "xor" => Self::Xor,
            "copy" => Self::Copy,
            "dup" => Self::Dup,
            "exch" => Self::Exch,
            "index" => Self::Index,
            "pop" => Self::Pop,
            "roll" => Self::Roll,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Instruction {
    Push(Value),
    Apply(Operator),
    /// Pops a boolean and jumps if it is false.
    JumpIfFalse(usize),
    Jump(usize),
}

/// A parsed calculator program.
///
/// ```
/// use telchar_document::Calculator;
/// let mean = Calculator::parse("{ add 2 div }").unwrap();
/// assert_eq!(mean.run(&[1.0, 4.0]).unwrap(), vec![2.5]);
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Calculator {
    source: String,
    code: Vec<Instruction>,
}

/// An open `{`: where its code starts and the completed `{ }` blocks that
/// still wait for their `if` or `ifelse`.
struct Frame {
    start: usize,
    blocks: Vec<usize>,
}

/// Splits the source into braces and words; `%` starts a comment.
fn tokens(source: &str) -> impl Iterator<Item = &str> {
    source
        .split(['\r', '\n'])
        .flat_map(|line| line.split('%').next().unwrap_or_default().split_ascii_whitespace())
        .flat_map(|word| word.split_inclusive(['{', '}']))
        .flat_map(|part| match part.strip_suffix(['{', '}']) {
            Some(head) => [head, &part[head.len()..]],
            None => [part, ""],
        })
        .filter(|t| !t.is_empty())
}

/// A number in PDF syntax (7.3.3); integers outside 32 bits become reals.
fn parse_number(token: &str) -> Option<Value> {
    let body = token.strip_prefix(['+', '-']).unwrap_or(token);
    let digits = body.bytes().filter(u8::is_ascii_digit).count();
    let points = body.bytes().filter(|&b| b == b'.').count();
    if digits == 0 || points > 1 || digits + points != body.len() {
        return None;
    }
    if points == 0
        && let Ok(i) = token.parse::<i32>()
    {
        return Some(Value::Int(i));
    }
    token.parse::<f64>().ok().map(Value::Real)
}

impl Calculator {
    /// Parses a program, which shall be enclosed in braces (7.10.5.2).
    pub fn parse(source: &str) -> Result<Self> {
        let mut code = Vec::new();
        let mut frames: Vec<Frame> = Vec::new();
        let mut finished = false;
        for token in tokens(source) {
            if finished {
                return Err(bad("text after the closing brace of a calculator function (7.10.5.2)"));
            }
            if token == "{" {
                if frames.len() >= MAX_NESTING {
                    return Err(bad("calculator function nested deeper than 255 (7.10.5.3)"));
                }
                if !frames.is_empty() {
                    // Entry of a conditional block, patched by `if` / `ifelse`.
                    code.push(Instruction::Jump(0));
                }
                frames.push(Frame { start: code.len(), blocks: Vec::new() });
                continue;
            }
            let depth = frames.len();
            let Some(frame) = frames.last_mut() else {
                return Err(bad("a calculator function shall be enclosed in braces (7.10.5.2)"));
            };
            let end = code.len();
            match (token, frame.blocks.as_slice()) {
                ("if", &[a]) => {
                    code[a - 1] = Instruction::JumpIfFalse(end);
                    frame.blocks.clear();
                }
                ("ifelse", &[a, b]) => {
                    code[a - 1] = Instruction::JumpIfFalse(b);
                    code[b - 1] = Instruction::Jump(end);
                    frame.blocks.clear();
                }
                ("if" | "ifelse", _) => {
                    return Err(bad(format!("'{token}' without its expression blocks (7.10.5.2)")));
                }
                (_, &[_, ..]) => {
                    return Err(bad("an expression in braces shall be followed by if or ifelse (7.10.5.2)"));
                }
                ("}", _) => {
                    let start = frame.start;
                    frames.pop();
                    match frames.last_mut() {
                        Some(parent) => parent.blocks.push(start),
                        None => finished = depth == 1,
                    }
                }
                ("true", _) => code.push(Instruction::Push(Value::Bool(true))),
                ("false", _) => code.push(Instruction::Push(Value::Bool(false))),
                _ => {
                    if let Some(v) = parse_number(token) {
                        code.push(Instruction::Push(v));
                    } else if let Some(op) = Operator::parse(token) {
                        code.push(Instruction::Apply(op));
                    } else {
                        return Err(bad(format!("unknown calculator operator '{token}' (Table 42)")));
                    }
                }
            }
        }
        if !finished {
            return Err(bad("unbalanced braces in a calculator function (7.10.5.2)"));
        }
        Ok(Self { source: source.trim().to_owned(), code })
    }

    /// The program text.
    #[must_use]
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Runs the program with `inputs` as the initial operand stack and
    /// returns the operands left on it, which shall be numbers (7.10.5.3).
    pub fn run(&self, inputs: &[f64]) -> Result<Vec<f64>> {
        let mut stack = Stack(Vec::with_capacity(16));
        for &v in inputs {
            stack.push(Value::Real(v))?;
        }
        let mut pc = 0;
        while let Some(&instruction) = self.code.get(pc) {
            pc += 1;
            match instruction {
                Instruction::Push(v) => stack.push(v)?,
                Instruction::Apply(op) => stack.apply(op)?,
                Instruction::Jump(target) => pc = target,
                Instruction::JumpIfFalse(target) => match stack.pop()? {
                    Value::Bool(true) => {}
                    Value::Bool(false) => pc = target,
                    _ => return Err(bad("if and ifelse need a boolean operand (B.4)")),
                },
            }
        }
        stack
            .0
            .into_iter()
            .map(|v| match v {
                Value::Int(i) => Ok(f64::from(i)),
                Value::Real(r) if r.is_finite() => Ok(r),
                Value::Real(_) => Err(bad("calculator function result is not finite")),
                Value::Bool(_) => Err(bad("calculator function results shall be numbers (7.10.5.3)")),
            })
            .collect()
    }
}

struct Stack(Vec<Value>);

/// An integer result, or a real if it does not fit 32 bits.
fn int_or_real(v: i64) -> Value {
    i32::try_from(v).map_or(Value::Real(v as f64), Value::Int)
}

impl Stack {
    fn push(&mut self, v: Value) -> Result<()> {
        if self.0.len() >= MAX_STACK {
            return Err(bad("calculator function stack overflow (7.10.5.3)"));
        }
        self.0.push(v);
        Ok(())
    }

    fn pop(&mut self) -> Result<Value> {
        self.0.pop().ok_or_else(|| bad("calculator function stack underflow"))
    }

    fn number(&mut self) -> Result<f64> {
        match self.pop()? {
            Value::Int(i) => Ok(f64::from(i)),
            Value::Real(r) => Ok(r),
            Value::Bool(_) => Err(bad("calculator operator needs a number")),
        }
    }

    fn int(&mut self) -> Result<i32> {
        match self.pop()? {
            Value::Int(i) => Ok(i),
            _ => Err(bad("calculator operator needs an integer")),
        }
    }

    /// A non-negative count operand not larger than the stack.
    fn count(&mut self) -> Result<usize> {
        let n = self.int()?;
        usize::try_from(n)
            .ok()
            .filter(|&n| n <= self.0.len())
            .ok_or_else(|| bad("calculator stack operator count out of range"))
    }

    fn real(&mut self, v: f64) -> Result<()> {
        if v.is_finite() { self.push(Value::Real(v)) } else { Err(bad("undefined result in a calculator function")) }
    }

    /// Integer arithmetic for two integers, real arithmetic otherwise.
    fn arithmetic(&mut self, int: fn(i64, i64) -> i64, real: fn(f64, f64) -> f64) -> Result<()> {
        let (b, a) = (self.pop()?, self.pop()?);
        match (a, b) {
            (Value::Int(a), Value::Int(b)) => self.push(int_or_real(int(a.into(), b.into()))),
            _ => {
                self.0.extend([a, b]);
                let (b, a) = (self.number()?, self.number()?);
                self.real(real(a, b))
            }
        }
    }

    /// Unary operators that keep the operand's type.
    fn rounding(&mut self, int: fn(i64) -> i64, real: fn(f64) -> f64) -> Result<()> {
        match self.pop()? {
            Value::Int(a) => self.push(int_or_real(int(a.into()))),
            v => {
                self.0.push(v);
                let a = self.number()?;
                self.real(real(a))
            }
        }
    }

    fn compare(&mut self, test: fn(f64, f64) -> bool) -> Result<()> {
        let (b, a) = (self.number()?, self.number()?);
        self.push(Value::Bool(test(a, b)))
    }

    fn equal(&mut self) -> Result<bool> {
        let (b, a) = (self.pop()?, self.pop()?);
        Ok(match (a, b) {
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Bool(_), _) | (_, Value::Bool(_)) => false,
            _ => {
                self.0.extend([a, b]);
                self.number()? == self.number()?
            }
        })
    }

    fn logical(&mut self, int: fn(i32, i32) -> i32, boolean: fn(bool, bool) -> bool) -> Result<()> {
        let (b, a) = (self.pop()?, self.pop()?);
        self.push(match (a, b) {
            (Value::Int(a), Value::Int(b)) => Value::Int(int(a, b)),
            (Value::Bool(a), Value::Bool(b)) => Value::Bool(boolean(a, b)),
            _ => return Err(bad("logical operators need two booleans or two integers (B.3)")),
        })
    }

    fn apply(&mut self, op: Operator) -> Result<()> {
        match op {
            Operator::Add => self.arithmetic(|a, b| a + b, |a, b| a + b),
            Operator::Sub => self.arithmetic(|a, b| a - b, |a, b| a - b),
            Operator::Mul => self.arithmetic(|a, b| a * b, |a, b| a * b),
            Operator::Div => {
                let (b, a) = (self.number()?, self.number()?);
                self.real(a / b)
            }
            Operator::Idiv | Operator::Mod => {
                let (b, a) = (i64::from(self.int()?), i64::from(self.int()?));
                let result = if op == Operator::Idiv { a.checked_div(b) } else { a.checked_rem(b) };
                self.push(int_or_real(result.ok_or_else(|| bad("division by zero in a calculator function"))?))
            }
            Operator::Neg => self.rounding(|a| -a, |a| -a),
            Operator::Abs => self.rounding(i64::abs, f64::abs),
            Operator::Ceiling => self.rounding(|a| a, f64::ceil),
            Operator::Floor => self.rounding(|a| a, f64::floor),
            // Halfway cases go to the greater integer.
            Operator::Round => self.rounding(|a| a, |a| (a + 0.5).floor()),
            Operator::Truncate => self.rounding(|a| a, f64::trunc),
            Operator::Sqrt => {
                let a = self.number()?;
                self.real(a.sqrt())
            }
            Operator::Sin => {
                let a = self.number()?;
                self.real((a % 360.0).to_radians().sin())
            }
            Operator::Cos => {
                let a = self.number()?;
                self.real((a % 360.0).to_radians().cos())
            }
            Operator::Atan => {
                let (den, num) = (self.number()?, self.number()?);
                if den == 0.0 && num == 0.0 {
                    return Err(bad("atan of 0/0 is undefined"));
                }
                let degrees = num.atan2(den).to_degrees();
                self.real(if degrees < 0.0 { degrees + 360.0 } else { degrees })
            }
            Operator::Exp => {
                let (exponent, base) = (self.number()?, self.number()?);
                self.real(base.powf(exponent))
            }
            Operator::Ln => {
                let a = self.number()?;
                self.real(a.ln())
            }
            Operator::Log => {
                let a = self.number()?;
                self.real(a.log10())
            }
            Operator::Cvi => {
                let a = self.number()?.trunc();
                if a < f64::from(i32::MIN) || a > f64::from(i32::MAX) {
                    return Err(bad("cvi operand outside the integer range"));
                }
                self.push(Value::Int(a as i32))
            }
            Operator::Cvr => {
                let a = self.number()?;
                self.real(a)
            }
            Operator::Eq => {
                let e = self.equal()?;
                self.push(Value::Bool(e))
            }
            Operator::Ne => {
                let e = self.equal()?;
                self.push(Value::Bool(!e))
            }
            Operator::Gt => self.compare(|a, b| a > b),
            Operator::Ge => self.compare(|a, b| a >= b),
            Operator::Lt => self.compare(|a, b| a < b),
            Operator::Le => self.compare(|a, b| a <= b),
            Operator::And => self.logical(|a, b| a & b, |a, b| a & b),
            Operator::Or => self.logical(|a, b| a | b, |a, b| a | b),
            Operator::Xor => self.logical(|a, b| a ^ b, |a, b| a ^ b),
            Operator::Not => {
                let v = match self.pop()? {
                    Value::Int(a) => Value::Int(!a),
                    Value::Bool(a) => Value::Bool(!a),
                    Value::Real(_) => return Err(bad("not needs a boolean or an integer (B.3)")),
                };
                self.push(v)
            }
            Operator::Bitshift => {
                let (shift, a) = (self.int()?, self.int()?);
                // Positive is left; vacated bits are zero.
                let bits = a as u32;
                let n = shift.unsigned_abs();
                let r = if shift >= 0 { bits.checked_shl(n) } else { bits.checked_shr(n) };
                self.push(Value::Int(r.unwrap_or(0) as i32))
            }
            Operator::Pop => self.pop().map(|_| ()),
            Operator::Exch => {
                let (b, a) = (self.pop()?, self.pop()?);
                self.0.extend([b, a]);
                Ok(())
            }
            Operator::Dup => {
                let a = self.pop()?;
                self.0.push(a);
                self.push(a)
            }
            Operator::Copy => {
                let n = self.count()?;
                let start = self.0.len() - n;
                (start..start + n).try_for_each(|i| self.push(self.0[i]))
            }
            Operator::Index => {
                let n = self.count()?;
                let v = self.0.len().checked_sub(n + 1).map(|i| self.0[i]);
                self.push(v.ok_or_else(|| bad("calculator stack operator count out of range"))?)
            }
            Operator::Roll => {
                let j = self.int()?;
                let n = self.count()?;
                if n > 0 {
                    let start = self.0.len() - n;
                    let by = i64::from(j).rem_euclid(n as i64) as usize;
                    self.0[start..].rotate_right(by);
                }
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(source: &str, inputs: &[f64]) -> Vec<f64> {
        Calculator::parse(source).unwrap().run(inputs).unwrap()
    }

    fn fails(source: &str, inputs: &[f64]) {
        assert!(Calculator::parse(source).unwrap().run(inputs).is_err(), "{source}");
    }

    #[test]
    fn specification_examples() {
        // 7.10.5.3: the DoubleDot spot function.
        let dot = "{360 mul sin\n2 div\nexch 360 mul sin\n2 div\nadd\n}";
        let v = run(dot, &[0.25, 0.25]);
        assert!((v[0] - 1.0).abs() < 1e-12, "{v:?}");
        // 8.6.6.4 EXAMPLE 2: LogoGreen.
        let v = run("{dup 0.84 mul\nexch 0.00 exch dup 0.44 mul exch 0.21 mul\n}", &[1.0]);
        assert_eq!(v, vec![0.84, 0.0, 0.44, 0.21]);
    }

    #[test]
    fn arithmetic_operators() {
        assert_eq!(run("{3 4 add 2 sub 5 mul}", &[]), vec![25.0]);
        assert_eq!(run("{7 2 div 7 2 idiv -7 2 idiv 5 3 mod -5 3 mod}", &[]), vec![3.5, 3.0, -3.0, 2.0, -2.0]);
        assert_eq!(run("{4.5 neg -3 abs 3.2 ceiling -4.8 floor}", &[]), vec![-4.5, 3.0, 4.0, -5.0]);
        assert_eq!(run("{6.5 round -6.5 round 3.2 truncate -4.8 truncate}", &[]), vec![7.0, -6.0, 3.0, -4.0]);
        assert_eq!(run("{16 sqrt 9 0.5 exp 100 log 1 ln}", &[]), vec![4.0, 3.0, 2.0, 0.0]);
        assert_eq!(run("{-47.8 cvi 3 cvr}", &[]), vec![-47.0, 3.0]);
        for (source, want) in
            [("{0 1 atan}", 0.0), ("{1 0 atan}", 90.0), ("{-100 0 atan}", 270.0), ("{4 4 atan}", 45.0)]
        {
            assert!((run(source, &[])[0] - want).abs() < 1e-9, "{source}");
        }
        assert!((run("{30 sin}", &[])[0] - 0.5).abs() < 1e-12);
        assert!((run("{60 cos}", &[])[0] - 0.5).abs() < 1e-12);
        // Integer overflow continues in real arithmetic.
        assert_eq!(run("{2147483647 1 add}", &[]), vec![2_147_483_648.0]);
    }

    #[test]
    fn relational_and_bitwise_operators() {
        let b = |s: &str| run(&format!("{{{s} {{1}} {{0}} ifelse}}"), &[])[0] == 1.0;
        assert!(b("4.0 4 eq") && b("4 5 ne") && b("true true eq") && !b("true 1 eq"));
        assert!(b("5 4 gt") && b("4 4 ge") && b("3 4 lt") && b("4 4 le"));
        assert!(b("true false or") && !b("true false and") && b("true false xor") && b("false not"));
        assert_eq!(run("{99 1 and 52 7 and 17 5 or 7 3 xor 52 not}", &[]), vec![1.0, 4.0, 21.0, 4.0, -53.0]);
        assert_eq!(run("{7 3 bitshift 142 -3 bitshift 1 40 bitshift}", &[]), vec![56.0, 17.0, 0.0]);
    }

    #[test]
    fn stack_operators() {
        assert_eq!(run("{1 2 3 2 copy}", &[]), vec![1.0, 2.0, 3.0, 2.0, 3.0]);
        assert_eq!(run("{1 2 3 0 copy}", &[]), vec![1.0, 2.0, 3.0]);
        assert_eq!(run("{10 20 30 0 index 3 index}", &[]), vec![10.0, 20.0, 30.0, 30.0, 10.0]);
        assert_eq!(run("{1 2 3 3 -1 roll}", &[]), vec![2.0, 3.0, 1.0]);
        assert_eq!(run("{1 2 3 3 1 roll}", &[]), vec![3.0, 1.0, 2.0]);
        assert_eq!(run("{1 2 3 3 0 roll}", &[]), vec![1.0, 2.0, 3.0]);
        assert_eq!(run("{1 2 exch dup pop pop}", &[]), vec![2.0]);
    }

    #[test]
    fn conditionals_and_comments() {
        let f = "{ % absolute difference\n dup 0.5 gt { 0.5 sub } { 0.5 exch sub } ifelse % end\n }";
        assert_eq!(run(f, &[0.75]), vec![0.25]);
        assert_eq!(run(f, &[0.0]), vec![0.5]);
        assert_eq!(run("{dup 1 gt{pop 1}if}", &[3.0]), vec![1.0]);
        assert_eq!(run("{dup 1 gt{pop 1}if}", &[0.5]), vec![0.5]);
        // Nested conditionals and code after them.
        let g = "{dup 0 lt{pop 0}{dup 1 gt{pop 1}{dup mul}ifelse}ifelse 10 mul}";
        assert_eq!(run(g, &[-2.0]), vec![0.0]);
        assert_eq!(run(g, &[0.5]), vec![2.5]);
        assert_eq!(run(g, &[7.0]), vec![10.0]);
    }

    #[test]
    fn syntax_errors() {
        for source in [
            "",
            "1 add",
            "{1 add",
            "{1 add}}",
            "{1} {2}",
            "{1 foo}",
            "{true {1}}",
            "{true {1} {2} if}",
            "{true {1} ifelse}",
            "{true if}",
            "{{1} 2 if}",
            "{(a)}",
            "{1.2.3}",
            "{1e5}",
            "{-}",
        ] {
            assert!(Calculator::parse(source).is_err(), "{source}");
        }
        let nested = |n: usize| format!("{}1{}", "{true ".repeat(n - 1) + "{", "}".to_owned() + &" if}".repeat(n - 1));
        assert!(Calculator::parse(&nested(MAX_NESTING)).is_ok());
        assert!(Calculator::parse(&nested(MAX_NESTING + 1)).is_err());
    }

    #[test]
    fn run_time_errors() {
        fails("{add}", &[1.0]);
        fails("{1 0 div}", &[]);
        fails("{1 0 idiv}", &[]);
        fails("{1 0 mod}", &[]);
        fails("{-1 sqrt}", &[]);
        fails("{0 ln}", &[]);
        fails("{0 0 atan}", &[]);
        fails("{1.5 2 idiv}", &[]);
        fails("{1 {2} if}", &[]);
        fails("{true 1 add}", &[]);
        fails("{true}", &[]);
        fails("{1 5 index}", &[]);
        fails("{1 -1 copy}", &[]);
        fails("{1 2 3 1 roll}", &[]);
        fails("{1 2.0 and}", &[]);
        fails("{1e0 pop}".replace("1e0", "99999999999 cvi").as_str(), &[]);
        // The stack holds exactly 100 entries.
        let push = |n: usize| format!("{{{}}}", "1 ".repeat(n));
        assert_eq!(run(&push(MAX_STACK), &[]).len(), MAX_STACK);
        fails(&push(MAX_STACK + 1), &[]);
    }
}
