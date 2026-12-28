package me.yricky.oh.abcd.decompiler.v2

import me.yricky.oh.abcd.decompiler.behaviour.FunSimCtx
import me.yricky.oh.abcd.decompiler.behaviour.IrOp
import me.yricky.oh.abcd.decompiler.behaviour.JSValue

data class LocatedIrOp(
    val op: IrOp,
    val location: BytecodeLocation
)

private data class RegisterContext(
    val localRegisterCount: Int,
    val parameters: List<String>
) {
    fun reg(regId: FunSimCtx.RegId): SemanticExpr {
        return when {
            regId == FunSimCtx.RegId.ACC -> SemanticExpr.Acc
            regId == FunSimCtx.RegId.GLOBAL -> SemanticExpr.Name("AtkTsGlobal")
            regId == FunSimCtx.RegId.THIS -> SemanticExpr.Name("this")
            regId == FunSimCtx.RegId.ARGUMENTS -> SemanticExpr.Name("arguments")
            regId.isReg() -> registerOrParameter(regId.getRegV().toInt())
            (regId.value and FunSimCtx.RegId.MASK) == FunSimCtx.RegId.MASK_LEX -> {
                val payload = regId.value and 0xffff_ffffL
                SemanticExpr.LexSlot(
                    level = (payload ushr 16).toInt() and 0xffff,
                    slot = payload.toInt() and 0xffff
                )
            }
            else -> SemanticExpr.Name(regId.toJS().removePrefix("__").removeSuffix("__"))
        }
    }

    private fun registerOrParameter(index: Int): SemanticExpr {
        if (index < localRegisterCount) return SemanticExpr.Register(index)
        val parameterIndex = index - localRegisterCount
        return SemanticExpr.Name(parameters.getOrElse(parameterIndex) { "arg_reg_$index" })
    }
}

class IrOpSemanticLowerer {
    fun lower(
        name: String,
        parameters: List<String>,
        registerCount: Int,
        ops: List<LocatedIrOp>
    ): SemanticMethod {
        val registerContext = RegisterContext(registerCount, parameters)
        val jumpTargets = ops.asSequence()
            .mapNotNull { jumpTargetLabel(it) }
            .toSet()
        return SemanticMethod(
            name = name,
            parameters = parameters,
            registerCount = registerCount,
            statements = ops.flatMap { locatedOp ->
                val targetLabel = locatedOp.location.bytecodeOffset
                    ?.let { labelName(it) }
                    ?.takeIf { it in jumpTargets }
                buildList {
                    targetLabel?.let { add(SemanticStatement.Label(it)) }
                    add(lowerStatement(locatedOp.op, locatedOp.location, registerContext))
                }
            }
        )
    }

