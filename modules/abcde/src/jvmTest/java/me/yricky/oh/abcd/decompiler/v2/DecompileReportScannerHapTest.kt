package me.yricky.oh.abcd.decompiler.v2

import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import java.io.File

class DecompileReportScannerHapTest {
    @Test
    fun scansProvidedHapAndWritesReport() {
        val hap = File(System.getProperty("hapPath") ?: "/tmp/2.hap")
        assumeTrue("HAP fixture does not exist: ${hap.absolutePath}", hap.exists())

        val scanner = DecompileReportScanner()
        val report = scanner.scanPath(hap, seed = 1L, sampleSize = 10)
        val outDir = File("build/decompile-report")
        scanner.writeReport(report, outDir)

        assertTrue(report.totalMethods > 0)
        assertTrue(
            "unsupported opcodes remain: ${report.categoryCounts[DecompileFailureCategory.UNSUPPORTED_OPCODE]}",
            (report.categoryCounts[DecompileFailureCategory.UNSUPPORTED_OPCODE] ?: 0) == 0
        )
        assertTrue(
            "unsupported exception regions remain: ${report.categoryCounts[DecompileFailureCategory.UNSUPPORTED_EXCEPTION_REGION]}",
            (report.categoryCounts[DecompileFailureCategory.UNSUPPORTED_EXCEPTION_REGION] ?: 0) == 0
        )
        assertTrue(File(outDir, "decompile-report.md").isFile)
        assertTrue(File(outDir, "decompile-report.json").isFile)
        assertTrue("decompile failures remain: ${report.failureCount}", report.failureCount == 0)
    }
}
