package me.yricky.oh.abcd.decompiler.v2

import me.yricky.oh.abcd.decompiler.behaviour.FunSimCtx
import me.yricky.oh.abcd.decompiler.behaviour.IrOp
import me.yricky.oh.abcd.decompiler.behaviour.JSValue
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class IrMethodDecompilerTest {
    @Test
    fun decompilesLocatedIrWithSelectedMode() {
        val input = IrMethodInput(
            name = "identity",
            parameters = listOf("FunctionObject", "NewTarget", "this", "arg0"),
            registerCount = 0,
            ops = listOf(
                LocatedIrOp(
                    IrOp.AssignReg(FunSimCtx.RegId.ACC, IrOp.LoadReg(FunSimCtx.RegId.regId(3))),
                    BytecodeLocation("identity", 0x100, 0, 0, "lda")
                ),
                LocatedIrOp(
                    IrOp.Return.ReturnAcc,
                    BytecodeLocation("identity", 0x100, 1, 1, "return")
                )
            )
        )

        val semantic = IrMethodDecompiler().decompile(input, DecompileOptions(mode = DecompileMode.SEMANTIC))
        val readable = IrMethodDecompiler().decompile(input, DecompileOptions(mode = DecompileMode.READABLE))

        assertEquals(DecompileMode.SEMANTIC, semantic.mode)
        assertEquals(DecompileMode.READABLE, readable.mode)
        assertEquals(
            """
            function identity(FunctionObject, NewTarget, this, arg0) {
              let _acc_: any;
              _acc_ = arg0;
              return _acc_;
            }
            """.trimIndent(),
            semantic.text
        )
        assertEquals(
            """
            function identity(FunctionObject, NewTarget, this, arg0) {
              return arg0;
            }
            """.trimIndent(),
            readable.text
        )
        assertEquals(2, semantic.stats.instructionCount)
        assertEquals(2, semantic.stats.mappingCount)
    }

    @Test
    fun mapsArgumentRegistersAfterLocalRegisters() {
        val input = IrMethodInput(
            name = "withLocals",
            parameters = listOf("FunctionObject", "NewTarget", "this", "arg0"),
            registerCount = 2,
            ops = listOf(
                LocatedIrOp(
                    IrOp.AssignReg(FunSimCtx.RegId.ACC, IrOp.LoadReg(FunSimCtx.RegId.regId(1))),
                    BytecodeLocation("withLocals", 0x100, 0, 0, "lda.local")
                ),
                LocatedIrOp(
                    IrOp.AssignReg(FunSimCtx.RegId.regId(0), IrOp.LoadReg(FunSimCtx.RegId.regId(5))),
                    BytecodeLocation("withLocals", 0x100, 1, 1, "sta.arg")
                )
            )
        )

        val result = IrMethodDecompiler().decompile(input, DecompileOptions(mode = DecompileMode.SEMANTIC))

        assertEquals(
            """
            function withLocals(FunctionObject, NewTarget, this, arg0) {
              let _acc_: any;
              let v0: any;
              let v1: any;
              _acc_ = v1;
              v0 = arg0;
            }
            """.trimIndent(),
            result.text
        )
    }

    @Test
    fun insertsLabelsForJumpTargets() {
        val input = IrMethodInput(
            name = "branchy",
            parameters = listOf("FunctionObject", "NewTarget", "this"),
            registerCount = 0,
            ops = listOf(
                LocatedIrOp(
                    IrOp.JumpIf(4, IrOp.LoadReg(FunSimCtx.RegId.ACC)),
                    BytecodeLocation("branchy", 0x100, 0, 0, "jeqz")
                ),
                LocatedIrOp(
                    IrOp.AssignReg(FunSimCtx.RegId.ACC, IrOp.JustImm(JSValue.Number(1))),
                    BytecodeLocation("branchy", 0x100, 2, 1, "ldai")
                ),
                LocatedIrOp(
                    IrOp.Return.ReturnAcc,
                    BytecodeLocation("branchy", 0x100, 4, 2, "return")
                )
            )
        )

        val result = IrMethodDecompiler().decompile(input, DecompileOptions(mode = DecompileMode.SEMANTIC))

        assertEquals(
            """
            function branchy(FunctionObject, NewTarget, this) {
              let _acc_: any;
              if (_acc_) goto label_0004;
              _acc_ = 1;
              label_0004:
              return _acc_;
            }
            """.trimIndent(),
            result.text
        )
        assertEquals(3, result.stats.instructionCount)
        assertEquals(3, result.stats.mappingCount)
    }

    @Test
    fun includesDebugArtifactsWhenRequested() {
        val input = IrMethodInput(
            name = "debuggable",
            parameters = emptyList(),
            registerCount = 0,
            ops = listOf(
                LocatedIrOp(
                    IrOp.Disabled,
                    BytecodeLocation("debuggable", 0x100, 0, 0, "disabled.op")
                )
            )
        )

        val error = runCatching {
            IrMethodDecompiler().decompile(input, DecompileOptions(includeDebugArtifacts = true))
        }.exceptionOrNull() as DecompileException

        assertTrue(error.artifacts.asm.orEmpty().contains("disabled.op"))
        assertTrue(error.artifacts.ir.orEmpty().contains("Disabled"))
    }

    @Test
    fun annotatesExceptionRegionsInsteadOfFailing() {
        val input = IrMethodInput(
            name = "tryMethod",
            parameters = emptyList(),
            registerCount = 0,
            exceptionRegions = listOf(
                ExceptionRegion(
                    startPc = 0,
                    length = 4,
                    catches = listOf(ExceptionHandler(typeIdx = 0, handlerPc = 4, codeSize = 2))
                )
            ),
            ops = listOf(
                LocatedIrOp(
                    IrOp.Return.ReturnUndefined,
                    BytecodeLocation("tryMethod", 0x100, 0, 0, "returnundefined")
                )
            )
        )

        val result = IrMethodDecompiler().decompile(input, DecompileOptions(mode = DecompileMode.SEMANTIC))

        assertEquals(
            """
            function tryMethod() {
              let _acc_: any;
              /* try 0x0..0x4 catch(type=0, handler=0x4, size=2) */
              return;
            }
            """.trimIndent(),
            result.text
        )
        assertEquals(1, result.stats.exceptionRegionCount)
    }
}
