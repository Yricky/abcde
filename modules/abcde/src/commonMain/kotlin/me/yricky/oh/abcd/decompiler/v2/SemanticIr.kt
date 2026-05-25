package me.yricky.oh.abcd.decompiler.v2

data class SemanticMethod(
    val name: String,
    val parameters: List<String>,
    val registerCount: Int,
    val statements: List<SemanticStatement>
)

sealed interface SemanticStatement {
    val location: BytecodeLocation?

    data class Label(
        val name: String
    ) : SemanticStatement {
        override val location: BytecodeLocation? = null
    }

    data class Assign(
        val target: SemanticExpr,
        val value: SemanticExpr,
        override val location: BytecodeLocation? = null
    ) : SemanticStatement

    data class Return(
        val value: SemanticExpr?,
        override val location: BytecodeLocation? = null
    ) : SemanticStatement

    data class Throw(
        val value: SemanticExpr,
        override val location: BytecodeLocation? = null
    ) : SemanticStatement

    data class Raw(
        val text: String,
        override val location: BytecodeLocation? = null
    ) : SemanticStatement
}

sealed interface SemanticExpr {
    data object Acc : SemanticExpr
    data class Register(val index: Int) : SemanticExpr
    data class LexSlot(val level: Int, val slot: Int) : SemanticExpr
    data class Name(val value: String) : SemanticExpr
    data class Literal(val text: String) : SemanticExpr
    data class Property(val receiver: SemanticExpr, val name: String) : SemanticExpr
    data class Index(val receiver: SemanticExpr, val index: SemanticExpr) : SemanticExpr
    data class Call(val callee: SemanticExpr, val args: List<SemanticExpr>) : SemanticExpr
}
