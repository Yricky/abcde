package me.yricky.oh.abcd.decompiler.v2

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class DecompileReportTest {
    @Test
    fun samplesAreDeterministicWithSeed() {
        val successes = (0 until 20).map {
            DecompileReportMethod.success(
                methodName = "ok$it",
                className = "C",
                mode = DecompileMode.SEMANTIC,
                scope = DecompileScope.METHOD,
                text = "function ok$it() {}"
            )
        }
        val failures = (0 until 20).map {
            DecompileReportMethod.failure(
                methodName = "bad$it",
                className = "C",
                mode = DecompileMode.SEMANTIC,
                scope = DecompileScope.METHOD,
                category = DecompileFailureCategory.UNSUPPORTED_OPCODE,
                asmName = "bad.op$it",
                message = "failed $it"
            )
        }

        val reportA = DecompileReportBuilder(seed = 42L, sampleSize = 10).build(successes + failures)
        val reportB = DecompileReportBuilder(seed = 42L, sampleSize = 10).build(successes + failures)

        assertEquals(reportA.successSamples.map { it.methodName }, reportB.successSamples.map { it.methodName })
        assertEquals(reportA.failureSamples.map { it.methodName }, reportB.failureSamples.map { it.methodName })
        assertEquals(40, reportA.totalMethods)
        assertEquals(20, reportA.successCount)
        assertEquals(20, reportA.failureCount)
        assertEquals(10, reportA.successSamples.size)
        assertEquals(10, reportA.failureSamples.size)
    }

    @Test
    fun rendersMarkdownAndJsonSummary() {
        val report = DecompileReportBuilder(seed = 7L, sampleSize = 10).build(
            listOf(
                DecompileReportMethod.success("ok", "C", DecompileMode.READABLE, DecompileScope.METHOD, "function ok() {}"),
                DecompileReportMethod.failure(
                    methodName = "bad",
                    className = "C",
                    mode = DecompileMode.READABLE,
                    scope = DecompileScope.METHOD,
                    category = DecompileFailureCategory.UNSUPPORTED_EXCEPTION_REGION,
                    asmName = "throw",
                    message = "unsupported try region"
                )
            )
        )

        val markdown = DecompileReportRenderer.renderMarkdown(report)
        val json = DecompileReportRenderer.renderJson(report)

        assertTrue(markdown.contains("# Decompile Report"))
        assertTrue(markdown.contains("Total methods: 2"))
        assertTrue(markdown.contains("UNSUPPORTED_EXCEPTION_REGION"))
        assertTrue(json.contains("\"seed\":7"))
        assertTrue(json.contains("\"successCount\":1"))
        assertTrue(json.contains("\"failureCount\":1"))
        assertTrue(json.contains("\"methods\""))
        assertTrue(json.contains("\"methodName\":\"bad\""))
    }
}
