//! A minimal WebAssembly binary encoder.
//!
//! Covers exactly what the Gutshot code generator needs: function types,
//! imported and defined functions, globals, exports and code. No memory,
//! tables or data segments. Writing the bytes directly keeps the compiler
//! free of dependencies, so it can itself be compiled to Wasm for the
//! browser playground.
//!
//! Format reference: the WebAssembly Core Specification, chapter 5
//! ("Binary Format").

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ValType {
    I32,
    I64,
    F64,
}

impl ValType {
    fn byte(self) -> u8 {
        match self {
            ValType::I32 => 0x7F,
            ValType::I64 => 0x7E,
            ValType::F64 => 0x7C,
        }
    }
}

/// The result type of a `block`, `loop` or `if`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockType {
    Empty,
    Value(ValType),
}

/// Opcodes used by the code generator.
pub mod op {
    pub const UNREACHABLE: u8 = 0x00;
    pub const BLOCK: u8 = 0x02;
    pub const LOOP: u8 = 0x03;
    pub const IF: u8 = 0x04;
    pub const ELSE: u8 = 0x05;
    pub const END: u8 = 0x0B;
    pub const BR: u8 = 0x0C;
    pub const BR_IF: u8 = 0x0D;
    pub const RETURN: u8 = 0x0F;
    pub const CALL: u8 = 0x10;
    pub const DROP: u8 = 0x1A;
    pub const SELECT: u8 = 0x1B;
    pub const LOCAL_GET: u8 = 0x20;
    pub const LOCAL_SET: u8 = 0x21;
    pub const LOCAL_TEE: u8 = 0x22;
    pub const GLOBAL_GET: u8 = 0x23;
    pub const GLOBAL_SET: u8 = 0x24;
    pub const I32_CONST: u8 = 0x41;
    pub const I64_CONST: u8 = 0x42;
    pub const F64_CONST: u8 = 0x44;

    pub const I32_EQZ: u8 = 0x45;
    pub const I32_EQ: u8 = 0x46;
    pub const I32_NE: u8 = 0x47;
    pub const I32_LT_S: u8 = 0x48;
    pub const I32_GT_S: u8 = 0x4A;
    pub const I32_LE_S: u8 = 0x4C;
    pub const I32_GE_S: u8 = 0x4E;
    pub const I64_EQZ: u8 = 0x50;
    pub const I64_EQ: u8 = 0x51;
    pub const I64_NE: u8 = 0x52;
    pub const I64_LT_S: u8 = 0x53;
    pub const I64_GT_S: u8 = 0x55;
    pub const I64_LE_S: u8 = 0x57;
    pub const I64_GE_S: u8 = 0x59;
    pub const F64_EQ: u8 = 0x61;
    pub const F64_NE: u8 = 0x62;
    pub const F64_LT: u8 = 0x63;
    pub const F64_GT: u8 = 0x64;
    pub const F64_LE: u8 = 0x65;
    pub const F64_GE: u8 = 0x66;

    pub const I32_ADD: u8 = 0x6A;
    pub const I32_SUB: u8 = 0x6B;
    pub const I32_MUL: u8 = 0x6C;
    pub const I32_AND: u8 = 0x71;
    pub const I32_OR: u8 = 0x72;
    pub const I32_SHL: u8 = 0x74;
    pub const I32_SHR_U: u8 = 0x76;
    pub const I64_ADD: u8 = 0x7C;
    pub const I64_SUB: u8 = 0x7D;
    pub const I64_MUL: u8 = 0x7E;
    pub const I64_DIV_S: u8 = 0x7F;
    pub const I64_REM_S: u8 = 0x81;
    pub const I64_AND: u8 = 0x83;
    pub const I64_OR: u8 = 0x84;
    pub const I64_SHL: u8 = 0x86;
    pub const I64_SHR_S: u8 = 0x87;
    pub const I64_SHR_U: u8 = 0x88;
    pub const F64_ABS: u8 = 0x99;
    pub const F64_NEG: u8 = 0x9A;
    pub const F64_ADD: u8 = 0xA0;
    pub const F64_SUB: u8 = 0xA1;
    pub const F64_MUL: u8 = 0xA2;
    pub const F64_DIV: u8 = 0xA3;
    pub const F64_MIN: u8 = 0xA4;
    pub const F64_MAX: u8 = 0xA5;

