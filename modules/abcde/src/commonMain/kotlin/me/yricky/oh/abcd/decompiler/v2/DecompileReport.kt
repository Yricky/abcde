package me.yricky.oh.abcd.decompiler.v2

import kotlin.random.Random

data class DecompileReportMethod(
    val methodName: String,
    val className: String?,
    val mode: DecompileMode,
    val scope: DecompileScope,
    val success: Boolean,
    val text: String? = null,
    val category: DecompileFailureCategory? = null,
    val asmName: String? = null,
    val message: String? = null
) {
    companion object {
        fun success(
            methodName: String,
            className: String?,
            mode: DecompileMode,
            scope: DecompileScope,
            text: String
        ): DecompileReportMethod {
            return DecompileReportMethod(
                methodName = methodName,
                className = className,
                mode = mode,
                scope = scope,
                success = true,
                text = text
            )
        }

        fun failure(
            methodName: String,
            className: String?,
            mode: DecompileMode,
            scope: DecompileScope,
            category: DecompileFailureCategory,
            asmName: String?,
            message: String
        ): DecompileReportMethod {
            return DecompileReportMethod(
                methodName = methodName,
                className = className,
                mode = mode,
                scope = scope,
                success = false,
                category = category,
                asmName = asmName,
                message = message
            )
        }
    }
}

data class DecompileReport(
    val seed: Long,
    val totalMethods: Int,
    val successCount: Int,
    val failureCount: Int,
    val categoryCounts: Map<DecompileFailureCategory, Int>,
    val asmFailureCounts: Map<String, Int>,
    val successSamples: List<DecompileReportMethod>,
    val failureSamples: List<DecompileReportMethod>,
    val methods: List<DecompileReportMethod>
)

class DecompileReportBuilder(
    private val seed: Long,
    private val sampleSize: Int = 10
) {
    fun build(methods: List<DecompileReportMethod>): DecompileReport {
        val successes = methods.filter { it.success }
        val failures = methods.filter { !it.success }
        return DecompileReport(
            seed = seed,
            totalMethods = methods.size,
            successCount = successes.size,
            failureCount = failures.size,
            categoryCounts = failures.mapNotNull { it.category }.groupingBy { it }.eachCount(),
            asmFailureCounts = failures.mapNotNull { it.asmName }.groupingBy { it }.eachCount(),
            successSamples = sample(successes),
            failureSamples = sample(failures),
            methods = methods
        )
    }

    private fun sample(methods: List<DecompileReportMethod>): List<DecompileReportMethod> {
        return methods.shuffled(Random(seed)).take(sampleSize)
    }
}

class DecompileReportAccumulator(
    private val seed: Long,
    private val sampleSize: Int = 10,
    private val keepMethods: Boolean = true
) {
    private val successRandom = Random(seed)
    private val failureRandom = Random(seed xor -0x61c8864680b583ebL)
    private val methods = mutableListOf<DecompileReportMethod>()
    private val successSamples = mutableListOf<DecompileReportMethod>()
    private val failureSamples = mutableListOf<DecompileReportMethod>()
    private val categoryCounts = mutableMapOf<DecompileFailureCategory, Int>()
    private val asmFailureCounts = mutableMapOf<String, Int>()
    private var totalCount = 0
    private var successCount = 0
    private var failureCount = 0

    fun add(method: DecompileReportMethod) {
        totalCount++
        if (keepMethods) {
            methods.add(method.copy(text = null))
        }
        if (method.success) {
            successCount++
            sample(method, successSamples, successRandom, successCount)
        } else {
            failureCount++
            method.category?.let { categoryCounts[it] = categoryCounts.getOrDefault(it, 0) + 1 }
            method.asmName?.let { asmFailureCounts[it] = asmFailureCounts.getOrDefault(it, 0) + 1 }
            sample(method, failureSamples, failureRandom, failureCount)
        }
    }

    fun build(): DecompileReport {
        return DecompileReport(
            seed = seed,
            totalMethods = totalCount,
            successCount = successCount,
            failureCount = failureCount,
            categoryCounts = categoryCounts.toMap(),
            asmFailureCounts = asmFailureCounts.toMap(),
            successSamples = successSamples.toList(),
            failureSamples = failureSamples.toList(),
            methods = methods.toList()
        )
    }

    private fun sample(
        method: DecompileReportMethod,
        samples: MutableList<DecompileReportMethod>,
        random: Random,
        seenCount: Int
    ) {
        if (sampleSize <= 0) return
        if (samples.size < sampleSize) {
            samples.add(method)
            return
        }
        val replacementIndex = random.nextInt(seenCount)
        if (replacementIndex < sampleSize) {
            samples[replacementIndex] = method
        }
    }
}

