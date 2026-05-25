package me.yricky.oh.abcd.decompiler.v2

import me.yricky.oh.abcd.AbcBuf
import me.yricky.oh.abcd.cfm.AbcClass
import me.yricky.oh.abcd.cfm.AbcMethod
import me.yricky.oh.common.wrapAsLEByteBuf
import java.io.File
import java.nio.ByteOrder
import java.nio.channels.FileChannel
import java.util.zip.ZipFile

class DecompileReportScanner(
    private val decompiler: Decompiler = DefaultDecompiler()
) {
    fun scanPath(
        path: File,
        seed: Long = 0L,
        sampleSize: Int = 10,
        modes: List<DecompileMode> = listOf(DecompileMode.SEMANTIC, DecompileMode.READABLE)
    ): DecompileReport {
        return when (path.extension.lowercase()) {
            "hap" -> scanHapReport(path, seed, sampleSize, modes)
            "abc" -> scanAbcReport(openAbc(path), seed, sampleSize, modes)
            else -> throw IllegalArgumentException("unsupported report input: ${path.absolutePath}")
        }
    }

    fun writeReport(report: DecompileReport, outDir: File) {
        if (!outDir.exists()) {
            outDir.mkdirs()
        }
        File(outDir, "decompile-report.md").writeText(DecompileReportRenderer.renderMarkdown(report))
        File(outDir, "decompile-report.json").bufferedWriter().use {
            DecompileReportRenderer.writeJson(report, it)
        }
    }

    fun scanAbc(
        abc: AbcBuf,
        modes: List<DecompileMode> = listOf(DecompileMode.SEMANTIC, DecompileMode.READABLE)
    ): List<DecompileReportMethod> {
        return abc.classes.values.asSequence()
            .filterIsInstance<AbcClass>()
            .flatMap { clazz -> clazz.methods.asSequence().map { clazz to it } }
            .filter { (_, method) -> method.codeItem != null }
            .flatMap { (clazz, method) ->
                modes.asSequence().map { mode -> scanMethod(clazz, method, mode) }
            }
            .toList()
    }

    private fun scanAbcReport(
        abc: AbcBuf,
        seed: Long,
        sampleSize: Int,
        modes: List<DecompileMode>
    ): DecompileReport {
        val accumulator = DecompileReportAccumulator(seed = seed, sampleSize = sampleSize)
        scanAbcInto(abc, modes, accumulator)
        return accumulator.build()
    }

    private fun scanAbcInto(
        abc: AbcBuf,
        modes: List<DecompileMode>,
        accumulator: DecompileReportAccumulator
    ) {
        abc.classes.values.asSequence()
            .filterIsInstance<AbcClass>()
            .flatMap { clazz -> clazz.methods.asSequence().map { clazz to it } }
            .filter { (_, method) -> method.codeItem != null }
            .forEach { (clazz, method) ->
                modes.forEach { mode ->
                    accumulator.add(scanMethod(clazz, method, mode))
                }
            }
    }

    private fun scanHapReport(
        path: File,
        seed: Long,
        sampleSize: Int,
        modes: List<DecompileMode>
    ): DecompileReport {
        val accumulator = DecompileReportAccumulator(seed = seed, sampleSize = sampleSize, keepMethods = false)
        ZipFile(path).use { zip ->
            zip.entries().asSequence()
                .filter { !it.isDirectory && it.name.endsWith(".abc", ignoreCase = true) }
                .forEach { entry ->
                    val tempAbc = kotlin.io.path.createTempFile(
                        prefix = "decompile-report-",
                        suffix = ".abc"
                    ).toFile()
                    try {
                        zip.getInputStream(entry).use { input ->
                            tempAbc.outputStream().use { output -> input.copyTo(output) }
                        }
                        scanAbcInto(openAbc(tempAbc, tag = entry.name), modes, accumulator)
                    } finally {
                        tempAbc.delete()
                    }
                }
        }
        return accumulator.build()
    }

    private fun scanMethod(clazz: AbcClass, method: AbcMethod, mode: DecompileMode): DecompileReportMethod {
        val options = DecompileOptions(
            scope = DecompileScope.METHOD,
            mode = mode,
            includeDebugArtifacts = false,
            maxSampleTextLength = 2_048
        )
        return runCatching { decompiler.decompileMethod(method, options) }.fold(
            onSuccess = {
                DecompileReportMethod.success(
                    methodName = method.name,
                    className = clazz.name,
                    mode = mode,
                    scope = DecompileScope.METHOD,
                    text = it.text.take(options.maxSampleTextLength)
                )
            },
            onFailure = {
                val decompileException = it as? DecompileException
                DecompileReportMethod.failure(
                    methodName = method.name,
                    className = clazz.name,
                    mode = mode,
                    scope = DecompileScope.METHOD,
                    category = decompileException?.category ?: DecompileFailureCategory.RENDER_FAILURE,
                    asmName = decompileException?.location?.asmName,
                    message = it.message ?: it::class.qualifiedName.orEmpty()
                )
            }
        )
    }

    private fun openAbc(path: File, tag: String = path.name): AbcBuf {
        val mmap = FileChannel.open(path.toPath()).map(FileChannel.MapMode.READ_ONLY, 0, path.length())
        return AbcBuf(tag, wrapAsLEByteBuf(mmap.order(ByteOrder.LITTLE_ENDIAN)))
    }
}