    private fun lowerStatement(
        op: IrOp,
        location: BytecodeLocation,
        registerContext: RegisterContext
    ): SemanticStatement {
        return when (op) {
            IrOp.Debugger -> SemanticStatement.Raw("debugger;", location)
            IrOp.Deprecated -> SemanticStatement.Raw("__abc_deprecated();", location)
            IrOp.NOP -> SemanticStatement.Raw("/* nop */", location)
            is IrOp.JustAnno -> SemanticStatement.Raw("/* ${op.anno} */", location)
            is IrOp.NewLex -> SemanticStatement.Raw("__abc_new_lex(${op.size});", location)
            is IrOp.StoreModuleVar -> SemanticStatement.Assign(
                SemanticExpr.Name("__module_${op.slot}"),
                SemanticExpr.Acc,
                location
            )
            is IrOp.StoreArraySpread -> SemanticStatement.Assign(
                SemanticExpr.Acc,
                SemanticExpr.Call(
                    SemanticExpr.Name("__abc_store_array_spread"),
                    listOf(registerContext.reg(op.array), registerContext.reg(op.index), SemanticExpr.Acc)
                ),
                location
            )
            is IrOp.StoreSuperByName -> SemanticStatement.Raw(
                "__abc_store_super_by_name(${quoteStringLiteral(op.name)}, ${renderFallbackExpr(registerContext.reg(op.receiver))}, _acc_);",
                location
            )
            is IrOp.CheckSuperCall -> SemanticStatement.Raw("__abc_check_super_call(_acc_, ${op.kind});", location)
            is IrOp.RuntimeStatement -> SemanticStatement.Raw(
                renderFallbackExpr(
                    SemanticExpr.Call(
                        SemanticExpr.Name(op.name),
                        op.args.map { expr(it, location, registerContext) }
                    )
                ) + ";",
                location
            )
            is IrOp.AssignReg -> SemanticStatement.Assign(
                registerContext.reg(op.left),
                expr(op.right, location, registerContext),
                location
            )
            is IrOp.AssignObj -> SemanticStatement.Assign(
                expr(op.left, location, registerContext),
                expr(op.right, location, registerContext),
                location
            )
            is IrOp.DeleteProp -> SemanticStatement.Raw(
                "delete ${renderFallbackExpr(registerContext.reg(op.obj))}[${renderFallbackExpr(registerContext.reg(op.prop))}];",
                location
            )
            is IrOp.Return -> SemanticStatement.Return(
                if (op.hasValue) SemanticExpr.Acc else null,
                location
            )
            IrOp.Throw.Acc -> SemanticStatement.Throw(SemanticExpr.Acc, location)
            is IrOp.Throw.Error -> SemanticStatement.Throw(
                SemanticExpr.Call(
                    SemanticExpr.Name("Error"),
                    listOf(SemanticExpr.Literal(quoteStringLiteral(op.type)))
                ),
                location
            )
            is IrOp.Jump -> SemanticStatement.Raw("goto ${targetOffset(location, op.offset)};", location)
            is IrOp.JumpIf -> SemanticStatement.Raw(
                "if (${renderFallbackExpr(expr(op.condition, location, registerContext))}) goto ${targetOffset(location, op.offset)};",
                location
            )
            is IrOp.UnImplemented -> unsupported(location, "instruction is not implemented")
            IrOp.Disabled -> unsupported(location, "instruction is disabled in this ISA")
        }
    }