object DecompileReportRenderer {
    fun renderMarkdown(report: DecompileReport): String {
        return buildString {
            appendLine("# Decompile Report")
            appendLine()
            appendLine("Seed: ${report.seed}")
            appendLine("Total methods: ${report.totalMethods}")
            appendLine("Success count: ${report.successCount}")
            appendLine("Failure count: ${report.failureCount}")
            appendLine()
            appendLine("## Failure Categories")
            if (report.categoryCounts.isEmpty()) {
                appendLine()
                appendLine("- none")
            } else {
                report.categoryCounts.entries.sortedBy { it.key.name }.forEach {
                    appendLine("- ${it.key}: ${it.value}")
                }
            }
            appendLine()
            appendLine("## Failed Opcodes")
            if (report.asmFailureCounts.isEmpty()) {
                appendLine()
                appendLine("- none")
            } else {
                report.asmFailureCounts.entries.sortedByDescending { it.value }.forEach {
                    appendLine("- `${it.key}`: ${it.value}")
                }
            }
            appendLine()
            appendLine("## Success Samples")
            report.successSamples.forEach {
                appendLine()
                appendLine("### ${it.className ?: "<no-class>"}.${it.methodName}")
                appendLine()
                appendLine("```ts")
                appendLine(it.text.orEmpty())
                appendLine("```")
            }
            appendLine()
            appendLine("## Failure Samples")
            report.failureSamples.forEach {
                appendLine()
                appendLine("### ${it.className ?: "<no-class>"}.${it.methodName}")
                appendLine()
                appendLine("- category: ${it.category}")
                appendLine("- asm: ${it.asmName}")
                appendLine("- message: ${it.message}")
            }
        }
    }

    fun renderJson(report: DecompileReport): String {
        return buildString {
            writeJson(report, this)
        }
    }

    fun writeJson(report: DecompileReport, out: Appendable) {
        out.append('{')
        out.append("\"seed\":${report.seed},")
        out.append("\"totalMethods\":${report.totalMethods},")
        out.append("\"successCount\":${report.successCount},")
        out.append("\"failureCount\":${report.failureCount},")
        out.append("\"categoryCounts\":${mapJson(report.categoryCounts.mapKeys { it.key.name })},")
        out.append("\"asmFailureCounts\":${mapJson(report.asmFailureCounts)},")
        out.append("\"successSamples\":")
        writeMethodsJson(report.successSamples, out)
        out.append(',')
        out.append("\"failureSamples\":")
        writeMethodsJson(report.failureSamples, out)
        out.append(',')
        out.append("\"methods\":")
        writeMethodsJson(report.methods, out)
        out.append('}')
    }

    private fun mapJson(map: Map<String, Int>): String {
        return map.entries.joinToString(prefix = "{", postfix = "}") {
            "\"${escape(it.key)}\":${it.value}"
        }
    }

    private fun methodsJson(methods: List<DecompileReportMethod>): String {
        return buildString {
            writeMethodsJson(methods, this)
        }
    }

    private fun writeMethodsJson(methods: List<DecompileReportMethod>, out: Appendable) {
        out.append('[')
        methods.forEachIndexed { index, method ->
            if (index > 0) out.append(',')
            out.append('{')
            out.append("\"methodName\":\"${escape(method.methodName)}\",")
            out.append("\"className\":${method.className?.let { name -> "\"${escape(name)}\"" } ?: "null"},")
            out.append("\"mode\":\"${method.mode}\",")
            out.append("\"scope\":\"${method.scope}\",")
            out.append("\"success\":${method.success},")
            out.append("\"text\":${method.text?.let { text -> "\"${escape(text)}\"" } ?: "null"},")
            out.append("\"category\":${method.category?.let { category -> "\"$category\"" } ?: "null"},")
            out.append("\"asmName\":${method.asmName?.let { asm -> "\"${escape(asm)}\"" } ?: "null"},")
            out.append("\"message\":${method.message?.let { message -> "\"${escape(message)}\"" } ?: "null"}")
            out.append('}')
        }
        out.append(']')
    }

    private fun escape(value: String): String {
        return buildString {
            value.forEach {
                when (it) {
                    '\\' -> append("\\\\")
                    '"' -> append("\\\"")
                    '\n' -> append("\\n")
                    '\r' -> append("\\r")
                    '\t' -> append("\\t")
                    else -> append(it)
                }
            }
        }
    }
}
