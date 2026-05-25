package me.yricky.oh.abcd.decompiler.v2

data class ExceptionHandler(
    val typeIdx: Int,
    val handlerPc: Int,
    val codeSize: Int
)

data class ExceptionRegion(
    val startPc: Int,
    val length: Int,
    val catches: List<ExceptionHandler>
)

data class IrMethodInput(
    val name: String,
    val parameters: List<String>,
    val registerCount: Int,
    val exceptionRegionCount: Int = 0,
    val ops: List<LocatedIrOp>,
    val exceptionRegions: List<ExceptionRegion> = emptyList()
)

class IrMethodDecompiler(
    private val lowerer: IrOpSemanticLowerer = IrOpSemanticLowerer(),
    private val semanticRenderer: SemanticRenderer = SemanticRenderer(),
    private val readableRenderer: ReadableRenderer = ReadableRenderer()
) {
    fun decompile(input: IrMethodInput, options: DecompileOptions = DecompileOptions()): DecompileResult {
        val fallbackArtifacts = options.debugArtifactsFor(input)
        val method = try {
            lowerer.lower(
                name = input.name,
                parameters = input.parameters,
                registerCount = input.registerCount,
                ops = input.ops
            ).withExceptionRegionComments(input)
        } catch (error: DecompileException) {
            throw error.withArtifacts(fallbackArtifacts)
        } catch (error: Throwable) {
            throw DecompileException(
                category = DecompileFailureCategory.RENDER_FAILURE,
                detail = error.message ?: error::class.simpleName.orEmpty(),
                artifacts = fallbackArtifacts,
                cause = error
            )
        }
        val rendered = try {
            when (options.mode) {
                DecompileMode.SEMANTIC -> semanticRenderer.renderMethod(method)
                DecompileMode.READABLE -> readableRenderer.renderMethod(method)
            }
        } catch (error: DecompileException) {
            throw error.withArtifacts(options.debugArtifactsFor(input, method))
        } catch (error: Throwable) {
            throw DecompileException(
                category = DecompileFailureCategory.RENDER_FAILURE,
                detail = error.message ?: error::class.simpleName.orEmpty(),
                artifacts = options.debugArtifactsFor(input, method),
                cause = error
            )
        }
        return rendered.copy(
            stats = rendered.stats.copy(
                methodCount = 1,
                instructionCount = input.ops.size,
                exceptionRegionCount = input.actualExceptionRegionCount(),
                mappingCount = rendered.mappings.size
            ),
            debugArtifacts = options.debugArtifactsFor(input, method)
        )
    }

    private fun SemanticMethod.withExceptionRegionComments(input: IrMethodInput): SemanticMethod {
        val comments = input.exceptionRegionComments()
        if (comments.isEmpty()) return this
        return copy(statements = comments + statements)
    }

    private fun IrMethodInput.exceptionRegionComments(): List<SemanticStatement> {
        if (exceptionRegions.isNotEmpty()) {
            return exceptionRegions.map { SemanticStatement.Raw(it.renderComment()) }
        }
        if (exceptionRegionCount > 0) {
            return listOf(SemanticStatement.Raw("/* exception regions: $exceptionRegionCount (details unavailable) */"))
        }
        return emptyList()
    }

    private fun ExceptionRegion.renderComment(): String {
        val endPc = startPc + length
        val renderedCatches = catches.joinToString(", ") {
            "catch(type=${it.typeIdx}, handler=0x${it.handlerPc.toString(16)}, size=${it.codeSize})"
        }.ifEmpty { "catch(<none>)" }
        return "/* try 0x${startPc.toString(16)}..0x${endPc.toString(16)} $renderedCatches */"
    }

    private fun IrMethodInput.actualExceptionRegionCount(): Int {
        return exceptionRegions.size.takeIf { it > 0 } ?: exceptionRegionCount
    }

    private fun DecompileOptions.debugArtifactsFor(
        input: IrMethodInput,
        method: SemanticMethod? = null
    ): DebugArtifacts {
        if (!includeDebugArtifacts) return DebugArtifacts()
        return DebugArtifacts(
            asm = input.ops.joinToString(separator = "\n") {
                val offset = it.location.bytecodeOffset?.let { value -> "0x${value.toString(16)}" } ?: "<unknown>"
                val operands = if (it.location.operands.isEmpty()) "" else " ${it.location.operands.joinToString(" ")}"
                "$offset ${it.location.asmName ?: "<unknown>"}$operands"
            },
            ir = method?.toString() ?: input.ops.joinToString(separator = "\n") {
                "${it.location.instructionIndex ?: "?"}: ${it.op::class.simpleName ?: it.op::class.toString()}"
            }
        )
    }

    private fun DecompileException.withArtifacts(fallback: DebugArtifacts): DecompileException {
        val merged = DebugArtifacts(
            asm = artifacts.asm ?: fallback.asm,
            cfg = artifacts.cfg ?: fallback.cfg,
            ir = artifacts.ir ?: fallback.ir,
            structuredTree = artifacts.structuredTree ?: fallback.structuredTree,
            stacktrace = artifacts.stacktrace ?: fallback.stacktrace
        )
        return DecompileException(
            category = category,
            location = location,
            detail = detail,
            artifacts = merged,
            cause = this
        )
    }
}
