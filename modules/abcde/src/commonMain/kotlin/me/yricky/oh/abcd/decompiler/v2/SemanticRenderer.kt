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
        val asyncMethod = AsyncReadableRecoverer(semanticRenderer).recover(method)
        if (asyncMethod != null) {
            return renderAsyncMethod(method, asyncMethod)
        }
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

    private fun renderAsyncMethod(method: SemanticMethod, asyncMethod: RecoveredAsyncMethod): DecompileResult {
        val writer = DecompileTextWriter()
        writer.appendLine("async function ${method.name}(${asyncMethod.parameters.joinToString(", ")}) {")
        writer.indent {
            asyncMethod.lines.forEach { line ->
                writer.appendLine(line.text, extraIndent = line.indent)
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

private data class RecoveredAsyncMethod(
    val parameters: List<String>,
    val lines: List<ReadableLine>
)

private data class ReadableLine(
    val indent: Int,
    val text: String
)

private data class AsyncResolveReturn(
    val nextIndex: Int,
    val resolvesUndefined: Boolean
)

private class AsyncReadableRecoverer(
    private val semanticRenderer: SemanticRenderer
) {
    fun recover(method: SemanticMethod): RecoveredAsyncMethod? {
        val enter = method.statements.withIndex().firstNotNullOfOrNull { (index, statement) ->
            val assign = statement as? SemanticStatement.Assign ?: return@firstNotNullOfOrNull null
            val register = assign.target as? SemanticExpr.Register ?: return@firstNotNullOfOrNull null
            if (isCallNamed(assign.value, "__abc_async_function_enter")) {
                AsyncEnter(index, register.index)
            } else {
                null
            }
        } ?: return null

        val rejectTailStart = findSyntheticRejectTail(method.statements, enter.asyncRegister) ?: return null
        val sourceParameters = sourceParameters(method.parameters)
        val parser = AsyncBodyParser(
            statements = method.statements.subList(enter.index + 1, rejectTailStart),
            asyncRegister = enter.asyncRegister,
            sourceParameters = sourceParameters,
            semanticRenderer = semanticRenderer
        )
        val lines = parser.parse() ?: return null
        if (lines.isEmpty()) return null
        return RecoveredAsyncMethod(sourceParameters, lines)
    }

    private fun findSyntheticRejectTail(statements: List<SemanticStatement>, asyncRegister: Int): Int? {
        for (index in statements.size - SYNTHETIC_REJECT_TAIL_SIZE downTo 0) {
            if (!isAssignRegFromAcc(statements.getOrNull(index))) continue
            val catchRegister = (statements[index] as SemanticStatement.Assign).target as SemanticExpr.Register
            if (!isAssignAccFromReg(statements.getOrNull(index + 1), catchRegister.index)) continue
            if (!isAsyncReject(statements.getOrNull(index + 2), asyncRegister)) continue
            if (!isReturnAcc(statements.getOrNull(index + 3))) continue
            return if (statements.getOrNull(index - 1) is SemanticStatement.Label) index - 1 else index
        }
        return null
    }

    private fun sourceParameters(parameters: List<String>): List<String> {
        val hiddenPrefix = listOf("FunctionObject", "NewTarget", "this")
        return if (parameters.take(hiddenPrefix.size) == hiddenPrefix) {
            parameters.drop(hiddenPrefix.size)
        } else {
            parameters
        }
    }

    private data class AsyncEnter(
        val index: Int,
        val asyncRegister: Int
    )

    private companion object {
        const val SYNTHETIC_REJECT_TAIL_SIZE = 4
    }
}

private class AsyncBodyParser(
    private val statements: List<SemanticStatement>,
    private val asyncRegister: Int,
    private val sourceParameters: List<String>,
    private val semanticRenderer: SemanticRenderer
) {
    private val aliases = mutableMapOf<Int, SemanticExpr>()
    private val argName = Regex("arg([0-9]+)")
    private var acc: SemanticExpr? = null

    fun parse(): List<ReadableLine>? {
        val lines = mutableListOf<ReadableLine>()
        var index = 0
        while (index < statements.size) {
            when (val statement = statements[index]) {
                is SemanticStatement.Raw -> {
                    if (!isIgnorableRaw(statement.text)) return null
                    index++
                }

                is SemanticStatement.Label -> {
                    index++
                }

                is SemanticStatement.Assign -> {
                    val target = resolveExpr(statement.target)
                    val value = resolveExpr(statement.value)
                    when (statement.target) {
                        SemanticExpr.Acc -> {
                            val call = (value as? SemanticExpr.Call)?.let(::normalizeCall)
                            if (call != null && !isRuntimeCall(call)) {
                                val awaitEnd = consumeAwaitReturnIfTrue(index + 1)
                                if (awaitEnd != null) {
                                    lines += ReadableLine(0, "if (await ${semanticRenderer.renderExpr(call)}) {")
                                    lines += ReadableLine(1, "return;")
                                    lines += ReadableLine(0, "}")
                                    acc = null
                                    index = awaitEnd
                                    continue
                                }

                                val resolveReturn = consumeAsyncResolveReturn(index + 1)
                                if (resolveReturn != null) {
                                    val renderedCall = semanticRenderer.renderExpr(call)
                                    lines += if (resolveReturn.resolvesUndefined) {
                                        ReadableLine(0, "$renderedCall;")
                                    } else {
                                        ReadableLine(0, "return $renderedCall;")
                                    }
                                    acc = null
                                    index = resolveReturn.nextIndex
                                    continue
                                }
                            }
                            acc = call ?: value
                            index++
                        }

                        is SemanticExpr.Register -> {
                            aliases[statement.target.index] = value
                            index++
                        }

                        else -> {
                            lines += ReadableLine(
                                0,
                                "${semanticRenderer.renderExpr(target)} = ${semanticRenderer.renderExpr(value)};"
                            )
                            index++
                        }
                    }
                }

                is SemanticStatement.Return,
                is SemanticStatement.Throw -> return null
            }
        }
        return lines
    }

    private fun consumeAwaitReturnIfTrue(startIndex: Int): Int? {
        if (!isAssignAccCall(startIndex, "__abc_async_function_await_uncaught")) return null
        if (!isAssignAccCall(startIndex + 1, "__abc_suspend_generator")) return null
        if (!isAssignAccFromReg(statements.getOrNull(startIndex + 2), asyncRegister)) return null
        if (!isAssignAccCall(startIndex + 3, "__abc_resume_generator")) return null
        val resultRegister = assignedRegisterFromAcc(statements.getOrNull(startIndex + 4)) ?: return null
        if (!isAssignAccFromReg(statements.getOrNull(startIndex + 5), asyncRegister)) return null
        if (!isAssignAccCall(startIndex + 6, "__abc_get_resume_mode")) return null
        assignedRegisterFromAcc(statements.getOrNull(startIndex + 7)) ?: return null

        val searchLimit = minOf(statements.size, startIndex + AWAIT_PATTERN_SEARCH_LIMIT)
        for (returnIndex in startIndex + 8 until searchLimit) {
            if (!isReturnAcc(statements.getOrNull(returnIndex))) continue
            if (!isAsyncResolve(statements.getOrNull(returnIndex - 1), asyncRegister)) continue
            val next = returnIndex + 1
            if (statements.getOrNull(next) !is SemanticStatement.Label) return null
            if (!awaitResultWasCheckedBeforeReturn(resultRegister, startIndex + 8, returnIndex)) return null
            return next + 1
        }
        return null
    }

    private fun awaitResultWasCheckedBeforeReturn(resultRegister: Int, startIndex: Int, returnIndex: Int): Boolean {
        for (index in startIndex until returnIndex) {
            if (isAssignAccFromReg(statements.getOrNull(index), resultRegister)) {
                return true
            }
        }
        return false
    }

    private fun consumeAsyncResolveReturn(startIndex: Int): AsyncResolveReturn? {
        if (isAssignAccUndefined(statements.getOrNull(startIndex)) &&
            isAsyncResolve(statements.getOrNull(startIndex + 1), asyncRegister) &&
            isReturnAcc(statements.getOrNull(startIndex + 2))
        ) {
            return AsyncResolveReturn(nextIndex = startIndex + 3, resolvesUndefined = true)
        }
        if (isAsyncResolve(statements.getOrNull(startIndex), asyncRegister) &&
            isReturnAcc(statements.getOrNull(startIndex + 1))
        ) {
            return AsyncResolveReturn(nextIndex = startIndex + 2, resolvesUndefined = false)
        }
        return null
    }

    private fun resolveExpr(expr: SemanticExpr): SemanticExpr {
        return when (expr) {
            SemanticExpr.Acc -> acc ?: SemanticExpr.Acc
            is SemanticExpr.Register -> aliases[expr.index] ?: expr
            is SemanticExpr.LexSlot -> expr
            is SemanticExpr.Name -> sourceName(expr)
            is SemanticExpr.Literal -> expr
            is SemanticExpr.Property -> SemanticExpr.Property(resolveExpr(expr.receiver), expr.name)
            is SemanticExpr.Index -> SemanticExpr.Index(resolveExpr(expr.receiver), resolveExpr(expr.index))
            is SemanticExpr.Call -> SemanticExpr.Call(resolveExpr(expr.callee), expr.args.map(::resolveExpr))
        }
    }

    private fun sourceName(expr: SemanticExpr.Name): SemanticExpr {
        val match = argName.matchEntire(expr.value) ?: return expr
        val sourceIndex = match.groupValues[1].toIntOrNull() ?: return expr
        val sourceName = sourceParameters.getOrNull(sourceIndex) ?: return expr
        return SemanticExpr.Name(sourceName)
    }

    private fun normalizeCall(call: SemanticExpr.Call): SemanticExpr.Call {
        val callee = call.callee
        if (callee is SemanticExpr.Property && callee.name == "call" && call.args.isNotEmpty()) {
            return SemanticExpr.Call(callee.receiver, call.args.drop(1))
        }
        return call
    }

    private fun isAssignAccCall(index: Int, name: String): Boolean {
        val assign = statements.getOrNull(index) as? SemanticStatement.Assign ?: return false
        return assign.target == SemanticExpr.Acc && isCallNamed(assign.value, name)
    }

    private fun isRuntimeCall(call: SemanticExpr.Call): Boolean {
        val name = call.callee as? SemanticExpr.Name ?: return false
        return name.value.startsWith("__abc_")
    }

    private fun isIgnorableRaw(text: String): Boolean {
        return text == "/* nop */" || text.startsWith("/* try ")
    }

    private companion object {
        const val AWAIT_PATTERN_SEARCH_LIMIT = 32
    }
}

private fun isCallNamed(expr: SemanticExpr, name: String): Boolean {
    val call = expr as? SemanticExpr.Call ?: return false
    val callee = call.callee as? SemanticExpr.Name ?: return false
    return callee.value == name
}

private fun isAssignRegFromAcc(statement: SemanticStatement?): Boolean {
    val assign = statement as? SemanticStatement.Assign ?: return false
    return assign.target is SemanticExpr.Register && assign.value == SemanticExpr.Acc
}

private fun assignedRegisterFromAcc(statement: SemanticStatement?): Int? {
    if (!isAssignRegFromAcc(statement)) return null
    return ((statement as SemanticStatement.Assign).target as SemanticExpr.Register).index
}

private fun isAssignAccFromReg(statement: SemanticStatement?, register: Int): Boolean {
    val assign = statement as? SemanticStatement.Assign ?: return false
    return assign.target == SemanticExpr.Acc && assign.value == SemanticExpr.Register(register)
}

private fun isAsyncResolve(statement: SemanticStatement?, asyncRegister: Int): Boolean {
    val assign = statement as? SemanticStatement.Assign ?: return false
    if (assign.target != SemanticExpr.Acc) return false
    val call = assign.value as? SemanticExpr.Call ?: return false
    if ((call.callee as? SemanticExpr.Name)?.value != "__abc_async_function_resolve") return false
    return call.args.firstOrNull() == SemanticExpr.Register(asyncRegister)
}

private fun isAsyncReject(statement: SemanticStatement?, asyncRegister: Int): Boolean {
    val assign = statement as? SemanticStatement.Assign ?: return false
    if (assign.target != SemanticExpr.Acc) return false
    val call = assign.value as? SemanticExpr.Call ?: return false
    if ((call.callee as? SemanticExpr.Name)?.value != "__abc_async_function_reject") return false
    return call.args.firstOrNull() == SemanticExpr.Register(asyncRegister)
}

private fun isAssignAccUndefined(statement: SemanticStatement?): Boolean {
    val assign = statement as? SemanticStatement.Assign ?: return false
    if (assign.target != SemanticExpr.Acc) return false
    return assign.value == SemanticExpr.Name("undefined") || assign.value == SemanticExpr.Literal("undefined")
}

private fun isReturnAcc(statement: SemanticStatement?): Boolean {
    val ret = statement as? SemanticStatement.Return ?: return false
    return ret.value == SemanticExpr.Acc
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

    fun appendLine(text: String, extraIndent: Int = 0) {
        sb.append("  ".repeat(indent + extraIndent)).append(text).append('\n')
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
