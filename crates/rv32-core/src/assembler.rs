//! Ensamblador RV32IM de dos pasadas.
//!
//! La primera pasada analiza cada línea, coloca las instrucciones y los datos en su sección y
//! registra las etiquetas como pares *(sección, desplazamiento)*. Una vez conocidas las bases
//! de todas las secciones, la segunda evalúa las expresiones y codifica.

use crate::disasm::{disassemble_at, SymbolMap};
use crate::isa::{parse_register, Format, Instr, Op, CSR_NAMES};
use crate::memory::{
    Segment, SegmentKind, DATA_BASE, DATA_MAX, STACK_SIZE, STACK_TOP, TEXT_BASE, TEXT_MAX,
};
use crate::program::{
    default_data_segments, ListingEntry, Program, ProgramKind, INITIAL_GP, INITIAL_SP,
};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;

/// Error de ensamblado con posición (líneas y columnas desde 1).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AsmError {
    pub line: u32,
    pub column: u32,
    pub message: String,
}

impl fmt::Display for AsmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Error en línea {}, columna {}: {}",
            self.line, self.column, self.message
        )
    }
}

impl std::error::Error for AsmError {}

/// Se deja de analizar al llegar a este número de errores.
const MAX_ERRORS: usize = 50;
/// Límite de operadores y anidamiento por expresión: acota la recursión.
const MAX_EXPR_NODES: usize = 200;
/// Caracteres que pueden añadir en total las sustituciones de `.eqv`.
const MAX_EXPANSION: usize = 1 << 20;
/// Longitud máxima de un nombre: se repite en cada instrucción del listado que lo usa.
const MAX_NAME: usize = 255;

// ---------------------------------------------------------------------------
// Análisis léxico
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Ident(String),
    Num(i64),
    /// Referencia a etiqueta numérica: `1b` / `1f`.
    LocalRef(u32, bool),
    Str(Vec<u8>),
    /// `%hi`, `%lo`, `%pcrel_hi`, `%pcrel_lo`.
    Reloc(String),
    Punct(&'static str),
    Other(char),
}

impl Tok {
    /// Tamaño aproximado, en caracteres.
    fn weight(&self) -> usize {
        1 + match self {
            Tok::Ident(s) | Tok::Reloc(s) => s.len(),
            Tok::Str(s) => s.len(),
            _ => 0,
        }
    }
}

#[derive(Clone, Debug)]
struct Token {
    tok: Tok,
    /// Índices de carácter `[start, end)` dentro de la línea.
    start: usize,
    end: usize,
}

/// Error con columna (índice de carácter desde 0), a falta de la línea.
type ColErr = (usize, String);
type ColResult<T> = Result<T, ColErr>;

fn err<T>(col: usize, msg: impl Into<String>) -> ColResult<T> {
    Err((col, msg.into()))
}

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || matches!(c, '_' | '.' | '$')
}
fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '.' | '$')
}

/// Interpreta una secuencia de escape; `i` apunta al carácter que sigue a la barra.
fn escape(chars: &[char], i: &mut usize) -> ColResult<u8> {
    let at = *i;
    let Some(&c) = chars.get(at) else {
        return err(at, "secuencia de escape incompleta");
    };
    *i += 1;
    Ok(match c {
        'n' => b'\n',
        't' => b'\t',
        'r' => b'\r',
        'a' => 7,
        'b' => 8,
        'f' => 12,
        'v' => 11,
        '\\' | '"' | '\'' => c as u8,
        '0'..='7' => {
            let mut v = c.to_digit(8).unwrap_or(0);
            for _ in 0..2 {
                match chars.get(*i).and_then(|c| c.to_digit(8)) {
                    Some(d) if v * 8 + d <= 255 => {
                        v = v * 8 + d;
                        *i += 1;
                    }
                    _ => break,
                }
            }
            v as u8
        }
        'x' => {
            let mut v = 0;
            let mut n = 0;
            while let Some(d) = chars.get(*i).and_then(|c| c.to_digit(16)).filter(|_| n < 2) {
                v = v * 16 + d;
                n += 1;
                *i += 1;
            }
            if n == 0 {
                return err(at, "\\x necesita dígitos hexadecimales");
            }
            v as u8
        }
        _ => return err(at, format!("secuencia de escape desconocida: \\{c}")),
    })
}

fn number(text: &str, col: usize) -> ColResult<i64> {
    let lower = text.to_ascii_lowercase();
    let (digits, radix) = if let Some(h) = lower.strip_prefix("0x") {
        (h, 16)
    } else if let Some(b) = lower.strip_prefix("0b") {
        (b, 2)
    } else if lower.len() > 1 && lower.starts_with('0') {
        // Como en GNU as y RARS, un cero inicial indica octal.
        (&lower[1..], 8)
    } else {
        (lower.as_str(), 10)
    };
    if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
        return err(col, format!("número no válido: {text}"));
    }
    match i64::from_str_radix(digits, radix) {
        Ok(v) if v <= u32::MAX as i64 => Ok(v),
        _ => err(col, format!("el número {text} no cabe en 32 bits")),
    }
}

