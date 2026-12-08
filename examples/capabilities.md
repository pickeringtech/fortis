# Authority as a parameter

A function that prints, waits or draws random numbers needs that capability as a parameter. A test is given its own, so it touches nothing real and waits for nothing.

`greet.ft`, from `docs/guide/14-tests.md#11`:

```fortis
import fortis.host { Console, Clock, Random, Environment }

func greet(console: Console, name: StringView) {
  console.print("hello ${name}")
}

test "greets by name" (console: Console) {
  greet(console, "Ann")
  expect console.printed() == List.of("hello Ann")
}

test "the clock starts at the epoch and sleeps instantly" (clock: Clock) {
  expect clock.now() == Timestamp.epoch()
  await clock.sleep(Duration.seconds(2))
  expect clock.elapsedSince(Timestamp.epoch()).nanoseconds() == 2000000000
}

test "random repeats for the same seed" (random: Random, env: Environment) {
  let a = random.seeded(42)
  let b = random.seeded(42)
  expect a.below(1000000) == b.below(1000000)
  expect env.get("PATH") == null
}
```

`fortis test greet.ft` runs its tests, and they pass.

Review notes:

1. **Authority is a parameter**: `greet` can print because it is given a console. Without one, it could not. (line 3)
2. **A console that remembers**: The test's console keeps each line, and `printed()` gives them back. (lines 7–10)
3. **Two seconds, at once**: The test's clock starts at the epoch, and sleeping moves it on without waiting. (lines 12–16)
4. **Random, and repeatable**: The same seed gives the same numbers. (lines 18–21)
5. **Nothing from your machine**: The environment is empty in a test, even `PATH`. (line 22)

The chapter that teaches it: [Tests](/docs/guide/14-tests.md#capabilities-in-tests).
