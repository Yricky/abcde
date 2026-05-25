package me.yricky.oh.abcd.decompiler.v2

enum class DecompileScope {
    METHOD,
    CLASS,
    MODULE
}

enum class DecompileMode {
    SEMANTIC,
    READABLE
}

data class DecompileOptions(
    val scope: DecompileScope = DecompileScope.METHOD,
    val mode: DecompileMode = DecompileMode.SEMANTIC,
    val includeDebugArtifacts: Boolean = false,
    val maxSampleTextLength: Int = 16_384,
    val randomSeed: Long = 0L
)

enum class DiagnosticSeverity {
    INFO,
    WARNING,
    ERROR
}

data class DecompileDiagnostic(
    val severity: DiagnosticSeverity,
    val message: String,
    val location: BytecodeLocation? = null
)

data class DecompileStats(
    val methodCount: Int = 0,
    val instructionCount: Int = 0,
    val blockCount: Int = 0,
    val exceptionRegionCount: Int = 0,
    val mappingCount: Int = 0,
    val skippedOptimizationCount: Int = 0
)

data class DebugArtifacts(
    val asm: String? = null,
    val cfg: String? = null,
    val ir: String? = null,
    val structuredTree: String? = null,
    val stacktrace: String? = null
)

data class OutputRange(
    val line: Int,
    val startColumn: Int,
    val endColumn: Int
) {
    fun contains(line: Int, column: Int): Boolean {
        return this.line == line && column >= startColumn && column < endColumn
    }
}

data class BytecodeLocation(
    val methodName: String? = null,
    val methodOffset: Int? = null,
    val bytecodeOffset: Int? = null,
    val instructionIndex: Int? = null,
    val asmName: String? = null,
    val operands: List<String> = emptyList(),
    val className: String? = null
)

data class SourceMapping(
    val output: OutputRange,
    val location: BytecodeLocation
)

data class DecompileResult(
    val text: String,
    val scope: DecompileScope,
    val mode: DecompileMode,
    val diagnostics: List<DecompileDiagnostic> = emptyList(),
    val stats: DecompileStats = DecompileStats(),
    val mappings: List<SourceMapping> = emptyList(),
    val debugArtifacts: DebugArtifacts = DebugArtifacts()
) {
    fun mappingAt(line: Int, column: Int): SourceMapping? {
        return mappings.firstOrNull { it.output.contains(line, column) }
    }
}

enum class DecompileFailureCategory {
    UNSUPPORTED_OPCODE,
    UNSUPPORTED_OPERAND,
    UNSUPPORTED_EXCEPTION_REGION,
    UNSUPPORTED_ASYNC_PATTERN,
    UNSUPPORTED_GENERATOR_PATTERN,
    INVALID_CONTROL_FLOW,
    RENDER_FAILURE
}

class DecompileException(
    val category: DecompileFailureCategory,
    val location: BytecodeLocation? = null,
    val detail: String,
    val artifacts: DebugArtifacts = DebugArtifacts(),
    cause: Throwable? = null
) : RuntimeException(buildMessage(category, location, detail), cause) {
    companion object {
        private fun buildMessage(
            category: DecompileFailureCategory,
            location: BytecodeLocation?,
            detail: String
        ): String {
            val loc = location?.let {
                val method = it.methodName ?: "<unknown-method>"
                val off = it.bytecodeOffset?.let { offset -> "0x${offset.toString(16)}" } ?: "<unknown-offset>"
                val ins = it.asmName ?: "<unknown-instruction>"
                val operands = if (it.operands.isEmpty()) "" else " operands=${it.operands}"
                " at $method:$off#$ins$operands"
            } ?: ""
            return "$category$loc: $detail"
        }
    }
}
