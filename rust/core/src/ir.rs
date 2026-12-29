//! Owned source IR: no source-text expressions, independent of Oxc arena lifetimes.
use serde::Serialize;

pub mod visit;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum FunctionFlavor {
    Sync,
    Async,
    Concurrent,
    AsyncConcurrent,
}

impl FunctionFlavor {
    pub fn is_async(self) -> bool {
        matches!(self, Self::Async | Self::AsyncConcurrent)
    }
    pub fn is_concurrent(self) -> bool {
        matches!(self, Self::Concurrent | Self::AsyncConcurrent)
    }
}

/// Canonical unsigned decimal digits, serialized as a string so that
/// consumers never have to round a literal through a floating point value.
/// Only compiler literal spellings can construct the value passed to Oxc.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct BigIntLiteral(String);

impl BigIntLiteral {
    pub fn parse(text: &str) -> anyhow::Result<Self> {
        // LDBIGINT reads a constant-pool string without the source suffix.
        // Ark converts it with StringToBigInt. Do not accept separators,
        // signs, whitespace or other input outside this proven subset.
        let (radix, digits) = match text.as_bytes() {
            [b'0', b'x' | b'X', rest @ ..] => (16, rest),
            [b'0', b'o' | b'O', rest @ ..] => (8, rest),
            [b'0', b'b' | b'B', rest @ ..] => (2, rest),
            digits => (10, digits),
        };
        // Bound work and the resulting decimal expansion before conversion.
        anyhow::ensure!(
            !digits.is_empty()
                && digits.len() <= 4096
                && digits.iter().all(|&c| char::from(c).is_digit(radix)),
            "unsupported_bigint_literal: invalid or excessive constant"
        );
        let value = num_bigint::BigUint::parse_bytes(digits, radix)
            .ok_or_else(|| anyhow::anyhow!("unsupported_bigint_literal: invalid digits"))?;
        Ok(Self(value.to_str_radix(10)))
    }

