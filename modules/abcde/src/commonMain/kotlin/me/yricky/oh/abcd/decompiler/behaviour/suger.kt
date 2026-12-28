package me.yricky.oh.abcd.decompiler.behaviour

import me.yricky.oh.abcd.isa.Inst.Companion.toUnsignedInt

fun IrOp.Expression.st2Acc(): IrOp = IrOp.AssignReg(FunSimCtx.RegId.ACC, this)
fun JSValue.just(): IrOp.Expression = IrOp.JustImm(this)
fun FunSimCtx.RegId.ld(): IrOp.Expression = IrOp.LoadReg(this)
fun regId(opUnit: Number): FunSimCtx.RegId = FunSimCtx.RegId.regId(opUnit.toUnsignedInt())
