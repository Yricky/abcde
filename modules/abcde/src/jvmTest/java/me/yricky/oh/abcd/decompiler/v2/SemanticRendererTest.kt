package me.yricky.oh.abcd.decompiler.v2

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class SemanticRendererTest {
    @Test
    fun rendersSemanticFunctionWithRegistersAndMappings() {
        val method = SemanticMethod(
            name = "add",
            parameters = listOf("FunctionObject", "NewTarget", "this", "arg0"),
            registerCount = 1,
            statements = listOf(
                SemanticStatement.Assign(
                    target = SemanticExpr.Acc,
                    value = SemanticExpr.Name("arg0"),
                    location = BytecodeLocation(
                        methodName = "add",
                        methodOffset = 0x100,
                        bytecodeOffset = 0x0,
                        instructionIndex = 0,
                        asmName = "lda"
                    )
                ),
                SemanticStatement.Assign(
                    target = SemanticExpr.Register(0),
                    value = SemanticExpr.Acc,
                    location = BytecodeLocation(
                        methodName = "add",
                        methodOffset = 0x100,
                        bytecodeOffset = 0x1,
                        instructionIndex = 1,
                        asmName = "sta"
                    )
                ),
                SemanticStatement.Return(
                    value = SemanticExpr.Register(0),
                    location = BytecodeLocation(
                        methodName = "add",
                        methodOffset = 0x100,
                        bytecodeOffset = 0x2,
                        instructionIndex = 2,
                        asmName = "return"
                    )
                )
            )
        )

        val result = SemanticRenderer().renderMethod(method)

        assertEquals(
            """
            function add(FunctionObject, NewTarget, this, arg0) {
              let _acc_: any;
              let v0: any;
              _acc_ = arg0;
              v0 = _acc_;
              return v0;
            }
            """.trimIndent(),
            result.text
        )
        assertEquals(DecompileScope.METHOD, result.scope)
        assertEquals(DecompileMode.SEMANTIC, result.mode)
        assertEquals(3, result.mappings.size)
        assertEquals(0x1, result.mappingAt(line = 5, column = 4)?.location?.bytecodeOffset)
    }

    @Test
    fun readableModeCanInlineAccumulatorWhenSafe() {
        val method = SemanticMethod(
            name = "identity",
            parameters = listOf("FunctionObject", "NewTarget", "this", "arg0"),
            registerCount = 0,
            statements = listOf(
                SemanticStatement.Assign(
                    target = SemanticExpr.Acc,
                    value = SemanticExpr.Name("arg0"),
                    location = BytecodeLocation("identity", 0x100, 0, 0, "lda")
                ),
                SemanticStatement.Return(
                    value = SemanticExpr.Acc,
                    location = BytecodeLocation("identity", 0x100, 1, 1, "return")
                )
            )
        )

        val result = ReadableRenderer().renderMethod(method)

        assertEquals(
            """
            function identity(FunctionObject, NewTarget, this, arg0) {
              return arg0;
            }
            """.trimIndent(),
            result.text
        )
        assertEquals(DecompileMode.READABLE, result.mode)
        assertTrue(result.diagnostics.none { it.severity == DiagnosticSeverity.ERROR })
    }

    @Test
    fun escapesPropertyNamesAndStringLiterals() {
        val method = SemanticMethod(
            name = "escaped",
            parameters = listOf("FunctionObject", "NewTarget", "this"),
            registerCount = 0,
            statements = listOf(
                SemanticStatement.Assign(
                    target = SemanticExpr.Property(SemanticExpr.Name("this"), "foo-bar"),
                    value = SemanticExpr.Literal("\"a\\\"b\\n\""),
                    location = BytecodeLocation("escaped", 0x100, 0, 0, "stobjbyname")
                )
            )
        )

        val result = SemanticRenderer().renderMethod(method)

        assertEquals(
            """
            function escaped(FunctionObject, NewTarget, this) {
              let _acc_: any;
              this["foo-bar"] = "a\"b\n";
            }
            """.trimIndent(),
            result.text
        )
    }
}