fn lex(line: &str) -> ColResult<Vec<Token>> {
    let chars: Vec<char> = line.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(&c) = chars.get(i) {
        let start = i;
        let next = chars.get(i + 1).copied();
        let tok = match c {
            _ if c.is_whitespace() => {
                i += 1;
                continue;
            }
            '#' => break,
            '/' if next == Some('/') => break,
            '"' => {
                i += 1;
                let mut bytes = Vec::new();
                loop {
                    match chars.get(i) {
                        None => return err(start, "cadena sin cerrar"),
                        Some('"') => break,
                        Some('\\') => {
                            i += 1;
                            bytes.push(escape(&chars, &mut i)?);
                        }
                        Some(ch) => {
                            bytes.extend_from_slice(ch.encode_utf8(&mut [0; 4]).as_bytes());
                            i += 1;
                        }
                    }
                }
                i += 1;
                Tok::Str(bytes)
            }
            '\'' => {
                i += 1;
                let v = match chars.get(i) {
                    None | Some('\'') => return err(start, "carácter vacío"),
                    Some('\\') => {
                        i += 1;
                        escape(&chars, &mut i)? as i64
                    }
                    Some(ch) => {
                        i += 1;
                        *ch as i64
                    }
                };
                if chars.get(i) != Some(&'\'') {
                    return err(start, "falta la comilla de cierre del carácter");
                }
                i += 1;
                Tok::Num(v)
            }
            _ if c.is_ascii_digit() => {
                while chars.get(i).is_some_and(|c| c.is_ascii_alphanumeric()) {
                    i += 1;
                }
                let text: String = chars[start..i].iter().collect();
                let (body, last) = text.split_at(text.len() - 1);
                let decimal = !body.is_empty() && body.bytes().all(|b| b.is_ascii_digit());
                match last {
                    "b" | "f" if decimal => match body.parse() {
                        Ok(n) => Tok::LocalRef(n, last == "f"),
                        Err(_) => return err(start, "etiqueta numérica demasiado grande"),
                    },
                    _ => Tok::Num(number(&text, start)?),
                }
            }
            _ if is_ident_start(c) => {
                while chars.get(i).is_some_and(|c| is_ident_char(*c)) {
                    i += 1;
                }
                if i - start > MAX_NAME {
                    return err(start, format!("nombre de más de {MAX_NAME} caracteres"));
                }
                Tok::Ident(chars[start..i].iter().collect())
            }
            '%' if next.is_some_and(is_ident_start) => {
                i += 1;
                while chars.get(i).is_some_and(|c| is_ident_char(*c)) {
                    i += 1;
                }
                Tok::Reloc(chars[start + 1..i].iter().collect())
            }
            _ => {
                let two = match (c, next) {
                    ('<', Some('<')) => Some("<<"),
                    ('>', Some('>')) => Some(">>"),
                    _ => None,
                };
                if let Some(p) = two {
                    i += 2;
                    Tok::Punct(p)
                } else {
                    i += 1;
                    match "()+-*/%&|^~,:;=".find(c) {
                        Some(k) => Tok::Punct(&"()+-*/%&|^~,:;="[k..k + 1]),
                        None => Tok::Other(c),
                    }
                }
            }
        };
        out.push(Token { tok, start, end: i });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Expresiones y operandos
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
enum RelocKind {
    Hi,
    Lo,
    PcrelHi,
    PcrelLo,
}

#[derive(Clone, Debug)]
enum Expr {
    Num(i64),
    Sym(String, usize),
    /// `.`: dirección de la sentencia actual.
    Dot,
    Unary(&'static str, Box<Expr>),
    Bin(&'static str, Box<Expr>, Box<Expr>, usize),
    Reloc(RelocKind, Box<Expr>, usize),
}

impl Expr {
    fn for_each_symbol(&self, f: &mut impl FnMut(&str, usize)) {
        match self {
            Expr::Num(_) | Expr::Dot => {}
            Expr::Sym(name, col) => f(name, *col),
            Expr::Unary(_, e) | Expr::Reloc(_, e, _) => e.for_each_symbol(f),
            Expr::Bin(_, a, b, _) => {
                a.for_each_symbol(f);
                b.for_each_symbol(f);
            }
        }
    }

    /// Primer símbolo de la expresión que aún no está en `known`.
    fn first_missing(&self, known: &HashMap<String, Value>) -> Option<&str> {
        match self {
            Expr::Num(_) | Expr::Dot => None,
            Expr::Sym(name, _) => (!known.contains_key(name)).then_some(name),
            Expr::Unary(_, e) | Expr::Reloc(_, e, _) => e.first_missing(known),
            Expr::Bin(_, a, b, _) => a.first_missing(known).or_else(|| b.first_missing(known)),
        }
    }
}

#[derive(Clone, Debug)]
enum Operand {
    Reg(u8),
    Expr(Expr),
    Mem(Expr, u8),
}

/// Contador de definiciones de cada etiqueta numérica.
type LocalCounts = HashMap<u32, u32>;

fn local_name(n: u32, k: u32) -> String {
    // El espacio garantiza que no choque con un identificador real.
    format!("{n} #{k}")
}

struct Parser<'a> {
    toks: &'a [Token],
    pos: usize,
    locals: &'a LocalCounts,
    nodes: usize,
    in_reloc: bool,
    in_list: bool,
    /// Columna a la que atribuir los errores de "falta algo al final".
    end: usize,
}

impl<'a> Parser<'a> {
    fn new(toks: &'a [Token], locals: &'a LocalCounts) -> Self {
        Parser {
            toks,
            pos: 0,
            locals,
            nodes: 0,
            in_reloc: false,
            in_list: false,
            end: toks.last().map_or(0, |t| t.end),
        }
    }
    fn peek(&self) -> Option<&'a Tok> {
        self.toks.get(self.pos).map(|t| &t.tok)
    }
    fn col(&self) -> usize {
        self.toks.get(self.pos).map_or(self.end, |t| t.start)
    }
    fn at_end(&self) -> bool {
        self.pos >= self.toks.len()
    }
    fn eat(&mut self, p: &str) -> bool {
        let hit = matches!(self.peek(), Some(Tok::Punct(q)) if *q == p);
        self.pos += hit as usize;
        hit
    }
    fn expect(&mut self, p: &str) -> ColResult<()> {
        if self.eat(p) {
            Ok(())
        } else {
            err(self.col(), format!("se esperaba «{p}»"))
        }
    }
    fn node(&mut self) -> ColResult<()> {
        self.nodes += 1;
        if self.nodes > MAX_EXPR_NODES {
            return err(self.col(), "expresión demasiado compleja");
        }
        Ok(())
    }

    fn primary(&mut self) -> ColResult<Expr> {
        self.node()?;
        let col = self.col();
        let Some(tok) = self.peek() else {
            return err(col, "falta un operando");
        };
        self.pos += 1;
        match tok {
            Tok::Num(n) => Ok(Expr::Num(*n)),
            Tok::Ident(s) if s == "." => Ok(Expr::Dot),
            Tok::Ident(s) => {
                if parse_register(s).is_some() {
                    return err(col, format!("no se esperaba el registro {s} aquí"));
                }
                Ok(Expr::Sym(s.clone(), col))
            }
            Tok::LocalRef(n, forward) => {
                let count = self.locals.get(n).copied().unwrap_or(0);
                if !forward && count == 0 {
                    return err(col, format!("no hay ninguna etiqueta «{n}:» anterior"));
                }
                Ok(Expr::Sym(local_name(*n, count + *forward as u32), col))
            }
            Tok::Reloc(name) => {
                let kind = match name.as_str() {
                    "hi" => RelocKind::Hi,
                    "lo" => RelocKind::Lo,
                    "pcrel_hi" => RelocKind::PcrelHi,
                    "pcrel_lo" => RelocKind::PcrelLo,
                    _ => return err(col, format!("reubicación no soportada: %{name}")),
                };
                // Sin anidar: un %pcrel_lo que apuntara a sí mismo no terminaría de evaluarse.
                if std::mem::replace(&mut self.in_reloc, true) {
                    return err(
                        col,
                        format!("%{name} no puede ir dentro de otra reubicación"),
                    );
                }
                self.expect("(")?;
                let e = self.expr(0)?;
                self.expect(")")?;
                self.in_reloc = false;
                Ok(Expr::Reloc(kind, Box::new(e), col))
            }
            Tok::Punct("(") => {
                let in_list = std::mem::replace(&mut self.in_list, false);
                let e = self.expr(0)?;
                self.in_list = in_list;
                self.expect(")")?;
                Ok(e)
            }
            Tok::Punct(p @ ("-" | "~" | "+")) => {
                let e = self.primary()?;
                Ok(if *p == "+" {
                    e
                } else {
                    Expr::Unary(p, Box::new(e))
                })
            }
            Tok::Str(_) => err(col, "no se esperaba una cadena aquí"),
            Tok::Punct(p) => err(col, format!("no se esperaba «{p}» aquí")),
            Tok::Other(c) => err(col, format!("carácter inesperado: «{c}»")),
        }
    }

    fn expr(&mut self, min: u8) -> ColResult<Expr> {
        let mut lhs = self.primary()?;
        while let Some(Tok::Punct(p)) = self.peek() {
            let prec = match *p {
                "+" | "-" if self.starts_signed_number() => break,
                // Precedencia de C, como Ripes; GNU as usa otra para `<<`, `&`, `|` y `^`.
                "|" => 1,
                "^" => 2,
                "&" => 3,
                "<<" | ">>" => 4,
                "+" | "-" => 5,
                "*" | "/" | "%" => 6,
                _ => break,
            };
            if prec <= min {
                break;
            }
            let col = self.col();
            self.pos += 1;
            let rhs = self.expr(prec)?;
            lhs = Expr::Bin(p, Box::new(lhs), Box::new(rhs), col);
        }
        Ok(lhs)
    }

    /// En una lista de datos, `1 -2` son dos valores (RARS) y `a - 2` o `a-2`, uno.
    fn starts_signed_number(&self) -> bool {
        let [Some(before), Some(sign), Some(after)] =
            [self.pos.wrapping_sub(1), self.pos, self.pos + 1].map(|k| self.toks.get(k))
        else {
            return false;
        };
        self.in_list
            && before.end < sign.start
            && sign.end == after.start
            && matches!(after.tok, Tok::Num(_))
    }

    fn register(&mut self) -> Option<u8> {
        match self.peek() {
            Some(Tok::Ident(s)) => {
                let r = parse_register(s)?;
                self.pos += 1;
                Some(r)
            }
            _ => None,
        }
    }

    /// `(reg)`, si es lo que viene a continuación.
    fn base_register(&mut self) -> Option<u8> {
        let save = self.pos;
        if self.eat("(") {
            if let Some(r) = self.register() {
                if self.eat(")") {
                    return Some(r);
                }
            }
        }
        self.pos = save;
        None
    }

    fn operand(&mut self) -> ColResult<Operand> {
        if let Some(r) = self.register() {
            return Ok(Operand::Reg(r));
        }
        if let Some(b) = self.base_register() {
            return Ok(Operand::Mem(Expr::Num(0), b));
        }
        let e = self.expr(0)?;
        if let Some(b) = self.base_register() {
            return Ok(Operand::Mem(e, b));
        }
        if self.eat("(") {
            let col = self.col();
            return match self.register() {
                None => err(col, "se esperaba un registro"),
                Some(_) => err(self.col(), "se esperaba «)»"),
            };
        }
        Ok(Operand::Expr(e))
    }

    /// Lista de operandos. Como en RARS, la coma es opcional después de un registro.
    fn operands(&mut self) -> ColResult<Vec<(Operand, usize)>> {
        let mut out = Vec::new();
        while !self.at_end() {
            self.nodes = 0;
            let col = self.col();
            let op = self.operand()?;
            let is_reg = matches!(op, Operand::Reg(_));
            out.push((op, col));
            if self.at_end() {
                break;
            }
            if self.eat(",") {
                if self.at_end() {
                    return err(self.col(), "falta un operando después de la coma");
                }
            } else if !is_reg {
                return err(self.col(), "se esperaba una coma entre operandos");
            }
        }
        Ok(out)
    }

    /// Expresiones con repetición opcional `valor : veces`. Como en RARS, la coma entre
    /// elementos es opcional y puede sobrar una al final.
    fn data_list(&mut self) -> ColResult<Vec<(Expr, usize, Option<Expr>)>> {
        let mut out = Vec::new();
        self.in_list = true;
        loop {
            self.nodes = 0;
            let col = self.col();
            let e = self.expr(0)?;
            let times = if self.eat(":") {
                Some(self.expr(0)?)
            } else {
                None
            };
            out.push((e, col, times));
            self.eat(",");
            if self.at_end() {
                return Ok(out);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Secciones, símbolos y evaluación
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Sec {
    Text,
    Data,
    Rodata,
    Bss,
    /// Secciones de metadatos (`.note`, `.comment`…): se analizan y se descartan.
    Discard,
}

impl Sec {
    fn from_name(name: &str) -> Sec {
        let is = |p: &str| {
            name.strip_prefix(p)
                .is_some_and(|r| r.is_empty() || r.starts_with('.'))
        };
        if is(".text") {
            Sec::Text
        } else if is(".rodata") || is(".srodata") {
            Sec::Rodata
        } else if is(".data") || is(".sdata") {
            Sec::Data
        } else if is(".bss") || is(".sbss") {
            Sec::Bss
        } else {
            Sec::Discard
        }
    }
}

/// Valor de una expresión: constante o dirección dentro de una sección.
#[derive(Clone, Copy, Debug)]
struct Value {
    v: i64,
    sec: Option<Sec>,
}

fn undefined(name: &str) -> String {
    match name.split_once(" #") {
        Some((n, _)) => format!("no hay ninguna etiqueta «{n}:» posterior"),
        None => format!("símbolo no definido: {name}"),
    }
}

struct EvalCtx<'a> {
    symbols: &'a HashMap<String, Value>,
    /// Bases definitivas de las secciones; `None` durante la primera pasada.
    bases: Option<&'a HashMap<Sec, u32>>,
    dot: Value,
    pcrel_hi: &'a HashMap<u32, Expr>,
}

impl EvalCtx<'_> {
    fn place(&self, v: Value) -> Value {
        match (v.sec, self.bases) {
            (Some(s), Some(b)) => Value {
                v: v.v.wrapping_add(b.get(&s).copied().unwrap_or(0) as i64),
                sec: v.sec,
            },
            _ => v,
        }
    }

    fn eval(&self, e: &Expr) -> ColResult<Value> {
        let abs = |v| Value { v, sec: None };
        match e {
            Expr::Num(n) => Ok(abs(*n)),
            Expr::Dot => Ok(self.place(self.dot)),
            Expr::Sym(name, col) => match self.symbols.get(name) {
                Some(v) => Ok(self.place(*v)),
                None => err(*col, undefined(name)),
            },
            Expr::Unary(op, e) => {
                let v = self.eval(e)?;
                if v.sec.is_some() {
                    return err(0, format!("no se puede aplicar «{op}» a una dirección"));
                }
                Ok(abs(if *op == "-" { v.v.wrapping_neg() } else { !v.v }))
            }
            Expr::Bin(op, a, b, col) => self.binary(op, self.eval(a)?, self.eval(b)?, *col),
            Expr::Reloc(kind, e, col) => self.reloc(*kind, e, *col).map(abs),
        }
    }

    fn binary(&self, op: &str, a: Value, b: Value, col: usize) -> ColResult<Value> {
        let sec = match (op, a.sec, b.sec) {
            (_, None, None) => None,
            ("+", s, None) | ("+", None, s) | ("-", s, None) => s,
            // Con las bases ya fijadas vale cualquier diferencia; antes, solo la interna.
            ("-", Some(x), Some(y)) if x == y || self.bases.is_some() => None,
            _ => return err(col, format!("operación «{op}» no válida entre direcciones")),
        };
        let (x, y) = (a.v, b.v);
        let shift = u32::try_from(y).ok().filter(|s| *s < 64);
        let r = match op {
            "+" => x.checked_add(y),
            "-" => x.checked_sub(y),
            "*" => x.checked_mul(y),
            "/" | "%" if y == 0 => return err(col, "división por cero"),
            "/" => x.checked_div(y),
            "%" => x.checked_rem(y),
            "&" => Some(x & y),
            "|" => Some(x | y),
            "^" => Some(x ^ y),
            "<<" => shift.map(|s| x << s),
            _ => shift.map(|s| x >> s),
        };
        match r {
            Some(v) => Ok(Value { v, sec }),
            None => err(col, "desbordamiento en la expresión"),
        }
    }

    fn reloc(&self, kind: RelocKind, e: &Expr, col: usize) -> ColResult<i64> {
        if self.bases.is_none() {
            return err(col, "las reubicaciones no son constantes");
        }
        let v = self.eval(e)?.v as u32;
        let pc = self.place(self.dot).v as u32;
        Ok(match kind {
            RelocKind::Hi => hi20(v) as i64,
            RelocKind::Lo => lo12(v) as i64,
            RelocKind::PcrelHi => hi20(v.wrapping_sub(pc)) as i64,
            RelocKind::PcrelLo => {
                let Some(target) = self.pcrel_hi.get(&v) else {
                    return err(
                        col,
                        "%pcrel_lo debe apuntar a la etiqueta de un auipc con %pcrel_hi",
                    );
                };
                lo12((self.eval(target)?.v as u32).wrapping_sub(v)) as i64
            }
        })
    }
}

/// 20 bits altos corregidos para compensar el signo de los 12 bajos.
fn hi20(v: u32) -> u32 {
    v.wrapping_add(0x800) >> 12
}
fn lo12(v: u32) -> i32 {
    ((v << 20) as i32) >> 20
}

// ---------------------------------------------------------------------------
// Primera pasada
// ---------------------------------------------------------------------------

enum StmtKind {
    Instr {
        name: String,
        ops: Vec<(Operand, usize)>,
        words: u32,
    },
    /// `(expresión, columna, repeticiones)` de `width` bytes cada una.
    Data {
        width: u32,
        items: Vec<(Expr, usize, usize)>,
    },
}

struct Stmt {
    sec: Sec,
    off: u32,
    line: u32,
    col: usize,
    text: String,
    kind: StmtKind,
}

struct DeferredEqu {
    name: String,
    expr: Expr,
    dot: Value,
    line: u32,
}

#[derive(Default)]
struct Buffers {
    text: Vec<u8>,
    data: Vec<u8>,
    rodata: Vec<u8>,
    bss: Vec<u8>,
    discard: Vec<u8>,
}

impl Buffers {
    fn get(&mut self, s: Sec) -> &mut Vec<u8> {
        match s {
            Sec::Text => &mut self.text,
            Sec::Data => &mut self.data,
            Sec::Rodata => &mut self.rodata,
            Sec::Bss => &mut self.bss,
            Sec::Discard => &mut self.discard,
        }
    }
    fn data_total(&self) -> usize {
        self.data.len() + self.rodata.len() + self.bss.len() + self.discard.len()
    }
}

const NOP: u32 = 0x0000_0013;

struct Assembler {
    sec: Sec,
    bufs: Buffers,
    symbols: HashMap<String, Value>,
    defined_at: HashMap<String, u32>,
    globals: HashSet<String>,
    locals: LocalCounts,
    pending_labels: Vec<String>,
    eqvs: HashMap<String, Vec<Token>>,
    /// Caracteres añadidos hasta ahora por los `.eqv`.
    expanded: usize,
    /// Directiva de datos que puede continuar en la línea siguiente (RARS).
    continued: Option<String>,
    /// Hubo una línea ilegible o un `.equ` erróneo: pueden faltar símbolos.
    definitions_failed: bool,
    stmts: Vec<Stmt>,
    deferred: Vec<DeferredEqu>,
    /// Desplazamiento en `.text` del auipc → expresión de su `%pcrel_hi`.
    pcrel_hi: HashMap<u32, Expr>,
    errors: Vec<AsmError>,
    line: u32,
}

/// Ensambla un fichero fuente. En caso de fallo devuelve todos los errores encontrados.
pub fn assemble(source: &str) -> Result<Program, Vec<AsmError>> {
    let mut a = Assembler {
        sec: Sec::Text,
        bufs: Buffers::default(),
        symbols: HashMap::new(),
        defined_at: HashMap::new(),
        globals: HashSet::new(),
        locals: HashMap::new(),
        pending_labels: Vec::new(),
        eqvs: HashMap::new(),
        expanded: 0,
        continued: None,
        definitions_failed: false,
        stmts: Vec::new(),
        deferred: Vec::new(),
        pcrel_hi: HashMap::new(),
        errors: Vec::new(),
        line: 0,
    };
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    for (n, text) in source.lines().enumerate() {
        a.line = n as u32 + 1;
        if let Err((col, msg)) = a.process_line(text) {
            a.error(a.line, col, msg);
        }
        if a.errors.len() >= MAX_ERRORS {
            break;
        }
    }
    a.bind_labels();
    a.finish()
}

impl Assembler {
    fn error(&mut self, line: u32, col: usize, message: String) {
        self.errors.push(AsmError {
            line,
            column: col as u32 + 1,
            message,
        });
    }

    fn process_line(&mut self, text: &str) -> ColResult<()> {
        let toks = lex(text).inspect_err(|_| self.definitions_failed = true)?;
        let toks = self.expand_eqvs(toks)?;
        let chars: Vec<char> = text.chars().collect();
        for part in toks.split(|t| t.tok == Tok::Punct(";")) {
            self.statement(part, &chars)?;
        }
        Ok(())
    }

    fn statement(&mut self, mut toks: &[Token], chars: &[char]) -> ColResult<()> {
        // Etiquetas al principio de la sentencia.
        while let [first, colon, rest @ ..] = toks {
            if colon.tok != Tok::Punct(":") {
                break;
            }
            match &first.tok {
                Tok::Ident(name) => self.define_label(name, first.start)?,
                Tok::Num(n) => {
                    let n = *n as u32;
                    let k = self.locals.entry(n).or_insert(0);
                    *k += 1;
                    let name = local_name(n, *k);
                    self.pending_labels.push(name);
                }
                _ => return err(first.start, "etiqueta no válida"),
            }
            toks = rest;
        }
        let Some((head, rest)) = toks.split_first() else {
            return Ok(());
        };
        let Tok::Ident(name) = &head.tok else {
            let value = matches!(head.tok, Tok::Num(_) | Tok::Str(_) | Tok::Punct("-" | "+"));
            if let Some(name) = self.continued.clone().filter(|_| value) {
                return self.directive(&name, head, toks);
            }
            return err(head.start, "se esperaba una instrucción o directiva");
        };
        let name = name.to_ascii_lowercase();
        if name.starts_with('.') {
            let data = [".word", ".half", ".byte", ".ascii", ".asciz", ".string"];
            self.continued = data.contains(&name.as_str()).then(|| name.clone());
            let result = self.directive(&name, head, rest);
            if matches!(name.as_str(), ".equ" | ".set" | ".eqv") {
                self.definitions_failed |= result.is_err();
            }
            return result;
        }
        self.continued = None;
        let words_end = toks.last().map_or(head.end, |t| t.end);
        let text: String = chars[head.start..words_end].iter().collect();
        self.instruction(name, head.start, rest, text)
    }

    fn define_label(&mut self, name: &str, col: usize) -> ColResult<()> {
        if parse_register(name).is_some() {
            return err(
                col,
                format!("«{name}» es un registro: no puede ser etiqueta"),
            );
        }
        if name == "." {
            return err(col, "etiqueta no válida");
        }
        self.claim_name(name, col)?;
        self.pending_labels.push(name.to_owned());
        Ok(())
    }

    fn claim_name(&mut self, name: &str, col: usize) -> ColResult<()> {
        match self.defined_at.insert(name.to_owned(), self.line) {
            Some(prev) => {
                self.defined_at.insert(name.to_owned(), prev);
                err(
                    col,
                    format!("el símbolo «{name}» ya se definió en la línea {prev}"),
                )
            }
            None => Ok(()),
        }
    }

    fn here(&mut self) -> Value {
        Value {
            v: self.bufs.get(self.sec).len() as i64,
            sec: Some(self.sec),
        }
    }

    /// Fija las etiquetas pendientes en la posición actual.
    fn bind_labels(&mut self) {
        let here = self.here();
        for name in std::mem::take(&mut self.pending_labels) {
            self.symbols.insert(name, here);
        }
    }

    fn reserve(&mut self, bytes: u64, col: usize) -> ColResult<()> {
        let (used, max, name) = match self.sec {
            Sec::Text => (self.bufs.text.len(), TEXT_MAX, ".text"),
            _ => (self.bufs.data_total(), DATA_MAX, "datos"),
        };
        if used as u64 + bytes > max as u64 {
            return err(
                col,
                format!("la sección de {name} supera el máximo de {max} bytes"),
            );
        }
        Ok(())
    }

    fn align(&mut self, to: u32, col: usize) -> ColResult<()> {
        let len = self.bufs.get(self.sec).len() as u64;
        let pad = len.next_multiple_of(to as u64) - len;
        self.reserve(pad, col)?;
        let is_text = self.sec == Sec::Text;
        let buf = self.bufs.get(self.sec);
        if is_text && pad % 4 == 0 {
            (0..pad / 4).for_each(|_| buf.extend_from_slice(&NOP.to_le_bytes()));
        } else {
            buf.resize((len + pad) as usize, 0);
        }
        Ok(())
    }

    fn const_eval(&mut self, e: &Expr) -> ColResult<Value> {
        let dot = self.here();
        EvalCtx {
            symbols: &self.symbols,
            bases: None,
            dot,
            pcrel_hi: &self.pcrel_hi,
        }
        .eval(e)
    }

    /// Evalúa una expresión que debe ser constante ya en la primera pasada.
    fn constant(&mut self, e: &Expr, col: usize, lo: i64, hi: i64) -> ColResult<i64> {
        let v = self.const_eval(e)?;
        if v.sec.is_some() {
            return err(col, "se esperaba una constante, no una dirección");
        }
        if !(lo..=hi).contains(&v.v) {
            return err(col, format!("valor {} fuera de rango [{lo}, {hi}]", v.v));
        }
        Ok(v.v)
    }

    fn directive(&mut self, name: &str, head: &Token, rest: &[Token]) -> ColResult<()> {
        let locals = std::mem::take(&mut self.locals);
        let result = self.directive_inner(name, head, rest, &locals);
        self.locals = locals;
        result
    }

    fn directive_inner(
        &mut self,
        name: &str,
        head: &Token,
        rest: &[Token],
        locals: &LocalCounts,
    ) -> ColResult<()> {
        let mut p = Parser::new(rest, locals);
        let col = p.col();
        match name {
            ".text" | ".data" | ".rodata" | ".bss" => {
                if p.at_end() {
                    self.switch(Sec::from_name(name));
                    return Ok(());
                }
                let base = match name {
                    ".text" => TEXT_BASE,
                    ".data" => DATA_BASE,
                    _ => return err(col, format!("{name} no admite argumentos")),
                };
                let e = p.expr(0)?;
                if !p.at_end() {
                    return err(p.col(), "sobra texto después de la dirección");
                }
                let addr = self.constant(&e, col, 0, u32::MAX as i64)?;
                self.switch(Sec::from_name(name));
                self.advance_to(base, addr as u32, col)?;
            }
            ".section" => match p.peek() {
                Some(Tok::Ident(s)) => self.switch(Sec::from_name(s)),
                Some(Tok::Str(s)) => self.switch(Sec::from_name(&String::from_utf8_lossy(s))),
                _ => return err(col, ".section necesita un nombre de sección"),
            },
            ".globl" | ".global" => {
                if p.at_end() {
                    return err(col, format!("{name} necesita al menos un símbolo"));
                }
                loop {
                    match p.peek() {
                        Some(Tok::Ident(s)) => self.globals.insert(s.clone()),
                        _ => return err(p.col(), "se esperaba un nombre de símbolo"),
                    };
                    p.pos += 1;
                    if p.at_end() {
                        break;
                    }
                    p.eat(",");
                }
            }
            ".word" | ".long" | ".4byte" | ".half" | ".short" | ".2byte" | ".byte" => {
                let width = match name {
                    ".byte" => 1,
                    ".half" | ".short" | ".2byte" => 2,
                    _ => 4,
                };
                // Como RARS, .word y .half se alinean solas (y sus etiquetas con ellas).
                self.align(width, head.start)?;
                self.bind_labels();
                let mut items = Vec::new();
                let mut total = 0;
                for (e, c, times) in p.data_list()? {
                    let n = match times {
                        Some(t) => self.constant(&t, c, 0, DATA_MAX as i64)? as usize,
                        None => 1,
                    };
                    total += n;
                    self.reserve(total as u64 * width as u64, c)?;
                    items.push((e, c, n));
                }
                let off = self.emit_zeros(total * width as usize);
                self.push_stmt(
                    off,
                    head.start,
                    String::new(),
                    StmtKind::Data { width, items },
                );
            }
            ".ascii" | ".asciz" | ".string" => {
                self.bind_labels();
                loop {
                    let c = p.col();
                    let Some(Tok::Str(s)) = p.peek() else {
                        return err(c, format!("{name} necesita una cadena entre comillas"));
                    };
                    p.pos += 1;
                    self.reserve(s.len() as u64 + 1, c)?;
                    let buf = self.bufs.get(self.sec);
                    buf.extend_from_slice(s);
                    if name != ".ascii" {
                        buf.push(0);
                    }
                    p.eat(",");
                    if p.at_end() {
                        break;
                    }
                }
            }
            ".space" | ".zero" | ".skip" => {
                self.bind_labels();
                let e = p.expr(0)?;
                let n = self.constant(&e, col, 0, DATA_MAX as i64)?;
                let fill = if p.eat(",") {
                    let c = p.col();
                    let e = p.expr(0)?;
                    self.constant(&e, c, -128, 255)? as u8
                } else {
                    0
                };
                self.reserve(n as u64, col)?;
                let buf = self.bufs.get(self.sec);
                buf.resize(buf.len() + n as usize, fill);
            }
            ".align" | ".p2align" | ".balign" => {
                // Como en RARS, una etiqueta justo antes de .align en los datos apunta al dato
                // ya alineado. En el código se sigue a GNU as.
                if name != ".align" || self.sec == Sec::Text {
                    self.bind_labels();
                }
                let e = p.expr(0)?;
                let to = if name == ".balign" {
                    let n = self.constant(&e, col, 1, 65536)?;
                    if n & (n - 1) != 0 {
                        return err(col, format!(".balign necesita una potencia de 2, no {n}"));
                    }
                    n as u32
                } else {
                    1 << self.constant(&e, col, 0, 16)?
                };
                // Valor de relleno y salto máximo: se aceptan y se ignoran.
                p.pos = rest.len();
                self.align(to, head.start)?;
                self.bind_labels();
            }
            ".eqv" => return self.eqv(rest, col),
            ".equ" | ".set" => {
                let Some(Tok::Ident(sym)) = p.peek() else {
                    return err(
                        col,
                        format!("{name} necesita un nombre: {name} NOMBRE, valor"),
                    );
                };
                p.pos += 1;
                p.expect(",")?;
                let expr = p.expr(0)?;
                self.define_equ(sym, col, expr)?;
            }
            ".comm" | ".lcomm" => {
                let Some(Tok::Ident(sym)) = p.peek() else {
                    return err(col, format!("{name} necesita un nombre"));
                };
                p.pos += 1;
                p.expect(",")?;
                let e = p.expr(0)?;
                let size = self.constant(&e, col, 0, DATA_MAX as i64)?;
                let align = if p.eat(",") {
                    let e = p.expr(0)?;
                    self.constant(&e, col, 1, 65536)?
                } else {
                    4
                };
                if align & (align - 1) != 0 {
                    return err(col, "la alineación debe ser potencia de 2");
                }
                self.claim_name(sym, col)?;
                let previous = std::mem::replace(&mut self.sec, Sec::Bss);
                let placed = self
                    .align(align as u32, col)
                    .and_then(|()| self.reserve(size as u64, col));
                if placed.is_ok() {
                    let here = self.here();
                    self.symbols.insert(sym.clone(), here);
                    self.emit_zeros(size as usize);
                }
                self.sec = previous;
                placed?;
            }
            // Metadatos que emiten gcc y clang: no afectan a la simulación.
            ".type" | ".size" | ".file" | ".ident" | ".option" | ".attribute" | ".weak"
            | ".local" | ".hidden" | ".extern" | ".addrsig" | ".addrsig_sym" | ".loc" => {
                p.pos = rest.len();
            }
            _ if name.starts_with(".cfi_") => p.pos = rest.len(),
            ".macro" | ".endm" | ".end_macro" | ".include" | ".rept" => {
                return err(head.start, format!("{name} no está soportada"));
            }
            _ => return err(head.start, format!("directiva desconocida: {name}")),
        }
        if name != ".section" && name != ".globl" && name != ".global" {
            let extra = matches!(name, ".text" | ".data" | ".rodata" | ".bss");
            if !extra && !p.at_end() {
                return err(p.col(), "sobra texto al final de la directiva");
            }
        }
        Ok(())
    }

    fn switch(&mut self, sec: Sec) {
        self.bind_labels();
        self.sec = sec;
    }

    /// `.eqv NOMBRE[,] texto`. Si el texto es una expresión se guarda su valor, como `.equ`; si
    /// no (un registro, `4(sp)`, una cadena, una instrucción), se sustituye tal cual.
    fn eqv(&mut self, rest: &[Token], col: usize) -> ColResult<()> {
        let [first, value @ ..] = rest else {
            return err(col, ".eqv necesita un nombre: .eqv NOMBRE, valor");
        };
        let Tok::Ident(name) = &first.tok else {
            return err(col, ".eqv necesita un nombre: .eqv NOMBRE, valor");
        };
        let value = match value {
            [comma, tail @ ..] if comma.tok == Tok::Punct(",") => tail,
            _ => value,
        };
        let Some(head) = value.first() else {
            return err(first.end, format!("falta el valor de «{name}»"));
        };
        let mnemonic = matches!(&head.tok, Tok::Ident(s) if is_mnemonic(&s.to_ascii_lowercase()));
        let mut p = Parser::new(value, &self.locals);
        if let (Ok(expr), true, false) = (p.expr(0), p.at_end(), mnemonic) {
            return self.define_equ(name, col, expr);
        }
        if parse_register(name).is_some() || name == "." {
            return err(col, format!("«{name}» no puede usarse como símbolo"));
        }
        self.claim_name(name, col)?;
        self.eqvs.insert(name.clone(), value.to_vec());
        Ok(())
    }

    /// Sustituye los nombres definidos con `.eqv`. Su texto ya se expandió al definirlos.
    fn expand_eqvs(&mut self, toks: Vec<Token>) -> ColResult<Vec<Token>> {
        let known = |t: &Token| matches!(&t.tok, Tok::Ident(s) if self.eqvs.contains_key(s));
        if self.eqvs.is_empty() || !toks.iter().any(known) {
            return Ok(toks);
        }
        let mut out = Vec::with_capacity(toks.len());
        for t in toks {
            match &t.tok {
                Tok::Ident(s) if self.eqvs.contains_key(s) => {
                    let text = &self.eqvs[s];
                    self.expanded += text.iter().map(|e| e.tok.weight()).sum::<usize>();
                    if self.expanded > MAX_EXPANSION {
                        return err(t.start, "las sustituciones de .eqv ocupan demasiado");
                    }
                    // Los errores señalan el lugar donde se usa el nombre.
                    out.extend(text.iter().map(|e| Token {
                        tok: e.tok.clone(),
                        start: t.start,
                        end: t.end,
                    }));
                }
                _ => out.push(t),
            }
        }
        Ok(out)
    }

    /// Rellena la sección actual hasta la dirección `addr` (`.data 0x10010000`).
    fn advance_to(&mut self, base: u32, addr: u32, col: usize) -> ColResult<()> {
        let here = base + self.bufs.get(self.sec).len() as u32;
        let is_text = self.sec == Sec::Text;
        let max = base + if is_text { TEXT_MAX } else { DATA_MAX };
        if !(here..max).contains(&addr) || (is_text && addr % 4 != 0) {
            return err(
                col,
                format!("la dirección debe estar entre 0x{here:08x} y 0x{max:08x}"),
            );
        }
        let pad = (addr - here) as usize;
        self.reserve(pad as u64, col)?;
        if is_text {
            let nops = NOP.to_le_bytes().repeat(pad / 4);
            self.bufs.text.extend_from_slice(&nops);
        } else {
            self.emit_zeros(pad);
        }
        Ok(())
    }

    fn define_equ(&mut self, name: &str, col: usize, expr: Expr) -> ColResult<()> {
        if parse_register(name).is_some() || name == "." {
            return err(col, format!("«{name}» no puede usarse como símbolo"));
        }
        self.claim_name(name, col)?;
        // Las etiquetas de esta misma línea o las anteriores ya deben tener dirección.
        self.bind_labels();
        match self.const_eval(&expr) {
            Ok(v) => {
                self.symbols.insert(name.to_owned(), v);
            }
            // Puede depender de un símbolo posterior: se reintenta al acabar la pasada.
            Err(_) => {
                let dot = self.here();
                self.deferred.push(DeferredEqu {
                    name: name.to_owned(),
                    expr,
                    dot,
                    line: self.line,
                });
            }
        }
        Ok(())
    }

    fn emit_zeros(&mut self, n: usize) -> u32 {
        let buf = self.bufs.get(self.sec);
        let off = buf.len();
        buf.resize(off + n, 0);
        off as u32
    }

    fn push_stmt(&mut self, off: u32, col: usize, text: String, kind: StmtKind) {
        if self.sec != Sec::Discard {
            self.stmts.push(Stmt {
                sec: self.sec,
                off,
                line: self.line,
                col,
                text,
                kind,
            });
        }
    }

    fn instruction(
        &mut self,
        name: String,
        col: usize,
        rest: &[Token],
        text: String,
    ) -> ColResult<()> {
        if !is_mnemonic(&name) {
            return err(col, format!("instrucción desconocida: {name}"));
        }
        if self.sec != Sec::Text && self.sec != Sec::Discard {
            return err(
                col,
                "las instrucciones deben ir en .text (falta un «.text» antes)",
            );
        }
        let ops = Parser::new(rest, &self.locals).operands()?;
        self.align(4, col)?;
        self.bind_labels();
        let words = self.instr_words(&name, &ops);
        self.reserve(words as u64 * 4, col)?;
        let off = self.emit_zeros(words as usize * 4);
        for (op, _) in &ops {
            if let Operand::Expr(Expr::Reloc(RelocKind::PcrelHi, target, _)) = op {
                self.pcrel_hi.insert(off, (**target).clone());
            }
        }
        self.push_stmt(off, col, text, StmtKind::Instr { name, ops, words });
        Ok(())
    }

    /// Tamaño en palabras: debe quedar decidido en la primera pasada.
    fn instr_words(&mut self, name: &str, ops: &[(Operand, usize)]) -> u32 {
        match (name, ops) {
            ("li", [_, (Operand::Expr(e), _)]) => match self.const_eval(e) {
                Ok(Value { v, sec: None }) => load_immediate(0, v as u32).len() as u32,
                _ => 2,
            },
            ("la" | "call" | "tail" | "sext.b" | "sext.h" | "zext.h", _) => 2,
            // sw rs, constante
            (_, [_, (Operand::Expr(_), _)])
                if Op::from_mnemonic(name).is_some_and(|o| o.is_store()) =>
            {
                1
            }
            // lw rd, símbolo  /  sw rs, símbolo, rt
            (_, [_, (Operand::Expr(_), _), ..])
                if Op::from_mnemonic(name).is_some_and(|o| o.is_load() || o.is_store()) =>
            {
                2
            }
            _ => 1,
        }
    }

    // -----------------------------------------------------------------------
    // Segunda pasada
    // -----------------------------------------------------------------------

    /// Resuelve los `.equ` que usan símbolos definidos más adelante. Cada uno espera al
    /// símbolo que le falta, así que una cadena de N definiciones cuesta O(N).
    fn resolve_deferred(&mut self) {
        let mut waiting: HashMap<String, Vec<DeferredEqu>> = HashMap::new();
        let mut ready = std::mem::take(&mut self.deferred);
        let mut failed = Vec::new();
        while let Some(d) = ready.pop() {
            if let Some(missing) = d.expr.first_missing(&self.symbols) {
                let missing = missing.to_owned();
                waiting.entry(missing).or_default().push(d);
                continue;
            }
            match self.eval_deferred(&d) {
                Ok(v) => {
                    ready.extend(waiting.remove(&d.name).unwrap_or_default());
                    self.symbols.insert(d.name, v);
                }
                Err((col, msg)) => failed.push((d.line, col, msg)),
            }
        }
        for d in waiting.into_values().flatten() {
            if let Err((col, msg)) = self.eval_deferred(&d) {
                failed.push((d.line, col, msg));
            }
        }
        failed.sort_unstable();
        failed.truncate(MAX_ERRORS);
        for (line, col, msg) in failed {
            self.error(line, col, msg);
        }
    }

    fn eval_deferred(&self, d: &DeferredEqu) -> ColResult<Value> {
        EvalCtx {
            symbols: &self.symbols,
            bases: None,
            dot: d.dot,
            pcrel_hi: &self.pcrel_hi,
        }
        .eval(&d.expr)
    }

    /// Con errores en la primera pasada no hay segunda, pero los símbolos que no existen se
    /// pueden señalar ya, para corregirlo todo de una vez.
    fn report_undefined(&mut self) {
        // Con el máximo de errores no se ha llegado a leer el fuente entero.
        if self.definitions_failed || self.errors.len() >= MAX_ERRORS {
            return;
        }
        let mut found = Vec::new();
        for s in &self.stmts {
            let exprs: Vec<&Expr> = match &s.kind {
                StmtKind::Data { items, .. } => items.iter().map(|(e, ..)| e).collect(),
                StmtKind::Instr { name, .. } if name.starts_with("csr") || name == "fence" => {
                    continue
                }
                StmtKind::Instr { ops, .. } => ops
                    .iter()
                    .filter_map(|(o, _)| match o {
                        Operand::Expr(e) | Operand::Mem(e, _) => Some(e),
                        Operand::Reg(_) => None,
                    })
                    .collect(),
            };
            for e in exprs {
                e.for_each_symbol(&mut |name, col| {
                    if !self.symbols.contains_key(name) && !self.defined_at.contains_key(name) {
                        found.push((s.line, col, undefined(name)));
                    }
                });
            }
        }
        for (line, col, msg) in found.into_iter().take(MAX_ERRORS) {
            self.error(line, col, msg);
        }
        self.errors.sort_by_key(|e| (e.line, e.column));
        self.errors.truncate(MAX_ERRORS);
    }

    fn finish(mut self) -> Result<Program, Vec<AsmError>> {
        if !self.errors.is_empty() {
            self.report_undefined();
            return Err(self.errors);
        }
        self.resolve_deferred();
        if !self.errors.is_empty() {
            return Err(self.errors);
        }

        let rodata = (DATA_BASE + self.bufs.data.len() as u32).next_multiple_of(16);
        let bss = (rodata + self.bufs.rodata.len() as u32).next_multiple_of(16);
        let bases = HashMap::from([
            (Sec::Text, TEXT_BASE),
            (Sec::Data, DATA_BASE),
            (Sec::Rodata, rodata),
            (Sec::Bss, bss),
        ]);
        let pcrel_hi = std::mem::take(&mut self.pcrel_hi)
            .into_iter()
            .map(|(off, e)| (TEXT_BASE + off, e))
            .collect();

        let stmts = std::mem::take(&mut self.stmts);
        for s in &stmts {
            let ctx = EvalCtx {
                symbols: &self.symbols,
                bases: Some(&bases),
                dot: Value {
                    v: s.off as i64,
                    sec: Some(s.sec),
                },
                pcrel_hi: &pcrel_hi,
            };
            match encode_stmt(s, &ctx) {
                Ok(bytes) => {
                    let off = s.off as usize;
                    self.bufs.get(s.sec)[off..off + bytes.len()].copy_from_slice(&bytes);
                }
                Err((col, msg)) => {
                    self.error(s.line, col, msg);
                    if self.errors.len() >= MAX_ERRORS {
                        break;
                    }
                }
            }
        }
        if !self.errors.is_empty() {
            return Err(self.errors);
        }

        let symbols: BTreeMap<String, u32> = self
            .symbols
            .iter()
            .filter(|(n, _)| !n.contains(' '))
            .filter_map(|(n, v)| {
                let base = bases.get(&v.sec?)?;
                Some((n.clone(), base.wrapping_add(v.v as u32)))
            })
            .collect();
        Ok(self.build(symbols, &stmts, rodata, bss))
    }

    fn build(
        self,
        symbols: BTreeMap<String, u32>,
        stmts: &[Stmt],
        rodata: u32,
        bss: u32,
    ) -> Program {
        let code = self.bufs.text;
        let text_end = TEXT_BASE + code.len() as u32;
        let mut labels = SymbolMap::new();
        for (name, addr) in &symbols {
            // Se prefiere el nombre que no sea una etiqueta interna (.L…).
            let entry = labels.entry(*addr).or_insert_with(|| name.clone());
            if entry.starts_with('.') && !name.starts_with('.') {
                *entry = name.clone();
            }
        }

        let mut origin: HashMap<u32, &Stmt> = HashMap::new();
        for s in stmts.iter().filter(|s| s.sec == Sec::Text) {
            if let StmtKind::Instr { words, .. } = s.kind {
                origin.extend((0..words).map(|k| (TEXT_BASE + s.off + k * 4, s)));
            }
        }
        let listing = code
            .chunks(4)
            .enumerate()
            .map(|(k, w)| {
                let mut b = [0; 4];
                b[..w.len()].copy_from_slice(w);
                let (pc, raw) = (TEXT_BASE + k as u32 * 4, u32::from_le_bytes(b));
                let stmt = origin.get(&pc);
                ListingEntry {
                    pc,
                    raw,
                    disasm: disassemble_at(raw, pc, &labels),
                    line: stmt.map(|s| s.line),
                    source: stmt.map(|s| s.text.clone()),
                    label: labels.get(&pc).cloned(),
                }
            })
            .collect();

        let mut initial_regs = vec![(2, INITIAL_SP), (3, INITIAL_GP)];
        let main = symbols
            .get("main")
            .filter(|_| self.globals.contains("main"));
        let entry = match (symbols.get("_start"), main) {
            (Some(start), _) => *start,
            (None, Some(main)) => {
                // `ret` desde main llega al final del código y termina limpiamente.
                initial_regs.push((1, text_end));
                *main
            }
            _ => TEXT_BASE,
        };

        let mut segments = vec![Segment {
            kind: SegmentKind::Text,
            base: TEXT_BASE,
            size: code.len() as u32,
            writable: false,
            executable: true,
        }];
        segments.extend(default_data_segments());
        debug_assert!(segments
            .iter()
            .all(|s| s.base < STACK_TOP - STACK_SIZE || s.kind == SegmentKind::Stack));
        Program {
            kind: ProgramKind::Asm,
            entry,
            segments,
            init: vec![
                (TEXT_BASE, code),
                (DATA_BASE, self.bufs.data),
                (rodata, self.bufs.rodata),
                (bss, self.bufs.bss),
            ],
            text_end: Some(text_end),
            heap_start: DATA_BASE + DATA_MAX,
            initial_regs,
            listing,
            symbols,
        }
    }
}

/// Secuencia mínima para cargar un inmediato de 32 bits.
fn load_immediate(rd: u8, v: u32) -> Vec<Instr> {
    let (hi, lo) = (hi20(v), lo12(v));
    if v as i32 == lo {
        return vec![Instr::new(Op::Addi, rd, 0, 0, lo)];
    }
    let lui = Instr::new(Op::Lui, rd, 0, 0, (hi << 12) as i32);
    if lo == 0 {
        vec![lui]
    } else {
        vec![lui, Instr::new(Op::Addi, rd, rd, 0, lo)]
    }
}

/// Pseudoinstrucciones reconocidas (además de las instrucciones reales).
const PSEUDO: &[&str] = &[
    "nop",
    "li",
    "la",
    "mv",
    "not",
    "neg",
    "seqz",
    "snez",
    "sltz",
    "sgtz",
    "beqz",
    "bnez",
    "blez",
    "bgez",
    "bltz",
    "bgtz",
    "bgt",
    "ble",
    "bgtu",
    "bleu",
    "j",
    "jr",
    "ret",
    "call",
    "tail",
    "csrr",
    "csrw",
    "csrs",
    "csrc",
    "csrwi",
    "csrsi",
    "csrci",
    "rdcycle",
    "rdcycleh",
    "rdtime",
    "rdtimeh",
    "rdinstret",
    "rdinstreth",
    "zext.b",
    "sext.b",
    "sext.h",
    "zext.h",
    "b",
    "sgt",
    "sgtu",
    "unimp",
];

fn is_mnemonic(name: &str) -> bool {
    Op::from_mnemonic(name).is_some() || PSEUDO.contains(&name)
}

fn encode_stmt(s: &Stmt, ctx: &EvalCtx) -> ColResult<Vec<u8>> {
    match &s.kind {
        StmtKind::Data { width, items } => {
            let bits = width * 8;
            let (lo, hi) = (-(1i64 << (bits - 1)), (1i64 << bits) - 1);
            let mut out = Vec::new();
            for (e, col, times) in items {
                let v = ctx.eval(e).map_err(|e| at(e, *col))?.v;
                if !(lo..=hi).contains(&v) {
                    return err(*col, format!("el valor {v} no cabe en {bits} bits"));
                }
                let bytes = (v as u32).to_le_bytes();
                (0..*times).for_each(|_| out.extend_from_slice(&bytes[..*width as usize]));
            }
            Ok(out)
        }
        StmtKind::Instr { name, ops, words } => {
            let x = Expander {
                name,
                ops,
                ctx,
                col: s.col,
                pc: ctx.place(ctx.dot).v as u32,
            };
            let mut code = x.expand()?;
            if name == "li" && *words == 2 && code.len() == 1 {
                // El tamaño se reservó antes de conocer el valor.
                let v = if code[0].op == Op::Lui {
                    code[0].imm as u32
                } else {
                    code[0].imm as i64 as u32
                };
                let rd = code[0].rd;
                code = vec![
                    Instr::new(Op::Lui, rd, 0, 0, (hi20(v) << 12) as i32),
                    Instr::new(Op::Addi, rd, rd, 0, lo12(v)),
                ];
            }
            debug_assert_eq!(code.len(), *words as usize, "{name}");
            Ok(code.iter().flat_map(|i| i.encode().to_le_bytes()).collect())
        }
    }
}

/// Atribuye a `col` los errores que no traen columna propia.
fn at((c, msg): ColErr, col: usize) -> ColErr {
    (if c == 0 { col } else { c }, msg)
}

struct Expander<'a> {
    name: &'a str,
    ops: &'a [(Operand, usize)],
    ctx: &'a EvalCtx<'a>,
    col: usize,
    pc: u32,
}

impl Expander<'_> {
    fn arity(&self, usage: &str) -> ColResult<()> {
        let n = if usage.is_empty() {
            0
        } else {
            usage.split(',').count()
        };
        if self.ops.len() == n {
            return Ok(());
        }
        let col = self.ops.get(n).map_or(self.col, |(_, c)| *c);
        let form = if usage.is_empty() {
            "no admite operandos".to_owned()
        } else {
            format!("se escribe «{} {usage}»", self.name)
        };
        err(
            col,
            format!(
                "{} {form}; se han recibido {} operandos",
                self.name,
                self.ops.len()
            ),
        )
    }

    fn reg(&self, k: usize) -> ColResult<u8> {
        match &self.ops[k] {
            (Operand::Reg(r), _) => Ok(*r),
            (_, col) => err(*col, "se esperaba un registro"),
        }
    }

    fn value(&self, k: usize) -> ColResult<(Value, usize)> {
        match &self.ops[k] {
            (Operand::Expr(e), col) => Ok((self.ctx.eval(e).map_err(|e| at(e, *col))?, *col)),
            (Operand::Reg(_), col) => err(*col, "se esperaba un inmediato, no un registro"),
            (Operand::Mem(..), col) => {
                err(*col, "se esperaba un inmediato, no un operando de memoria")
            }
        }
    }

    fn range(&self, v: Value, col: usize, lo: i64, hi: i64, hint: &str) -> ColResult<i32> {
        if (lo..=hi).contains(&v.v) {
            Ok(v.v as i32)
        } else {
            err(
                col,
                format!("inmediato {} fuera de rango [{lo}, {hi}]{hint}", v.v),
            )
        }
    }

    /// Inmediato de 12 bits. Admite negativos escritos en 32 bits, como `0xFFFFFFF0`.
    fn signed12(&self, v: Value, col: usize, hint: &str) -> ColResult<i32> {
        let negative = (0xFFFF_F800..=0xFFFF_FFFF).contains(&v.v) && v.sec.is_none();
        let v = Value {
            v: v.v - if negative { 1 << 32 } else { 0 },
            sec: v.sec,
        };
        self.range(v, col, -2048, 2047, hint)
    }

    fn imm12(&self, k: usize) -> ColResult<i32> {
        let (v, col) = self.value(k)?;
        self.signed12(v, col, "; usa «li» para cargarlo en un registro")
    }

    fn uimm(&self, k: usize, hi: i64) -> ColResult<i32> {
        let (v, col) = self.value(k)?;
        self.range(v, col, 0, hi, "")
    }

    /// Operando `imm(rs1)`.
    fn mem(&self, k: usize) -> ColResult<(i32, u8)> {
        match &self.ops[k] {
            (Operand::Mem(e, base), col) => {
                let v = self.ctx.eval(e).map_err(|e| at(e, *col))?;
                let imm = self.signed12(v, *col, "")?;
                Ok((imm, *base))
            }
            (_, col) => err(
                *col,
                "se esperaba un operando de memoria: desplazamiento(registro)",
            ),
        }
    }

    /// Destino de salto. Una dirección se convierte en relativa; una constante ya lo es.
    fn offset(&self, k: usize, bits: u32) -> ColResult<i32> {
        let (v, col) = self.value(k)?;
        let off = match v.sec {
            Some(_) => v.v - self.pc as i64,
            None => v.v,
        };
        let max = 1i64 << (bits - 1);
        if !(-max..max).contains(&off) {
            return err(
                col,
                format!(
                    "destino a {off} bytes, fuera del alcance de {} (±{max})",
                    self.name
                ),
            );
        }
        if off % 2 != 0 {
            return err(col, "el destino del salto debe ser par");
        }
        Ok(off as i32)
    }

    fn csr(&self, k: usize) -> ColResult<u16> {
        if let (Operand::Expr(Expr::Sym(name, _)), _) = &self.ops[k] {
            if let Some((_, addr)) = CSR_NAMES.iter().find(|(n, _)| n == name) {
                return Ok(*addr);
            }
            if !self.ctx.symbols.contains_key(name) {
                return err(self.ops[k].1, format!("CSR desconocida: {name}"));
            }
        }
        Ok(self.uimm(k, 0xFFF)? as u16)
    }

    fn fence_set(&self, k: usize) -> ColResult<i32> {
        let (op, col) = &self.ops[k];
        if let Operand::Expr(Expr::Num(0)) = op {
            return Ok(0);
        }
        let Operand::Expr(Expr::Sym(s, _)) = op else {
            return err(*col, "se esperaba un subconjunto de «iorw»");
        };
        let mut bits = 0;
        for c in s.chars() {
            bits |= match c {
                'i' => 8,
                'o' => 4,
                'r' => 2,
                'w' => 1,
                _ => return err(*col, "se esperaba un subconjunto de «iorw»"),
            };
        }
        Ok(bits)
    }

    /// `auipc tmp, hi` + instrucción con el desplazamiento bajo.
    fn pcrel(&self, k: usize, tmp: u8, second: impl Fn(i32) -> Instr) -> ColResult<Vec<Instr>> {
        let (v, col) = self.value(k)?;
        if !(-(1i64 << 31)..1i64 << 32).contains(&v.v) {
            return err(col, "la dirección no cabe en 32 bits");
        }
        let d = (v.v as u32).wrapping_sub(self.pc);
        Ok(vec![
            Instr::new(Op::Auipc, tmp, 0, 0, (hi20(d) << 12) as i32),
            second(lo12(d)),
        ])
    }

    fn expand(&self) -> ColResult<Vec<Instr>> {
        match Op::from_mnemonic(self.name) {
            Some(op) => self.real(op),
            None => self.pseudo(),
        }
    }

    fn real(&self, op: Op) -> ColResult<Vec<Instr>> {
        let n = self.ops.len();
        let is_symbol = |k: usize| matches!(self.ops.get(k), Some((Operand::Expr(_), _)));
        let one = |i: Instr| Ok(vec![i]);
        match op.format() {
            Format::R => {
                self.arity("rd, rs1, rs2")?;
                one(Instr::new(op, self.reg(0)?, self.reg(1)?, self.reg(2)?, 0))
            }
            _ if op == Op::Jalr => match (n, self.ops) {
                (1, _) => one(Instr::new(op, 1, self.reg(0)?, 0, 0)),
                (2, [_, (Operand::Mem(..), _)]) => {
                    let (imm, base) = self.mem(1)?;
                    one(Instr::new(op, self.reg(0)?, base, 0, imm))
                }
                (2, [_, (Operand::Expr(_), _)]) => {
                    one(Instr::new(op, 1, self.reg(0)?, 0, self.imm12(1)?))
                }
                (2, _) => one(Instr::new(op, self.reg(0)?, self.reg(1)?, 0, 0)),
                _ => {
                    self.arity("rd, rs1, imm")?;
                    one(Instr::new(
                        op,
                        self.reg(0)?,
                        self.reg(1)?,
                        0,
                        self.imm12(2)?,
                    ))
                }
            },
            Format::I if op.is_load() => {
                self.arity("rd, imm(rs1)")?;
                let rd = self.reg(0)?;
                if is_symbol(1) {
                    if rd == 0 {
                        return err(self.ops[0].1, "el destino no puede ser x0 con un símbolo");
                    }
                    return self.pcrel(1, rd, |lo| Instr::new(op, rd, rd, 0, lo));
                }
                let (imm, base) = self.mem(1)?;
                one(Instr::new(op, rd, base, 0, imm))
            }
            Format::S => {
                if is_symbol(1) && n == 2 {
                    let (v, _) = self.value(1)?;
                    if v.sec.is_none() {
                        // Dirección absoluta (RARS): `sw t0, -4`.
                        return one(Instr::new(op, 0, 0, self.reg(0)?, self.imm12(1)?));
                    }
                }
                if is_symbol(1) {
                    self.arity("rs2, símbolo, rtemporal")?;
                    let (src, tmp) = (self.reg(0)?, self.reg(2)?);
                    if tmp == 0 || tmp == src {
                        return err(
                            self.ops[2].1,
                            "el temporal debe ser distinto de x0 y del registro a guardar",
                        );
                    }
                    return self.pcrel(1, tmp, |lo| Instr::new(op, 0, tmp, src, lo));
                }
                self.arity("rs2, imm(rs1)")?;
                let (imm, base) = self.mem(1)?;
                one(Instr::new(op, 0, base, self.reg(0)?, imm))
            }
            Format::I => {
                self.arity("rd, rs1, imm")?;
                one(Instr::new(
                    op,
                    self.reg(0)?,
                    self.reg(1)?,
                    0,
                    self.imm12(2)?,
                ))
            }
            Format::Shift => {
                self.arity("rd, rs1, shamt")?;
                one(Instr::new(
                    op,
                    self.reg(0)?,
                    self.reg(1)?,
                    0,
                    self.uimm(2, 31)?,
                ))
            }
            Format::B => {
                self.arity("rs1, rs2, destino")?;
                let (a, b) = (self.reg(0)?, self.reg(1)?);
                one(Instr::new(op, 0, a, b, self.offset(2, 13)?))
            }
            Format::U => {
                self.arity("rd, imm20")?;
                let imm = self.uimm(1, 0xF_FFFF)?;
                one(Instr::new(op, self.reg(0)?, 0, 0, imm << 12))
            }
            Format::J if n == 1 => one(Instr::new(op, 1, 0, 0, self.offset(0, 21)?)),
            Format::J => {
                self.arity("rd, destino")?;
                one(Instr::new(op, self.reg(0)?, 0, 0, self.offset(1, 21)?))
            }
            Format::Csr => {
                self.arity("rd, csr, rs1")?;
                one(Instr::csr(op, self.reg(0)?, self.csr(1)?, self.reg(2)?, 0))
            }
            Format::CsrImm => {
                self.arity("rd, csr, uimm")?;
                one(Instr::csr(
                    op,
                    self.reg(0)?,
                    self.csr(1)?,
                    0,
                    self.uimm(2, 31)?,
                ))
            }
            Format::Sys => {
                self.arity("")?;
                one(Instr::new(op, 0, 0, 0, 0))
            }
            Format::Fence if n == 0 => one(Instr::new(op, 0, 0, 0, 0xFF)),
            Format::Fence => {
                self.arity("pred, succ")?;
                let imm = self.fence_set(0)? << 4 | self.fence_set(1)?;
                one(Instr::new(op, 0, 0, 0, imm))
            }
        }
    }

    fn pseudo(&self) -> ColResult<Vec<Instr>> {
        let one = |i: Instr| Ok(vec![i]);
        // rd, rs → instrucción real
        let two = |f: fn(u8, u8) -> Instr| {
            self.arity("rd, rs")?;
            one(f(self.reg(0)?, self.reg(1)?))
        };
        // Extensión desde 8 o 16 bits con dos desplazamientos
        let extend = |right: Op, shamt: i32| {
            self.arity("rd, rs")?;
            let (d, s) = (self.reg(0)?, self.reg(1)?);
            Ok(vec![
                Instr::new(Op::Slli, d, s, 0, shamt),
                Instr::new(right, d, d, 0, shamt),
            ])
        };
        // rs, destino → salto contra x0 (`swap` pone el registro en rs2)
        let zero_branch = |op: Op, swap: bool| {
            self.arity("rs, destino")?;
            let r = self.reg(0)?;
            let (a, b) = if swap { (0, r) } else { (r, 0) };
            one(Instr::new(op, 0, a, b, self.offset(1, 13)?))
        };
        // rs1, rs2, destino → salto con los operandos intercambiados
        let swapped = |op: Op| {
            self.arity("rs1, rs2, destino")?;
            let (a, b) = (self.reg(0)?, self.reg(1)?);
            one(Instr::new(op, 0, b, a, self.offset(2, 13)?))
        };
        let read_csr = |addr: u16| {
            self.arity("rd")?;
            one(Instr::csr(Op::Csrrs, self.reg(0)?, addr, 0, 0))
        };
        let csr_reg = |op: Op| {
            self.arity("csr, rs")?;
            one(Instr::csr(op, 0, self.csr(0)?, self.reg(1)?, 0))
        };
        let csr_imm = |op: Op| {
            self.arity("csr, uimm")?;
            one(Instr::csr(op, 0, self.csr(0)?, 0, self.uimm(1, 31)?))
        };
        match self.name {
            "nop" => {
                self.arity("")?;
                one(Instr::new(Op::Addi, 0, 0, 0, 0))
            }
            "li" => {
                self.arity("rd, imm")?;
                let rd = self.reg(0)?;
                let (v, col) = self.value(1)?;
                self.range(v, col, i32::MIN as i64, u32::MAX as i64, "")?;
                Ok(load_immediate(rd, v.v as u32))
            }
            "la" => {
                self.arity("rd, símbolo")?;
                let rd = self.reg(0)?;
                self.pcrel(1, rd, |lo| Instr::new(Op::Addi, rd, rd, 0, lo))
            }
            "mv" => two(|d, s| Instr::new(Op::Addi, d, s, 0, 0)),
            "not" => two(|d, s| Instr::new(Op::Xori, d, s, 0, -1)),
            "neg" => two(|d, s| Instr::new(Op::Sub, d, 0, s, 0)),
            "seqz" => two(|d, s| Instr::new(Op::Sltiu, d, s, 0, 1)),
            "snez" => two(|d, s| Instr::new(Op::Sltu, d, 0, s, 0)),
            "sltz" => two(|d, s| Instr::new(Op::Slt, d, s, 0, 0)),
            "sgtz" => two(|d, s| Instr::new(Op::Slt, d, 0, s, 0)),
            "zext.b" => two(|d, s| Instr::new(Op::Andi, d, s, 0, 255)),
            "sgt" | "sgtu" => {
                self.arity("rd, rs1, rs2")?;
                let op = if self.name == "sgt" {
                    Op::Slt
                } else {
                    Op::Sltu
                };
                one(Instr::new(op, self.reg(0)?, self.reg(2)?, self.reg(1)?, 0))
            }
            "beqz" => zero_branch(Op::Beq, false),
            "bnez" => zero_branch(Op::Bne, false),
            "blez" => zero_branch(Op::Bge, true),
            "bgez" => zero_branch(Op::Bge, false),
            "bltz" => zero_branch(Op::Blt, false),
            "bgtz" => zero_branch(Op::Blt, true),
            "bgt" => swapped(Op::Blt),
            "ble" => swapped(Op::Bge),
            "bgtu" => swapped(Op::Bltu),
            "bleu" => swapped(Op::Bgeu),
            "sext.b" => extend(Op::Srai, 24),
            "sext.h" => extend(Op::Srai, 16),
            "zext.h" => extend(Op::Srli, 16),
            "j" | "b" => {
                self.arity("destino")?;
                one(Instr::new(Op::Jal, 0, 0, 0, self.offset(0, 21)?))
            }
            "jr" if self.ops.len() == 2 => {
                one(Instr::new(Op::Jalr, 0, self.reg(0)?, 0, self.imm12(1)?))
            }
            "jr" => {
                self.arity("rs")?;
                one(Instr::new(Op::Jalr, 0, self.reg(0)?, 0, 0))
            }
            "ret" => {
                self.arity("")?;
                one(Instr::new(Op::Jalr, 0, 1, 0, 0))
            }
            "call" => {
                self.arity("símbolo")?;
                self.pcrel(0, 1, |lo| Instr::new(Op::Jalr, 1, 1, 0, lo))
            }
            "tail" => {
                self.arity("símbolo")?;
                self.pcrel(0, 6, |lo| Instr::new(Op::Jalr, 0, 6, 0, lo))
            }
            "csrr" => {
                self.arity("rd, csr")?;
                one(Instr::csr(Op::Csrrs, self.reg(0)?, self.csr(1)?, 0, 0))
            }
            "csrw" => csr_reg(Op::Csrrw),
            "csrs" => csr_reg(Op::Csrrs),
            "csrc" => csr_reg(Op::Csrrc),
            "csrwi" => csr_imm(Op::Csrrwi),
            "csrsi" => csr_imm(Op::Csrrsi),
            "csrci" => csr_imm(Op::Csrrci),
            "rdcycle" => read_csr(0xC00),
            "rdtime" => read_csr(0xC01),
            "rdinstret" => read_csr(0xC02),
            "rdcycleh" => read_csr(0xC80),
            "rdtimeh" => read_csr(0xC81),
            "rdinstreth" => read_csr(0xC82),
            "unimp" => {
                self.arity("")?;
                one(Instr::csr(Op::Csrrw, 0, 0xC00, 0, 0))
            }
            other => err(self.col, format!("instrucción desconocida: {other}")),
        }
    }
}
