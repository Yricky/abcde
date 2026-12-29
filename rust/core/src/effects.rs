//! Explicit source-lowering effects. ISA exception lists omit observable getter
//! throws, so they are deliberately not used as a no-throw proof.
//!
//! Proof sources: arkcompiler_ets_runtime/ecmascript/interpreter/interpreter-inl.cpp
//! LDOBJBYNAME handlers call GET_PROPERTY and check abrupt completion before
//! SET_ACC; call/new dispatch returns a value only on success; EXCEPTION restores
//! the same frame and writes only its accumulator. Arithmetic slow paths can run
//! coercions, and property stores can run setters/Proxy traps before throwing.
//! Constants, local copies, boolean tests and environment bookkeeping do not run
//! user code. Allocation-only failures are subject to the existing runtime/
//! standard-intrinsic assumptions. TDZ checks are independently proved by lexical
//! and binding recovery; they remain conservative throw sites here.
//! Ordinary DEFINECLASSWITHBUFFER (interpreter-inl.cpp) calls
//! RuntimeCreateClassWithBuffer and checks abrupt completion before SET_ACC.
//! runtime_stubs-inl.h attaches the existing environment to newly allocated
//! functions; it does not replace the frame environment or write its slots.
//! Heritage/prototype getters may throw or mutate shared bindings, whose native
//! references remain live. Class kind, heritage and capture checks still apply.
//! DEFINEMETHOD calls RuntimeDefineMethod and NewJSFunction(method, homeObject):
//! with a proven ECMAObject home it allocates and attaches the current environment,
//! without invoking user code. Allocation failures use the same assumptions as
//! DEFINEFUNC; lowering independently rejects observable home-object protocols.
//! DEFINEGETTERSETTERBYVALUE calls RuntimeDefineGetterSetterByValue: key
//! conversion, optional name definition and own descriptor definition precede
//! its successful ACC=receiver write. properties::recover separately proves
//! receiver/function kinds and supplies the complete lowering; unknown operands
//! are still rejected, including inside protected regions.
//! Unknown protocol operations require a new proof before entering a protected region.
use crate::isa::Instruction;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Pure,
    MayThrow,
    Unproven,
}
pub fn effect(i: &Instruction) -> Effect {
    use Effect::*;
    match i.name.strip_prefix("wide.").unwrap_or(&i.name) {
        "nop"
        | crate::sendable::SELF
        | "ldglobal"
        | "ldundefined"
        | "ldnull"
        | "ldtrue"
        | "ldfalse"
        | "ldnan"
        | "ldinfinity"
        | "ldai"
        | "fldai"
        | "lda.str"
        | "lda"
        | "sta"
        | "mov"
        | "ldhole"
        | "newlexenv"
        | "newlexenvwithname"
        | "poplexenv"
        | "ldlexvar"
        | "stlexvar"
        | "jmp"
        | "jeqz"
        | "jnez"
        | "return"
        | "returnundefined"
        | "typeof"
        | "istrue"
        | "isfalse"
        | "callruntime.istrue"
        | "callruntime.isfalse"
        | "stricteq"
        | "strictnoteq"
        | "createemptyobject"
        | "createemptyarray"
        | "createobjectwithbuffer"
        | "createarraywithbuffer"
        | "definefunc"
        | "definemethod"
        | "getunmappedargs"
        | "copyrestargs"
        | "getmodulenamespace"
        | "stmodulevar" => Pure,
        "defineclasswithbuffer"
        | crate::sendable::DEFINE
        | "definegettersetterbyvalue"
        | "async.await"
        // Interpreter checks abrupt completion before SET_ACC. Specifier
        // string proof is separate; loading/rejection remains asynchronous.
        | "dynamicimport"
        | "throw"
        | "getiterator"
        | "getpropiterator"
        | "getnextpropname"
        | "throw.ifnotobject"
        | "throw.undefinedifhole"
        | "throw.undefinedifholewithname"
        | "throw.ifsupernotcorrectcall"
        | "ldthis"
        | "ldobjbyname"
        | "ldobjbyvalue"
        | "ldobjbyindex"
        | "ldthisbyname"
        | "ldthisbyvalue"
        | "ldsuperbyname"
        | "ldsuperbyvalue"
        | "stobjbyname"
        | "stobjbyvalue"
        | "stobjbyindex"
        | "stthisbyname"
        | "stthisbyvalue"
        | "stsuperbyname"
        | "stsuperbyvalue"
        | "stownbyname"
        | "stownbyvalue"
        | "stownbyindex"
        | "definepropertybyname"
        | "definefieldbyname"
        | "callruntime.definefieldbyvalue"
        | "callruntime.definefieldbyindex"
        | "apply"
        | "newobjapply"
        | "starrayspread"
        | "callarg0"
        | "callarg1"
        | "callargs2"
        | "callargs3"
        | "callrange"
        | "callthisrange"
        | "callthis0"
        | "callthis1"
        | "callthis2"
        | "callthis3"
        | "newobjrange"
        | "add2"
        | "sub2"
        | "mul2"
        | "div2"
        | "mod2"
        | "eq"
        | "noteq"
        | "less"
        | "lesseq"
        | "greater"
        | "greatereq"
        | "shl2"
        | "shr2"
        | "ashr2"
        | "and2"
        | "or2"
        | "xor2"
        | "exp"
        | "isin"
        | "instanceof"
        | "neg"
        // StringToBigInt can fail before writing ACC. Source recovery
        // separately restricts the constant to checked integer digits.
        | "ldbigint"
        // Both coercion and strict property deletion can invoke user
        // hooks. The interpreter writes ACC only on normal completion.
        | "tonumber"
        | "delobjprop"
        | "tonumeric"
        | "not"
        | "inc"
        | "dec"
        | "tryldglobalbyname"
        | "ldglobalvar"
        // Lazy access evaluates the target module before reading its live
        // export; preserve dispatch at the original load PC.
        | "callruntime.ldlazymodulevar"
        | "callruntime.wideldlazymodulevar"
        | "ldexternalmodulevar"
        | "ldlocalmodulevar" => MayThrow,
        op if crate::sendable::shared_import(op).is_some() => MayThrow,
        _ => Unproven,
    }
}

/// Abstract discovery only: these operations produce public JS values on normal
/// completion. ToNumeric may invoke user coercion; GetIterator may invoke getters
/// and @@iterator. Neither is thereby authorized for source generation.
pub fn discovery_effect(i: &Instruction) -> Effect {
    match i.name.strip_prefix("wide.").unwrap_or(&i.name) {
        "tonumeric" | "getiterator" | "defineclasswithbuffer" => Effect::MayThrow,
        // Context discovery has no original home-object or method-role contract.
        "definemethod" => Effect::Unproven,
        // An unconstrained property enumerator is a VM-private object.
        // Source lowering separately verifies its only use before contraction.
        "getpropiterator" | "getnextpropname" => Effect::Unproven,
        _ => effect(i),
    }
}
