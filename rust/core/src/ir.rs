//! Owned source IR: no source-text expressions, independent of Oxc arena lifetimes.
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum FunctionFlavor {
    Sync,
    Async,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum Expr {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Name(String),
    /// A fresh read of the live import binding. It evaluates the dependency
    /// before reading its current export and can run user code or throw.
    LazyImportRead {
        binding: Import,
    },
    This,
    Super,
    /// Validated default-derived-constructor protocol: forwards the caller's
    /// actual argument list, without consulting any application iterator.
    SuperForwardAllArgs,
    NewTarget,
    Await(Box<Expr>),
    /// Native dynamic import with a proven string specifier.
    DynamicImport(Box<Expr>),
    Unary {
        op: String,
        value: Box<Expr>,
    },
    Update {
        op: String,
        value: Box<Expr>,
    },
    Binary {
        op: String,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Property {
        object: Box<Expr>,
        key: Box<Expr>,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    New {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    Closure {
        flavor: FunctionFlavor,
        params: Vec<String>,
        body: Vec<Statement>,
        arrow: bool,
    },
    /// Native non-constructable ordinary method; its original home object is unobservable.
    Method {
        flavor: FunctionFlavor,
        params: Vec<String>,
        body: Vec<Statement>,
    },
    Class {
        heritage: Option<Box<Expr>>,
        constructor: ClassFunction,
        methods: Vec<ClassMethod>,
    },
    Array(Vec<Expr>),
    Object(Vec<(String, Expr)>),
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ClassFunction {
    pub flavor: FunctionFlavor,
    pub params: Vec<String>,
    pub body: Vec<Statement>,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ClassMethod {
    pub key: String,
    pub is_static: bool,
    pub function: ClassFunction,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Statement {
    pub offsets: Vec<u32>,
    pub kind: Stmt,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CatchClause {
    pub binding: String,
    pub body: Vec<Statement>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum Stmt {
    Let {
        name: String,
        value: Option<Expr>,
    },
    Assign {
        target: Expr,
        value: Expr,
    },
    Expr(Expr),
    Return(Option<Expr>),
    Throw(Expr),
    If {
        condition: Expr,
        then_body: Vec<Statement>,
        else_body: Vec<Statement>,
    },
    Try {
        body: Vec<Statement>,
        catch: Option<CatchClause>,
        finally: Vec<Statement>,
    },
    While {
        condition: Expr,
        body: Vec<Statement>,
    },
    Switch {
        value: Expr,
        cases: Vec<(f64, Vec<Statement>)>,
    },
    Break,
    Continue,
}

#[derive(Clone, Debug, Serialize)]
pub struct Function {
    pub flavor: FunctionFlavor,
    pub name: String,
    pub params: Vec<String>,
    pub body: Vec<Statement>,
}

/// A real ES module import. None denotes a namespace import; Some("default")
/// denotes the default export. The local alias is separate from the export name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Import {
    pub phase: crate::metadata::RequestPhase,
    pub module_request_index: u32,
    pub source: String,
    pub imported: Option<String>,
    pub local: String,
}

impl Statement {
    pub fn at(offset: u32, kind: Stmt) -> Self {
        Self {
            offsets: vec![offset],
            kind,
        }
    }
    pub fn synthetic(kind: Stmt) -> Self {
        Self {
            offsets: vec![],
            kind,
        }
    }
}

impl Expr {
    pub fn name(name: impl Into<String>) -> Self {
        Self::Name(name.into())
    }
    pub fn binary(op: &str, left: Self, right: Self) -> Self {
        Self::Binary {
            op: op.into(),
            left: Box::new(left),
            right: Box::new(right),
        }
    }
    pub fn unary(op: &str, value: Self) -> Self {
        Self::Unary {
            op: op.into(),
            value: Box::new(value),
        }
    }
    pub fn property(object: Self, key: Self) -> Self {
        Self::Property {
            object: Box::new(object),
            key: Box::new(key),
        }
    }
    pub fn call(callee: Self, args: Vec<Self>) -> Self {
        Self::Call {
            callee: Box::new(callee),
            args,
        }
    }
}
