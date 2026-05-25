package me.yricky.oh.abcd.decompiler.v2

import me.yricky.oh.abcd.cfm.AbcClass
import me.yricky.oh.abcd.cfm.AbcMethod
import me.yricky.oh.abcd.isa.asmName

interface Decompiler {
    fun decompileMethod(
        method: AbcMethod,
        options: DecompileOptions = DecompileOptions()
    ): DecompileResult

    fun decompileClass(
        clazz: AbcClass,
        options: DecompileOptions = DecompileOptions(scope = DecompileScope.CLASS)
    ): DecompileResult

    fun decompileModule(
        clazz: AbcClass,
        options: DecompileOptions = DecompileOptions(scope = DecompileScope.MODULE)
    ): DecompileResult
}

class DefaultDecompiler(
    private val methodDecompiler: IrMethodDecompiler = IrMethodDecompiler()
) : Decompiler {
    override fun decompileMethod(method: AbcMethod, options: DecompileOptions): DecompileResult {
        val input = method.toIrMethodInput()
        return methodDecompiler.decompile(
            input,
            options.copy(scope = DecompileScope.METHOD)
        )
    }

    override fun decompileClass(clazz: AbcClass, options: DecompileOptions): DecompileResult {
        val methodResults = clazz.methods.asSequence()
            .filterIsInstance<AbcMethod>()
            .filter { it.codeItem != null }
            .map { decompileMethod(it, options.copy(scope = DecompileScope.METHOD)) }
            .toList()
        return aggregateClass(clazz, methodResults, options.mode)
    }

    override fun decompileModule(clazz: AbcClass, options: DecompileOptions): DecompileResult {
        val classResult = decompileClass(clazz, options.copy(scope = DecompileScope.CLASS))
        val prefix = buildString {
            clazz.moduleInfo?.let { moduleInfo ->
                moduleInfo.regularImports.forEach { appendLine(it.toString()) }
                moduleInfo.namespaceImports.forEach { appendLine(it.toString()) }
                moduleInfo.indirectExports.forEach { appendLine(it.toString()) }
                moduleInfo.starExports.forEach { appendLine(it.toString()) }
                if (isNotEmpty()) appendLine()
            }
        }
        val lineShift = prefix.lineCount()
        return classResult.copy(
            text = prefix + classResult.text,
            scope = DecompileScope.MODULE,
            mappings = classResult.mappings.map { it.shiftLines(lineShift) },
            stats = classResult.stats.copy(mappingCount = classResult.mappings.size)
        )
    }

    private fun AbcMethod.toIrMethodInput(): IrMethodInput {
        val code = codeItem ?: throw DecompileException(
            category = DecompileFailureCategory.UNSUPPORTED_OPERAND,
            location = BytecodeLocation(
                methodName = name,
                methodOffset = offset,
                className = clazz?.name
            ),
            detail = "method has no code item"
        )
        return IrMethodInput(
            name = sanitizeIdentifier(scopeInfo?.decorateMethodName(this) ?: name),
            parameters = code.parameters(),
            registerCount = code.numVRegs,
            exceptionRegionCount = code.tryBlocks.size,
            exceptionRegions = code.tryBlocks.map { tryBlock ->
                ExceptionRegion(
                    startPc = tryBlock.startPc,
                    length = tryBlock.length,
                    catches = tryBlock.catchBlocks.map {
                        ExceptionHandler(
                            typeIdx = it.typeIdx,
                            handlerPc = it.handlerPc,
                            codeSize = it.codeSize
                        )
                    }
                )
            },
            ops = code.asm.list.map { item ->
                LocatedIrOp(
                    op = item.irOp,
                    location = BytecodeLocation(
                        methodName = name,
                        methodOffset = offset,
                        bytecodeOffset = item.codeOffset,
                        instructionIndex = item.index,
                        asmName = item.asmName,
                        operands = item.opUnits.map { it.toString() },
                        className = clazz?.name
                    )
                )
            }
        )
    }

    private fun me.yricky.oh.abcd.code.Code.parameters(): List<String> {
        val params = mutableListOf("FunctionObject", "NewTarget", "this")
        repeat((numArgs - 3).coerceAtLeast(0)) {
            params.add("arg$it")
        }
        return params
    }

    private fun aggregateClass(
        clazz: AbcClass,
        methodResults: List<DecompileResult>,
        mode: DecompileMode
    ): DecompileResult {
        val className = sanitizeIdentifier(clazz.name.substringAfterLast('/').ifEmpty { "AnonymousClass" })
        val sb = StringBuilder()
        val mappings = mutableListOf<SourceMapping>()
        sb.append("class ").append(className)
        clazz.superClass?.name?.substringAfterLast('/')?.takeIf { it.isNotEmpty() }?.let {
            sb.append(" extends ").append(sanitizeIdentifier(it))
        }
        sb.appendLine(" {")
        var currentLine = 2
        methodResults.forEach { result ->
            sb.appendLine("  /* method ${result.text.lineSequence().firstOrNull() ?: "<unknown>"} */")
            currentLine++
            result.text.lineSequence().forEach { line ->
                sb.append("  ").appendLine(line)
            }
            mappings.addAll(result.mappings.map { it.shift(lineShift = currentLine - 1, columnShift = 2) })
            currentLine += result.text.lineCount()
        }
        sb.append("}")
        return DecompileResult(
            text = sb.toString(),
            scope = DecompileScope.CLASS,
            mode = mode,
            diagnostics = methodResults.flatMap { it.diagnostics },
            stats = DecompileStats(
                methodCount = methodResults.size,
                instructionCount = methodResults.sumOf { it.stats.instructionCount },
                mappingCount = mappings.size
            ),
            mappings = mappings
        )
    }
}

internal fun sanitizeIdentifier(raw: String): String {
    val cleaned = raw.replace(Regex("[^A-Za-z0-9_$]"), "_")
    return if (cleaned.firstOrNull()?.let { it.isLetter() || it == '_' || it == '$' } == true) {
        cleaned
    } else {
        "_$cleaned"
    }
}

private fun SourceMapping.shiftLines(lineShift: Int): SourceMapping {
    return shift(lineShift = lineShift, columnShift = 0)
}

private fun SourceMapping.shift(lineShift: Int, columnShift: Int): SourceMapping {
    return copy(
        output = output.copy(
            line = output.line + lineShift,
            startColumn = output.startColumn + columnShift,
            endColumn = output.endColumn + columnShift
        )
    )
}

private fun String.lineCount(): Int {
    if (isEmpty()) return 0
    return count { it == '\n' } + 1
}
