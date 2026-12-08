# A whole program on one page

Types, an interface, a failure, cleanup and a test, as they stand together in a real module. Nothing is set up anywhere else.

`todo.ft`, from `docs/guide/tour.md#2`:

```fortis
import fortis.host { Console }

export type TodoId = Int<1..>

export enum Status derive Equatable {
  Open
  Done(by: String)
  Dropped(reason: String)
}

export error EmptyTitle {
  code: "todo.empty_title"
  payload { id: TodoId }
  message: "to-do ${id} has an empty title"
}

export interface Describable {
  pure func describe(self) String
}

export mixin Labelled {
  requires pure func title(self) String
  export pure func label(self) String => "[${self.title()}]"
}

export class Todo implements Describable with Labelled {
  export id: TodoId
  name: String
  status: Status

  export pure try func create(id: TodoId, name: owned String) Todo {
    if name.byteCount() == 0 {
      fail EmptyTitle(id: id)
    }
    return Todo(id, name: move name, status: Open)
  }

  export pure func title(self) String => copy self.name

  export pure func finish(editable self, by: StringView) {
    self.status = Done(by: by as String)
  }

  export pure func isOpen(self) Bool => self.status == Open

  export pure func describe(self) String {
    let phase = match self.status {
      Open => "open"
      Done(by: who) => "done by ${who}"
      Dropped(reason: why) => "dropped: ${why}"
    }
    return "${self.id} ${self.label()} ${phase}"
  }
}

export pure func countOpen(todos: List[Todo]) Int {
  let open = pure noalloc fn(t: Todo) Bool => t.isOpen()
  return todos.countWhere(open)
}

func show(console: Console, todos: List[Todo]) {
  defer {
    console.print("${countOpen(todos)} open")
  }
  for t in todos {
    console.print(t.describe())
  }
}

try func main(console: Console) {
  let mut first = Todo.create(id: TodoId(1), name: "write the guide") or fail
  let second = Todo.create(id: TodoId(2), name: "check the examples") or fail
  first.finish("ada")
  let todos = List.of(move first, move second)
  show(console, todos)
  let fallback = Todo.create(id: TodoId(3), name: "") catch e {
    report e
    recover Todo.create(id: TodoId(3), name: "untitled") or fail
  }
  console.print(fallback.describe())
}

test "a new to-do is open" {
  let t = Todo.create(id: TodoId(9), name: "x")
  expect t.isOpen()
}
```

Expected output:

```
1 [write the guide] done by ada
2 [check the examples] open
1 open
3 [untitled] open
```

Review notes:

1. **An id is not just a number**: `TodoId` is a type of its own, from 1 up. No other `Int` is taken for one by accident. (line 3)
2. **A closed set of states**: `Done` and `Dropped` carry what belongs to them, and the `match` has to answer all three. (lines 5–9, 47–51)
3. **Made only when valid**: `name` and `status` are private, so other modules go through `create`, which refuses an empty title. (lines 28–29, 31–36)
4. **Change is in the signature**: `editable self` says that `finish` changes the to-do. `describe` takes plain `self`, and cannot. (lines 40, 46)
5. **Runs on the way out**: `defer` prints the count when `show` ends, whichever way it ends. (lines 62–64)
6. **Passed on, or replaced**: `or fail` passes a failure up. `catch` reports it and carries on with another title. (lines 71–72, 76–79)
7. **The test is beside the code**: `fortis test` runs it. (lines 83–86)

The chapter that teaches it: [A tour of Fortis](/docs/guide/tour.md#a-whole-program).