    private fun expr(
        exp: IrOp.Expression,
        location: BytecodeLocation,
        registerContext: RegisterContext
    ): SemanticExpr {
        return when (exp) {
            is IrOp.JustImm -> jsValue(exp.value)
            is IrOp.LoadReg -> registerContext.reg(exp.regId)
            is IrOp.LoadExternalModule -> SemanticExpr.Name(exp.ext.localName ?: "__abc_external_module")
            is IrOp.GetModuleNamespace -> SemanticExpr.Call(
                SemanticExpr.Name("import"),
                listOf(SemanticExpr.Literal(quoteStringLiteral(exp.ns.toString())))
            )
            is IrOp.DynamicImport -> SemanticExpr.Call(
                SemanticExpr.Name("import"),
                listOf(registerContext.reg(exp.regId))
            )
            is IrOp.RuntimeCall -> SemanticExpr.Call(
                SemanticExpr.Name(exp.name),
                exp.args.map { expr(it, location, registerContext) }
            )
            is IrOp.LoadModuleVar -> SemanticExpr.Name("__module_${exp.slot}")
            is IrOp.NewInst -> SemanticExpr.Call(
                SemanticExpr.Name("__abc_new"),
                listOf(registerContext.reg(exp.clazz)) + exp.constructorArgs.map { registerContext.reg(it) }
            )
            is IrOp.CallAcc -> callAcc(exp, registerContext)
            is IrOp.SuperCall -> SemanticExpr.Call(
                SemanticExpr.Name("__abc_super_call"),
                exp.args.map { registerContext.reg(it) }
            )
            is IrOp.NewClass -> SemanticExpr.Call(
                SemanticExpr.Name("__abc_define_class"),
                listOf(
                    SemanticExpr.Literal(quoteStringLiteral(exp.constructor.method.name)),
                    registerContext.reg(exp.parent)
                )
            )
            is IrOp.ObjField.Name -> SemanticExpr.Property(registerContext.reg(exp.obj), exp.name)
            is IrOp.ObjField.Index -> SemanticExpr.Index(registerContext.reg(exp.obj), SemanticExpr.Literal(exp.index.toString()))
            is IrOp.ObjField.Value -> SemanticExpr.Index(registerContext.reg(exp.obj), registerContext.reg(exp.value))
            is IrOp.BiExp.Add -> binary("+", exp, location, registerContext)
            is IrOp.BiExp.Sub -> binary("-", exp, location, registerContext)
            is IrOp.BiExp.Mul -> binary("*", exp, location, registerContext)
            is IrOp.BiExp.Div -> binary("/", exp, location, registerContext)
            is IrOp.BiExp.Mod -> binary("%", exp, location, registerContext)
            is IrOp.BiExp.Eq -> binary("==", exp, location, registerContext)
            is IrOp.BiExp.NEq -> binary("!=", exp, location, registerContext)
            is IrOp.BiExp.Less -> binary("<", exp, location, registerContext)
            is IrOp.BiExp.LEq -> binary("<=", exp, location, registerContext)
            is IrOp.BiExp.Ge -> binary(">", exp, location, registerContext)
            is IrOp.BiExp.GEq -> binary(">=", exp, location, registerContext)
            is IrOp.BiExp.Shl -> binary("<<", exp, location, registerContext)
            is IrOp.BiExp.Shr -> binary(">>>", exp, location, registerContext)
            is IrOp.BiExp.AShr -> binary(">>", exp, location, registerContext)
            is IrOp.BiExp.And -> binary("&", exp, location, registerContext)
            is IrOp.BiExp.Or -> binary("|", exp, location, registerContext)
            is IrOp.BiExp.Xor -> binary("^", exp, location, registerContext)
            is IrOp.BiExp.Exp -> binary("**", exp, location, registerContext)
            is IrOp.BiExp.IsIn -> binary("in", exp, location, registerContext)
            is IrOp.BiExp.InstOf -> binary("instanceof", exp, location, registerContext)
            is IrOp.BiExp.StrictEq -> binary("===", exp, location, registerContext)
            is IrOp.BiExp.StrictNEq -> binary("!==", exp, location, registerContext)
            is IrOp.UaExp.TypeOf -> unary("typeof", exp.source, location, registerContext, callLike = true)
            is IrOp.UaExp.ToNumber -> runtimeUnary("ToNumber", exp.source, location, registerContext)
            is IrOp.UaExp.ToNumeric -> runtimeUnary("ToNumeric", exp.source, location, registerContext)
            is IrOp.UaExp.Neg -> unary("-", exp.source, location, registerContext)
            is IrOp.UaExp.Not -> unary("~", exp.source, location, registerContext)
            is IrOp.UaExp.Inc -> SemanticExpr.Literal("(${renderFallbackExpr(expr(exp.source, location, registerContext))} + 1)")
            is IrOp.UaExp.Dec -> SemanticExpr.Literal("(${renderFallbackExpr(expr(exp.source, location, registerContext))} - 1)")
            is IrOp.UaExp.IsTrue -> SemanticExpr.Literal("(${renderFallbackExpr(expr(exp.source, location, registerContext))} == true)")
            is IrOp.UaExp.IsFalse -> SemanticExpr.Literal("(${renderFallbackExpr(expr(exp.source, location, registerContext))} == false)")
            is IrOp.UaExp.GetTemplateObject -> SemanticExpr.Call(
                SemanticExpr.Name("__abc_get_template_object"),
                listOf(expr(exp.source, location, registerContext))
            )
        }
    }

    private fun callAcc(exp: IrOp.CallAcc, registerContext: RegisterContext): SemanticExpr.Call {
        val args = exp.args.map { registerContext.reg(it) }
        val thisArg = exp.overrideThis?.let { registerContext.reg(it) }
        return if (thisArg == null) {
            SemanticExpr.Call(SemanticExpr.Acc, args)
        } else {
            SemanticExpr.Call(SemanticExpr.Property(SemanticExpr.Acc, "call"), listOf(thisArg) + args)
        }
    }