    pub fn decimal(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum Expr {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    BigInt(BigIntLiteral),
    String(String),
    Name(String),
    /// A fresh read of the live import binding. It evaluates the dependency
    /// before reading its current export and can run user code or throw.
    LazyImportRead {
        binding: Import,
    },
    This,
    /// Ark LDGLOBAL, distinct from a lexical read of the same spelling.
    GlobalObject,
    Super,
    /// Validated default-derived-constructor protocol: forwards the caller's
    /// actual argument list, without consulting any application iterator.
    SuperForwardAllArgs,
    /// SUPERCALLSPREAD iterates the supplied array and preserves native
    /// constructor binding, new.target and the timing of super errors.
    SuperSpread(Box<Expr>),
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
    /// Evaluate the condition once, then exactly one of the value arms.
    Conditional {
        condition: Box<Expr>,
        consequent: Box<Expr>,
        alternate: Box<Expr>,
    },
    Property {
        object: Box<Expr>,
        key: Box<Expr>,
    },
    /// Strict deletion evaluates a property reference without reading it.
    /// On normal completion the result is a boolean.
    DeleteProperty {
        object: Box<Expr>,
        key: Box<Expr>,
    },
    /// The defining home is captured once. Its current prototype is
    /// consulted on every access with the method's actual receiver.
    SuperProperty {
        home: Box<Expr>,
        key: Box<Expr>,
        receiver: Box<Expr>,
    },
    /// Define an own, writable, configurable data property. This operation
    /// bypasses prototype setters and does not change the accumulator. The
    /// expression result is the object, as for Object.defineProperty.
    DefineDataProperty {
        object: Box<Expr>,
        key: Box<Expr>,
        value: Box<Expr>,
        enumerable: bool,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    /// The callee is an already evaluated function value. The receiver
    /// need not be the object from which the function was loaded.
    CallWithReceiver {
        callee: Box<Expr>,
        receiver: Box<Expr>,
        args: Vec<Expr>,
    },
    /// An already materialized argument array, never re-iterated at the call.
    Apply {
        callee: Box<Expr>,
        receiver: Box<Expr>,
        arguments: Box<Expr>,
    },
    ConstructWithArray {
        callee: Box<Expr>,
        arguments: Box<Expr>,
    },
    SpreadArray(Box<Expr>),
    /// Append own data elements to a previously materialized private array.
    /// Existing entries are not iterated, even if its prototype was modified.
    AppendSpread {
        array: Box<Expr>,
        iterable: Box<Expr>,
    },
    /// A dense fixed prefix followed by exactly one iterable expansion.
    /// Prefix elements are read individually, never iterated a second time.
    ArrayWithSpread {
        prefix: Vec<Expr>,
        iterable: Box<Expr>,
    },
    New {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    /// Native callable plus the VM template descriptors. These are metadata,
    /// not source-level calls to Object.defineProperties. The emitter supplies
    /// descriptor fixups only when the selected spelling needs them.
    FunctionObject {
        value: Box<Expr>,
        name: String,
        length: u32,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        member_overrides: Vec<MethodDescriptor>,
    },
    Closure {
        flavor: FunctionFlavor,
        params: Vec<String>,
        /// The last binding receives the native rest array.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        has_rest: bool,
        body: Vec<Statement>,
        arrow: bool,
    },
    /// A literal method is bound to its enclosing object, including for super.
    /// A detached method must have an unobservable original home object.
    Method {
        #[serde(skip_serializing_if = "Option::is_none")]
        literal_length: Option<u32>,
        flavor: FunctionFlavor,
        params: Vec<String>,
        /// The last binding receives the native rest array.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        has_rest: bool,
        body: Vec<Statement>,
    },
    Class {
        /// A named shared class uses the Ark compiler's constructor directive.
        /// It must never silently fall back to an ordinary ECMAScript class.
        #[serde(skip_serializing_if = "Option::is_none")]
        sendable_name: Option<String>,
        /// Ordered Ark field layout with verified static values.
        /// Instance writes remain in the constructor body.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        sendable_fields: Vec<crate::sendable::Field>,
        heritage: Option<Box<Expr>>,
        constructor: ClassFunction,
        methods: Vec<ClassMethod>,
    },
    Array(Vec<Expr>),
    Object(Vec<(String, Expr)>),
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ClassFunction {
    /// First optional parameter in a shared class. The body retains the
    /// original default expressions and their evaluation order.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub literal_length: Option<u32>,
    pub flavor: FunctionFlavor,
    pub params: Vec<String>,
    /// The last binding receives the native rest array.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub has_rest: bool,
    pub body: Vec<Statement>,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MethodDescriptor {
    pub member_index: usize,
    pub name: String,
    pub length: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ClassMethod {
    pub key: String,
    pub is_static: bool,
    pub function: ClassFunction,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Statement {
    /// Method owning the relative offsets. A synthetic statement can belong
    /// to a method even when it has no instructions of its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner_method: Option<u32>,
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
    /// Fixed-length iterator consumption. All targets are distinct locals.
    /// The iterable is evaluated once. An abrupt step may leave earlier
    /// assignments committed, while the final close runs after all writes.
    Destructure {
        targets: Vec<Expr>,
        iterable: Expr,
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
    /// The RHS is evaluated once, with a fresh immutable binding per step.
    ForOf {
        binding: String,
        iterable: Expr,
        body: Vec<Statement>,
    },
    /// Enumerate enumerable string keys, including the prototype chain.
    /// This operation has no iterator return method.
    ForIn {
        binding: String,
        object: Expr,
        body: Vec<Statement>,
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
    /// The last binding receives the native rest array.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub has_rest: bool,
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

impl Stmt {
    pub fn kind_name(&self) -> &'static str {
        match self {
            Stmt::Let { .. } => "Let",
            Stmt::Assign { .. } => "Assign",
            Stmt::Destructure { .. } => "Destructure",
            Stmt::Expr(_) => "Expr",
            Stmt::Return(_) => "Return",
            Stmt::Throw(_) => "Throw",
            Stmt::If { .. } => "If",
            Stmt::Try { .. } => "Try",
            Stmt::ForOf { .. } => "ForOf",
            Stmt::ForIn { .. } => "ForIn",
            Stmt::While { .. } => "While",
            Stmt::Switch { .. } => "Switch",
            Stmt::Break => "Break",
            Stmt::Continue => "Continue",
        }
    }
}

impl Statement {
    pub fn kind_name(&self) -> &'static str {
        self.kind.kind_name()
    }

    pub fn at(offset: u32, kind: Stmt) -> Self {
        Self {
            owner_method: None,
            offsets: vec![offset],
            kind,
        }
    }
    pub fn synthetic(kind: Stmt) -> Self {
        Self {
            owner_method: None,
            offsets: vec![],
            kind,
        }
    }
}

impl Expr {
    pub fn kind_name(&self) -> &'static str {
        match self {
            Expr::Undefined => "Undefined",
            Expr::Null => "Null",
            Expr::Bool(_) => "Bool",
            Expr::Number(_) => "Number",
            Expr::BigInt(_) => "BigInt",
            Expr::String(_) => "String",
            Expr::Name(_) => "Name",
            Expr::LazyImportRead { .. } => "LazyImportRead",
            Expr::This => "This",
            Expr::GlobalObject => "GlobalObject",
            Expr::Super => "Super",
            Expr::SuperForwardAllArgs => "SuperForwardAllArgs",
            Expr::SuperSpread(_) => "SuperSpread",
            Expr::NewTarget => "NewTarget",
            Expr::Await(_) => "Await",
            Expr::DynamicImport(_) => "DynamicImport",
            Expr::Unary { .. } => "Unary",
            Expr::Update { .. } => "Update",
            Expr::Binary { .. } => "Binary",
            Expr::Conditional { .. } => "Conditional",
            Expr::Property { .. } => "Property",
            Expr::DeleteProperty { .. } => "DeleteProperty",
            Expr::SuperProperty { .. } => "SuperProperty",
            Expr::DefineDataProperty { .. } => "DefineDataProperty",
            Expr::Call { .. } => "Call",
            Expr::CallWithReceiver { .. } => "CallWithReceiver",
            Expr::Apply { .. } => "Apply",
            Expr::ConstructWithArray { .. } => "ConstructWithArray",
            Expr::SpreadArray(_) => "SpreadArray",
            Expr::AppendSpread { .. } => "AppendSpread",
            Expr::ArrayWithSpread { .. } => "ArrayWithSpread",
            Expr::New { .. } => "New",
            Expr::FunctionObject { .. } => "FunctionObject",
            Expr::Closure { .. } => "Closure",
            Expr::Method { .. } => "Method",
            Expr::Class { .. } => "Class",
            Expr::Array(_) => "Array",
            Expr::Object(_) => "Object",
        }
    }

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
    pub fn call_with_receiver(callee: Expr, receiver: Expr, args: Vec<Expr>) -> Self {
        Self::CallWithReceiver {
            callee: Box::new(callee),
            receiver: Box::new(receiver),
            args,
        }
    }
    pub fn call(callee: Self, args: Vec<Self>) -> Self {
        Self::Call {
            callee: Box::new(callee),
            args,
        }
    }
}