    pub const I32_WRAP_I64: u8 = 0xA7;
    pub const I64_EXTEND_I32_S: u8 = 0xAC;
    pub const I64_EXTEND_I32_U: u8 = 0xAD;
    pub const F64_CONVERT_I64_S: u8 = 0xB9;
    /// Prefix for the saturating truncation instructions.
    pub const MISC_PREFIX: u8 = 0xFC;
    pub const I64_TRUNC_SAT_F64_S: u32 = 6;
}

pub fn write_uleb(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let byte = (v & 0x7F) as u8;
        v >>= 7;
        if v == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

pub fn write_sleb(out: &mut Vec<u8>, mut v: i64) {
    loop {
        let byte = (v & 0x7F) as u8;
        v >>= 7;
        let done = (v == 0 && byte & 0x40 == 0) || (v == -1 && byte & 0x40 != 0);
        if done {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

fn write_name(out: &mut Vec<u8>, s: &str) {
    write_uleb(out, s.len() as u64);
    out.extend_from_slice(s.as_bytes());
}

/// The body of one function: its extra locals and its instructions.
#[derive(Clone, Debug, Default)]
pub struct Code {
    /// Locals beyond the parameters, in index order.
    pub locals: Vec<ValType>,
    pub bytes: Vec<u8>,
}

impl Code {
    pub fn new() -> Code {
        Code::default()
    }

    /// Declares a new local and returns its index, given the number of
    /// parameters (which come first in the index space).
    pub fn add_local(&mut self, params: usize, ty: ValType) -> u32 {
        self.locals.push(ty);
        (params + self.locals.len() - 1) as u32
    }

    pub fn op(&mut self, opcode: u8) -> &mut Self {
        self.bytes.push(opcode);
        self
    }

    fn op_u32(&mut self, opcode: u8, arg: u32) -> &mut Self {
        self.bytes.push(opcode);
        write_uleb(&mut self.bytes, arg as u64);
        self
    }

    pub fn i32_const(&mut self, v: i32) -> &mut Self {
        self.bytes.push(op::I32_CONST);
        write_sleb(&mut self.bytes, v as i64);
        self
    }

    pub fn i64_const(&mut self, v: i64) -> &mut Self {
        self.bytes.push(op::I64_CONST);
        write_sleb(&mut self.bytes, v);
        self
    }

    pub fn f64_const(&mut self, v: f64) -> &mut Self {
        self.bytes.push(op::F64_CONST);
        self.bytes.extend_from_slice(&v.to_le_bytes());
        self
    }

    pub fn local_get(&mut self, i: u32) -> &mut Self {
        self.op_u32(op::LOCAL_GET, i)
    }

    pub fn local_set(&mut self, i: u32) -> &mut Self {
        self.op_u32(op::LOCAL_SET, i)
    }

    pub fn local_tee(&mut self, i: u32) -> &mut Self {
        self.op_u32(op::LOCAL_TEE, i)
    }

    pub fn global_get(&mut self, i: u32) -> &mut Self {
        self.op_u32(op::GLOBAL_GET, i)
    }

    pub fn global_set(&mut self, i: u32) -> &mut Self {
        self.op_u32(op::GLOBAL_SET, i)
    }

    pub fn call(&mut self, f: u32) -> &mut Self {
        self.op_u32(op::CALL, f)
    }

    pub fn br(&mut self, depth: u32) -> &mut Self {
        self.op_u32(op::BR, depth)
    }

    pub fn br_if(&mut self, depth: u32) -> &mut Self {
        self.op_u32(op::BR_IF, depth)
    }

    fn structured(&mut self, opcode: u8, bt: BlockType) -> &mut Self {
        self.bytes.push(opcode);
        self.bytes.push(match bt {
            BlockType::Empty => 0x40,
            BlockType::Value(t) => t.byte(),
        });
        self
    }

    pub fn block(&mut self, bt: BlockType) -> &mut Self {
        self.structured(op::BLOCK, bt)
    }

    pub fn loop_(&mut self, bt: BlockType) -> &mut Self {
        self.structured(op::LOOP, bt)
    }

    pub fn if_(&mut self, bt: BlockType) -> &mut Self {
        self.structured(op::IF, bt)
    }

    pub fn i64_trunc_sat_f64_s(&mut self) -> &mut Self {
        self.bytes.push(op::MISC_PREFIX);
        write_uleb(&mut self.bytes, op::I64_TRUNC_SAT_F64_S as u64);
        self
    }

    fn encode(&self, out: &mut Vec<u8>) {
        let mut body = Vec::new();
        // Locals are run-length encoded as (count, type) groups.
        let mut groups: Vec<(u32, ValType)> = Vec::new();
        for &t in &self.locals {
            match groups.last_mut() {
                Some((n, last)) if *last == t => *n += 1,
                _ => groups.push((1, t)),
            }
        }
        write_uleb(&mut body, groups.len() as u64);
        for (n, t) in groups {
            write_uleb(&mut body, n as u64);
            body.push(t.byte());
        }
        body.extend_from_slice(&self.bytes);
        body.push(op::END);
        write_uleb(out, body.len() as u64);
        out.extend_from_slice(&body);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ConstVal {
    I32(i32),
    I64(i64),
    F64(f64),
}

impl ConstVal {
    pub fn ty(self) -> ValType {
        match self {
            ConstVal::I32(_) => ValType::I32,
            ConstVal::I64(_) => ValType::I64,
            ConstVal::F64(_) => ValType::F64,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FuncType {
    params: Vec<ValType>,
    results: Vec<ValType>,
}

/// A module under construction.
///
/// Functions are declared first ([`Module::declare_func`]) so that every
/// function's index is known before any body is generated; bodies are filled
/// in afterwards with [`Module::set_body`]. All imports must be added before
/// the first declaration, because imported functions come first in the
/// function index space.
#[derive(Default)]
pub struct Module {
    types: Vec<FuncType>,
    imports: Vec<(String, String, u32)>,
    funcs: Vec<(u32, Option<Code>)>,
    globals: Vec<(ConstVal, bool)>,
    exports: Vec<(String, u32)>,
}

impl Module {
    pub fn new() -> Module {
        Module::default()
    }

    fn type_index(&mut self, params: &[ValType], results: &[ValType]) -> u32 {
        let t = FuncType {
            params: params.to_vec(),
            results: results.to_vec(),
        };
        if let Some(i) = self.types.iter().position(|x| *x == t) {
            return i as u32;
        }
        self.types.push(t);
        (self.types.len() - 1) as u32
    }

    pub fn import_func(
        &mut self,
        module: &str,
        name: &str,
        params: &[ValType],
        results: &[ValType],
    ) -> u32 {
        assert!(self.funcs.is_empty(), "imports must precede functions");
        let ty = self.type_index(params, results);
        self.imports.push((module.into(), name.into(), ty));
        (self.imports.len() - 1) as u32
    }

    pub fn declare_func(&mut self, params: &[ValType], results: &[ValType]) -> u32 {
        let ty = self.type_index(params, results);
        self.funcs.push((ty, None));
        (self.imports.len() + self.funcs.len() - 1) as u32
    }

    pub fn set_body(&mut self, func: u32, code: Code) {
        let i = func as usize - self.imports.len();
        self.funcs[i].1 = Some(code);
    }

    pub fn add_global(&mut self, init: ConstVal, mutable: bool) -> u32 {
        self.globals.push((init, mutable));
        (self.globals.len() - 1) as u32
    }

    pub fn export_func(&mut self, name: &str, func: u32) {
        self.exports.push((name.into(), func));
    }

    /// Encodes the module. Panics if a declared function has no body.
    pub fn finish(&self) -> Vec<u8> {
        let mut out = b"\0asm".to_vec();
        out.extend_from_slice(&1u32.to_le_bytes());

        section(&mut out, 1, self.types.len(), |s| {
            for t in &self.types {
                s.push(0x60);
                write_uleb(s, t.params.len() as u64);
                s.extend(t.params.iter().map(|p| p.byte()));
                write_uleb(s, t.results.len() as u64);
                s.extend(t.results.iter().map(|r| r.byte()));
            }
        });
        section(&mut out, 2, self.imports.len(), |s| {
            for (m, n, ty) in &self.imports {
                write_name(s, m);
                write_name(s, n);
                s.push(0x00); // function import
                write_uleb(s, *ty as u64);
            }
        });
        section(&mut out, 3, self.funcs.len(), |s| {
            for (ty, _) in &self.funcs {
                write_uleb(s, *ty as u64);
            }
        });
        section(&mut out, 6, self.globals.len(), |s| {
            for (init, mutable) in &self.globals {
                s.push(init.ty().byte());
                s.push(*mutable as u8);
                let mut c = Code::new();
                match *init {
                    ConstVal::I32(v) => c.i32_const(v),
                    ConstVal::I64(v) => c.i64_const(v),
                    ConstVal::F64(v) => c.f64_const(v),
                };
                s.extend_from_slice(&c.bytes);
                s.push(op::END);
            }
        });
        section(&mut out, 7, self.exports.len(), |s| {
            for (name, f) in &self.exports {
                write_name(s, name);
                s.push(0x00); // function export
                write_uleb(s, *f as u64);
            }
        });
        section(&mut out, 10, self.funcs.len(), |s| {
            for (i, (_, code)) in self.funcs.iter().enumerate() {
                code.as_ref()
                    .unwrap_or_else(|| panic!("function {i} has no body"))
                    .encode(s);
            }
        });
        out
    }
}

/// Writes a section holding `count` entries, skipping it when empty.
fn section(out: &mut Vec<u8>, id: u8, count: usize, body: impl FnOnce(&mut Vec<u8>)) {
    if count == 0 {
        return;
    }
    let mut s = Vec::new();
    write_uleb(&mut s, count as u64);
    body(&mut s);
    out.push(id);
    write_uleb(out, s.len() as u64);
    out.extend_from_slice(&s);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uleb(v: u64) -> Vec<u8> {
        let mut o = Vec::new();
        write_uleb(&mut o, v);
        o
    }

    fn sleb(v: i64) -> Vec<u8> {
        let mut o = Vec::new();
        write_sleb(&mut o, v);
        o
    }

    #[test]
    fn leb128() {
        assert_eq!(uleb(0), [0x00]);
        assert_eq!(uleb(127), [0x7F]);
        assert_eq!(uleb(128), [0x80, 0x01]);
        assert_eq!(uleb(624_485), [0xE5, 0x8E, 0x26]);
        assert_eq!(sleb(0), [0x00]);
        assert_eq!(sleb(-1), [0x7F]);
        assert_eq!(sleb(63), [0x3F]);
        assert_eq!(sleb(64), [0xC0, 0x00]);
        assert_eq!(sleb(-64), [0x40]);
        assert_eq!(sleb(-65), [0xBF, 0x7F]);
        assert_eq!(sleb(-123_456), [0xC0, 0xBB, 0x78]);
        assert_eq!(sleb(i64::MIN).len(), 10);
    }

    #[test]
    fn empty_module_is_just_the_header() {
        assert_eq!(Module::new().finish(), b"\0asm\x01\0\0\0");
    }

    #[test]
    fn function_returning_a_constant() {
        let mut m = Module::new();
        let f = m.declare_func(&[], &[ValType::I32]);
        let mut c = Code::new();
        c.i32_const(42);
        m.set_body(f, c);
        m.export_func("answer", f);
        let expected: &[u8] = &[
            0, b'a', b's', b'm', 1, 0, 0, 0, // header
            1, 5, 1, 0x60, 0, 1, 0x7F, // type section: () -> i32
            3, 2, 1, 0, // function section
            7, 10, 1, 6, b'a', b'n', b's', b'w', b'e', b'r', 0, 0, // export
            10, 6, 1, 4, 0, 0x41, 42, 0x0B, // code: no locals, i32.const 42
        ];
        assert_eq!(m.finish(), expected);
    }

    #[test]
    fn locals_are_grouped_by_type() {
        let mut c = Code::new();
        c.add_local(0, ValType::I64);
        c.add_local(0, ValType::I64);
        c.add_local(0, ValType::F64);
        let mut out = Vec::new();
        c.encode(&mut out);
        assert_eq!(out, [6, 2, 2, 0x7E, 1, 0x7C, 0x0B]);
    }

    #[test]
    fn saturating_truncation_is_the_signed_variant() {
        // 0xFC 6 is i64.trunc_sat_f64_s; 0xFC 7 is the unsigned variant,
        // which turns every negative float into 0.
        let mut c = Code::new();
        c.i64_trunc_sat_f64_s();
        assert_eq!(c.bytes, [0xFC, 0x06]);
    }

    #[test]
    fn types_are_deduplicated_and_imports_come_first() {
        let mut m = Module::new();
        let imp = m.import_func("env", "random", &[], &[ValType::F64]);
        let a = m.declare_func(&[], &[ValType::F64]);
        let b = m.declare_func(&[ValType::I64], &[]);
        assert_eq!((imp, a, b), (0, 1, 2));
        assert_eq!(m.types.len(), 2);
    }
}
