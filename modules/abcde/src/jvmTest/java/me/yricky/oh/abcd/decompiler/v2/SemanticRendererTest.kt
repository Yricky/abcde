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
    fun readableModeCanRecoverAsyncAwaitStateMachine() {
        val method = SemanticMethod(
            name = "resolveMessageLinkMessages",
            parameters = listOf(
                "FunctionObject",
                "NewTarget",
                "this",
                "routeConfig",
                "rustClient",
                "link",
                "previewToken",
                "token",
                "openFromChatId",
                "uiContext"
            ),
            registerCount = 13,
            statements = listOf(
                raw("/* try 0x4..0xa7 catch(type=0, handler=0xa7, size=0) */"),
                raw("/* nop */"),
                assign(reg(0), call(name("__abc_async_function_enter"))),
                assignAcc(SemanticExpr.Literal("1")),
                assign(reg(2), SemanticExpr.Acc)
            ) + asyncReturnIfTrue(
                methodName = "step1",
                labelAfterReturn = "label_step2"
            ) + asyncReturnIfTrue(
                methodName = "step2",
                labelAfterReturn = "label_resolve"
            ) + listOf(
                assignAcc(name("this")),
                assignAcc(prop(SemanticExpr.Acc, "resolvePermission")),
                assignAcc(call(prop(SemanticExpr.Acc, "call"), name("this"), name("rustClient"), name("token"), name("routeConfig"))),
                assignAcc(name("undefined")),
                assignAcc(call(name("__abc_async_function_resolve"), reg(0), SemanticExpr.Acc)),
                SemanticStatement.Return(SemanticExpr.Acc),
                assign(reg(1), SemanticExpr.Acc),
                assignAcc(reg(1)),
                assignAcc(call(name("__abc_async_function_reject"), reg(0), SemanticExpr.Acc)),
                SemanticStatement.Return(SemanticExpr.Acc)
            )
        )

        val result = ReadableRenderer().renderMethod(method)

        assertEquals(
            """
            async function resolveMessageLinkMessages(routeConfig, rustClient, link, previewToken, token, openFromChatId, uiContext) {
              if (await this.step1(routeConfig, rustClient, link, previewToken, token, openFromChatId, uiContext)) {
                return;
              }
              if (await this.step2(routeConfig, rustClient, link, previewToken, token, openFromChatId, uiContext)) {
                return;
              }
              this.resolvePermission(rustClient, token, routeConfig);
            }
            """.trimIndent(),
            result.text
        )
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

    private fun asyncReturnIfTrue(methodName: String, labelAfterReturn: String): List<SemanticStatement> {
        return listOf(
            assignAcc(name("this")),
            assignAcc(prop(SemanticExpr.Acc, methodName)),
            assign(reg(5), name("this")),
            assign(reg(6), name("routeConfig")),
            assign(reg(7), name("rustClient")),
            assign(reg(8), name("link")),
            assign(reg(9), name("previewToken")),
            assign(reg(10), name("token")),
            assign(reg(11), name("openFromChatId")),
            assign(reg(12), name("uiContext")),
            assignAcc(call(prop(SemanticExpr.Acc, "call"), reg(5), reg(6), reg(7), reg(8), reg(9), reg(10), reg(11), reg(12))),
            assignAcc(call(name("__abc_async_function_await_uncaught"), reg(0), SemanticExpr.Acc)),
            assignAcc(call(name("__abc_suspend_generator"), reg(0), SemanticExpr.Acc)),
            assignAcc(reg(0)),
            assignAcc(call(name("__abc_resume_generator"), SemanticExpr.Acc)),
            assign(reg(3), SemanticExpr.Acc),
            assignAcc(reg(0)),
            assignAcc(call(name("__abc_get_resume_mode"), SemanticExpr.Acc)),
            assign(reg(4), SemanticExpr.Acc),
            assignAcc(reg(2)),
            assignAcc(SemanticExpr.Literal("(v4 == _acc_)")),
            raw("if ((_acc_ == 0)) goto ${labelAfterReturn}_no_throw;"),
            assignAcc(reg(3)),
            SemanticStatement.Throw(SemanticExpr.Acc),
            SemanticStatement.Label("${labelAfterReturn}_no_throw"),
            assignAcc(reg(3)),
            assignAcc(SemanticExpr.Literal("(_acc_ == false)")),
            raw("if ((_acc_ != 0)) goto $labelAfterReturn;"),
            assignAcc(name("undefined")),
            assignAcc(call(name("__abc_async_function_resolve"), reg(0), SemanticExpr.Acc)),
            SemanticStatement.Return(SemanticExpr.Acc),
            SemanticStatement.Label(labelAfterReturn)
        )
    }

    private fun assign(target: SemanticExpr, value: SemanticExpr): SemanticStatement {
        return SemanticStatement.Assign(target = target, value = value)
    }

    private fun assignAcc(value: SemanticExpr): SemanticStatement {
        return assign(SemanticExpr.Acc, value)
    }

    private fun reg(index: Int): SemanticExpr.Register = SemanticExpr.Register(index)

    private fun name(value: String): SemanticExpr.Name = SemanticExpr.Name(value)

    private fun prop(receiver: SemanticExpr, name: String): SemanticExpr.Property {
        return SemanticExpr.Property(receiver, name)
    }

    private fun call(callee: SemanticExpr, vararg args: SemanticExpr): SemanticExpr.Call {
        return SemanticExpr.Call(callee, args.toList())
    }

    private fun raw(text: String): SemanticStatement.Raw = SemanticStatement.Raw(text)
}
