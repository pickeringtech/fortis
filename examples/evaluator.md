# Overflow is a failure

An expression tree, printed and evaluated in seventy lines. Overflow and division by zero come back as failures, beside the expression that caused them.

`evaluator.ft`, from `docs/guide/worked-examples.md#4`:

```fortis
import fortis.host { Console }

export error DivideByZero {
  code: "calc.divide_by_zero"
}

enum Expr {
  Number(value: Int)
  Add(left: Expr, right: Expr)
  Multiply(left: Expr, right: Expr)
  Divide(left: Expr, right: Expr)
  Negate(operand: Expr)
}

pure try func eval(e: Expr) Int {
  return match e {
    Number(value: v) => v
    Add(left: l, right: r) => {
      let a = eval(l) or fail
      let b = eval(r) or fail
      give a + b or fail
    }
    Multiply(left: l, right: r) => {
      let a = eval(l) or fail
      let b = eval(r) or fail
      give a * b or fail
    }
    Divide(left: l, right: r) => {
      let a = eval(l) or fail
      let b = eval(r) or fail
      if b == 0 {
        fail DivideByZero()
      }
      give a / b or fail
    }
    Negate(operand: o) => {
      let a = eval(o) or fail
      give 0 - a or fail
    }
  }
}

pure func show(e: Expr) String {
  return match e {
    Number(value: v) => "${v}"
    Add(left: l, right: r) => "(${show(l)} + ${show(r)})"
    Multiply(left: l, right: r) => "(${show(l)} * ${show(r)})"
    Divide(left: l, right: r) => "(${show(l)} / ${show(r)})"
    Negate(operand: o) => "-${show(o)}"
  }
}

pure func number(v: Int) Expr => Number(value: v)

func main(console: Console) {
  let examples = List.of(
    Expr.Add(left: number(2), right: Multiply(left: number(3), right: number(4))),
    Negate(operand: Divide(left: number(10), right: number(3))),
    Divide(left: number(1), right: Add(left: number(2), right: Negate(operand: number(2)))),
    Multiply(left: number(4611686018427387904), right: number(2)),
  )
  for e in examples {
    match eval(e) {
      success(v) => console.print("${show(e)} = ${v}")
      failure(f) => {
        console.print("${show(e)} fails: ${f.code}")
        report f
      }
    }
  }
}
```

Expected output:

```
(2 + (3 * 4)) = 14
-(10 / 3) = -3
(1 / (2 + -2)) fails: calc.divide_by_zero
(4611686018427387904 * 2) fails: numeric.overflow
```

Review notes:

1. **A tree that owns its branches**: `Expr` holds `Expr`. Each node owns its children, with no pointers to look after. (lines 7–13)
2. **Every shape has an answer**: Add a sixth variant, and the checker names both `match`es that do not cover it. (lines 16, 44)
3. **Checked arithmetic**: `a * b` can overflow, so its result has to be handled. `or fail` passes the overflow up. (lines 21, 26, 34, 38)
4. **A failure with a name**: Dividing by zero has an error of its own, with a stable code. (lines 3–5, 31–33)
5. **Too big for 64 bits**: Twice 4,611,686,018,427,387,904 does not fit. The output says `numeric.overflow`, and no number. (line 60)
6. **Both results, side by side**: The loop prints the value or the code, reports the failure and goes on. (lines 63–69)

The chapter that teaches it: [Worked examples](/docs/guide/worked-examples.md#an-expression-evaluator).
