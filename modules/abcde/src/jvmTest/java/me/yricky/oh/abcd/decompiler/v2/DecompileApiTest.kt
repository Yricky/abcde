package me.yricky.oh.abcd.decompiler.v2

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class DecompileApiTest {
    @Test
    fun resultFindsMappingForOutputPosition() {
        val mapping = SourceMapping(
            output = OutputRange(line = 3, startColumn = 2, endColumn = 14),
            location = BytecodeLocation(
                methodName = "foo",
                methodOffset = 0x120,
                bytecodeOffset = 0x8,
                instructionIndex = 2,
                asmName = "sta"
            )
        )
        val result = DecompileResult(
            text = "function foo() {\n  let _acc_: any;\n  _acc_ = 1;\n}",
            scope = DecompileScope.METHOD,
            mode = DecompileMode.SEMANTIC,
            mappings = listOf(mapping)
        )

        assertEquals(mapping, result.mappingAt(line = 3, column = 8))
        assertNull(result.mappingAt(line = 3, column = 14))
        assertNull(result.mappingAt(line = 2, column = 8))
    }

    @Test
    fun exceptionMessageIncludesActionableBytecodeLocation() {
        val exception = DecompileException(
            category = DecompileFailureCategory.UNSUPPORTED_OPCODE,
            location = BytecodeLocation(
                methodName = "bar",
                methodOffset = 0x200,
                bytecodeOffset = 0x1a,
                instructionIndex = 7,
                asmName = "asyncfunctionawaituncaught",
                operands = listOf("v0")
            ),
            detail = "async await pattern is not recognized"
        )

        val message = exception.message ?: ""

        assertTrue(message.contains("UNSUPPORTED_OPCODE"))
        assertTrue(message.contains("bar"))
        assertTrue(message.contains("0x1a"))
        assertTrue(message.contains("asyncfunctionawaituncaught"))
        assertTrue(message.contains("async await pattern is not recognized"))
    }
}
