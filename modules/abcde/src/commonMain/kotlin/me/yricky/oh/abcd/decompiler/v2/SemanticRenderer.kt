package me.yricky.oh.abcd.decompiler.v2

class SemanticRenderer {
    fun renderMethod(method: SemanticMethod): DecompileResult {
        val writer = DecompileTextWriter()
        writer.appendLine("function ${method.name}(${method.parameters.joinToString(", ")}) {")
        writer.indent {
            writer.appendLine("let _acc_: any;")
            repeat(method.registerCount) {
                writer.appendLine("let v$it: any;")
            }
            method.statements.forEach {
                writer.appendStatement(renderStatement(it), it.location)
            }
        }
        writer.appendLine("}")
        return writer.result(DecompileScope.METHOD, DecompileMode.SEMANTIC)
    }

    internal fun renderStatement(statement: SemanticStatement): String {
        return when (statement) {
            is SemanticStatement.Label -> "${statement.name}:"
            is SemanticStatement.Assign -> "${renderExpr(statement.target)} = ${renderExpr(statement.value)};"
            is SemanticStatement.Return -> statement.value?.let { "return ${renderExpr(it)};" } ?: "return;"
            is SemanticStatement.Throw -> "throw ${renderExpr(statement.value)};"
            is SemanticStatement.Raw -> statement.text
        }
    }

    internal fun renderExpr(expr: SemanticExpr): String {
        return when (expr) {
            SemanticExpr.Acc -> "_acc_"
            is SemanticExpr.Register -> "v${expr.index}"
            is SemanticExpr.LexSlot -> "lex_${expr.level}_${expr.slot}"
            is SemanticExpr.Name -> expr.value
            is SemanticExpr.Literal -> expr.text
            is SemanticExpr.Property -> renderPropertyAccess(expr)
            is SemanticExpr.Index -> "${renderExpr(expr.receiver)}[${renderExpr(expr.index)}]"
            is SemanticExpr.Call -> "${renderExpr(expr.callee)}(${expr.args.joinToString(", ") { renderExpr(it) }})"
        }
    }

    private fun renderPropertyAccess(expr: SemanticExpr.Property): String {
        val receiver = renderExpr(expr.receiver)
        return if (expr.name.matches(IDENTIFIER)) {
            "$receiver.${expr.name}"
        } else {
            "$receiver[${quoteStringLiteral(expr.name)}]"
        }
    }

    private companion object {
        val IDENTIFIER = Regex("[A-Za-z_$][A-Za-z0-9_$]*")
    }
}

class ReadableRenderer {
    private val semanticRenderer = SemanticRenderer()

    fun renderMethod(method: SemanticMethod): DecompileResult {
        val optimized = inlineAccumulatorReturn(method.statements)
        val writer = DecompileTextWriter()
        writer.appendLine("function ${method.name}(${method.parameters.joinToString(", ")}) {")
        writer.indent {
            repeat(method.registerCount) {
                writer.appendLine("let v$it: any;")
            }
            optimized.forEach {
                writer.appendStatement(semanticRenderer.renderStatement(it), it.location)
            }
        }
        writer.appendLine("}")
        return writer.result(DecompileScope.METHOD, DecompileMode.READABLE)
    }

    private fun inlineAccumulatorReturn(statements: List<SemanticStatement>): List<SemanticStatement> {
        if (statements.size == 2) {
            val assign = statements[0] as? SemanticStatement.Assign
            val ret = statements[1] as? SemanticStatement.Return
            if (assign != null && ret != null && assign.target == SemanticExpr.Acc && ret.value == SemanticExpr.Acc) {
                return listOf(ret.copy(value = assign.value))
            }
        }
        return statements
    }
}

private class DecompileTextWriter {
    private val sb = StringBuilder()
    private val mappings = mutableListOf<SourceMapping>()
    private var indent = 0
    private var line = 1

    fun indent(block: () -> Unit) {
        indent++
        block()
        indent--
    }

    fun appendLine(text: String) {
        sb.append("  ".repeat(indent)).append(text).append('\n')
        line++
    }

    fun appendStatement(text: String, location: BytecodeLocation?) {
        val startColumn = indent * 2
        sb.append("  ".repeat(indent)).append(text).append('\n')
        if (location != null) {
            mappings.add(SourceMapping(OutputRange(line, startColumn, startColumn + text.length), location))
        }
        line++
    }

    fun result(scope: DecompileScope, mode: DecompileMode): DecompileResult {
        return DecompileResult(
            text = sb.toString().trimEnd(),
            scope = scope,
            mode = mode,
            stats = DecompileStats(mappingCount = mappings.size),
            mappings = mappings.toList()
        )
    }
}

internal fun quoteStringLiteral(value: String): String {
    val escaped = buildString {
        value.forEach { ch ->
            when (ch) {
                '\\' -> append("\\\\")
                '"' -> append("\\\"")
                '\n' -> append("\\n")
                '\r' -> append("\\r")
                '\t' -> append("\\t")
                else -> append(ch)
            }
        }
    }
    return "\"$escaped\""
}