    private fun binary(
        op: String,
        exp: IrOp.BiExp,
        location: BytecodeLocation,
        registerContext: RegisterContext
    ): SemanticExpr {
        return SemanticExpr.Literal(
            "(${renderFallbackExpr(expr(exp.l, location, registerContext))} $op ${renderFallbackExpr(expr(exp.r, location, registerContext))})"
        )
    }

    private fun unary(
        op: String,
        source: IrOp.Expression,
        location: BytecodeLocation,
        registerContext: RegisterContext,
        callLike: Boolean = false
    ): SemanticExpr {
        val src = renderFallbackExpr(expr(source, location, registerContext))
        return if (callLike) {
            SemanticExpr.Literal("$op($src)")
        } else {
            SemanticExpr.Literal("($op$src)")
        }
    }

    private fun runtimeUnary(
        name: String,
        source: IrOp.Expression,
        location: BytecodeLocation,
        registerContext: RegisterContext
    ): SemanticExpr {
        return SemanticExpr.Call(SemanticExpr.Name(name), listOf(expr(source, location, registerContext)))
    }

    private fun jsValue(value: JSValue): SemanticExpr {
        return when (value) {
            JSValue.Undefined, JSValue.Hole -> SemanticExpr.Name("undefined")
            JSValue.Null -> SemanticExpr.Name("null")
            JSValue.True -> SemanticExpr.Name("true")
            JSValue.False -> SemanticExpr.Name("false")
            JSValue.Nan -> SemanticExpr.Name("NaN")
            JSValue.Infinity -> SemanticExpr.Name("Infinity")
            is JSValue.Number -> SemanticExpr.Literal(value.value.toString())
            is JSValue.BigInt -> SemanticExpr.Literal("${value.value}n")
            is JSValue.Str -> SemanticExpr.Literal(quoteStringLiteral(value.value))
            is JSValue.ArrInst -> SemanticExpr.Literal(
                value.content.joinToString(prefix = "[", postfix = "]") { renderFallbackExpr(jsValue(it)) }
            )
            is JSValue.ObjInst -> SemanticExpr.Literal(
                value.content.entries.joinToString(prefix = "{", postfix = "}") {
                    "${quoteStringLiteral(it.key)}: ${renderFallbackExpr(jsValue(it.value))}"
                }
            )
            is JSValue.InternalLiteral -> SemanticExpr.Call(
                SemanticExpr.Name("__abc_literal"),
                listOf(
                    SemanticExpr.Literal(quoteStringLiteral(value.kind)),
                    SemanticExpr.Literal(quoteStringLiteral(value.value))
                )
            )
            is JSValue.Function -> SemanticExpr.Name("function ${value.method.name}")
            is JSValue.ClassObj -> SemanticExpr.Name("__abc_class")
            is JSValue.Error -> SemanticExpr.Name("Error")
            JSValue.Symbol.Iterator -> SemanticExpr.Name("Symbol.iterator")
            JSValue.Symbol.SymbolObj -> SemanticExpr.Name("Symbol")
        }
    }

    private fun targetOffset(location: BytecodeLocation, relativeOffset: Int): String {
        return labelName(targetOffsetValue(location, relativeOffset))
    }

    private fun jumpTargetLabel(op: LocatedIrOp): String? {
        val offset = when (val irOp = op.op) {
            is IrOp.Jump -> irOp.offset
            is IrOp.JumpIf -> irOp.offset
            else -> return null
        }
        return labelName(targetOffsetValue(op.location, offset))
    }

    private fun targetOffsetValue(location: BytecodeLocation, relativeOffset: Int): Int {
        return (location.bytecodeOffset ?: 0) + relativeOffset
    }

    private fun labelName(target: Int): String {
        return "label_${target.toString(16).padStart(4, '0')}"
    }

    private fun renderFallbackExpr(expr: SemanticExpr): String {
        return SemanticRenderer().renderExpr(expr)
    }

    private fun unsupported(location: BytecodeLocation, detail: String): Nothing {
        throw DecompileException(
            category = DecompileFailureCategory.UNSUPPORTED_OPCODE,
            location = location,
            detail = detail
        )
    }
}
