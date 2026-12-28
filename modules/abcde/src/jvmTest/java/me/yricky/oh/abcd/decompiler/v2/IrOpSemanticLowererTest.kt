package me.yricky.oh.abcd.decompiler.v2

import me.yricky.oh.abcd.decompiler.behaviour.FunSimCtx
import me.yricky.oh.abcd.decompiler.behaviour.IrOp
import me.yricky.oh.abcd.decompiler.behaviour.JSValue
import org.junit.Assert.assertEquals
import org.junit.Test

class IrOpSemanticLowererTest {
    @Test
    fun lowersSimpleRegisterFlowIntoSemanticMethod() {
        val lowerer = IrOpSemanticLowerer()

        val method = lowerer.lower(
            name = "simple",
            parameters = listOf("FunctionObject", "NewTarget", "this"),
            registerCount = 1,
            ops = listOf(
                LocatedIrOp(
                    op = IrOp.AssignReg(
                        left = FunSimCtx.RegId.ACC,
                        right = IrOp.JustImm(JSValue.Number(7))
                    ),
                    location = BytecodeLocation("simple", 0x100, 0x0, 0, "ldai")
                ),
                LocatedIrOp(
                    op = IrOp.AssignReg(
                        left = FunSimCtx.RegId.regId(0),
                        right = IrOp.LoadReg(FunSimCtx.RegId.ACC)
                    ),
                    location = BytecodeLocation("simple", 0x100, 0x1, 1, "sta")
                ),
                LocatedIrOp(
                    op = IrOp.Return.ReturnAcc,
                    location = BytecodeLocation("simple", 0x100, 0x2, 2, "return")
                )
            )
        )

        assertEquals("simple", method.name)
        assertEquals(1, method.registerCount)
        assertEquals(
            listOf(
                SemanticStatement.Assign(SemanticExpr.Acc, SemanticExpr.Literal("7"), BytecodeLocation("simple", 0x100, 0x0, 0, "ldai")),
                SemanticStatement.Assign(SemanticExpr.Register(0), SemanticExpr.Acc, BytecodeLocation("simple", 0x100, 0x1, 1, "sta")),
                SemanticStatement.Return(SemanticExpr.Acc, BytecodeLocation("simple", 0x100, 0x2, 2, "return"))
            ),
            method.statements
        )
    }

    @Test(expected = DecompileException::class)
    fun throwsForUnsupportedIrOperation() {
        IrOpSemanticLowerer().lower(
            name = "unsupported",
            parameters = emptyList(),
            registerCount = 0,
            ops = listOf(
                LocatedIrOp(
                    op = IrOp.Disabled,
                    location = BytecodeLocation("unsupported", 0x100, 0x0, 0, "bad.op")
                )
            )
        )
    }

    @Test
    fun preservesLexicalSlotsInSemanticMode() {
        val method = IrOpSemanticLowerer().lower(
            name = "lexical",
            parameters = emptyList(),
            registerCount = 0,
            ops = listOf(
                LocatedIrOp(
                    op = IrOp.AssignReg(
                        left = FunSimCtx.RegId.lexId(2, 7),
                        right = IrOp.LoadReg(FunSimCtx.RegId.ACC)
                    ),
                    location = BytecodeLocation("lexical", 0x100, 0x0, 0, "stlexvar")
                )
            )
        )

        assertEquals(
            listOf(
                SemanticStatement.Assign(
                    SemanticExpr.LexSlot(level = 2, slot = 7),
                    SemanticExpr.Acc,
                    BytecodeLocation("lexical", 0x100, 0x0, 0, "stlexvar")
                )
            ),
            method.statements
        )
    }

    @Test
    fun lowersCallWithExplicitThisThroughRuntimeCall() {
        val method = IrOpSemanticLowerer().lower(
            name = "callThis",
            parameters = listOf("FunctionObject", "NewTarget", "this", "arg0"),
            registerCount = 0,
            ops = listOf(
                LocatedIrOp(
                    op = IrOp.AssignReg(
                        left = FunSimCtx.RegId.ACC,
                        right = IrOp.CallAcc(
                            args = listOf(FunSimCtx.RegId.regId(3)),
                            overrideThis = FunSimCtx.RegId.THIS
                        )
                    ),
                    location = BytecodeLocation("callThis", 0x100, 0x0, 0, "callthis1")
                )
            )
        )

        assertEquals(
            listOf(
                SemanticStatement.Assign(
                    SemanticExpr.Acc,
                    SemanticExpr.Call(
                        SemanticExpr.Property(SemanticExpr.Acc, "call"),
                        listOf(SemanticExpr.Name("this"), SemanticExpr.Name("arg0"))
                    ),
                    BytecodeLocation("callThis", 0x100, 0x0, 0, "callthis1")
                )
            ),
            method.statements
        )
    }

    @Test
    fun lowersTemplateObjectThroughRuntimeHelper() {
        val method = IrOpSemanticLowerer().lower(
            name = "template",
            parameters = emptyList(),
            registerCount = 0,
            ops = listOf(
                LocatedIrOp(
                    op = IrOp.AssignReg(
                        left = FunSimCtx.RegId.ACC,
                        right = IrOp.UaExp.GetTemplateObject(IrOp.LoadReg(FunSimCtx.RegId.ACC))
                    ),
                    location = BytecodeLocation("template", 0x100, 0x0, 0, "gettemplateobject")
                )
            )
        )

        assertEquals(
            listOf(
                SemanticStatement.Assign(
                    SemanticExpr.Acc,
                    SemanticExpr.Call(
                        SemanticExpr.Name("__abc_get_template_object"),
                        listOf(SemanticExpr.Acc)
                    ),
                    BytecodeLocation("template", 0x100, 0x0, 0, "gettemplateobject")
                )
            ),
            method.statements
        )
    }
}
